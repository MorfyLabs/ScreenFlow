//! O mouse à parte numa janela de verdade (só no Windows): as mensagens chegam no lugar certo e o ponteiro real não anda.
#![cfg(windows)]

use screenflow_control::host::VirtualMouse;
use screenflow_wincontrol::virtual_mouse::Mice;
use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use uuid::Uuid;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

static SEEN: Mutex<Vec<(u32, i32, i32)>> = Mutex::new(Vec::new());

unsafe extern "system" fn record(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if matches!(message, WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONUP) {
        SEEN.lock().unwrap().push((message, (lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32));
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[test]
fn two_mice_click_two_places_without_moving_the_real_pointer() {
    let (ready, window) = channel::<isize>();
    std::thread::spawn(move || unsafe {
        let instance = GetModuleHandleW(None).unwrap();
        let class = WNDCLASSW { lpfnWndProc: Some(record), hInstance: instance.into(), lpszClassName: w!("ScreenFlowMouseTest"), ..Default::default() };
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WS_EX_TOPMOST, w!("ScreenFlowMouseTest"), w!("teste"), WS_POPUP | WS_VISIBLE, 100, 100, 400, 300, None, None, Some(instance.into()), None,
        )
        .unwrap();
        ready.send(window.0 as isize).unwrap();
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
    });
    let window = HWND(window.recv_timeout(Duration::from_secs(10)).unwrap() as *mut _);
    std::thread::sleep(Duration::from_millis(300));

    let mut origin = POINT::default();
    let _ = unsafe { ClientToScreen(window, &mut origin) };
    let (mut before, mut after) = (POINT::default(), POINT::default());
    let _ = unsafe { SetCursorPos(10, 10) };
    let known = unsafe { GetCursorPos(&mut before) }.is_ok();
    if unsafe { WindowFromPoint(POINT { x: origin.x + 20, y: origin.y + 30 }) } != window {
        // No CI há área de trabalho: se não deu, o teste não pode passar calado.
        assert!(std::env::var_os("CI").is_none(), "a janela de teste não apareceu debaixo do ponto");
        eprintln!("sem área de trabalho interativa: nada para testar aqui");
        return;
    }

    let mut mice = Mice::default();
    let (ana, bia) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let button = |down| VirtualMouse::Button { button: 0, down };
    mice.apply(ana, origin.x + 20, origin.y + 30, button(true));
    mice.apply(bia, origin.x + 200, origin.y + 150, button(true));
    mice.apply(ana, origin.x + 20, origin.y + 30, button(false));
    mice.apply(bia, origin.x + 200, origin.y + 150, button(false));

    let start = Instant::now();
    while SEEN.lock().unwrap().len() < 4 && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let seen = SEEN.lock().unwrap().clone();
    assert_eq!(seen, [(WM_LBUTTONDOWN, 20, 30), (WM_LBUTTONDOWN, 200, 150), (WM_LBUTTONUP, 20, 30), (WM_LBUTTONUP, 200, 150)]);
    if known {
        let _ = unsafe { GetCursorPos(&mut after) };
        assert_eq!((after.x, after.y), (before.x, before.y), "o ponteiro real não anda");
    }
}
