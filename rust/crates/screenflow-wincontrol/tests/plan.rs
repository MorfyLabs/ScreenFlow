//! Como cada evento vira um `SendInput` e onde o mouse pode andar (as mesmas regras da 1.8.5).

use screenflow_control::area::{ScreenRect, desk_units};
use screenflow_control::event::{GamepadState, MOUSE_BUTTON_LEFT, MOUSE_BUTTON_MIDDLE, MOUSE_BUTTON_RIGHT, MOUSE_BUTTON_X1, MOUSE_BUTTON_X2, RemoteInputEvent};
use screenflow_media::display::{CaptureTarget, DisplayMonitor};
use screenflow_media::layout::{CaptureArea, RelativeRect};
use screenflow_wincontrol::plan::*;

fn no_map(_: u32) -> u32 {
    panic!("só teclas consultam o MapVirtualKey")
}

#[test]
fn mouse_events_become_the_same_flags_as_the_csharp_version() {
    assert_eq!(
        plan(&RemoteInputEvent::mouse_move(100, 200), no_map),
        Some(Planned::Mouse { flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, data: 0, dx: 100, dy: 200 })
    );
    assert_eq!(
        plan(&RemoteInputEvent::desk_move(65535, 0), no_map),
        Some(Planned::Mouse { flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, data: 0, dx: 65535, dy: 0 })
    );
    let button = |b, down| plan(&RemoteInputEvent::mouse_button(b, down), no_map);
    let m = |flags, data| Some(Planned::Mouse { flags, data, dx: 0, dy: 0 });
    assert_eq!(button(MOUSE_BUTTON_LEFT, true), m(MOUSEEVENTF_LEFTDOWN, 0));
    assert_eq!(button(MOUSE_BUTTON_LEFT, false), m(MOUSEEVENTF_LEFTUP, 0));
    assert_eq!(button(MOUSE_BUTTON_RIGHT, true), m(MOUSEEVENTF_RIGHTDOWN, 0));
    assert_eq!(button(MOUSE_BUTTON_RIGHT, false), m(MOUSEEVENTF_RIGHTUP, 0));
    assert_eq!(button(MOUSE_BUTTON_MIDDLE, true), m(MOUSEEVENTF_MIDDLEDOWN, 0));
    assert_eq!(button(MOUSE_BUTTON_MIDDLE, false), m(MOUSEEVENTF_MIDDLEUP, 0));
    assert_eq!(button(MOUSE_BUTTON_X1, true), m(MOUSEEVENTF_XDOWN, 1));
    assert_eq!(button(MOUSE_BUTTON_X1, false), m(MOUSEEVENTF_XUP, 1));
    assert_eq!(button(MOUSE_BUTTON_X2, true), m(MOUSEEVENTF_XDOWN, 2));
    assert_eq!(button(MOUSE_BUTTON_X2, false), m(MOUSEEVENTF_XUP, 2));
    // Rolagem para baixo: o negativo vai como o `unchecked((uint)(int)delta)` do C#.
    assert_eq!(plan(&RemoteInputEvent::wheel(-120, false), no_map), m(MOUSEEVENTF_WHEEL, 0xFFFF_FF88));
    assert_eq!(plan(&RemoteInputEvent::wheel(120, true), no_map), m(MOUSEEVENTF_HWHEEL, 120));
    assert_eq!(plan(&RemoteInputEvent::gamepad(GamepadState::NEUTRAL), no_map), None);
    assert_eq!(plan(&RemoteInputEvent::RELEASE_ALL, no_map), None);
}

