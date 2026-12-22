//! O ícone da barra de tarefas na cor do tema (`TaskbarIcon.cs`): o botão fixado mostra o ícone do atalho, não o da
//! janela, então os atalhos que abrem este ScreenFlow.exe passam a apontar para um .ico na cor do tema.

use super::window::Handle;
use super::{APP_USER_MODEL_ID, wide};
use crate::ui::app_icon;
use egui::Color32;
use screenflow_room::log;
use screenflow_settings::ico;
use std::io;
use std::path::{Path, PathBuf};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ, STGM_READWRITE,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_PublicDesktop, IShellLinkW, KNOWN_FOLDER_FLAG, SHCNE_ASSOCCHANGED, SHCNE_UPDATEITEM,
    SHCNF_IDLIST, SHCNF_PATHW, SHChangeNotify, SHGetKnownFolderPath, ShellLink,
};
use windows::core::{GUID, HSTRING, Interface};

/// Grava o .ico da cor atual (16 a 256 pixels) e apaga os de cores antigas. Devolve o caminho.
fn write_theme_ico(folder: &Path, accent: Color32) -> io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let path = folder.join(ico::name_for(accent.r(), accent.g(), accent.b()));
    if !path.exists() {
        let images: Vec<(i32, Vec<u8>)> =
            [16, 20, 24, 32, 40, 48, 64, 256].into_iter().filter_map(|size| Some((size as i32, app_icon::png(size, accent)?))).collect();
        let images: Vec<(i32, &[u8])> = images.iter().map(|(size, png)| (*size, png.as_slice())).collect();
        let bytes = ico::build(&images).map_err(|e| io::Error::other(e.0))?;
        let temp = path.with_extension("ico.tmp");
        std::fs::write(&temp, bytes)?;
        std::fs::rename(&temp, &path)?;
    }
    // Os das últimas cores ficam: um atalho que não deu para trocar ainda aponta para um deles.
    let mut others: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(folder)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| *p != path && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("screenflow-")) && p.extension().is_some_and(|e| e == "ico"))
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .collect();
    others.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
    for (_, other) in others.into_iter().skip(7) {
        let _ = std::fs::remove_file(other);
    }
    Ok(path)
}

/// Põe a cor do tema nos atalhos e no botão da janela, sem travar a tela.
pub fn update(window: Option<Handle>, data: &Path, accent: Color32) {
    let Ok(exe) = std::env::current_exe() else { return };
    let folder = data.join("icones");
    let spawned = std::thread::Builder::new().name("ScreenFlow atalhos".into()).spawn(move || {
        let ico = match write_theme_ico(&folder, accent) {
            Ok(ico) => ico,
            Err(error) => return log::warn(&format!("Não deu para gravar o ícone do tema: {error}")),
        };
        let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        if let Some(window) = window
            && let Err(error) = set_relaunch(window, &exe, &ico)
        {
            log::debug(&format!("Ícone de reabrir da janela: {error}"));
        }
        apply_to_shortcuts(&exe, &ico);
        if started {
            unsafe { CoUninitialize() };
        }
    });
    if let Err(error) = spawned {
        log::debug(&format!("Atalhos com o ícone do tema: {error}"));
    }
}

/// Diz à barra de tarefas que ícone usar para este botão (vale para quem fixa o ScreenFlow com ele aberto).
fn set_relaunch(window: Handle, exe: &Path, ico: &Path) -> windows::core::Result<()> {
    const APP_USER_MODEL: GUID = GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3);
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(window.hwnd())?;
        for (property, value) in
            [(5, APP_USER_MODEL_ID.to_owned()), (2, format!("\"{}\"", exe.display())), (3, format!("{},0", ico.display())), (4, "ScreenFlow".to_owned())]
        {
            store.SetValue(&PROPERTYKEY { fmtid: APP_USER_MODEL, pid: property }, &PROPVARIANT::from(value.as_str()))?;
        }
        store.Commit()
    }
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let text = PathBuf::from(HSTRING::from_wide(path.as_wide()).to_os_string());
        CoTaskMemFree(Some(path.0.cast_const().cast()));
        Some(text)
    }
}

/// Onde ficam os atalhos que a pessoa vê: os fixados, o Menu Iniciar e a área de trabalho.
fn shortcut_folders() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if let Some(app_data) = std::env::var_os("APPDATA") {
        let pinned = Path::new(&app_data).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned");
        folders.push(pinned.join("TaskBar"));
        folders.push(pinned.join("StartMenu"));
    }
    for programs in [FOLDERID_Programs, FOLDERID_CommonPrograms].iter().filter_map(known_folder) {
        let children = std::fs::read_dir(&programs).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_dir()).take(100).collect::<Vec<_>>()).unwrap_or_default();
        folders.push(programs);
        folders.extend(children);
    }
    folders.extend([FOLDERID_Desktop, FOLDERID_PublicDesktop].iter().filter_map(known_folder));
    folders
}

fn apply_to_shortcuts(exe: &Path, ico: &Path) {
    let mut changed = 0;
    for folder in shortcut_folders() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        let shortcuts = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"))).take(200);
        for shortcut in shortcuts {
            match apply_to_shortcut(&shortcut, exe, ico) {
                Ok(true) => changed += 1,
                Ok(false) => {}
                // Atalho de todos os usuários sem permissão de escrita, ou aberto por outro programa: segue com os demais.
                Err(error) => log::debug(&format!("Atalho {} sem o ícone do tema: {error}", shortcut.file_name().unwrap_or_default().to_string_lossy())),
            }
        }
    }
    if changed > 0 {
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
        log::info(&format!("{changed} atalho(s) do ScreenFlow com o ícone do tema ({}).", ico.file_name().unwrap_or_default().to_string_lossy()));
    }
}

fn same_path(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Troca o ícone do atalho se ele abre este programa. `true`: trocou.
fn apply_to_shortcut(shortcut: &Path, exe: &Path, ico: &Path) -> windows::core::Result<bool> {
    let name = HSTRING::from(shortcut.as_os_str());
    let read = |buffer: &[u16]| String::from_utf16_lossy(&buffer[..buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len())]);
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let file: IPersistFile = link.cast()?;
        file.Load(&name, STGM_READ)?;
        let mut buffer = [0u16; 1024];
        link.GetPath(&mut buffer, std::ptr::null_mut(), 0)?;
        if !same_path(&read(&buffer), &exe.to_string_lossy()) {
            return Ok(false);
        }
        let (mut buffer, mut index) = ([0u16; 1024], 0);
        link.GetIconLocation(&mut buffer, &mut index)?;
        if same_path(&read(&buffer), &ico.to_string_lossy()) {
            return Ok(false);
        }
        file.Load(&name, STGM_READWRITE)?;
        link.SetIconLocation(&HSTRING::from(ico.as_os_str()), 0)?;
        file.Save(&name, true)?;
        let path = wide(&shortcut.to_string_lossy());
        SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, Some(path.as_ptr().cast()), None);
    }
    Ok(true)
}
