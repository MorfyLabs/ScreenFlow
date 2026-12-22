//! O que a janela do app pede ao Windows por fora do egui: a moldura no tom do tema, o ícone na cor do tema, a tela
//! cheia de verdade e quem está na frente (`ThemeManager.ApplyFrame`, `TaskbarIcon` e `WindowFullscreen`).

use crate::ui::app_icon::{self, Badge};
use egui::Color32;
use screenflow_room::log;
use std::collections::HashMap;
use std::sync::Mutex;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTONULL, MONITOR_FROM_FLAGS, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, HICON, HWND_NOTOPMOST, HWND_TOPMOST, ICON_BIG, ICON_SMALL,
    ICONINFO, SM_CXICON, SM_CXSMICON, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SendMessageW, SetForegroundWindow, SetWindowPos,
    WM_SETICON,
};

/// Um HWND que pode ir de uma thread para outra (as funções usadas aqui aceitam qualquer thread).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle(pub isize);

impl Handle {
    pub fn hwnd(self) -> HWND {
        HWND(self.0 as *mut _)
    }
}

/// O ícone do app num HICON do tamanho pedido. Quem pede solta com `DestroyIcon`.
pub fn icon(size: u32, accent: Color32, badge: Badge) -> Option<HICON> {
    let mut pixels = app_icon::render(size, accent, badge);
    if pixels.is_empty() {
        return None;
    }
    // RGBA para BGRA, com alfa reto.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let side = size as i32;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: side,
            biHeight: -side, // de cima para baixo
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let mask = CreateBitmap(side, side, 1, 1, None);
        // SAFETY: a seção tem lado × lado × 4 bytes, o tamanho de `pixels`.
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u8>(), pixels.len());
        let icon = CreateIconIndirect(&ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color }).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// Moldura do Windows 11 no tom do tema: cantos arredondados, barra escura e borda discreta. No Windows 10 antigo nada
/// muda.
pub fn apply_frame(window: Handle, dark: bool, border: Color32) {
    let set = |attribute: DWMWINDOWATTRIBUTE, value: u32| unsafe {
        let _ = DwmSetWindowAttribute(window.hwnd(), attribute, (&raw const value).cast(), size_of::<u32>() as u32);
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32);
    set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
    set(DWMWA_BORDER_COLOR, border.r() as u32 | (border.g() as u32) << 8 | (border.b() as u32) << 16);
}

/// Os ícones que cada janela está usando (soltos na próxima troca).
static ICONS: Mutex<Option<HashMap<isize, (isize, isize)>>> = Mutex::new(None);

/// Põe o ícone na cor do tema na janela (barra de tarefas e Alt+Tab).
pub fn set_icons(window: Handle, accent: Color32) {
    let hwnd = window.hwnd();
    let dpi = match unsafe { GetDpiForWindow(hwnd) } {
        0 => 96,
        dpi => dpi,
    };
    let (small, big) = unsafe { (GetSystemMetricsForDpi(SM_CXSMICON, dpi).max(16), GetSystemMetricsForDpi(SM_CXICON, dpi).max(32)) };
    let (Some(small), Some(big)) = (icon(small as u32, accent, Badge::None), icon(big as u32, accent, Badge::None)) else {
        return log::debug("Ícone da janela na cor do tema: o Windows não criou o ícone.");
    };
    unsafe {
        SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(small.0 as isize)));
        SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(big.0 as isize)));
    }
    // Os de antes só saem depois que a janela já está com os novos.
    let old = ICONS.lock().unwrap().get_or_insert_default().insert(window.0, (small.0 as isize, big.0 as isize));
    if let Some((small, big)) = old {
        unsafe {
            let _ = DestroyIcon(HICON(small as *mut _));
            let _ = DestroyIcon(HICON(big as *mut _));
        }
    }
}

fn monitor_rect(hwnd: HWND, flags: MONITOR_FROM_FLAGS) -> Option<RECT> {
    let monitor: HMONITOR = unsafe { MonitorFromWindow(hwnd, flags) };
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool().then_some(info.rcMonitor)
}

/// A janela cobre o monitor inteiro (tela cheia de verdade ou sem bordas, como os jogos e os players de vídeo).
pub fn covers_monitor(hwnd: HWND) -> bool {
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return false;
    }
    monitor_rect(hwnd, MONITOR_DEFAULTTONULL)
        .is_some_and(|screen| rect.left <= screen.left && rect.top <= screen.top && rect.right >= screen.right && rect.bottom >= screen.bottom)
}

/// A janela na frente e o processo dela.
pub fn foreground() -> Option<(HWND, u32)> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return None;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (pid != 0).then_some((hwnd, pid))
}

/// Traz a janela para a frente (o clique no ícone perto do relógio dá essa permissão ao app).
pub fn bring_to_front(window: Handle) {
    unsafe {
        let _ = SetForegroundWindow(window.hwnd());
    }
}

/// Tela cheia de verdade: a janela cobre o monitor inteiro, e a barra de tarefas some. Por cima de tudo só enquanto está
/// em uso, para não tapar o programa da frente depois de um Alt+Tab.
pub fn cover_monitor(window: Handle, active: bool) {
    let hwnd = window.hwnd();
    let result = if active {
        let Some(r) = monitor_rect(hwnd, MONITOR_DEFAULTTONEAREST) else { return };
        unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW) }
    } else {
        unsafe { SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) }
    };
    if let Err(error) = result {
        log::debug(&format!("Tela cheia: {error}"));
    }
}
