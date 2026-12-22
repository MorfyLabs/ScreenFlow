//! As miniaturas de "O que transmitir" (`SourceThumbnails.cs`): um retrato pequeno de cada monitor e de cada janela (que
//! desenha a janela mesmo atrás de outras). Só para mostrar na escolha: nada sai do PC.

use crate::gdi::{Canvas, ScreenDc};
use screenflow_media::app_audio::{CaptureKind, SmallImage};
use screenflow_media::display::{CaptureTarget, DisplayMonitor};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{CAPTUREBLT, HALFTONE, SRCCOPY, SetBrushOrgEx, SetStretchBltMode, StretchBlt};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsHungAppWindow};

/// PW_RENDERFULLCONTENT: o conteúdo desenhado pela placa de vídeo também.
const FULL_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

/// Uma miniatura que cabe em `max`, ou nada se o Windows não deixar.
pub fn capture(target: &CaptureTarget, monitor: Option<&DisplayMonitor>, max: (i32, i32)) -> Option<SmallImage> {
    match target.kind {
        CaptureKind::Monitor => from_screen(monitor?, max),
        CaptureKind::Window if target.handle != 0 => from_window(HWND(target.handle as *mut _), max),
        _ => None,
    }
}

fn fit(width: i32, height: i32, max: (i32, i32)) -> (i32, i32) {
    let scale = (max.0 as f64 / width as f64).min(max.1 as f64 / height as f64);
    (((width as f64 * scale) as i32).max(1), ((height as f64 * scale) as i32).max(1))
}

fn from_screen(monitor: &DisplayMonitor, max: (i32, i32)) -> Option<SmallImage> {
    if monitor.width <= 0 || monitor.height <= 0 {
        return None;
    }
    let (w, h) = fit(monitor.width, monitor.height, max);
    let screen = ScreenDc::new()?;
    let small = Canvas::new(w, h)?;
    // SAFETY: os dois contextos estão vivos durante a cópia.
    let copied = unsafe {
        SetStretchBltMode(small.dc, HALFTONE);
        let _ = SetBrushOrgEx(small.dc, 0, 0, None);
        StretchBlt(small.dc, 0, 0, w, h, Some(screen.0), monitor.x, monitor.y, monitor.width, monitor.height, SRCCOPY | CAPTUREBLT)
    };
    copied.as_bool().then(|| small.image(true))
}

fn from_window(window: HWND, max: (i32, i32)) -> Option<SmallImage> {
    let mut rect = RECT::default();
    // SAFETY: a janela vem da lista do Windows; se já fechou, as chamadas só falham.
    unsafe {
        // Uma janela travada segura o PrintWindow: fica sem miniatura.
        if IsHungAppWindow(window).as_bool() {
            return None;
        }
        GetWindowRect(window, &mut rect).ok()?;
    }
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
    // Janelas gigantes (ou com tamanho estranho) ficam sem miniatura em vez de pesar a memória.
    if !(8..=16384).contains(&width) || !(8..=16384).contains(&height) {
        return None;
    }
    let (w, h) = fit(width, height, max);
    let full = Canvas::new(width, height)?;
    let small = Canvas::new(w, h)?;
    // SAFETY: os contextos estão vivos durante as chamadas.
    unsafe {
        if !PrintWindow(window, full.dc, FULL_CONTENT).as_bool() {
            return None;
        }
        SetStretchBltMode(small.dc, HALFTONE);
        let _ = SetBrushOrgEx(small.dc, 0, 0, None);
        StretchBlt(small.dc, 0, 0, w, h, Some(full.dc), 0, 0, width, height, SRCCOPY).as_bool().then(|| small.image(true))
    }
}
