//! A parte do controle remoto que não precisa do Windows: como cada evento vira uma entrada do `SendInput`
//! (`SendInputInjector.Inject` da 1.8.5) e qual retângulo da área de trabalho é a fonte transmitida (`ScreenAreas.For`).

use screenflow_control::area::{RemoteInputArea, ScreenRect};
use screenflow_control::event::{MOUSE_BUTTON_LEFT, MOUSE_BUTTON_MIDDLE, MOUSE_BUTTON_RIGHT, MOUSE_BUTTON_X1, RemoteInputEvent, RemoteInputKind};
use screenflow_control::mapping::key_plan;
use screenflow_media::app_audio::CaptureKind;
use screenflow_media::display::{CaptureTarget, DisplayMonitor};
use screenflow_media::layout::CaptureArea;

pub const MOUSEEVENTF_MOVE: u32 = 0x0001;
pub const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
pub const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
pub const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
pub const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
pub const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
pub const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
pub const MOUSEEVENTF_XDOWN: u32 = 0x0080;
pub const MOUSEEVENTF_XUP: u32 = 0x0100;
pub const MOUSEEVENTF_WHEEL: u32 = 0x0800;
pub const MOUSEEVENTF_HWHEEL: u32 = 0x1000;
pub const MOUSEEVENTF_VIRTUALDESK: u32 = 0x4000;
pub const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;
pub const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
pub const KEYEVENTF_KEYUP: u32 = 0x0002;
pub const KEYEVENTF_SCANCODE: u32 = 0x0008;
/// `MapVirtualKey` com `MAPVK_VK_TO_VSC_EX`.
pub const MAPVK_VK_TO_VSC_EX: u32 = 4;

/// Uma entrada do `SendInput`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Planned {
    Mouse { flags: u32, data: u32, dx: i32, dy: i32 },
    Key { virtual_key: u16, scan_code: u16, flags: u32 },
}

fn mouse(flags: u32, data: u32) -> Planned {
    Planned::Mouse { flags, data, dx: 0, dy: 0 }
}

/// O que o `SendInput` recebe para este evento (`None`: controle de jogo e "soltar tudo" não passam por aqui).
/// `map_vk` é o `MapVirtualKey(vk, MAPVK_VK_TO_VSC_EX)` do PC de quem transmite: a tecla vai pelo código de varredura
/// (que os jogos leem) calculado aqui, e o número que veio da rede nunca é usado como veio.
pub fn plan(e: &RemoteInputEvent, map_vk: impl FnOnce(u32) -> u32) -> Option<Planned> {
    match e.kind {
        // (Segurança) A posição já vem levada para a área transmitida sobre a área de trabalho inteira; sem VirtualDesk
        // o Windows a leria como posição no monitor principal.
        RemoteInputKind::MouseMove => Some(Planned::Mouse {
            flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | if e.virtual_desk { MOUSEEVENTF_VIRTUALDESK } else { 0 },
            data: 0,
            dx: e.x as i32,
            dy: e.y as i32,
        }),
        // (2.0.3) Sem ABSOLUTE: anda a partir de onde está, como um mouse de verdade (a câmera dos jogos).
        RemoteInputKind::MouseDelta => {
            let (dx, dy) = e.delta_of();
            Some(Planned::Mouse { flags: MOUSEEVENTF_MOVE, data: 0, dx: dx as i32, dy: dy as i32 })
        }
        RemoteInputKind::MouseButton => Some(match e.button {
            MOUSE_BUTTON_LEFT => mouse(if e.down { MOUSEEVENTF_LEFTDOWN } else { MOUSEEVENTF_LEFTUP }, 0),
            MOUSE_BUTTON_RIGHT => mouse(if e.down { MOUSEEVENTF_RIGHTDOWN } else { MOUSEEVENTF_RIGHTUP }, 0),
            MOUSE_BUTTON_MIDDLE => mouse(if e.down { MOUSEEVENTF_MIDDLEDOWN } else { MOUSEEVENTF_MIDDLEUP }, 0),
            MOUSE_BUTTON_X1 => mouse(if e.down { MOUSEEVENTF_XDOWN } else { MOUSEEVENTF_XUP }, 1),
            _ => mouse(if e.down { MOUSEEVENTF_XDOWN } else { MOUSEEVENTF_XUP }, 2),
        }),
        RemoteInputKind::Wheel => Some(mouse(if e.horizontal { MOUSEEVENTF_HWHEEL } else { MOUSEEVENTF_WHEEL }, e.delta as i32 as u32)),
        RemoteInputKind::Key => {
            let (use_scan, code, extended) = key_plan(e.virtual_key, map_vk(e.virtual_key as u32), e.extended);
            let flags = if e.down { 0 } else { KEYEVENTF_KEYUP } | if use_scan { KEYEVENTF_SCANCODE } else { 0 } | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
            Some(Planned::Key { virtual_key: if use_scan { 0 } else { code }, scan_code: if use_scan { code } else { 0 }, flags })
        }
        _ => None,
    }
}

