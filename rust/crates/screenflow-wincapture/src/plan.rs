//! Qual captura abrir (o `CaptureFactory` da 1.8.5): a câmera pelo Media Capture; "Todos os monitores" com uma captura
//! por tela; senão o Windows.Graphics.Capture (com cursor, e o único que captura janela), e a Desktop Duplication como
//! reserva para um monitor. Sem o Windows: quem abre cada uma é um [`CaptureOpener`].

use screenflow_media::app_audio::CaptureKind;
use screenflow_media::display::{CaptureTarget, DisplayMonitor, is_all};
use screenflow_room::log;

/// Quem abre cada tipo de captura.
pub trait CaptureOpener {
    type Capture;
    fn open_camera(&self, target: &CaptureTarget) -> Result<Self::Capture, String>;
    fn open_all_monitors(&self) -> Result<Self::Capture, String>;
    /// O Windows.Graphics.Capture existe neste Windows (10 1903 ou mais novo).
    fn wgc_supported(&self) -> bool;
    /// Pelo WGC: a janela `window` (HWND), ou o monitor `monitor` (HMONITOR) quando `window` é 0.
    fn open_wgc(&self, monitor: isize, window: isize) -> Result<Self::Capture, String>;
    fn open_dxgi(&self, monitor: &DisplayMonitor) -> Result<Self::Capture, String>;
}

pub fn open<O: CaptureOpener>(opener: &O, target: &CaptureTarget, monitor: Option<&DisplayMonitor>) -> Result<O::Capture, String> {
    if target.kind == CaptureKind::Camera {
        return opener.open_camera(target);
    }
    if let Some(all) = monitor
        && is_all(Some(&all.device_name))
    {
        return opener.open_all_monitors();
    }
    let window = target.kind == CaptureKind::Window;
    if opener.wgc_supported() {
        let opened = if window { opener.open_wgc(0, target.handle) } else { opener.open_wgc(monitor.map_or(0, |m| m.handle), 0) };
        match opened {
            Ok(capture) => return Ok(capture),
            Err(error) => {
                log::warn(&format!("Windows.Graphics.Capture falhou, tentando DXGI: {error}"));
                if window {
                    return Err(error);
                }
            }
        }
    }
    let Some(monitor) = monitor else { return Err("Captura de janela exige Windows 10 1903 ou mais novo.".into()) };
    opener.open_dxgi(monitor)
}
