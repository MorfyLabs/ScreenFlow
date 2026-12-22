//! A área de trabalho do Windows e a área transmitida, em pixels físicos (o app é PerMonitorV2), para o mouse do
//! controle remoto ficar preso no que está sendo mostrado (`ScreenAreas.cs`).

use crate::plan;
use screenflow_control::area::{RemoteInputArea, ScreenRect};
use screenflow_media::display::{CaptureTarget, DisplayMonitor};
use screenflow_media::layout::CaptureArea;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, GetWindowRect, IsIconic, IsWindow, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

/// A área de trabalho inteira (todos os monitores).
pub fn virtual_screen() -> ScreenRect {
    unsafe {
        ScreenRect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

/// O retângulo da janela na tela, sem a sombra (DWM) ou, sem o DWM, o da própria janela. `None` se a janela fechou ou
/// está minimizada.
pub fn window_rect(handle: isize) -> Option<ScreenRect> {
    let hwnd = HWND(handle as *mut _);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut frame = RECT::default();
        let dwm = DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&mut frame as *mut RECT).cast(), size_of::<RECT>() as u32);
        if dwm.is_err() && GetWindowRect(hwnd, &mut frame).is_err() {
            return None;
        }
        Some(ScreenRect::new(frame.left, frame.top, frame.right - frame.left, frame.bottom - frame.top))
    }
}

/// Onde o mouse pode andar nesta transmissão: o monitor ou a janela, com o recorte. `None` quando não dá para saber
/// (câmera, janela fechada ou minimizada): aí o mouse não anda.
pub fn input_area(target: &CaptureTarget, monitor: Option<&DisplayMonitor>, area: &CaptureArea) -> Option<RemoteInputArea> {
    plan::input_area(target, monitor, area, virtual_screen(), window_rect)
}
