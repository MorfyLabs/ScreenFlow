//! A câmera pelo Windows.Media.Capture (o `CameraCapture` e o `CameraDiscovery` da 1.8.5): o Windows já entrega cada
//! quadro em BGRA (converte MJPG/NV12/YUY2), que vai direto para a textura de trabalho e segue pelo mesmo caminho da
//! tela. A câmera só fica ligada enquanto a captura existir.
//!
//! Com o fundo desfocado ou trocado escolhido ([`CAMERA_EFFECTS`]), cada quadro passa pelo
//! [`CameraBackgroundProcessor`] antes de ir para a textura (o modelo abre na primeira vez que é preciso).

use crate::camera_format::{self, FrameFormat};
use crate::gpu::{GpuDevice, text};
use crate::source::{GpuCapture, Shared, Signal};
use screenflow_protocol::clock;
use screenflow_room::{culture, log};
use screenflow_segment::effect::{CAMERA_EFFECTS, CameraBackgroundProcessor, CameraEffectMode, Frame, Segmenter};
use screenflow_segment::onnx::OnnxSegmenter;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use windows::Devices::Enumeration::{DeviceClass, DeviceInformation};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapBufferAccessMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Capture::Frames::{MediaFrameFormat, MediaFrameReader, MediaFrameReaderAcquisitionMode, MediaFrameReaderStartStatus, MediaFrameSource, MediaFrameSourceKind};
use windows::Media::Capture::{MediaCapture, MediaCaptureInitializationSettings, MediaCaptureMemoryPreference, MediaCaptureSharingMode, MediaStreamType, StreamingCaptureMode};
use windows::Media::MediaProperties::MediaEncodingSubtypes;
use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_FLAG, D3D11_USAGE_DEFAULT, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::System::WinRT::IMemoryBufferByteAccess;
use windows::core::{HSTRING, Interface};

/// Uma câmera ligada e habilitada no Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraDevice {
    pub id: String,
    pub name: String,
}

/// Webcams e placas de captura ligadas e habilitadas, em ordem de nome.
pub fn cameras() -> Vec<CameraDevice> {
    let found = DeviceInformation::FindAllAsyncDeviceClass(DeviceClass::VideoCapture).and_then(|operation| operation.join());
    let devices = match found {
        Ok(devices) => devices,
        Err(error) => {
            log::warn(&format!("Não foi possível listar as câmeras: {}", text(error)));
            return Vec::new();
        }
    };
    let mut list: Vec<CameraDevice> = devices
        .into_iter()
        .filter(|d| d.IsEnabled().unwrap_or(false))
        .map(|d| CameraDevice { id: d.Id().map(|s| s.to_string()).unwrap_or_default(), name: d.Name().map(|s| s.to_string()).unwrap_or_default() })
        .collect();
    list.sort_by(|a, b| culture::compare(&a.name, &b.name));
    list
}

struct Frames {
    disposed: bool,
    texture: Shared<ID3D11Texture2D>,
    gpu: Arc<GpuDevice>,
    width: i32,
    height: i32,
    /// O fundo da câmera (criado na primeira vez que um efeito é escolhido) e o quadro tratado.
    background: Option<CameraBackgroundProcessor>,
    work: Vec<u8>,
}

struct State {
    frames: Mutex<Frames>,
    ready: Signal,
    last_timestamp_us: AtomicI64,
    size_changed: AtomicBool,
}

pub struct CameraCapture {
    state: Arc<State>,
    texture: ID3D11Texture2D,
    width: i32,
    height: i32,
    backend: String,
    capture: MediaCapture,
    reader: Option<MediaFrameReader>,
    token: Option<i64>,
}

// SAFETY: os objetos do Windows.Media.Capture são ágeis e a textura é do device com a proteção multithread ligada.
unsafe impl Send for CameraCapture {}

fn format_of(format: &MediaFrameFormat) -> FrameFormat {
    let video = format.VideoFormat().ok();
    let rate = format.FrameRate().ok();
    FrameFormat {
        width: video.as_ref().and_then(|v| v.Width().ok()).unwrap_or(0),
        height: video.as_ref().and_then(|v| v.Height().ok()).unwrap_or(0),
        rate_numerator: rate.as_ref().and_then(|r| r.Numerator().ok()).unwrap_or(0),
        rate_denominator: rate.as_ref().and_then(|r| r.Denominator().ok()).unwrap_or(0),
        subtype: format.Subtype().map(|s| s.to_string()).unwrap_or_default(),
    }
}

