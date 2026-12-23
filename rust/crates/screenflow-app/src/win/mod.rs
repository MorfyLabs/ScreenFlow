//! O que só existe no Windows e vive fora da janela.

pub mod clipboard;
pub mod dialogs;
pub mod instance;
pub mod layered;
pub mod media_info;
pub mod media_reader;
pub mod web_view;
pub mod overlays;
pub mod presence;
pub mod pads;
pub mod remote;
pub mod shell;
pub mod system_media;
pub mod taskbar;
pub mod toast;
pub mod window;

use windows::core::HSTRING;

/// Liga o processo ao atalho do instalador: é o que faz os avisos do Windows aparecerem com o nome e o ícone certos.
pub const APP_USER_MODEL_ID: &str = "Morfy3D.ScreenFlow";

/// O país do idioma do Windows ("pt-BR" → "BR").
pub fn country() -> Option<String> {
    let mut name = [0u16; 85];
    let length = unsafe { windows::Win32::Globalization::GetUserDefaultLocaleName(&mut name) };
    let name = String::from_utf16_lossy(&name[..(length.max(1) - 1) as usize]);
    name.rsplit('-').next().filter(|part| part.len() == 2 && *part != name).map(str::to_owned)
}

/// Texto para as funções "W" do Windows, com o zero no fim.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copia um texto para um campo de tamanho fixo, cortando com "…" sem partir um emoji no meio.
pub fn copy_text(text: &str, target: &mut [u16]) {
    let max = target.len() - 1;
    let units: Vec<u16> = text.encode_utf16().collect();
    let cut: Vec<u16> = if units.len() <= max {
        units
    } else {
        let mut end = max - 1;
        if (0xD800..0xDC00).contains(&units[end - 1]) {
            end -= 1;
        }
        units[..end].iter().copied().chain(std::iter::once(0x2026)).collect()
    };
    target[..cut.len()].copy_from_slice(&cut);
    target[cut.len()..].fill(0);
}

/// Mostra um aviso do Windows com o botão OK e espera ele fechar.
pub fn message_box(text: &str, error: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MessageBoxW};
    let icon = if error { MB_ICONERROR } else { MB_ICONWARNING };
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from("ScreenFlow"), MB_OK | icon | MB_SETFOREGROUND) };
}

/// Diz ao Windows quem é este programa. Uma vez, antes de abrir a janela.
pub fn register_process() -> Result<(), String> {
    use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
    unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_USER_MODEL_ID)) }.map_err(|e| e.to_string())
}
