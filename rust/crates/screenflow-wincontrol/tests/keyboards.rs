//! O teclado à parte em janelas de verdade (só no Windows): cada pessoa digita no campo em que clicou, alternando, e o
//! Ctrl de uma não vale para a outra.
#![cfg(windows)]

use screenflow_control::clipboard::Clip;
use screenflow_control::event::RemoteInputEvent;
use screenflow_control::host::VirtualMouse;
use screenflow_wincontrol::virtual_mouse::Mice;
use std::sync::mpsc::channel;
use std::time::Duration;
use uuid::Uuid;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

/// Uma janela com um campo de texto, cada uma na sua thread (como programas diferentes).
fn field(left: i32) -> HWND {
    let (ready, window) = channel::<isize>();
    std::thread::spawn(move || unsafe {
        let instance = GetModuleHandleW(None).unwrap();
        let edit = CreateWindowExW(
            WS_EX_TOPMOST, w!("EDIT"), w!(""), WS_POPUP | WS_VISIBLE | WS_BORDER, left, 420, 260, 40, None, None, Some(instance.into()), None,
        )
        .unwrap();
        ready.send(edit.0 as isize).unwrap();
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    });
    HWND(window.recv_timeout(Duration::from_secs(10)).unwrap() as *mut _)
}

fn text(window: HWND) -> String {
    let mut buffer = [0u16; 64];
    let length = unsafe { GetWindowTextW(window, &mut buffer) };
    String::from_utf16_lossy(&buffer[..usize::try_from(length).unwrap_or(0)]).to_lowercase()
}

#[test]
fn two_people_type_in_two_places() {
    let (left, right) = (field(100), field(500));
    std::thread::sleep(Duration::from_millis(500));
    if unsafe { WindowFromPoint(POINT { x: 130, y: 440 }) } != left {
        assert!(std::env::var_os("CI").is_none(), "o campo de teste não apareceu debaixo do ponto");
        eprintln!("sem área de trabalho interativa: nada para testar aqui");
        return;
    }
    let mut mice = Mice::default();
    let (ana, bia) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let pause = || std::thread::sleep(Duration::from_millis(150));
    for (who, x) in [(ana, 130), (bia, 530)] {
        mice.apply(who, x, 440, VirtualMouse::Button { button: 0, down: true });
        mice.apply(who, x, 440, VirtualMouse::Button { button: 0, down: false });
        pause();
    }
    let mut key = |who, vk: u16, down| {
        mice.key(who, &RemoteInputEvent::key(vk, 0, down, false));
        pause();
    };
    // Alternando: cada letra no campo de quem digitou, mesmo com a outra segurando Shift.
    for (who, letter) in [(ana, b'O'), (bia, b'T'), (ana, b'I'), (bia, b'U')] {
        key(who, u16::from(letter), true);
        key(who, u16::from(letter), false);
    }
    key(bia, 0x10, true);
    key(ana, u16::from(b'A'), true);
    key(ana, u16::from(b'A'), false);
    key(bia, 0x10, false);
    pause();
    assert_eq!((text(left).as_str(), text(right).as_str()), ("oia", "tu"));
    let mut typed = [0u16; 64];
    let length = unsafe { GetWindowTextW(left, &mut typed) };
    assert_eq!(String::from_utf16_lossy(&typed[..usize::try_from(length).unwrap_or(0)]).chars().last().map(|c| c.is_lowercase()), Some(true), "o Shift da outra não valeu");

    // (2.1.2) O que a Bia copiou no PC dela é colado no campo dela, sem ela segurar nada aqui.
    mice.paste(bia, Clip::Text(" colado".into()));
    pause();
    assert_eq!((text(left).as_str(), text(right).as_str()), ("oia", "tu colado"));
}