/// Inicializa a câmera no modo pedido. `Ok(false)`: não deu (o motivo foi para o registro).
fn initialize(capture: &MediaCapture, device_id: &str, sharing: MediaCaptureSharingMode) -> Result<bool, String> {
    let settings = MediaCaptureInitializationSettings::new().map_err(text)?;
    settings.SetVideoDeviceId(&HSTRING::from(device_id)).map_err(text)?;
    settings.SetStreamingCaptureMode(StreamingCaptureMode::Video).map_err(text)?;
    settings.SetMemoryPreference(MediaCaptureMemoryPreference::Cpu).map_err(text)?;
    settings.SetSharingMode(sharing).map_err(text)?;
    match capture.InitializeWithSettingsAsync(&settings).and_then(|operation| operation.join()) {
        Ok(()) => Ok(true),
        Err(error) if error.code() == E_ACCESSDENIED => Err(
            "O Windows bloqueou a câmera. Libere em Configurações › Privacidade e segurança › Câmera e ligue “Permitir que aplicativos da área de trabalho acessem a câmera”."
                .into(),
        ),
        Err(error) if sharing == MediaCaptureSharingMode::ExclusiveControl => {
            log::warn(&format!("Câmera em modo exclusivo falhou ({}). Tentando compartilhado.", text(error)));
            Ok(false)
        }
        Err(error) => {
            log::warn(&format!("Câmera falhou: {}", text(error)));
            Ok(false)
        }
    }
}

impl CameraCapture {
    pub fn new(gpu: Arc<GpuDevice>, device_id: &str, width: i32, height: i32, fps: i32) -> Result<Self, String> {
        let mut capture = MediaCapture::new().map_err(text)?;
        let exclusive = initialize(&capture, device_id, MediaCaptureSharingMode::ExclusiveControl)?;
        if !exclusive {
            // Outro app está com a câmera: tenta só ler, no formato que ela já estiver usando.
            let _ = capture.Close();
            capture = MediaCapture::new().map_err(text)?;
            if !initialize(&capture, device_id, MediaCaptureSharingMode::SharedReadOnly)? {
                let _ = capture.Close();
                return Err("A câmera está em uso por outro aplicativo. Feche o outro app e tente de novo.".into());
            }
        }
        match Self::start(gpu, capture.clone(), exclusive, width, height, fps) {
            Ok(camera) => Ok(camera),
            Err(error) => {
                let _ = capture.Close();
                Err(error)
            }
        }
    }

