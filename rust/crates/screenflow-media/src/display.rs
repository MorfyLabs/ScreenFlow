//! Os monitores e o alvo da captura (`DisplayMonitor.cs`, `CaptureTarget.cs` e `MonitorLayout.cs`). "Todos os
//! monitores" (1.8.3) é uma transmissão só com a área de trabalho de todas as telas lado a lado, do jeito que o Windows
//! as organiza (cada monitor na posição dele; o que não é tela fica preto). Aqui só a conta, sem Windows.

use crate::app_audio::CaptureKind;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayMonitor {
    /// O nome do dispositivo no Windows ("\\.\DISPLAY1"), que identifica o monitor.
    pub device_name: String,
    pub friendly_name: String,
    pub width: i32,
    pub height: i32,
    pub refresh_rate_hz: i32,
    pub is_primary: bool,
    /// A posição no desktop do Windows.
    pub x: i32,
    pub y: i32,
    /// O HMONITOR (0 quando não há).
    pub handle: isize,
}

impl DisplayMonitor {
    /// "Dell U2720Q — 3840 × 2160 @ 60 Hz (Principal)".
    pub fn display_label(&self) -> String {
        let mut label = format!("{} — {} × {}", self.friendly_name, self.width, self.height);
        if self.refresh_rate_hz > 0 {
            label.push_str(&format!(" @ {} Hz", self.refresh_rate_hz));
        }
        if self.is_primary {
            label.push_str(" (Principal)");
        }
        label
    }

    fn is_real(&self) -> bool {
        self.width > 0 && self.height > 0
    }
}

/// O "nome do dispositivo" do monitor sintético que representa todos eles (nenhum monitor real tem esse nome).
pub const ALL_ID: &str = "*todos*";

/// Só vale juntar quando há mais de um monitor.
pub fn can_combine(monitors: &[DisplayMonitor]) -> bool {
    monitors.iter().filter(|m| m.is_real()).count() >= 2
}

/// O retângulo (no desktop do Windows) que cobre todos os monitores, com tamanho par: (x, y, largura, altura).
pub fn bounding_box(monitors: &[DisplayMonitor]) -> (i32, i32, i32, i32) {
    let real: Vec<&DisplayMonitor> = monitors.iter().filter(|m| m.is_real()).collect();
    if real.is_empty() {
        return (0, 0, 0, 0);
    }
    let left = real.iter().map(|m| m.x).min().unwrap_or(0);
    let top = real.iter().map(|m| m.y).min().unwrap_or(0);
    let right = real.iter().map(|m| m.x.wrapping_add(m.width)).max().unwrap_or(0);
    let bottom = real.iter().map(|m| m.y.wrapping_add(m.height)).max().unwrap_or(0);
    (left, top, right.wrapping_sub(left).wrapping_add(1) & !1, bottom.wrapping_sub(top).wrapping_add(1) & !1)
}

/// Onde o monitor fica dentro da imagem que junta todos (canto de cima, à esquerda).
pub fn offset_of(monitor: &DisplayMonitor, monitors: &[DisplayMonitor]) -> (i32, i32) {
    let (x, y, _, _) = bounding_box(monitors);
    (monitor.x.wrapping_sub(x), monitor.y.wrapping_sub(y))
}

/// O monitor "de mentira" que cobre todos: serve de moldura para o recorte, o mouse remoto e a miniatura.
pub fn combine(monitors: &[DisplayMonitor]) -> DisplayMonitor {
    let (x, y, width, height) = bounding_box(monitors);
    DisplayMonitor {
        device_name: ALL_ID.into(),
        friendly_name: "Todos os monitores".into(),
        width,
        height,
        refresh_rate_hz: monitors.iter().map(|m| m.refresh_rate_hz).max().unwrap_or(0),
        is_primary: false,
        x,
        y,
        handle: 0,
    }
}

pub fn is_all(id: Option<&str>) -> bool {
    id == Some(ALL_ID)
}

/// Acha o monitor do alvo: o real pelo nome do dispositivo, ou o que cobre todos.
pub fn find(monitors: &[DisplayMonitor], id: Option<&str>) -> Option<DisplayMonitor> {
    if is_all(id) {
        return can_combine(monitors).then(|| combine(monitors));
    }
    monitors.iter().find(|m| Some(m.device_name.as_str()) == id).cloned()
}

/// Monitor, janela ou câmera escolhido no seletor da tela Transmitir.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureTarget {
    pub kind: CaptureKind,
    pub id: String,
    pub label: String,
    pub width: i32,
    pub height: i32,
    pub refresh_rate_hz: i32,
    /// A janela (HWND), quando é uma janela.
    pub handle: isize,
}

impl CaptureTarget {
    pub fn from_monitor(monitor: &DisplayMonitor) -> Self {
        CaptureTarget {
            kind: CaptureKind::Monitor,
            id: monitor.device_name.clone(),
            label: format!("Monitor · {}", monitor.display_label()),
            width: monitor.width,
            height: monitor.height,
            refresh_rate_hz: monitor.refresh_rate_hz,
            handle: 0,
        }
    }

    /// Todos os monitores numa transmissão só: o tamanho é o da área que cobre todos.
    pub fn all_monitors(monitors: &[DisplayMonitor]) -> Self {
        let all = combine(monitors);
        CaptureTarget {
            kind: CaptureKind::Monitor,
            id: ALL_ID.into(),
            label: format!("Todos os monitores ({})", monitors.len()),
            width: all.width,
            height: all.height,
            refresh_rate_hz: all.refresh_rate_hz,
            handle: 0,
        }
    }

    /// Câmera: o id é o identificador do dispositivo no Windows; o tamanho é o desejado (a câmera escolhe o mais próximo).
    pub fn from_camera(device_id: &str, name: &str, width: i32, height: i32, fps: i32) -> Self {
        CaptureTarget { kind: CaptureKind::Camera, id: device_id.into(), label: format!("Câmera · {name}"), width, height, refresh_rate_hz: fps, handle: 0 }
    }
}

impl std::fmt::Display for CaptureTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}
