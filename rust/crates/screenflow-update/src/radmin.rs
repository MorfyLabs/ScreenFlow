//! Instala o Radmin VPN pelo ScreenFlow (`RadminInstaller.cs` da 1.8.5): acha o instalador na página oficial, baixa,
//! confere a assinatura digital da Famatech e roda como administrador (o Windows pede permissão). Também acha o Radmin
//! VPN já instalado. O app só chama a instalação depois que a pessoa clicou para instalar.

use crate::APP_NAME;
use crate::release::Version;
use crate::updater::{GetError, agent, get_trusted};
use screenflow_net::radmin::{self, HOME_PAGE, KNOWN_INSTALLER, KNOWN_VERSION, MAX_BYTES, MIN_BYTES};
use screenflow_room::log;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use ureq::Agent;

/// O que deu errado: a explicação para mostrar, ou a pessoa recusou a permissão do Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RadminError {
    Cancelled,
    Failed(String),
}

fn failed(message: impl Into<String>) -> RadminError {
    RadminError::Failed(message.into())
}

const OFFLINE: &str = "Não deu para baixar o Radmin VPN. Confira a internet e tente de novo, ou baixe pelo site.";
const TOO_LARGE: &str = "O arquivo do Radmin VPN veio grande demais.";

fn https_only(url: Option<&str>) -> bool {
    url.is_some_and(|url| url.starts_with("https://"))
}

fn try_delete(path: &Path) {
    let _ = fs::remove_file(path);
}

/// O link do instalador mais novo da página oficial e a versão (ou os da última conhecida, se a página não abrir).
fn find(agent: &Agent) -> (String, String) {
    let page = get_trusted(agent, HOME_PAGE, https_only).ok().filter(|r| r.status().is_success());
    let html = page.and_then(|mut r| r.body_mut().with_config().limit(8 * 1024 * 1024).read_to_string().ok());
    match html.and_then(|html| radmin::find_installer(&html, HOME_PAGE)) {
        Some(link) => (link.absolute.clone(), radmin::version_of(&link)),
        None => {
            log::warn("A página do Radmin VPN não abriu ou não tem o link do instalador: usando a última versão conhecida.");
            (KNOWN_INSTALLER.into(), KNOWN_VERSION.into())
        }
    }
}

fn download(agent: &Agent, url: &str, path: &Path, progress: &mut dyn FnMut(f64)) -> Result<(), RadminError> {
    let mut response = get_trusted(agent, url, https_only).map_err(|error| match error {
        GetError::Untrusted => failed("O download do Radmin VPN foi desviado para um endereço sem HTTPS."),
        GetError::Network(_) => failed(OFFLINE),
    })?;
    if !response.status().is_success() {
        return Err(failed(OFFLINE));
    }
    let total = response.body().content_length().unwrap_or(0);
    let max = MAX_BYTES as u64;
    if total > max {
        return Err(failed(TOO_LARGE));
    }
    let mut source = response.body_mut().with_config().limit(max + 1).reader();
    let mut target = File::create(path).map_err(|_| failed(OFFLINE))?;
    let (mut buffer, mut read) = (vec![0u8; 128 * 1024], 0u64);
    loop {
        let n = source.read(&mut buffer).map_err(|_| failed(OFFLINE))?;
        if n == 0 {
            break;
        }
        read += n as u64;
        if read > max {
            return Err(failed(TOO_LARGE));
        }
        target.write_all(&buffer[..n]).map_err(|error| failed(format!("O download do Radmin VPN falhou ({error}). Tente de novo.")))?;
        if total > 0 {
            progress((read as f64 / total as f64).min(1.0));
        }
    }
    if read < MIN_BYTES as u64 || (total > 0 && read != total) {
        return Err(failed("O download do Radmin VPN veio incompleto. Tente de novo."));
    }
    Ok(())
}

/// Baixa, confere e instala, contando em `status` o que está fazendo. Demora: chame fora da thread da tela.
pub fn install(current: Version, status: &mut dyn FnMut(String)) -> Result<(), RadminError> {
    status("Procurando a versão mais nova do Radmin VPN…".into());
    let agent = agent(&format!("{APP_NAME}/{current}"));
    let (url, version) = find(&agent);
    let folder = std::env::temp_dir().join(format!("{APP_NAME}-radmin"));
    fs::create_dir_all(&folder).map_err(|error| failed(format!("O download do Radmin VPN falhou ({error}). Tente de novo.")))?;
    let path = folder.join(format!("Radmin_VPN_{version}.exe"));
    let mut last = -1;
    let result = download(&agent, &url, &path, &mut |part| {
        let percent = (part * 100.0) as i32;
        if std::mem::replace(&mut last, percent) != percent {
            status(format!("Baixando o Radmin VPN {version}… {percent}%"));
        }
    })
    .and_then(|()| run(&path, status));
    try_delete(&path);
    result
}

/// Confere a assinatura e roda. O arquivo fica aberto sem deixar ninguém trocá-lo da conferência até o fim.
#[cfg(windows)]
fn run(path: &Path, status: &mut dyn FnMut(String)) -> Result<(), RadminError> {
    use crate::authenticode::{Kind, verify};
    use crate::shell::{RunError, run_as_admin_and_wait};
    use std::os::windows::fs::OpenOptionsExt;
    status("Conferindo a assinatura digital da Famatech…".into());
    let guard = fs::OpenOptions::new().read(true).share_mode(1).open(path).map_err(|_| failed("O instalador do Radmin VPN não abriu."))?;
    let signature = verify(path);
    if signature.kind != Kind::Valid {
        log::warn(&format!("Assinatura do instalador do Radmin VPN não conferiu (0x{:08X}).", signature.code));
        return Err(failed(if signature.kind == Kind::Unsigned {
            "O instalador baixado não tem assinatura digital. Ele foi apagado por segurança."
        } else {
            "A assinatura digital do instalador baixado não confere. Ele foi apagado por segurança."
        }));
    }
    let signer = signature.signer.unwrap_or_default();
    if !signer.to_ascii_lowercase().starts_with(&radmin::PUBLISHER.to_ascii_lowercase()) {
        return Err(failed(format!("O instalador baixado foi assinado por \"{signer}\", não pela Famatech. Ele foi apagado por segurança.")));
    }
    status("Instalando o Radmin VPN… Aceite o pedido de permissão do Windows.".into());
    let code = run_as_admin_and_wait(path, radmin::SILENT_ARGUMENTS, &std::sync::atomic::AtomicBool::new(false));
    drop(guard);
    match code {
        Ok(code) => {
            log::info(&format!("Instalador do Radmin VPN terminou com o código {code}."));
            radmin::explain_exit_code(code as i32).map_or(Ok(()), |problem| Err(failed(problem)))
        }
        Err(RunError::Refused | RunError::Cancelled) => Err(RadminError::Cancelled),
        Err(RunError::Windows(_)) => Err(failed("O instalador do Radmin VPN não abriu.")),
    }
}

#[cfg(not(windows))]
fn run(_: &Path, _: &mut dyn FnMut(String)) -> Result<(), RadminError> {
    Err(failed("O Radmin VPN só instala no Windows."))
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