    fn start(gpu: Arc<GpuDevice>, capture: MediaCapture, exclusive: bool, width: i32, height: i32, fps: i32) -> Result<Self, String> {
        let rank = |source: &MediaFrameSource| match source.Info().and_then(|i| i.MediaStreamType()) {
            Ok(MediaStreamType::VideoRecord) => 0,
            Ok(MediaStreamType::VideoPreview) => 1,
            _ => 2,
        };
        let mut sources: Vec<MediaFrameSource> = capture
            .FrameSources()
            .map_err(text)?
            .into_iter()
            .map(|pair| pair.Value())
            .filter_map(Result::ok)
            .filter(|s| s.Info().and_then(|i| i.SourceKind()).is_ok_and(|k| k == MediaFrameSourceKind::Color))
            .collect();
        sources.sort_by_key(|s| rank(s));
        let source = sources.into_iter().next().ok_or("Esta câmera não oferece vídeo colorido.")?;
        if exclusive {
            let formats: Vec<MediaFrameFormat> = source.SupportedFormats().map(|list| list.into_iter().collect()).unwrap_or_default();
            let described: Vec<FrameFormat> = formats.iter().map(format_of).collect();
            if let Some(index) = camera_format::choose(&described, width, height, fps)
                && let Err(error) = source.SetFormatAsync(&formats[index]).and_then(|operation| operation.join())
            {
                log::warn(&format!("A câmera recusou {}: {}", described[index].describe(), text(error)));
            }
        }
        let current = format_of(&source.CurrentFormat().map_err(text)?);
        let (width, height) = ((current.width as i32 & !1).max(2), (current.height as i32 & !1).max(2));
        let texture = gpu.create_texture(width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, D3D11_USAGE_DEFAULT, D3D11_CPU_ACCESS_FLAG(0))?;
        let backend = format!("Câmera · {}", current.describe());
        let state = Arc::new(State {
            frames: Mutex::new(Frames { disposed: false, texture: Shared(texture.clone()), gpu, width, height, background: None, work: Vec::new() }),
            ready: Signal::default(),
            last_timestamp_us: AtomicI64::new(0),
            size_changed: AtomicBool::new(false),
        });
        let reader = capture.CreateFrameReaderWithSubtypeAsync(&source, &MediaEncodingSubtypes::Bgra8().map_err(text)?).and_then(|o| o.join()).map_err(text)?;
        let mut camera = Self { state: state.clone(), texture, width, height, backend, capture, reader: Some(reader.clone()), token: None };
        reader.SetAcquisitionMode(MediaFrameReaderAcquisitionMode::Realtime).map_err(text)?;
        let weak = Arc::downgrade(&state);
        camera.token = Some(
            reader
                .FrameArrived(&TypedEventHandler::new(move |reader: windows::core::Ref<MediaFrameReader>, _| {
                    if let (Some(state), Ok(reader)) = (weak.upgrade(), reader.ok())
                        && let Err(error) = on_frame(&state, reader)
                        && !lock(&state).disposed
                    {
                        log::debug(&format!("Frame da câmera descartado: {error}"));
                    }
                    Ok(())
                }))
                .map_err(text)?,
        );
        let status = reader.StartAsync().and_then(|o| o.join()).map_err(text)?;
        if status != MediaFrameReaderStartStatus::Success {
            return Err(match status {
                MediaFrameReaderStartStatus::DeviceNotAvailable => "A câmera não está disponível (desconectada ou em uso).".into(),
                MediaFrameReaderStartStatus::ExclusiveControlNotAvailable => "A câmera está em uso por outro aplicativo.".into(),
                other => format!("A câmera não iniciou ({}).", other.0),
            });
        }
        log::info(&format!("Câmera iniciada: {}", camera.backend));
        Ok(camera)
    }
}

/// O tratamento do fundo: o modelo de recorte de pessoa e a imagem escolhida, no tamanho do quadro.
fn new_background() -> CameraBackgroundProcessor {
    CameraBackgroundProcessor::new(
        || OnnxSegmenter::open().map(|s| Box::new(s) as Box<dyn Segmenter>),
        Some(Box::new(|w, h| screenflow_segment::image::load(CAMERA_EFFECTS.image_path().as_deref(), w, h))),
    )
}

fn lock(state: &State) -> std::sync::MutexGuard<'_, Frames> {
    state.frames.lock().unwrap_or_else(PoisonError::into_inner)
}

fn on_frame(state: &State, reader: &MediaFrameReader) -> Result<(), String> {
    if lock(state).disposed {
        return Ok(());
    }
    let reference = match reader.TryAcquireLatestFrame() {
        Ok(reference) => reference,
        Err(_) => return Ok(()),
    };
    let Ok(bitmap) = reference.VideoMediaFrame().and_then(|v| v.SoftwareBitmap()) else { return Ok(()) };
    let frame = if bitmap.BitmapPixelFormat().map_err(text)? != BitmapPixelFormat::Bgra8 {
        SoftwareBitmap::ConvertWithAlpha(&bitmap, BitmapPixelFormat::Bgra8, BitmapAlphaMode::Ignore).map_err(text)?
    } else {
        bitmap.clone()
    };
    let result = copy_frame(state, &frame);
    let _ = frame.Close();
    let _ = bitmap.Close();
    let _ = reference.Close();
    if result? {
        state.last_timestamp_us.store(clock::now_us(), Ordering::SeqCst);
        state.ready.set();
    }
    Ok(())
}

