//! "Abrir o ScreenFlow junto com o Windows" (`StartWithWindows` da 1.8.5): a linha `ScreenFlow` em
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, só da conta da pessoa, sem pedir administrador.

use screenflow_room::log;
use screenflow_settings::startup::windows_startup::{RUN_KEY, VALUE_NAME, command, points_to};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn exe_path() -> Option<String> {
    std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned())
}

/// Está ligado para esta cópia do ScreenFlow.
pub fn is_enabled() -> bool {
    let Some(exe) = exe_path() else { return false };
    let (key_name, value_name) = (wide(RUN_KEY), wide(VALUE_NAME));
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: os textos terminam em zero e `key` só é usado se a chave abriu.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key_name.as_ptr(), 0, KEY_READ, &mut key) } != ERROR_SUCCESS {
        return false;
    }
    let mut buffer = vec![0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: `buffer` tem `size` bytes.
    let status = unsafe { RegGetValueW(key, std::ptr::null(), value_name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size) };
    // SAFETY: a chave foi aberta acima.
    unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS {
        return false;
    }
    let text = String::from_utf16_lossy(&buffer[..(size as usize / 2)]);
    points_to(Some(text.trim_end_matches('\0')), &exe)
}

/// Liga ou desliga. Devolve o erro em uma frase, ou `None` se deu certo.
pub fn set(enabled: bool) -> Option<String> {
    let Some(exe) = exe_path() else { return Some("Não deu para achar o ScreenFlow.exe.".into()) };
    let (key_name, value_name) = (wide(RUN_KEY), wide(VALUE_NAME));
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: os textos terminam em zero; `key` só é usado se a chave abriu.
    let status = unsafe {
        RegCreateKeyExW(HKEY_CURRENT_USER, key_name.as_ptr(), 0, std::ptr::null(), 0, KEY_SET_VALUE, std::ptr::null(), &mut key, std::ptr::null_mut())
    };
    if status != ERROR_SUCCESS {
        log::warn(&format!("Abrir com o Windows: o registro respondeu {status}."));
        return Some(format!("O Windows não deixou mudar o início automático (erro {status})."));
    }
    let status = if enabled {
        match command(&exe) {
            Ok(line) => {
                let data = wide(&line);
                // SAFETY: `data` tem o tamanho passado, em bytes, com o zero do fim.
                unsafe { RegSetValueExW(key, value_name.as_ptr(), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32) }
            }
            Err(problem) => {
                // SAFETY: a chave foi aberta acima.
                unsafe { RegCloseKey(key) };
                return Some(problem.into());
            }
        }
    } else {
        // SAFETY: a chave foi aberta acima; apagar um valor que não existe não é erro aqui.
        match unsafe { RegDeleteValueW(key, value_name.as_ptr()) } {
            windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
            other => other,
        }
    };
    // SAFETY: a chave foi aberta acima.
    unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS {
        log::warn(&format!("Abrir com o Windows: o registro respondeu {status}."));
        return Some(format!("O Windows não deixou mudar o início automático (erro {status})."));
    }
    log::info(if enabled { "Abrir com o Windows: ligado." } else { "Abrir com o Windows: desligado." });
    None
}
