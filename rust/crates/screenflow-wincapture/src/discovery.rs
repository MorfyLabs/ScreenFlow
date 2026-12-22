//! Os monitores e as janelas do Windows para o seletor "monitor ou janela" (o `MonitorDiscovery` e o
//! `WindowDiscovery` da 1.8.5). Os nomes e a ordem ficam em [`crate::names`].

use crate::gpu::wide;
use crate::names::{self, ScreenInfo, WindowInfo};
use screenflow_media::display::{CaptureTarget, DisplayMonitor};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, MONITORINFOF_PRIMARY,
};
use windows::core::{BOOL, PCWSTR};

/// Os monitores ligados, o principal primeiro.
pub fn monitors() -> Vec<DisplayMonitor> {
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` é o endereço da lista abaixo, viva durante o EnumDisplayMonitors.
        let screens = unsafe { &mut *(data.0 as *mut Vec<ScreenInfo>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: a estrutura estendida tem o tamanho informado.
        if unsafe { GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) }.as_bool() {
            let r = info.monitorInfo.rcMonitor;
            let device_name = wide(&info.szDevice);
            screens.push(ScreenInfo {
                refresh_rate_hz: refresh_rate(&info.szDevice),
                device_name,
                x: r.left,
                y: r.top,
                width: r.right - r.left,
                height: r.bottom - r.top,
                is_primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                handle: monitor.0 as isize,
            });
        }
        true.into()
    }
    let mut screens: Vec<ScreenInfo> = Vec::new();
    // SAFETY: o retorno só usa a lista durante a chamada.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut screens as *mut Vec<ScreenInfo> as isize)) };
    names::monitors(screens)
}

/// A taxa de atualização do modo atual; 0 quando o driver não diz.
fn refresh_rate(device: &[u16; 32]) -> i32 {
    let mut mode = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: o nome termina em zero dentro do vetor; a estrutura tem o tamanho informado.
    let ok = unsafe { EnumDisplaySettingsW(PCWSTR(device.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) }.as_bool();
    if ok && mode.dmDisplayFrequency > 1 { mode.dmDisplayFrequency as i32 } else { 0 }
}

/// As janelas visíveis com título (menos as deste app, as minimizadas e as escondidas pelo Windows), em ordem.
pub fn windows() -> Vec<CaptureTarget> {
    unsafe extern "system" fn each(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` é o endereço da lista abaixo, viva durante o EnumWindows.
        let list = unsafe { &mut *(data.0 as *mut Vec<WindowInfo>) };
        // SAFETY: o HWND vem do Windows; as estruturas de saída são locais.
        unsafe {
            if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
                return true.into();
            }
            let length = GetWindowTextLengthW(window);
            if length <= 0 {
                return true.into();
            }
            let mut process = 0u32;
            GetWindowThreadProcessId(window, Some(&mut process));
            if process == std::process::id() {
                return true.into();
            }
            let mut cloaked = 0i32;
            if DwmGetWindowAttribute(window, DWMWA_CLOAKED, &mut cloaked as *mut i32 as *mut _, 4).is_ok() && cloaked != 0 {
                return true.into();
            }
            let mut title = vec![0u16; length as usize + 1];
            let copied = GetWindowTextW(window, &mut title).max(0) as usize;
            title.truncate(copied);
            let mut rect = RECT::default();
            let _ = GetClientRect(window, &mut rect);
            list.push(WindowInfo { handle: window.0 as isize, title, width: rect.right - rect.left, height: rect.bottom - rect.top });
        }
        true.into()
    }
    let mut list: Vec<WindowInfo> = Vec::new();
    // SAFETY: o retorno só usa a lista durante a chamada.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut list as *mut Vec<WindowInfo> as isize)) };
    names::windows(list)
}