/// Copia o quadro para a textura. `false` quando não copiou (o quadro é menor: a captura precisa ser refeita).
fn copy_frame(state: &State, frame: &SoftwareBitmap) -> Result<bool, String> {
    let (frame_width, frame_height) = (frame.PixelWidth().map_err(text)?, frame.PixelHeight().map_err(text)?);
    let buffer = frame.LockBuffer(BitmapBufferAccessMode::Read).map_err(text)?;
    let plane = buffer.GetPlaneDescription(0).map_err(text)?;
    let memory = buffer.CreateReference().map_err(text)?;
    let access: IMemoryBufferByteAccess = memory.cast().map_err(text)?;
    let (mut data, mut capacity) = (std::ptr::null_mut::<u8>(), 0u32);
    // SAFETY: o ponteiro vale enquanto a referência existir (até o fim desta função).
    unsafe { access.GetBuffer(&mut data, &mut capacity) }.map_err(text)?;
    let copied = {
        let mut frames = lock(state);
        if frames.disposed {
            false
        } else if frame_width < frames.width || frame_height < frames.height {
            state.size_changed.store(true, Ordering::SeqCst);
            state.ready.set();
            false
        } else {
            let region = D3D11_BOX { left: 0, top: 0, front: 0, right: frames.width as u32, bottom: frames.height as u32, back: 1 };
            let start = plane.StartIndex.max(0) as usize;
            let stride = plane.Stride.max(0) as usize;
            let (w, h) = (frames.width as usize, frames.height as usize);
            let mode = CAMERA_EFFECTS.mode();
            let needed = start + stride * (h - 1) + w * 4;
            if mode != CameraEffectMode::None && stride >= w * 4 && capacity as usize >= needed {
                // SAFETY: o buffer tem `capacity` bytes válidos enquanto a referência existir; conferido acima.
                let source = unsafe { std::slice::from_raw_parts(data.add(start), needed - start) };
                let frames = &mut *frames;
                let background = frames.background.get_or_insert_with(new_background);
                frames.work.resize(w * h * 4, 0);
                background.process(Frame { data: source, stride, width: w, height: h }, &mut frames.work, mode, CAMERA_EFFECTS.version());
                // SAFETY: `work` tem `height` linhas de `width * 4` bytes.
                unsafe {
                    frames.gpu.context.UpdateSubresource(&frames.texture.0, 0, Some(&region), frames.work.as_ptr().cast(), (w * 4) as u32, 0);
                }
            } else {
                // SAFETY: o plano tem pelo menos `height` linhas de `stride` bytes a partir de `StartIndex`.
                unsafe {
                    frames.gpu.context.UpdateSubresource(&frames.texture.0, 0, Some(&region), data.add(start).cast(), plane.Stride as u32, 0);
                }
            }
            true
        }
    };
    let _ = memory.Close();
    let _ = buffer.Close();
    Ok(copied)
}

impl GpuCapture for CameraCapture {
    fn backend(&self) -> String {
        self.backend.clone()
    }

    fn width(&self) -> i32 {
        self.width
    }

    fn height(&self) -> i32 {
        self.height
    }

    fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }

    fn size_changed(&self) -> bool {
        self.state.size_changed.load(Ordering::SeqCst)
    }

    fn wait_for_frame(&mut self, timeout: Duration) -> Option<i64> {
        let got = self.state.ready.wait(timeout);
        let timestamp = match self.state.last_timestamp_us.load(Ordering::SeqCst) {
            0 => clock::now_us(),
            stamp => stamp,
        };
        (got && !self.size_changed()).then_some(timestamp)
    }
}

impl Drop for CameraCapture {
    fn drop(&mut self) {
        {
            let mut frames = lock(&self.state);
            if frames.disposed {
                return;
            }
            frames.disposed = true;
        }
        if let Some(reader) = self.reader.take() {
            if let Some(token) = self.token.take() {
                let _ = reader.RemoveFrameArrived(token);
            }
            // Parar espera no máximo 2 s (como a versão em C#).
            if let Ok(stop) = reader.StopAsync() {
                let (sender, receiver) = std::sync::mpsc::channel();
                let stopping = Shared(stop);
                let _ = std::thread::Builder::new().name("ScreenFlow parar a câmera".into()).spawn(move || {
                    let stopping = stopping;
                    let _ = stopping.0.join();
                    let _ = sender.send(());
                });
                let _ = receiver.recv_timeout(Duration::from_secs(2));
            }
            let _ = reader.Close();
        }
        let _ = self.capture.Close();
        log::info("Câmera desligada.");
    }
}
