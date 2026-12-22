//! O núcleo da captura na GPU de verdade (ou no Direct3D de software do Windows, o WARP, no CI sem placa de vídeo): o
//! corte com área tapada (o mesmo autoteste da 1.8.5), a conversão BGRA → NV12 com escala nas cores do BT.709 limitado,
//! e o quadro até o encoder pela cópia de staging, decodificado de volta na cor certa.
#![cfg(windows)]

use screenflow_media::layout::{CaptureArea, RelativeRect};
use screenflow_media::quality::VideoCodec;
use screenflow_wincapture::convert::{GpuColorConverter, Nv12Staging, encode};
use screenflow_wincapture::crop::CaptureCrop;
use screenflow_wincapture::gpu::GpuDevice;
use std::sync::Arc;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

fn gpu(video: bool) -> Arc<GpuDevice> {
    video_gpu(video).expect("Direct3D 11 (placa ou WARP)")
}

/// A placa de vídeo, ou o WARP. Com `video`, o WARP precisa do suporte a vídeo, que o do CI não tem (887A0004,
/// DXGI_ERROR_UNSUPPORTED): aí não há onde rodar o Video Processor e o teste avisa e passa.
fn video_gpu(video: bool) -> Result<Arc<GpuDevice>, String> {
    let gpu = GpuDevice::create(None).or_else(|hardware| {
        eprintln!("sem placa de vídeo ({hardware}): WARP");
        if video { GpuDevice::create_software_with_video() } else { GpuDevice::create_software() }
    })?;
    eprintln!("GPU: {}", gpu.adapter_name);
    Ok(Arc::new(gpu))
}

fn gpu_with_video_processor() -> Option<Arc<GpuDevice>> {
    match video_gpu(true) {
        Ok(gpu) => Some(gpu),
        Err(error) if error.contains("887A0004") => {
            eprintln!("PULADO: nem placa de vídeo nem WARP com suporte a vídeo ({error}).");
            None
        }
        Err(error) => panic!("Direct3D 11: {error}"),
    }
}

const BIND: D3D11_BIND_FLAG = D3D11_BIND_FLAG(D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0);

/// Uma textura BGRA com os pixels dados (B, G, R, A por pixel).
fn texture(gpu: &GpuDevice, width: i32, height: i32, pixels: &[u8]) -> ID3D11Texture2D {
    let description = D3D11_TEXTURE2D_DESC {
        Width: width as u32,
        Height: height as u32,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: BIND.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let data = D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: width as u32 * 4, SysMemSlicePitch: 0 };
    let mut texture = None;
    unsafe { gpu.device.CreateTexture2D(&description, Some(&data), Some(&mut texture)) }.expect("textura");
    texture.unwrap()
}

/// O verde de cada pixel de uma textura BGRA, lido de volta.
fn green(gpu: &GpuDevice, source: &ID3D11Texture2D, width: i32, height: i32) -> Vec<Vec<u8>> {
    let staging = gpu.create_texture(width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_FLAG(0), D3D11_USAGE_STAGING, D3D11_CPU_ACCESS_READ).unwrap();
    unsafe {
        gpu.context.CopyResource(&staging, source);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
        let bytes = std::slice::from_raw_parts(mapped.pData as *const u8, mapped.RowPitch as usize * height as usize);
        let rows = (0..height as usize).map(|y| (0..width as usize).map(|x| bytes[y * mapped.RowPitch as usize + x * 4 + 1]).collect()).collect();
        gpu.context.Unmap(&staging, 0);
        rows
    }
}

#[test]
fn the_crop_keeps_the_region_and_paints_the_mask_black() {
    let gpu = gpu(false);
    let (w, h) = (640, 360);
    // Região: a metade da direita; área tapada: o quarto de cima à direita (vira a metade de cima da região).
    let area = CaptureArea { region: Some(RelativeRect::new(0.5, 0.0, 0.5, 1.0)), masks: vec![RelativeRect::new(0.75, 0.0, 0.25, 0.5)], ..Default::default() };
    let crop = CaptureCrop::new(gpu.clone(), &area, w, h).unwrap();
    assert_eq!((crop.width(), crop.height()), (w / 2, h));
    assert!(!crop.is_whole());
    assert_eq!(crop.mask_count(), 1);
    let source = texture(&gpu, w, h, &vec![255; (w * h * 4) as usize]);
    let target = gpu.create_texture(crop.width(), crop.height(), DXGI_FORMAT_B8G8R8A8_UNORM, BIND, D3D11_USAGE_DEFAULT, D3D11_CPU_ACCESS_FLAG(0)).unwrap();
    crop.copy(&source, &target);
    let pixels = green(&gpu, &target, crop.width(), crop.height());
    let (cw, ch) = (crop.width() as usize, crop.height() as usize);
    assert!(pixels[ch / 4][cw * 3 / 4] < 10, "a área tapada não saiu preta");
    assert!(pixels[ch * 3 / 4][cw / 4] > 245, "o resto não ficou intacto");
    assert!(pixels[ch / 4][cw / 8] > 245, "o resto de cima não ficou intacto");
    // A borda da área tapada fica no lugar certo: a coluna da metade da região.
    assert!(pixels[10][cw / 2 - 2] > 245 && pixels[10][cw / 2 + 2] < 10, "a área tapada saiu no lugar errado");
}

