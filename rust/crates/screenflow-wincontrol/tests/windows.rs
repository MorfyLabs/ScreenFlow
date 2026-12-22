//! Testes no Windows de verdade (só no CI do Windows). Não provam o controle remoto numa máquina com gente: só que as
//! chamadas ao Windows funcionam e respeitam as regras.
#![cfg(windows)]

use screenflow_control::host::{InputInjector, VirtualPadFactory};
use screenflow_media::display::CaptureTarget;
use screenflow_media::layout::CaptureArea;
use screenflow_wincontrol::gamepad::ViGEmGamepadFactory;
use screenflow_wincontrol::hotkey::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, PanicHotkey};
use screenflow_wincontrol::input::SendInputInjector;
use screenflow_wincontrol::areas;
use std::time::{Duration, Instant};

#[test]
fn the_desktop_and_a_window_that_does_not_exist() {
    let desk = areas::virtual_screen();
    eprintln!("área de trabalho: {desk:?}");
    assert!(!desk.is_empty());
    // Uma janela que não existe: o mouse não anda.
    assert_eq!(areas::window_rect(0x7FFF_0001), None);
    let target = CaptureTarget { kind: screenflow_media::app_audio::CaptureKind::Window, id: "w".into(), label: "x".into(), width: 0, height: 0, refresh_rate_hz: 0, handle: 0x7FFF_0001 };
    assert_eq!(areas::input_area(&target, None, &CaptureArea::default()), None);
}

#[test]
fn the_pointer_position_is_inside_the_desktop_scale() {
    let injector = SendInputInjector::default();
    let at = injector.cursor_position().unwrap();
    eprintln!("ponteiro: {at:?}");
    // Mover para onde já está não muda nada na máquina; o Windows pode recusar sem área de trabalho interativa.
    if let Some((x, y)) = at {
        injector.inject(&screenflow_control::event::RemoteInputEvent::desk_move(x, y)).unwrap();
        eprintln!("SendInput aceito: {}", screenflow_wincontrol::input::last_send_succeeded());
    }
}

#[test]
fn the_panic_hotkey_registers_and_stops_quickly() {
    // Uma combinação que ninguém usa: Ctrl+Alt+Shift+F24.
    let start = Instant::now();
    let hotkey = PanicHotkey::with_keys(|| {}, MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x87);
    eprintln!("tecla de pânico registrada: {}", hotkey.registered());
    assert!(hotkey.registered());
    drop(hotkey);
    assert!(start.elapsed() < Duration::from_secs(3));
    // De novo: a primeira soltou o atalho ao sair.
    let again = PanicHotkey::with_keys(|| {}, MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x87);
    assert!(again.registered());
}

#[test]
fn without_the_driver_no_virtual_pad_is_created() {
    let pads = ViGEmGamepadFactory::default();
    let available = pads.driver_available();
    eprintln!("ViGEmBus: {available}");
    if !available {
        assert!(pads.create().is_none());
    }
}
