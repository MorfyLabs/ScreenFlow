//! O Windows.Graphics.Capture (o `WgcCapture` da 1.8.5): monitor ou janela, com o cursor, direto numa textura D3D11.
//! Os quadros chegam num pool de threads livres e são copiados na GPU para a textura de trabalho.

use crate::crop::CaptureCrop;
use crate::gpu::{GpuDevice, text};
use crate::source::{GpuCapture, Shared, Signal};
use screenflow_media::layout::CaptureArea;
use screenflow_protocol::clock;
use screenflow_room::log;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_FLAG, D3D11_USAGE_DEFAULT, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::Interface;

/// O que o retorno do WGC usa, protegido pela trava: o `Drop` espera um retorno em andamento, e um retorno depois do
/// `Drop` sai sem mexer em nada.
struct Frames {
    disposed: bool,
    crop: CaptureCrop,
    texture: Shared<ID3D11Texture2D>,
    /// O tamanho do primeiro quadro que chegou.
    first_size: Option<(i32, i32)>,
}

struct State {
    frames: Mutex<Frames>,
    ready: Signal,
    last_timestamp_us: AtomicI64,
    size_changed: AtomicBool,
    lost: AtomicBool,
}

pub struct WgcCapture {
    state: Arc<State>,
    texture: ID3D11Texture2D,
    width: i32,
    height: i32,
    item: Option<GraphicsCaptureItem>,
    pool: Option<Direct3D11CaptureFramePool>,
    session: Option<GraphicsCaptureSession>,
    frame_token: Option<i64>,
    closed_token: Option<i64>,
}

// SAFETY: os objetos do WGC são ágeis e a textura é do device com a proteção multithread ligada.
unsafe impl Send for WgcCapture {}

/// O WGC existe neste Windows (10 1903 ou mais novo).
pub fn is_supported() -> bool {
    GraphicsCaptureSession::IsSupported().unwrap_or(false)
}

impl WgcCapture {
    /// Captura a janela `window` (HWND) ou, com `window` 0, o monitor `monitor` (HMONITOR).
    pub fn new(gpu: Arc<GpuDevice>, monitor: isize, window: isize, fps: i32, area: &CaptureArea) -> Result<Self, String> {
        let item = if window != 0 { item_for_window(window) } else { item_for_monitor(monitor) }?;
        let device = winrt_device(&gpu)?;
        let size = item.Size().map_err(text)?;
        let crop = CaptureCrop::new(gpu.clone(), area, (size.Width & !1).max(2), (size.Height & !1).max(2))?;
        let (width, height) = (crop.width(), crop.height());
        let texture = gpu.create_texture(width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, D3D11_USAGE_DEFAULT, D3D11_CPU_ACCESS_FLAG(0))?;
        let description = format!(
            "WGC iniciado: {} {}x{}{}{}",
            item.DisplayName().map(|n| n.to_string()).unwrap_or_default(),
            crop.source_width,
            crop.source_height,
            if crop.is_whole() { String::new() } else { format!(", saída {width}x{height} com {} área(s) tapada(s)", crop.mask_count()) },
            if area.show_cursor { "" } else { ", sem cursor" }
        );
        let state = Arc::new(State {
            frames: Mutex::new(Frames { disposed: false, crop, texture: Shared(texture.clone()), first_size: None }),
            ready: Signal::default(),
            last_timestamp_us: AtomicI64::new(0),
            size_changed: AtomicBool::new(false),
            lost: AtomicBool::new(false),
        });
        let mut capture = Self { state: state.clone(), texture, width, height, item: Some(item.clone()), pool: None, session: None, frame_token: None, closed_token: None };
        // Daqui em diante, uma falha solta o que já foi criado pelo `Drop`.
        let closed_state = Arc::downgrade(&state);
        capture.closed_token = Some(
            item.Closed(&TypedEventHandler::new(move |_, _| {
                if let Some(state) = closed_state.upgrade() {
                    let frames = state.frames.lock().unwrap_or_else(PoisonError::into_inner);
                    if !frames.disposed {
                        state.lost.store(true, Ordering::SeqCst);
                        state.ready.set();
                    }
                }
                Ok(())
            }))
            .map_err(text)?,
        );
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size).map_err(text)?;
        capture.pool = Some(pool.clone());
        let frame_state = Arc::downgrade(&state);
        capture.frame_token = Some(
            pool.FrameArrived(&TypedEventHandler::new(move |pool: windows::core::Ref<Direct3D11CaptureFramePool>, _| {
                if let (Some(state), Ok(pool)) = (frame_state.upgrade(), pool.ok()) {
                    on_frame(&state, pool);
                }
                Ok(())
            }))
            .map_err(text)?,
        );
        let session = pool.CreateCaptureSession(&item).map_err(text)?;
        capture.session = Some(session.clone());
        // Propriedades que não existem em todo Windows: sem elas, segue.
        let _ = session.SetIsCursorCaptureEnabled(area.show_cursor);
        let _ = session.SetIsBorderRequired(false); // Windows 11
        let _ = session.SetMinUpdateInterval(TimeSpan { Duration: 10_000_000 / fps.max(30) as i64 }); // Windows 11 24H2
        session.StartCapture().map_err(text)?;
        log::info(&description);
        Ok(capture)
    }
}