/// Metade esquerda vermelha, metade direita branca, com uma faixa preta embaixo.
fn red_white_black(width: i32, height: i32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let pixel: [u8; 4] = if y >= height * 3 / 4 { [0, 0, 0, 255] } else if x < width / 2 { [0, 0, 255, 255] } else { [255, 255, 255, 255] };
            pixels.extend_from_slice(&pixel);
        }
    }
    pixels
}

fn close(got: u8, want: u8, what: &str) {
    assert!((got as i32 - want as i32).abs() <= 3, "{what}: {got} em vez de {want}");
}

#[test]
fn converts_bgra_to_bt709_limited_nv12_with_scaling() {
    let Some(gpu) = gpu_with_video_processor() else { return };
    let (w, h) = (256, 128);
    let source = texture(&gpu, w, h, &red_white_black(w, h));
    let converter = match GpuColorConverter::new(gpu.clone(), &source, w, h, w / 2, h / 2, 30) {
        Ok(converter) => converter,
        Err(error) if gpu.adapter_name.contains("Basic Render") => {
            eprintln!("PULADO: o WARP não tem o Video Processor ({error}).");
            return;
        }
        Err(error) => panic!("o conversor não abriu: {error}"),
    };
    converter.convert().unwrap();
    let staging = Nv12Staging::new(gpu.clone(), w / 2, h / 2).unwrap();
    let frame = staging.read_frame(&converter.output).unwrap();
    let (ow, oh) = (w as usize / 2, h as usize / 2);
    // BT.709 limitado: branco Y 235, preto Y 16, U e V 128; vermelho Y 63, U 102, V 240.
    close(frame.y(ow * 3 / 4, oh / 4), 235, "Y do branco");
    close(frame.y(ow / 2, oh * 7 / 8), 16, "Y do preto");
    close(frame.y(ow / 4, oh / 4), 63, "Y do vermelho");
    let (u, v) = frame.uv(ow * 3 / 4, oh / 4);
    close(u, 128, "U do branco");
    close(v, 128, "V do branco");
    let (u, v) = frame.uv(ow / 4, oh / 4);
    close(u, 102, "U do vermelho");
    close(v, 240, "V do vermelho");
    eprintln!("conversor: Y {} {} {}", frame.y(ow / 4, oh / 4), frame.y(ow * 3 / 4, oh / 4), frame.y(ow / 2, oh * 7 / 8));
}

