//! BGRA da captura para NV12 do encoder, já no tamanho do vídeo, pelo Video Processor do D3D11 (o `GpuColorConverter`
//! da 1.8.5): o quadro não passa pela CPU. E a entrega ao encoder (o `VideoEncoder.Encode` da 1.8.5): a textura direto
//! para o NVENC/AMF, ou a cópia de staging para os outros.

use crate::gpu::{GpuDevice, text};
use screenflow_ffmpeg::video::{EncodedPacket, VideoEncoder};
use std::sync::Arc;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_FLAG, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_FLAG, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Texture2D,
    ID3D11VideoContext, ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709, DXGI_FORMAT_NV12, DXGI_RATIONAL,
};
use windows::core::Interface;

pub struct GpuColorConverter {
    gpu: Arc<GpuDevice>,
    video_context: ID3D11VideoContext,
    processor: ID3D11VideoProcessor,
    input_view: ID3D11VideoProcessorInputView,
    output_view: ID3D11VideoProcessorOutputView,
    pub output: ID3D11Texture2D,
    pub output_width: i32,
    pub output_height: i32,
}

// SAFETY: objetos do device com a proteção multithread ligada; usados por uma thread de cada vez (a do pipeline).
unsafe impl Send for GpuColorConverter {}

impl GpuColorConverter {
    pub fn new(gpu: Arc<GpuDevice>, source: &ID3D11Texture2D, source_width: i32, source_height: i32, output_width: i32, output_height: i32, fps: i32) -> Result<Self, String> {
        // SAFETY: chamadas D3D11 com objetos válidos; as descrições vivem durante cada chamada.
        unsafe {
            let video_device: ID3D11VideoDevice = gpu.device.cast().map_err(text)?;
            let video_context: ID3D11VideoContext = gpu.context.cast().map_err(text)?;
            let rate = DXGI_RATIONAL { Numerator: fps.max(1) as u32, Denominator: 1 };
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: source_width as u32,
                InputHeight: source_height as u32,
                OutputFrameRate: rate,
                OutputWidth: output_width as u32,
                OutputHeight: output_height as u32,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            let enumerator = video_device.CreateVideoProcessorEnumerator(&content).map_err(text)?;
            let processor = video_device.CreateVideoProcessor(&enumerator, 0).map_err(text)?;
            let output = gpu.create_texture(output_width, output_height, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, D3D11_USAGE_DEFAULT, D3D11_CPU_ACCESS_FLAG(0))?;
            let input = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 } },
            };
            let mut input_view = None;
            video_device.CreateVideoProcessorInputView(source, &enumerator, &input, Some(&mut input_view)).map_err(text)?;
            let output_description = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
            };
            let mut output_view = None;
            video_device.CreateVideoProcessorOutputView(&output, &enumerator, &output_description, Some(&mut output_view)).map_err(text)?;
            // RGB completo (desktop) para YUV limitado BT.709 (o que os decoders esperam).
            if let Ok(context1) = video_context.cast::<ID3D11VideoContext1>() {
                context1.VideoProcessorSetStreamColorSpace1(&processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
                context1.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            }
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            video_context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            Ok(Self {
                gpu,
                video_context,
                processor,
                input_view: input_view.ok_or("O Direct3D não devolveu a entrada do conversor.")?,
                output_view: output_view.ok_or("O Direct3D não devolveu a saída do conversor.")?,
                output,
                output_width,
                output_height,
            })
        }
    }

    pub fn convert(&self) -> Result<(), String> {
        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: std::mem::ManuallyDrop::new(Some(self.input_view.clone())),
            ..Default::default()
        };
        let streams = [stream];
        // SAFETY: o processador e as vistas são deste conversor.
        let result = unsafe { self.video_context.VideoProcessorBlt(&self.processor, &self.output_view, 0, &streams) };
        // A referência extra posta no `pInputSurface` é solta aqui (o `ManuallyDrop` não a solta sozinho).
        let [mut stream] = streams;
        // SAFETY: tirada uma vez só.
        unsafe { std::mem::ManuallyDrop::drop(&mut stream.pInputSurface) };
        result.map_err(text)
    }

    pub fn gpu(&self) -> &Arc<GpuDevice> {
        &self.gpu
    }
}