#[test]
fn keys_go_by_the_hosts_scan_code_not_the_one_from_the_network() {
    // "A" (0x41): o host diz 0x1E; o 0x99 que veio da rede é ignorado.
    let mut asked = None;
    let p = plan(&RemoteInputEvent::key(0x41, 0x99, true, false), |vk| {
        asked = Some(vk);
        0x1E
    });
    assert_eq!(asked, Some(0x41));
    assert_eq!(p, Some(Planned::Key { virtual_key: 0, scan_code: 0x1E, flags: KEYEVENTF_SCANCODE }));
    // Seta para a direita: prefixo 0xE0 vira estendida; ao soltar, KEYUP.
    assert_eq!(
        plan(&RemoteInputEvent::key(0x27, 0, false, false), |_| 0xE04D),
        Some(Planned::Key { virtual_key: 0, scan_code: 0x4D, flags: KEYEVENTF_KEYUP | KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY })
    );
    // Pause (prefixo 0xE1) e teclas sem código de varredura vão pelo código virtual.
    assert_eq!(plan(&RemoteInputEvent::key(0x13, 0, true, true), |_| 0xE11D), Some(Planned::Key { virtual_key: 0x13, scan_code: 0, flags: 0 }));
    assert_eq!(
        plan(&RemoteInputEvent::key(0xAD, 0, true, true), |_| 0),
        Some(Planned::Key { virtual_key: 0xAD, scan_code: 0, flags: KEYEVENTF_EXTENDEDKEY })
    );
}

fn monitor(x: i32, y: i32, w: i32, h: i32) -> DisplayMonitor {
    DisplayMonitor { device_name: r"\\.\DISPLAY2".into(), friendly_name: "Tela".into(), width: w, height: h, refresh_rate_hz: 60, is_primary: false, x, y, handle: 7 }
}

fn window(handle: isize) -> CaptureTarget {
    CaptureTarget { kind: screenflow_media::app_audio::CaptureKind::Window, id: "w".into(), label: "Janela".into(), width: 0, height: 0, refresh_rate_hz: 0, handle }
}

#[test]
fn the_mouse_area_is_the_monitor_or_the_window_with_the_crop() {
    let desk = ScreenRect::new(-1920, 0, 3840, 1080);
    let left = monitor(-1920, 0, 1920, 1080);
    let target = CaptureTarget::from_monitor(&left);
    let whole = input_area(&target, Some(&left), &CaptureArea::default(), desk, |_| panic!("monitor não consulta janela")).unwrap();
    assert_eq!(whole.capture, ScreenRect::new(-1920, 0, 1920, 1080));
    assert_eq!(whole.virtual_screen, desk);
    // Recorte da metade direita.
    let area = CaptureArea { region: Some(RelativeRect::new(0.5, 0.0, 0.5, 1.0)), ..CaptureArea::default() };
    assert_eq!(input_area(&target, Some(&left), &area, desk, |_| None).unwrap().capture, ScreenRect::new(-960, 0, 960, 1080));
    // Monitor sem os dados dele: não dá para saber.
    assert_eq!(input_area(&target, None, &area, desk, |_| None), None);

    // Janela: o retângulo vem de quem pergunta ao Windows; minimizada ou fechada, o mouse não anda.
    let mut asked = None;
    let w = input_area(&window(42), None, &CaptureArea::default(), desk, |h| {
        asked = Some(h);
        Some(ScreenRect::new(100, 50, 800, 600))
    });
    assert_eq!(asked, Some(42));
    assert_eq!(w.unwrap().capture, ScreenRect::new(100, 50, 800, 600));
    assert_eq!(input_area(&window(42), None, &CaptureArea::default(), desk, |_| None), None);
    assert_eq!(input_area(&window(42), None, &CaptureArea::default(), desk, |_| Some(ScreenRect::new(0, 0, 0, 10))), None);
    assert_eq!(input_area(&window(0), None, &CaptureArea::default(), desk, |_| panic!("janela sem handle")), None);
    // Câmera: nunca.
    let camera = CaptureTarget::from_camera("cam", "Webcam", 1280, 720, 30);
    assert_eq!(input_area(&camera, Some(&left), &CaptureArea::default(), desk, |_| None), None);
}

#[test]
fn the_real_pointer_is_measured_like_the_csharp_version() {
    let desk = ScreenRect::new(-1920, 0, 3840, 1080);
    // (offset + 0,5) * 65536 / tamanho, preso em 0..65535.
    assert_eq!(desk_units(-1920, 0, &desk), Some((8, 30)));
    assert_eq!(desk_units(0, 540, &desk), Some((32776, 32798)));
    assert_eq!(desk_units(1919, 1079, &desk), Some((65527, 65505)));
    assert_eq!(desk_units(5000, -10, &desk), Some((65535, 0)));
    assert_eq!(desk_units(0, 0, &ScreenRect::default()), None);
}