#[test]
fn a_converted_frame_reaches_a_cpu_encoder_and_decodes_in_the_right_colors() {
    if std::env::var_os("SCREENFLOW_FFMPEG_DIR").is_none() {
        assert!(std::env::var_os("CI").is_none(), "SCREENFLOW_FFMPEG_DIR não definido no CI");
        return;
    }
    screenflow_ffmpeg::ensure_loaded().expect("FFmpeg carregado");
    let Some(gpu) = gpu_with_video_processor() else { return };
    let (w, h) = (640, 360);
    let source = texture(&gpu, w, h, &red_white_black(w, h));
    let (ow, oh) = (320, 192);
    let converter = match GpuColorConverter::new(gpu.clone(), &source, w, h, ow, oh, 30) {
        Ok(converter) => converter,
        Err(error) if gpu.adapter_name.contains("Basic Render") => {
            eprintln!("PULADO: o WARP não tem o Video Processor ({error}).");
            return;
        }
        Err(error) => panic!("o conversor não abriu: {error}"),
    };
    let name = ["libx264", "libopenh264"]
        .into_iter()
        .find(|name| {
            let probe = screenflow_ffmpeg::video::EncoderSettings { encoder_name: (*name).into(), codec: VideoCodec::H264, width: 64, height: 64, fps: 30, bitrate_kbps: 500 };
            screenflow_ffmpeg::video::VideoEncoder::open(probe, None).is_ok()
        })
        .expect("um H.264 por software");
    let settings = screenflow_ffmpeg::video::EncoderSettings { encoder_name: name.into(), codec: VideoCodec::H264, width: ow, height: oh, fps: 30, bitrate_kbps: 3000 };
    // Com o device da captura: só NVENC/AMF recebem a textura; os de software caem na cópia de staging.
    let mut encoder = screenflow_ffmpeg::video::VideoEncoder::open(settings, Some(gpu.device_pointer() as _)).unwrap();
    assert!(!encoder.zero_copy());
    let staging = Nv12Staging::new(gpu.clone(), ow, oh).unwrap();
    let mut packets = Vec::new();
    for t in 0..8 {
        converter.convert().unwrap();
        packets.extend(encode(&mut encoder, &gpu, &converter.output, Some(&staging), t * 33_333).unwrap());
    }
    assert!(!packets.is_empty());
    let mut decoder = screenflow_ffmpeg::video::VideoDecoder::new(VideoCodec::H264, std::ptr::null_mut()).unwrap();
    let mut last = None;
    for packet in &packets {
        if let screenflow_ffmpeg::video::DecodeOutcome::Cpu(frame) = decoder.decode(&packet.data, packet.timestamp_us, None) {
            last = Some(frame);
        }
    }
    let frame = last.expect("um quadro decodificado");
    let frame = frame.lock().unwrap();
    let pixel = |x: i32, y: i32| {
        let at = (y * frame.stride + x * 4) as usize;
        (frame.pixels[at + 2] as i32, frame.pixels[at + 1] as i32, frame.pixels[at] as i32)
    };
    let (r, g, b) = pixel(ow / 4, oh / 4);
    assert!(r > 200 && g < 50 && b < 50, "vermelho virou {r},{g},{b}");
    let (r, g, b) = pixel(ow * 3 / 4, oh / 4);
    assert!(r > 220 && g > 220 && b > 220, "branco virou {r},{g},{b}");
    let (r, g, b) = pixel(ow / 2, oh * 7 / 8);
    assert!(r < 30 && g < 30 && b < 30, "preto virou {r},{g},{b}");
}

/// O CI não tem uma área de trabalho de verdade: a captura pode não abrir. O que importa é não travar e, se abrir,
/// entregar quadros do tamanho dito.
#[test]
fn smoke_test_of_the_screen_capture_and_the_lists() {
    use screenflow_session::media::CaptureSource;
    use screenflow_wincapture::{discovery, screen::ScreenCapture};
    use std::sync::mpsc;
    use std::time::Duration;
    let monitors = discovery::monitors();
    eprintln!("monitores: {monitors:?}");
    eprintln!("janelas: {}", discovery::windows().len());
    eprintln!("WGC: {}", screenflow_wincapture::wgc::is_supported());
    let Some(monitor) = monitors.first().cloned() else { return };
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let target = screenflow_media::display::CaptureTarget::from_monitor(&monitor);
        let outcome = ScreenCapture::open(&target, Some(&monitor), 30, &CaptureArea::default()).and_then(|mut capture| {
            let size = (capture.backend(), capture.width(), capture.height());
            capture.configure_output(capture.width() & !1, capture.height() & !1, 30)?;
            let frame = capture.wait_for_frame(Duration::from_millis(500));
            Ok((size, frame.is_some()))
        });
        let _ = sender.send(outcome);
    });
    let outcome = receiver.recv_timeout(Duration::from_secs(15)).expect("a captura da tela travou");
    eprintln!("captura da tela: {outcome:?}");
}

#[test]
fn smoke_test_of_the_camera_list_and_a_missing_camera() {
    use screenflow_wincapture::camera::{CameraCapture, cameras};
    use std::sync::mpsc;
    use std::time::Duration;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let list = cameras();
        let gpu = gpu(false);
        let missing = CameraCapture::new(gpu, "câmera que não existe", 1280, 720, 30).map(|_| ());
        let _ = sender.send((list, missing));
    });
    let (list, missing) = receiver.recv_timeout(Duration::from_secs(20)).expect("a câmera travou");
    eprintln!("câmeras: {list:?}");
    eprintln!("câmera que não existe: {missing:?}");
    assert!(missing.is_err(), "abriu uma câmera que não existe");
}
