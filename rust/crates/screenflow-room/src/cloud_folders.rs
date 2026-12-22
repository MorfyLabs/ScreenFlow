//! Acha a pasta do Google Drive para computador neste PC (a unidade "Google Drive" ou a pasta espelhada), como o
//! `CloudFolders.FindGoogleDrive` da versão em C# (o padrão do chat guardado, ver `archive`).

use std::path::{Path, PathBuf};

/// Nomes da pasta "Meu Drive" nos idiomas mais comuns.
pub const MY_DRIVE_NAMES: [&str; 6] = ["Meu Drive", "My Drive", "Mi unidad", "Mon Drive", "Il mio Drive", "Meine Ablage"];

const NOT_MY_DRIVE: [&str; 7] =
    [".shortcut-targets-by-id", "Drives compartilhados", "Shared drives", "Computadores", "Computers", "$RECYCLE.BIN", "System Volume Information"];

/// Uma unidade do PC: a raiz (`G:\`) e o nome do volume.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveInfo {
    pub root: PathBuf,
    pub label: Option<String>,
}

/// A pasta "Meu Drive": primeiro numa unidade cujo nome tem "Google Drive" (o modo padrão, G:), depois no modo espelhado
/// (a pasta dentro do usuário). `None` quando o Google Drive para computador não está neste PC.
pub fn find_google_drive(drives: &[DriveInfo], user_profile: Option<&Path>) -> Option<PathBuf> {
    for drive in drives {
        let Some(label) = &drive.label else { continue };
        if !label.to_ascii_lowercase().contains("google drive") {
            continue;
        }
        for name in MY_DRIVE_NAMES {
            let path = drive.root.join(name);
            if path.is_dir() {
                return Some(path);
            }
        }
        // Uma unidade sem nenhuma das pastas conhecidas (outro idioma): a primeira pasta que não é das especiais. Erro ao
        // listar só passa para a próxima unidade.
        let Ok(entries) = std::fs::read_dir(&drive.root) else { continue };
        for entry in entries {
            let Ok(entry) = entry else { break };
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if path.is_dir() && !NOT_MY_DRIVE.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                return Some(path);
            }
        }
    }
    let profile = user_profile.filter(|p| !p.as_os_str().is_empty())?;
    MY_DRIVE_NAMES.iter().chain(["Google Drive"].iter()).map(|name| profile.join(name)).find(|p| p.is_dir())
}

/// As unidades deste PC (menos CD/DVD e as que não estão prontas), como o `DriveInfo.GetDrives` do .NET.
#[cfg(windows)]
pub fn system_drives() -> Vec<DriveInfo> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
    const DRIVE_NO_ROOT_DIR: u32 = 1;
    const DRIVE_CDROM: u32 = 5;
    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let root = format!("{}:\\", (b'A' + i as u8) as char);
        let wide: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();
        let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
        if kind == DRIVE_CDROM || kind == DRIVE_NO_ROOT_DIR {
            continue;
        }
        let mut label = [0u16; 261];
        // Falha aqui é unidade que não está pronta (leitor sem disco, rede caída): fica de fora, como no .NET.
        let ok = unsafe {
            GetVolumeInformationW(
                wide.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            )
        };
        if ok == 0 {
            continue;
        }
        let end = label.iter().position(|&c| c == 0).unwrap_or(label.len());
        drives.push(DriveInfo { root: PathBuf::from(root), label: Some(String::from_utf16_lossy(&label[..end])) });
    }
    drives
}

/// Fora do Windows não há unidades com nome (o ScreenFlow só roda no Windows; isto serve aos testes).
#[cfg(not(windows))]
pub fn system_drives() -> Vec<DriveInfo> {
    Vec::new()
}

/// A pasta do Google Drive deste PC (as unidades e a pasta do usuário).
pub fn find_google_drive_here() -> Option<PathBuf> {
    let profile = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    find_google_drive(&system_drives(), profile.as_deref())
}