/// Janelas do próprio Windows que ignoram clique por mensagem: barra de tarefas, bandeja, menu Iniciar, busca, central
/// de notificações, menus e programas da Microsoft Store. Nelas o clique usa o mouse de verdade por um instante.
pub fn needs_real_mouse(class: &str) -> bool {
    [
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "NotifyIconOverflowWindow",
        "TopLevelWindowForOverflowXamlIsland",
        "Windows.UI.Core.CoreWindow",
        "XamlExplorerHostIslandWindow",
        "Xaml_WindowedPopupClass",
        "ApplicationFrameWindow",
        "ControlCenterWindow",
        "#32768",
    ]
    .contains(&class)
}

/// Shift, Ctrl, Alt e a tecla Windows.
pub fn is_modifier(virtual_key: u16) -> bool {
    matches!(virtual_key, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// As teclas de uma pessoa com os modificadores dela apertados antes e soltos depois.
pub fn wrapped(modifiers: &[RemoteInputEvent], keys: &[RemoteInputEvent]) -> Vec<RemoteInputEvent> {
    let release = |mut e: RemoteInputEvent| {
        e.down = false;
        e
    };
    // Só quem está apertando uma tecla precisa dos modificadores (soltar não).
    let around: &[RemoteInputEvent] = if keys.iter().any(|k| k.down) { modifiers } else { &[] };
    around.iter().copied().chain(keys.iter().copied()).chain(around.iter().rev().copied().map(release)).collect()
}

/// O retângulo da fonte transmitida na área de trabalho: o monitor, ou a janela (`window` devolve o retângulo dela,
/// `None` se fechou ou está minimizada). `None` quando não dá para saber (câmera, janela sem handle).
pub fn source_rect(target: &CaptureTarget, monitor: Option<&DisplayMonitor>, window: impl FnOnce(isize) -> Option<ScreenRect>) -> Option<ScreenRect> {
    let source = match target.kind {
        CaptureKind::Monitor => {
            let m = monitor?;
            ScreenRect::new(m.x, m.y, m.width, m.height)
        }
        CaptureKind::Window if target.handle != 0 => window(target.handle)?,
        _ => return None,
    };
    if source.is_empty() { None } else { Some(source) }
}

/// Onde o mouse pode andar nesta transmissão: a fonte com o recorte, dentro da área de trabalho inteira.
pub fn input_area(
    target: &CaptureTarget,
    monitor: Option<&DisplayMonitor>,
    area: &CaptureArea,
    virtual_screen: ScreenRect,
    window: impl FnOnce(isize) -> Option<ScreenRect>,
) -> Option<RemoteInputArea> {
    let source = source_rect(target, monitor, window)?;
    Some(RemoteInputArea::new(RemoteInputArea::crop(source, area.region.as_ref()), virtual_screen))
}

#[cfg(test)]
mod keyboard_tests {
    use super::*;

    #[test]
    fn modifiers_go_around_a_key_and_only_that_one() {
        let key = |vk, down| RemoteInputEvent::key(vk, 0, down, false);
        let ctrl = key(0x11, true);
        let typed: Vec<(u16, bool)> = wrapped(&[ctrl], &[key(0x43, true)]).iter().map(|e| (e.virtual_key, e.down)).collect();
        assert_eq!(typed, [(0x11, true), (0x43, true), (0x11, false)]);
        assert_eq!(wrapped(&[ctrl], &[key(0x43, false)]).len(), 1);
        assert!(is_modifier(0x5B) && is_modifier(0xA5) && !is_modifier(0x41));
    }

    #[test]
    fn only_the_shell_needs_the_real_mouse() {
        assert!(needs_real_mouse("Shell_TrayWnd") && needs_real_mouse("#32768") && needs_real_mouse("Windows.UI.Core.CoreWindow"));
        assert!(!needs_real_mouse("Chrome_WidgetWin_1") && !needs_real_mouse("Notepad"));
    }
}
