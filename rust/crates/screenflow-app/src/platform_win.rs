//! O Windows de verdade por trás do [`Platform`].

use crate::pages::settings::Device;
use crate::platform::Platform;
use crate::startup_win;
use screenflow_net::local_networks::{self, LocalNetworkAddress};
use screenflow_update::updater::{self, UpdateError};
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub struct Windows;

impl Platform for Windows {
    fn starts_with_windows(&self) -> bool {
        startup_win::is_enabled()
    }

    fn set_starts_with_windows(&self, on: bool) -> Option<String> {
        startup_win::set(on)
    }

    fn microphones(&self) -> Vec<Device> {
        screenflow_winaudio::devices::microphones().into_iter().map(|d| Device { id: d.id, name: d.name }).collect()
    }

    fn speakers(&self) -> Vec<Device> {
        screenflow_winaudio::devices::speakers().into_iter().map(|d| Device { id: d.id, name: d.name }).collect()
    }

    fn networks(&self) -> Vec<LocalNetworkAddress> {
        local_networks::list().into_iter().filter(|a| a.is_up).collect()
    }

    fn open(&self, target: &str) -> Result<(), String> {
        let file: Vec<u16> = target.encode_utf16().chain(Some(0)).collect();
        // SAFETY: o texto termina em zero e vive durante a chamada; os outros ponteiros são opcionais.
        let code = unsafe { ShellExecuteW(null_mut(), null(), file.as_ptr(), null(), null(), SW_SHOWNORMAL) } as usize;
        // Acima de 32 deu certo (a resposta é um número, e não uma janela).
        if code > 32 { Ok(()) } else { Err(format!("o Windows respondeu {code}")) }
    }

    fn launch_installer(&self, path: &Path) -> Result<(), UpdateError> {
        updater::launch_installer(path)
    }
}
