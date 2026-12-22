//! Os nomes que a lista de monitores e janelas mostra (o `MonitorDiscovery` e o `WindowDiscovery` da 1.8.5), sem o
//! Windows: o número de cada tela e o rótulo e a ordem das janelas.

use screenflow_media::app_audio::CaptureKind;
use screenflow_media::display::{CaptureTarget, DisplayMonitor};
use screenflow_room::culture;

/// Um monitor como o Windows lista: o nome do dispositivo, a área no desktop, se é o principal, a taxa e o HMONITOR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenInfo {
    pub device_name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub is_primary: bool,
    pub refresh_rate_hz: i32,
    pub handle: isize,
}

/// "Tela 1", "Tela 2"… na ordem do Windows, e depois o principal primeiro (a ordem dos outros fica).
pub fn monitors(screens: Vec<ScreenInfo>) -> Vec<DisplayMonitor> {
    let mut list: Vec<DisplayMonitor> = screens
        .into_iter()
        .enumerate()
        .map(|(index, s)| DisplayMonitor {
            device_name: s.device_name,
            friendly_name: format!("Tela {}", index + 1),
            width: s.width,
            height: s.height,
            refresh_rate_hz: s.refresh_rate_hz,
            is_primary: s.is_primary,
            x: s.x,
            y: s.y,
            handle: s.handle,
        })
        .collect();
    list.sort_by_key(|m| !m.is_primary);
    list
}

/// Uma janela visível com título e o tamanho da área útil.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub handle: isize,
    /// O título em UTF-16, como o Windows dá.
    pub title: Vec<u16>,
    pub width: i32,
    pub height: i32,
}

/// Só janelas de pelo menos 64×64, com o título cortado em 60 caracteres (contados em UTF-16, como no .NET), em ordem
/// alfabética do pt-BR.
pub fn windows(list: Vec<WindowInfo>) -> Vec<CaptureTarget> {
    let mut targets: Vec<CaptureTarget> = list
        .into_iter()
        .filter(|w| w.width >= 64 && w.height >= 64)
        .map(|w| {
            let title = if w.title.len() > 60 { format!("{}…", String::from_utf16_lossy(&w.title[..60])) } else { String::from_utf16_lossy(&w.title) };
            CaptureTarget {
                kind: CaptureKind::Window,
                id: w.handle.to_string(),
                label: format!("Janela · {title}"),
                width: w.width,
                height: w.height,
                refresh_rate_hz: 0,
                handle: w.handle,
            }
        })
        .collect();
    targets.sort_by(|a, b| culture::compare(&a.label, &b.label));
    targets
}