/// Um quadro NV12 lido de volta pela CPU: `y` com `pitch` bytes por linha e `height` linhas, e o UV logo depois.
pub struct Nv12Frame {
    pub data: Vec<u8>,
    pub pitch: usize,
    pub height: usize,
}

impl Nv12Frame {
    pub fn y(&self, x: usize, y: usize) -> u8 {
        self.data[y * self.pitch + x]
    }

    /// U e V do bloco 2×2 em (x, y).
    pub fn uv(&self, x: usize, y: usize) -> (u8, u8) {
        let at = self.pitch * self.height + (y / 2) * self.pitch + (x / 2) * 2;
        (self.data[at], self.data[at + 1])
    }
}

/// A cópia de staging de uma textura NV12 (para os encoders que recebem o quadro pela CPU).
pub struct Nv12Staging {
    gpu: Arc<GpuDevice>,
    staging: ID3D11Texture2D,
    width: i32,
    height: i32,
}

// SAFETY: como o conversor.
unsafe impl Send for Nv12Staging {}

impl Nv12Staging {
    pub fn new(gpu: Arc<GpuDevice>, width: i32, height: i32) -> Result<Self, String> {
        let staging = gpu.create_texture(width, height, DXGI_FORMAT_NV12, D3D11_BIND_FLAG(0), D3D11_USAGE_STAGING, D3D11_CPU_ACCESS_READ)?;
        Ok(Self { gpu, staging, width, height })
    }

    /// Copia `nv12` e entrega os bytes mapeados (Y com o passo do Direct3D, UV a partir de `passo × altura`).
    fn read<T>(&self, nv12: &ID3D11Texture2D, use_bytes: impl FnOnce(&[u8], usize) -> T) -> Result<T, String> {
        let context = &self.gpu.context;
        // SAFETY: o staging é do mesmo tamanho e formato; o mapeamento vale até o Unmap, sempre feito.
        unsafe {
            context.CopyResource(&self.staging, nv12);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).map_err(text)?;
            let pitch = mapped.RowPitch as usize;
            let length = pitch * self.height as usize * 3 / 2;
            let bytes = std::slice::from_raw_parts(mapped.pData as *const u8, length);
            let result = use_bytes(bytes, pitch);
            context.Unmap(&self.staging, 0);
            Ok(result)
        }
    }

    pub fn read_frame(&self, nv12: &ID3D11Texture2D) -> Result<Nv12Frame, String> {
        self.read(nv12, |bytes, pitch| Nv12Frame { data: bytes.to_vec(), pitch, height: self.height as usize })
    }

    pub fn width(&self) -> i32 {
        self.width
    }
}

/// Entrega `nv12` ao encoder: a textura direto (NVENC/AMF com o device da captura) ou pela cópia de staging.
pub fn encode(encoder: &mut VideoEncoder, gpu: &GpuDevice, nv12: &ID3D11Texture2D, staging: Option<&Nv12Staging>, timestamp_us: i64) -> Result<Vec<EncodedPacket>, String> {
    if encoder.zero_copy() {
        return encoder.encode_texture(timestamp_us, |target, index| {
            // SAFETY: o FFmpeg empresta a textura do pool dele (sem passar a referência): só usada durante a cópia.
            let Some(target) = (unsafe { ID3D11Texture2D::from_raw_borrowed(&target) }) else { return Err("O FFmpeg não deu a textura.".into()) };
            // SAFETY: as duas texturas são NV12 do mesmo device e do mesmo tamanho.
            unsafe { gpu.context.CopySubresourceRegion(target, index, 0, 0, 0, nv12, 0, None) };
            Ok(())
        });
    }
    let staging = staging.ok_or("Sem a cópia de staging para o encoder.")?;
    staging.read(nv12, |bytes, pitch| {
        let height = staging.height as usize;
        let (y, uv) = bytes.split_at(pitch * height);
        encoder.encode_nv12(y, pitch, uv, pitch, timestamp_us)
    })?
}