fn on_frame(state: &State, pool: &Direct3D11CaptureFramePool) {
    let mut frames = state.frames.lock().unwrap_or_else(PoisonError::into_inner);
    if frames.disposed {
        return;
    }
    let Ok(frame) = pool.TryGetNextFrame() else { return };
    let size: SizeInt32 = frame.ContentSize().unwrap_or_default();
    // Compara com o primeiro quadro, não com o tamanho que o Windows informou: em algumas janelas os dois nunca batem, e a
    // captura era refeita sem parar (quem assistia ouvia o som e ficava sem imagem).
    let now = (size.Width & !1, size.Height & !1);
    let informed = (frames.crop.source_width, frames.crop.source_height);
    let first = *frames.first_size.get_or_insert_with(|| {
        if now != informed {
            log::warn(&format!("A janela informou {}x{} e entrega quadros de {}x{}.", informed.0, informed.1, now.0, now.1));
        }
        now
    });
    if now != first {
        state.size_changed.store(true, Ordering::SeqCst);
        state.ready.set();
        let _ = frame.Close();
        return;
    }
    let copied = frame.Surface().and_then(|surface| surface.cast::<IDirect3DDxgiInterfaceAccess>()).and_then(|access| {
        // SAFETY: a superfície do quadro é uma textura D3D11 do device da captura.
        let texture: ID3D11Texture2D = unsafe { access.GetInterface() }?;
        frames.crop.copy(&texture, &frames.texture.0);
        Ok(())
    });
    let _ = frame.Close();
    if copied.is_ok() {
        state.last_timestamp_us.store(clock::now_us(), Ordering::SeqCst);
        state.ready.set();
    }
}

fn interop() -> Result<IGraphicsCaptureItemInterop, String> {
    windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(text)
}

fn item_for_window(window: isize) -> Result<GraphicsCaptureItem, String> {
    // SAFETY: o Windows confere o HWND.
    unsafe { interop()?.CreateForWindow(HWND(window as *mut _)) }.map_err(text)
}

fn item_for_monitor(monitor: isize) -> Result<GraphicsCaptureItem, String> {
    // SAFETY: o Windows confere o HMONITOR.
    unsafe { interop()?.CreateForMonitor(HMONITOR(monitor as *mut _)) }.map_err(text)
}

fn winrt_device(gpu: &GpuDevice) -> Result<IDirect3DDevice, String> {
    let dxgi: IDXGIDevice = gpu.device.cast().map_err(text)?;
    // SAFETY: device DXGI válido.
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }.map_err(text)?;
    inspectable.cast().map_err(text)
}

impl GpuCapture for WgcCapture {
    fn backend(&self) -> String {
        "Windows.Graphics.Capture".into()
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

    fn lost(&self) -> bool {
        self.state.lost.load(Ordering::SeqCst)
    }

    fn wait_for_frame(&mut self, timeout: Duration) -> Option<i64> {
        let got = self.state.ready.wait(timeout);
        let timestamp = match self.state.last_timestamp_us.load(Ordering::SeqCst) {
            0 => clock::now_us(),
            stamp => stamp,
        };
        (got && !self.size_changed() && !self.lost()).then_some(timestamp)
    }
}

impl Drop for WgcCapture {
    fn drop(&mut self) {
        {
            // Dentro da trava: um retorno em andamento já terminou e os próximos saem ao ver `disposed`.
            let mut frames = self.state.frames.lock().unwrap_or_else(PoisonError::into_inner);
            frames.disposed = true;
            if let (Some(pool), Some(token)) = (&self.pool, self.frame_token.take()) {
                let _ = pool.RemoveFrameArrived(token);
            }
            if let (Some(item), Some(token)) = (&self.item, self.closed_token.take()) {
                let _ = item.RemoveClosed(token);
            }
        }
        // Fora da trava: fechar o pool pode esperar um retorno, que tenta pegar a trava e sai.
        if let Some(session) = self.session.take() {
            let _ = session.Close();
        }
        if let Some(pool) = self.pool.take() {
            let _ = pool.Close();
        }
    }
}
