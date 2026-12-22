//! Instala o Radmin VPN pelo ScreenFlow (`RadminInstaller.cs` da 1.8.5): acha o instalador na página oficial, baixa,
//! confere a assinatura digital da Famatech e roda como administrador (o Windows pede permissão). Também acha o Radmin
//! VPN já instalado. O app só chama a instalação depois que a pessoa clicou para instalar.

use crate::APP_NAME;
use crate::release::Version;
use crate::updater::agent;
use crate::vendor::{self, Step, Vendor, VendorError};
use screenflow_net::radmin::{self, HOME_PAGE, KNOWN_INSTALLER, KNOWN_VERSION, MAX_BYTES, MIN_BYTES};
use screenflow_room::log;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use ureq::Agent;

const RADMIN: Vendor = Vendor { product: "Radmin VPN", publisher: radmin::PUBLISHER, min: MIN_BYTES as u64, max: MAX_BYTES as u64 };

/// O link do instalador mais novo da página oficial e a versão (ou os da última conhecida, se a página não abrir).
fn find(agent: &Agent) -> (String, String) {
    match vendor::page(agent, HOME_PAGE).and_then(|html| radmin::find_installer(&html, HOME_PAGE)) {
        Some(link) => (link.absolute.clone(), radmin::version_of(&link)),
        None => {
            log::warn("A página do Radmin VPN não abriu ou não tem o link do instalador: usando a última versão conhecida.");
            (KNOWN_INSTALLER.into(), KNOWN_VERSION.into())
        }
    }
}

/// Baixa, confere e instala, contando em `step` o que está fazendo. Demora: chame fora da thread da tela.
pub fn install(current: Version, cancel: &AtomicBool, step: &mut dyn FnMut(Step)) -> Result<(), VendorError> {
    step(Step::text("Procurando a versão mais nova do Radmin VPN…"));
    let agent = agent(&format!("{APP_NAME}/{current}"));
    let (url, version) = find(&agent);
    let path = RADMIN.temporary("radmin", &format!("Radmin_VPN_{version}.exe"))?;
    let result = RADMIN.download(&agent, &url, &path, &version, cancel, step).and_then(|_| {
        let code = RADMIN.run(&path, None, radmin::SILENT_ARGUMENTS, cancel, step)?;
        radmin::explain_exit_code(code).map_or(Ok(()), |problem| Err(VendorError::Failed(problem)))
    });
    vendor::try_delete(&path);
    result
}

#[cfg(not(windows))]
pub fn installed() -> Option<PathBuf> {
    None
}

/// O programa do Radmin VPN (a janela onde se entra numa rede), se estiver instalado.
#[cfg(windows)]
pub fn installed() -> Option<PathBuf> {
    let known = ["ProgramFiles(x86)", "ProgramFiles", "ProgramW6432"].into_iter().filter_map(std::env::var_os);
    let known = known.map(|root| PathBuf::from(root).join("Radmin VPN").join("RvRvpnGui.exe")).find(|path| path.is_file());
    known.or_else(windows_registry::find)
}

/// Instalado em outra pasta: o que o instalador deixou na lista de programas do Windows.
#[cfg(windows)]
mod windows_registry {
    use std::path::PathBuf;
    use std::ptr::null_mut;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: a chave foi aberta aqui e fecha uma vez só.
            unsafe { RegCloseKey(self.0) };
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn value(key: &Key, folder: &str, name: &str) -> Option<String> {
        let (folder, name) = (wide(folder), wide(name));
        let mut buffer = [0u16; 1024];
        let mut size = size_of_val(&buffer) as u32;
        // SAFETY: os textos terminam em zero, e `size` é o tamanho do espaço em bytes.
        let code = unsafe { RegGetValueW(key.0, folder.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, null_mut(), buffer.as_mut_ptr().cast(), &mut size) };
        (code == 0).then(|| String::from_utf16_lossy(&buffer[..(size as usize / 2).saturating_sub(1)]))
    }

    /// "C:\…\RvRvpnGui.exe,0", com ou sem aspas: o caminho, se for um programa que existe.
    fn executable(text: &str) -> Option<PathBuf> {
        let text = text.rsplit_once(',').filter(|(_, index)| index.trim().parse::<i32>().is_ok()).map_or(text, |(path, _)| path);
        let path = PathBuf::from(text.trim().trim_matches('"'));
        (path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) && path.is_file()).then_some(path)
    }

    pub fn find() -> Option<PathBuf> {
        let list = wide("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall");
        [KEY_WOW64_64KEY, KEY_WOW64_32KEY].into_iter().find_map(|view| {
            let mut key: HKEY = null_mut();
            // SAFETY: `list` termina em zero e `key` recebe a chave aberta.
            if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, list.as_ptr(), 0, KEY_READ | view, &mut key) } != 0 {
                return None;
            }
            let key = Key(key);
            (0..).map_while(|index| {
                let mut name = [0u16; 256];
                let mut length = name.len() as u32;
                // SAFETY: `length` é o tamanho de `name`; os outros ponteiros são opcionais.
                let code = unsafe { RegEnumKeyExW(key.0, index, name.as_mut_ptr(), &mut length, null_mut(), null_mut(), null_mut(), null_mut()) };
                (code == 0).then(|| String::from_utf16_lossy(&name[..length as usize]))
            })
            .filter(|name| value(&key, name, "DisplayName").is_some_and(|shown| shown.to_ascii_lowercase().starts_with("radmin vpn")))
            .find_map(|name| {
                let icon = value(&key, &name, "DisplayIcon").and_then(|icon| executable(&icon));
                icon.or_else(|| executable(&format!("{}\\RvRvpnGui.exe", value(&key, &name, "InstallLocation")?.trim().trim_matches('"').trim_end_matches('\\'))))
            })
        })
    }
}
