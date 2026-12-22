//! Os seletores de arquivo e de pasta do Windows. Cada um roda na própria thread, com a janela do app por trás dele.

use super::window::Handle;
use crate::desk::{FileDialog, Filter, Picked};
use screenflow_room::log;
use std::path::PathBuf;
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog,
    IFileDialog, IFileOpenDialog, IFileSaveDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{HSTRING, Interface, PCWSTR};

/// Abre o seletor e entrega o que a pessoa escolheu (nada se ela cancelou).
pub fn pick(owner: Option<Handle>, dialog: FileDialog, picked: Picked) {
    let spawned = std::thread::Builder::new().name("ScreenFlow seletor de arquivos".into()).spawn(move || {
        let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let files = show(owner, &dialog).unwrap_or_else(|error| {
            if error.code() != ERROR_CANCELLED.to_hresult() {
                log::warn(&format!("O seletor de arquivos do Windows não abriu: {error}"));
            }
            Vec::new()
        });
        if started {
            unsafe { CoUninitialize() };
        }
        picked(files);
    });
    if let Err(error) = spawned {
        log::warn(&format!("O seletor de arquivos do Windows não abriu: {error}"));
    }
}

fn show(owner: Option<Handle>, dialog: &FileDialog) -> windows::core::Result<Vec<PathBuf>> {
    let owner = owner.map(Handle::hwnd);
    unsafe {
        match dialog {
            FileDialog::Open { title, filters, many } => {
                let window: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                prepare(&window.cast()?, title, filters)?;
                let mut options = window.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST;
                if *many {
                    options |= FOS_ALLOWMULTISELECT;
                }
                window.SetOptions(options)?;
                window.Show(owner)?;
                let items = window.GetResults()?;
                (0..items.GetCount()?).map(|i| path_of(&items.GetItemAt(i)?)).collect()
            }
            FileDialog::Save { title, name, filters, start } => {
                let window: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
                prepare(&window.cast()?, title, filters)?;
                if let Some(start) = start
                    && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start.as_os_str()), None)
                {
                    let _ = window.SetFolder(&item);
                }
                window.SetFileName(&HSTRING::from(name.as_str()))?;
                if let Some((_, extension)) = name.rsplit_once('.') {
                    window.SetDefaultExtension(&HSTRING::from(extension))?;
                }
                window.SetOptions(window.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT)?;
                window.Show(owner)?;
                Ok(vec![path_of(&window.GetResult()?)?])
            }
            FileDialog::Folder { title, start } => {
                let window: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                window.SetTitle(&HSTRING::from(title.as_str()))?;
                window.SetOptions(window.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_PICKFOLDERS | FOS_PATHMUSTEXIST)?;
                if let Some(start) = start.as_ref().filter(|s| s.is_dir())
                    && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start.as_os_str()), None)
                {
                    let _ = window.SetFolder(&item);
                }
                window.Show(owner)?;
                Ok(vec![path_of(&window.GetResult()?)?])
            }
        }
    }
}

unsafe fn prepare(window: &IFileDialog, title: &str, filters: &[Filter]) -> windows::core::Result<()> {
    let texts: Vec<(HSTRING, HSTRING)> = filters.iter().map(|f| (HSTRING::from(f.name.as_str()), HSTRING::from(f.patterns.as_str()))).collect();
    let specs: Vec<COMDLG_FILTERSPEC> = texts.iter().map(|(n, p)| COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(p.as_ptr()) }).collect();
    unsafe {
        window.SetTitle(&HSTRING::from(title))?;
        if !specs.is_empty() {
            window.SetFileTypes(&specs)?;
        }
    }
    Ok(())
}

unsafe fn path_of(item: &IShellItem) -> windows::core::Result<PathBuf> {
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(HSTRING::from_wide(name.as_wide()).to_os_string());
        CoTaskMemFree(Some(name.0.cast_const().cast()));
        Ok(path)
    }
}
