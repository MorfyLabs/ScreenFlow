//! Os apps abertos que podem ficar fora do som ou ir sozinhos (o `AppAudioCatalog` da 1.8.5): os que têm som no Windows e
//! os que têm janela, com o nome e o ícone de cada um. Também o volume de um app no misturador do Windows (`AppVolume`).

use crate::gdi::Canvas;
use screenflow_media::app_audio::{MutedApp, RunningApp, SmallImage};
use screenflow_room::{culture, log};
use screenflow_winaudio::{processes, sessions};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::UI::Shell::ExtractIconExW;
use windows::Win32::UI::WindowsAndMessaging::{
    DI_NORMAL, DestroyIcon, DrawIconEx, EnumWindows, GW_OWNER, GetWindow, GetWindowTextLengthW, GetWindowThreadProcessId, HICON, IsWindowVisible,
};
use windows::core::{BOOL, HSTRING, PCWSTR};

/// Partes do Windows que têm janela mas não são apps de verdade.
const HIDDEN: [&str; 14] = [
    "explorer.exe",
    "applicationframehost.exe",
    "textinputhost.exe",
    "searchhost.exe",
    "searchapp.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "systemsettings.exe",
    "lockapp.exe",
    "dwm.exe",
    "widgets.exe",
    "gamebar.exe",
    "nvidia overlay.exe",
    "screenflow.exe",
];

const ICON_SIZE: i32 = 32;

/// Os apps com som ou com janela, com ícone.
pub fn list() -> Vec<RunningApp> {
    list_with(true)
}

/// Só os apps com som no Windows (tocando ou com o som aberto), sem ícone: leve o bastante para a lista que vai para quem
/// assiste a cada poucos segundos.
pub fn list_with_sound() -> Vec<RunningApp> {
    list_with(false)
}

fn list_with(windows: bool) -> Vec<RunningApp> {
    let own = std::process::id() as i32;
    let table = processes::snapshot().unwrap_or_default();
    let mut found: HashMap<String, (i32, bool)> = HashMap::new();
    let mut add = |id: i32, playing: bool| {
        let Some(entry) = table.get(&id).filter(|e| id != own && !e.exe.is_empty() && !HIDDEN.contains(&e.exe.as_str())) else { return };
        found.entry(entry.exe.clone()).or_insert((id, false)).1 |= playing;
    };
    match sessions::scan() {
        Ok(sessions) => sessions.into_iter().for_each(|(id, playing)| add(id, playing)),
        Err(error) => log::warn(&format!("Não deu para ler quem está tocando som: {error}")),
    }
    if windows {
        with_windows().into_iter().for_each(|id| add(id, false));
    }
    let mut apps: Vec<RunningApp> = found
        .into_iter()
        .map(|(exe, (id, playing))| {
            let path = processes::image_path(id);
            RunningApp { name: display_name(path.as_deref(), &exe), playing, icon: path.filter(|_| windows).and_then(|p| icon(&p)), exe }
        })
        .collect();
    apps.sort_by(|a, b| b.playing.cmp(&a.playing).then_with(|| culture::compare_ignore_case(&a.name, &b.name)));
    apps
}

/// Quem tem uma janela visível com título.
fn with_windows() -> Vec<i32> {
    unsafe extern "system" fn each(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` é o endereço da lista abaixo, viva durante o EnumWindows; a janela vem do Windows.
        unsafe {
            let list = &mut *(data.0 as *mut Vec<i32>);
            let owned = GetWindow(window, GW_OWNER).is_ok_and(|owner| !owner.is_invalid());
            if IsWindowVisible(window).as_bool() && !owned && GetWindowTextLengthW(window) > 0 {
                let mut process = 0u32;
                GetWindowThreadProcessId(window, Some(&mut process));
                list.push(process as i32);
            }
        }
        true.into()
    }
    let mut list: Vec<i32> = Vec::new();
    // SAFETY: o retorno só usa a lista durante a chamada.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut list as *mut Vec<i32> as isize)) };
    list
}

/// O executável da janela ("chrome.exe"), em minúsculas.
pub fn window_exe(handle: isize) -> Option<String> {
    let mut process = 0u32;
    // SAFETY: se a janela já fechou, o Windows só não preenche o processo.
    unsafe { GetWindowThreadProcessId(HWND(handle as *mut _), Some(&mut process)) };
    let path = processes::image_path(process as i32)?;
    Some(path.rsplit('\\').next()?.to_lowercase())
}

/// O nome que o próprio app diz ("Spotify", "Google Chrome"), ou o do executável.
fn display_name(path: Option<&str>, exe: &str) -> String {
    // O nome sai do arquivo do app: lido uma vez só (a lista de quem assiste é refeita a cada poucos segundos).
    static NAMES: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);
    let Some(path) = path else { return MutedApp::default_name(exe) };
    let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(name) = names.get(path) {
        return name.clone();
    }
    let name = file_name(path).unwrap_or_else(|| MutedApp::default_name(exe));
    if names.len() < 512 {
        names.insert(path.to_owned(), name.clone());
    }
    name
}

/// A descrição ou o nome do produto que o arquivo traz.
fn file_name(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: o bloco tem o tamanho que o Windows pediu; os ponteiros das consultas apontam para dentro dele.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()).ok()?;
        let query = |name: &str| -> Option<(*const u16, usize)> {
            let (mut data, mut length) = (std::ptr::null_mut(), 0u32);
            let ok = VerQueryValueW(block.as_ptr().cast(), &HSTRING::from(name), &mut data, &mut length).as_bool();
            (ok && !data.is_null() && length > 0).then_some((data as *const u16, length as usize))
        };
        let languages: Vec<(u16, u16)> = match query("\\VarFileInfo\\Translation") {
            Some((data, bytes)) => (0..bytes / 4).map(|i| (*data.add(i * 2), *data.add(i * 2 + 1))).collect(),
            None => Vec::new(),
        };
        for (language, page) in languages.into_iter().chain([(0x0409, 0x04B0), (0x0409, 0x04E4), (0x0409, 0)]) {
            for field in ["FileDescription", "ProductName"] {
                let Some((data, length)) = query(&format!("\\StringFileInfo\\{language:04x}{page:04x}\\{field}")) else { continue };
                let text = String::from_utf16_lossy(std::slice::from_raw_parts(data, length));
                let text = text.split('\0').next().unwrap_or_default().trim();
                if !text.is_empty() && text.encode_utf16().count() <= 60 {
                    return Some(text.to_owned());
                }
            }
        }
    }
    None
}

fn icon(path: &str) -> Option<SmallImage> {
    let path = HSTRING::from(path);
    let mut large = HICON::default();
    // SAFETY: o ícone é solto logo depois de desenhado.
    unsafe {
        ExtractIconExW(PCWSTR(path.as_ptr()), 0, Some(&mut large), None, 1);
        if large.is_invalid() {
            return None;
        }
        let image = Canvas::new(ICON_SIZE, ICON_SIZE)
            .and_then(|canvas| DrawIconEx(canvas.dc, 0, 0, large, ICON_SIZE, ICON_SIZE, 0, None, DI_NORMAL).ok().map(|()| canvas.image(false)));
        let _ = DestroyIcon(large);
        image
    }
}
