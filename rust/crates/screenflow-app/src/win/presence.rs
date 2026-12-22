//! O que a presença vê no Windows: há quanto tempo ninguém mexe no PC e que programa está em tela cheia na frente
//! (`PresenceService.cs`). Só o nome do programa sai daqui, nunca o título da janela nem o caminho.

use super::window;
use crate::desk::Watch;
use screenflow_room::presence::activity_names;
use std::collections::HashMap;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::core::{HSTRING, PWSTR};

/// Os nomes já lidos, por processo.
#[derive(Default)]
pub struct Names(HashMap<u32, String>);

/// Uma olhada. `activity` desligado: não procura o programa da frente (a pessoa não quer mostrar).
pub fn look(names: &mut Names, activity: bool) -> Watch {
    let mut watch = Watch { idle_ms: idle_ms(), ..Default::default() };
    let Some((hwnd, pid)) = window::foreground() else { return watch };
    watch.known = true;
    if pid == std::process::id() || !window::covers_monitor(hwnd) {
        return watch;
    }
    watch.covered = true;
    if activity {
        watch.activity = Some(names.of(pid)).filter(|n| !n.is_empty());
    }
    watch
}

impl Names {
    fn of(&mut self, pid: u32) -> String {
        if let Some(name) = self.0.get(&pid) {
            return name.clone();
        }
        let name = match process_path(pid) {
            Some(path) => {
                let (product, description) = version_names(&path);
                activity_names::friendly(Some(&path), product.as_deref(), description.as_deref())
            }
            // Programas de outra pessoa ou protegidos não deixam ler o caminho: não contam.
            None => String::new(),
        };
        if self.0.len() > 64 {
            self.0.clear();
        }
        self.0.insert(pid, name.clone());
        name
    }
}

fn idle_ms() -> u32 {
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        return 0;
    }
    unsafe { GetTickCount() }.wrapping_sub(info.dwTime)
}

fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 1024];
        let mut length = buffer.len() as u32;
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut length);
        let _ = CloseHandle(process);
        read.ok()?;
        Some(String::from_utf16_lossy(&buffer[..length as usize]))
    }
}

/// O nome do produto e a descrição que o programa traz dentro dele.
fn version_names(path: &str) -> (Option<String>, Option<String>) {
    let path = HSTRING::from(path);
    let size = unsafe { GetFileVersionInfoSizeW(&path, None) };
    if size == 0 {
        return (None, None);
    }
    let mut block = vec![0u8; size as usize];
    if unsafe { GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()) }.is_err() {
        return (None, None);
    }
    let query = |name: &str| -> Option<(*const u16, usize)> {
        let mut value = std::ptr::null_mut();
        let mut length = 0u32;
        unsafe { VerQueryValueW(block.as_ptr().cast(), &HSTRING::from(name), &mut value, &mut length) }.as_bool().then_some(())?;
        (!value.is_null() && length > 0).then_some((value.cast_const().cast(), length as usize))
    };
    // O idioma e a página de código da primeira tradução (o C# usa a mesma); sem ela, inglês em Unicode.
    let language = query(r"\VarFileInfo\Translation")
        .filter(|(_, length)| *length >= 4)
        // SAFETY: a resposta aponta para dentro de `block` e tem pelo menos dois números de 16 bits.
        .map(|(p, _)| unsafe { (p.read_unaligned(), p.add(1).read_unaligned()) })
        .unwrap_or((0x0409, 0x04B0));
    let text = |name: &str| {
        let (p, length) = query(&format!(r"\StringFileInfo\{:04x}{:04x}\{name}", language.0, language.1))?;
        // SAFETY: textos vêm contados em caracteres, dentro de `block`.
        let units: Vec<u16> = (0..length).map(|i| unsafe { p.add(i).read_unaligned() }).take_while(|c| *c != 0).collect();
        Some(String::from_utf16_lossy(&units))
    };
    (text("ProductName"), text("FileDescription"))
}
