//! A Desktop Duplication do DXGI (o `DxgiDuplicationCapture` da 1.8.5): copia o quadro do monitor para a textura própria,
//! na GPU. A reserva quando o Windows.Graphics.Capture não existe ou falha. Não mostra o cursor.

use crate::crop::CaptureCrop;
use crate::gpu::{GpuDevice, text, wide};
use crate::source::GpuCapture;
use screenflow_media::layout::CaptureArea;
use screenflow_protocol::clock;
use screenflow_room::log;
use std::sync::Arc;
use std::time::Duration;
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_FLAG, D3D11_USAGE_DEFAULT, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource};
use windows::core::Interface;

pub struct DxgiDuplicationCapture {
    gpu: Arc<GpuDevice>,
    device_name: String,
    duplication: Option<IDXGIOutputDuplication>,
    crop: CaptureCrop,
    texture: ID3D11Texture2D,
    source_width: i32,
    source_height: i32,
    size_changed: bool,
}

// SAFETY: objetos do device com a proteção multithread ligada; a captura é usada por uma thread de cada vez.
unsafe impl Send for DxgiDuplicationCapture {}

impl DxgiDuplicationCapture {
    pub fn new(gpu: Arc<GpuDevice>, monitor_device_name: &str, area: &CaptureArea) -> Result<Self, String> {
        let (duplication, width, height) = duplicate(&gpu, monitor_device_name)?;
        let crop = CaptureCrop::new(gpu.clone(), area, width, height)?;
        let texture = gpu.create_texture(crop.width(), crop.height(), DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, D3D11_USAGE_DEFAULT, D3D11_CPU_ACCESS_FLAG(0))?;
        Ok(Self { gpu, device_name: monitor_device_name.to_string(), duplication: Some(duplication), crop, texture, source_width: width, source_height: height, size_changed: false })
    }

    /// Refaz a duplicação (depois de perder o acesso). Avisa a mudança de tamanho.
    fn recreate(&mut self) -> Result<(), String> {
        self.duplication = None;
        let (duplication, width, height) = duplicate(&self.gpu, &self.device_name)?;
        if width != self.source_width || height != self.source_height {
            self.size_changed = true;
        }
        self.source_width = width;
        self.source_height = height;
        self.duplication = Some(duplication);
        Ok(())
    }

    fn copy(&self, resource: &IDXGIResource) -> Result<(), String> {
        let texture: ID3D11Texture2D = resource.cast().map_err(text)?;
        if self.crop.is_whole() && self.crop.width() == self.source_width && self.crop.height() == self.source_height {
            // SAFETY: as duas texturas são BGRA do mesmo tamanho e do mesmo device.
            unsafe { self.gpu.context.CopyResource(&self.texture, &texture) };
        } else {
            self.crop.copy(&texture, &self.texture);
        }
        Ok(())
    }
}

/// Acha a saída do monitor na placa do device e começa a duplicação. Devolve o tamanho do modo atual.
fn duplicate(gpu: &GpuDevice, device_name: &str) -> Result<(IDXGIOutputDuplication, i32, i32), String> {
    // SAFETY: chamadas DXGI com objetos válidos.
    unsafe {
        let mut index = 0;
        while let Ok(output) = gpu.adapter.EnumOutputs(index) {
            index += 1;
            if !output.GetDesc().is_ok_and(|d| wide(&d.DeviceName).eq_ignore_ascii_case(device_name)) {
                continue;
            }
            let output: IDXGIOutput1 = output.cast().map_err(text)?;
            let duplication = output.DuplicateOutput(&gpu.device).map_err(text)?;
            let mode = duplication.GetDesc().ModeDesc;
            return Ok((duplication, mode.Width as i32, mode.Height as i32));
        }
    }
    Err(format!("O monitor {device_name} não pertence à GPU {}. Conecte-o na GPU principal ou use captura de janela.", gpu.adapter_name))
}

impl GpuCapture for DxgiDuplicationCapture {
    fn backend(&self) -> String {
        "DXGI Desktop Duplication".into()
    }

    fn width(&self) -> i32 {
        self.crop.width()
    }

    fn height(&self) -> i32 {
        self.crop.height()
    }

    fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }

    fn size_changed(&self) -> bool {
        self.size_changed
    }

    fn wait_for_frame(&mut self, timeout: Duration) -> Option<i64> {
        let timestamp = clock::now_us();
        let duplication = self.duplication.clone()?;
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        // SAFETY: os ponteiros de saída são locais.
        let acquired = unsafe { duplication.AcquireNextFrame(timeout.as_millis().min(u32::MAX as u128) as u32, &mut info, &mut resource) };
        match acquired {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return None,
            Err(error) if error.code() == DXGI_ERROR_ACCESS_LOST => {
                log::warn("Desktop Duplication perdeu o acesso (troca de modo/UAC). Recriando.");
                std::thread::sleep(Duration::from_millis(50));
                if let Err(error) = self.recreate() {
                    log::warn(&format!("Falha na captura DXGI: {error}"));
                }
                return None;
            }
            Err(error) => {
                log::warn(&format!("Falha na captura DXGI: {}", text(error)));
                if self.recreate().is_err() {
                    std::thread::sleep(Duration::from_millis(200));
                }
                return None;
            }
        }
        // Só o cursor mudou: nada a copiar.
        let copied = match &resource {
            Some(resource) if info.LastPresentTime != 0 => self.copy(resource).map(|()| true),
            _ => Ok(false),
        };
        // O quadro pego sempre é devolvido, mesmo se a cópia falhar: sem isso o próximo AcquireNextFrame falha.
        // SAFETY: um quadro foi pego acima.
        let _ = unsafe { duplication.ReleaseFrame() };
        drop(resource);
        match copied {
            Ok(true) => Some(timestamp),
            Ok(false) => None,
            Err(error) => {
                log::warn(&format!("Falha na captura DXGI: {error}"));
                if self.recreate().is_err() {
                    std::thread::sleep(Duration::from_millis(200));
                }
                None
            }
        }
    }
}
