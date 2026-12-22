//! O instalador do driver do controle virtual (ViGEmBus), na primeira vez que o host libera um controle
//! (`GamepadDriverInstaller` da 1.8.5). Só baixa do repositório oficial do autor, por HTTPS, confere o tamanho e o
//! SHA-256 fixos e a assinatura digital (o Windows precisa aceitar e quem assina precisa ser o autor) e roda como
//! administrador (o Windows pede permissão). O app só chama isto depois que o host aceitou o aviso.

use crate::APP_NAME;
use crate::release::Version;
use crate::updater::{GetError, TrustPolicy, agent, get_trusted};
use screenflow_room::log;
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use ureq::Agent;

pub const VERSION: &str = "1.22.0";
/// Quem assina o instalador oficial (o nome exato do certificado; "começa com" deixaria passar outro nome).
pub const PUBLISHER: &str = "Nefarius Software Solutions e.U.";
/// (Segurança) O SHA-256 do instalador oficial da versão [`VERSION`]: o arquivo baixado precisa ser exatamente este,
/// além de ter a assinatura do autor. Ao trocar de versão, troque também o hash e o tamanho.
pub const SHA256: &str = "89220a7865076b342892f98865f3499fb7c4cfd673159e89d352c360fd014c6a";
pub const EXPECTED_BYTES: u64 = 6_278_576;
pub const SILENT_ARGUMENTS: &str = "/quiet /norestart";
pub const MIN_BYTES: u64 = 500_000;
pub const MAX_BYTES: u64 = 30_000_000;

/// O instalador oficial.
pub fn installer_url() -> String {
    format!("https://github.com/nefarius/ViGEmBus/releases/download/v{VERSION}/ViGEmBus_{VERSION}_x64_x86_arm64.exe")
}

/// Só o arquivo oficial: HTTPS na porta padrão, sem usuário, github.com, repositório do autor, um .exe.
/// (Mais estrito que o `Uri` do .NET: recusa caminhos com `..`, `%` ou `\`, que o .NET normalizaria.)
pub fn is_allowed(url: &str) -> bool {
    let Some(rest) = url.get(..8).filter(|s| s.eq_ignore_ascii_case("https://")).map(|_| &url[8..]) else { return false };
    let path_start = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let authority = &rest[..path_start];
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    if !host.eq_ignore_ascii_case("github.com") {
        return false;
    }
    let path = &rest[path_start..];
    let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
    path.starts_with("/nefarius/ViGEmBus/releases/download/")
        && path.len() > 4
        && path[path.len() - 4..].eq_ignore_ascii_case(".exe")
        && !path.contains("..")
        && !path.contains(['%', '\\'])
        && !path.chars().any(|c| c.is_control() || c == ' ')
}

/// O conteúdo é exatamente o do instalador oficial (tamanho e SHA-256 fixos).
pub fn matches_pinned(mut content: impl Read) -> io::Result<bool> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 128 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = match content.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        total += n as u64;
        if total > EXPECTED_BYTES {
            return Ok(false);
        }
        hash.update(&buffer[..n]);
    }
    let actual = hash.finalize();
    // Comparação sem atalho (como o `FixedTimeEquals` do C#); o hash fixo é público, mas não custa.
    let expected: Vec<u8> = (0..32).map(|i| u8::from_str_radix(&SHA256[i * 2..i * 2 + 2], 16).unwrap_or(0)).collect();
    let diff = actual.iter().zip(&expected).fold(0u8, |acc, (a, b)| acc | (a ^ b));
    Ok(total == EXPECTED_BYTES && diff == 0)
}

#[derive(Debug, PartialEq, Eq)]
pub enum DriverError {
    /// Quem usa o app cancelou ou recusou a permissão do Windows.
    Cancelled(String),
    /// A explicação para mostrar na tela.
    Failed(String),
}

impl fmt::Display for DriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DriverError::Cancelled(m) | DriverError::Failed(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for DriverError {}

fn failed(message: impl Into<String>) -> DriverError {
    DriverError::Failed(message.into())
}

fn try_delete(path: &Path) {
    if path.exists()
        && let Err(e) = fs::remove_file(path)
    {
        log::debug(&format!("Não apagou {}: {e}", path.display()));
    }
}

const TOO_LARGE: &str = "O arquivo do driver veio grande demais.";

pub struct DriverDownloader {
    agent: Agent,
    url: String,
    trusted: TrustPolicy,
    folder: PathBuf,
    /// O de verdade: o endereço também precisa ser o oficial ([`is_allowed`]).
    official: bool,
}

impl DriverDownloader {
    /// O de verdade: o instalador oficial, na pasta temporária "ScreenFlow-gamepad".
    pub fn new(current: Version) -> Self {
        let folder = std::env::temp_dir().join(format!("{APP_NAME}-gamepad"));
        DriverDownloader { official: true, ..Self::with(current, installer_url(), crate::integrity::is_trusted_url, folder) }
    }

    /// Com outro endereço, outra regra para os endereços e outra pasta (para os testes): o endereço inicial e cada
    /// redirecionamento precisam passar em `trusted`.
    pub fn with(current: Version, url: String, trusted: TrustPolicy, folder: PathBuf) -> Self {
        DriverDownloader { agent: agent(&format!("{APP_NAME}/{current}")), url, trusted, folder, official: false }
    }

    /// Baixa o instalador. Cancelando ou falhando, o arquivo é apagado.
    pub fn download(&self, progress: &mut dyn FnMut(f64), cancel: &AtomicBool) -> Result<PathBuf, DriverError> {
        if self.official && !is_allowed(&self.url) {
            return Err(failed("O link do driver não é o oficial."));
        }
        fs::create_dir_all(&self.folder).map_err(|e| failed(format!("O download do driver falhou ({e}). Tente de novo.")))?;
        let name = self.url.rsplit('/').next().unwrap_or("ViGEmBus.exe");
        let name = if name.is_empty() || name.contains(['?', '#', ':']) { "ViGEmBus.exe" } else { name };
        let path = self.folder.join(name);
        match self.download_to(&path, progress, cancel) {
            Ok(()) => Ok(path),
            Err(e) => {
                try_delete(&path);
                Err(e)
            }
        }
    }

    fn download_to(&self, path: &Path, progress: &mut dyn FnMut(f64), cancel: &AtomicBool) -> Result<(), DriverError> {
        let dropped = || failed("A conexão caiu no meio do download do driver. Confira a internet e tente de novo.");
        let io_failed = |e: io::Error| failed(format!("O download do driver falhou ({e}). Tente de novo."));
        // Os downloads do GitHub passam por um redirecionamento: cada destino também precisa ser HTTPS do GitHub.
        let mut response = get_trusted(&self.agent, &self.url, self.trusted).map_err(|e| match e {
            GetError::Untrusted => failed("O download do driver foi desviado para um endereço sem HTTPS."),
            GetError::Network(_) => dropped(),
        })?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(failed(format!("O GitHub respondeu com o código {status} ao baixar o driver.")));
        }
        let total = response.body().content_length().unwrap_or(0);
        if total > MAX_BYTES {
            return Err(failed(TOO_LARGE));
        }
        let mut source = response.body_mut().with_config().limit(MAX_BYTES + 1).reader();
        let mut target = File::create(path).map_err(io_failed)?;
        let mut buffer = vec![0u8; 128 * 1024];
        let mut read: u64 = 0;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(DriverError::Cancelled("O download do driver foi cancelado.".into()));
            }
            let n = match source.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) if read + 1 > MAX_BYTES => return Err(failed(TOO_LARGE)),
                Err(_) => return Err(dropped()),
            };
            read += n as u64;
            if read > MAX_BYTES {
                return Err(failed(TOO_LARGE));
            }
            target.write_all(&buffer[..n]).map_err(io_failed)?;
            if total > 0 {
                progress((read as f64 / total as f64).min(1.0));
            }
        }
        target.flush().map_err(io_failed)?;
        if read < MIN_BYTES || (total > 0 && read != total) {
            return Err(failed("O download do driver veio incompleto. Tente de novo."));
        }
        Ok(())
    }
}

/// O serviço do driver existe no Windows.
#[cfg(windows)]
pub fn is_installed() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW};
    let name: Vec<u16> = "SYSTEM\\CurrentControlSet\\Services\\ViGEmBus".encode_utf16().chain(Some(0)).collect();
    let mut key: HKEY = std::ptr::null_mut();
    let ok = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, name.as_ptr(), 0, KEY_READ, &mut key) } == 0;
    if ok {
        unsafe { RegCloseKey(key) };
    }
    ok
}

/// Confere e roda como administrador; devolve o código de saída do instalador. `Cancelled` se a pessoa recusar a
/// permissão do Windows ou cancelar a espera. (Segurança) O arquivo fica aberto sem deixar ninguém escrever nem apagar
/// desde a conferência (tamanho e hash fixos e assinatura do autor) até o instalador terminar: outro programa não
/// consegue trocá-lo no meio do caminho e ganhar a permissão de administrador no lugar dele. O arquivo é apagado no fim.
#[cfg(windows)]
pub fn install(path: &Path, cancel: &AtomicBool) -> Result<u32, DriverError> {
    use crate::authenticode::{Kind, verify};
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    let refuse = |message: String| {
        try_delete(path);
        Err(failed(message))
    };
    let guard = match fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path) {
        Ok(file) => file,
        Err(e) => return refuse(format!("Não deu para abrir o instalador do driver ({e}).")),
    };
    if !matches_pinned(&guard).unwrap_or(false) {
        drop(guard);
        return refuse("O instalador do driver não é o arquivo oficial esperado. Ele foi apagado por segurança.".into());
    }
    let status = verify(path);
    if status.kind != Kind::Valid {
        drop(guard);
        return refuse("A assinatura digital do instalador do driver não confere. Ele foi apagado por segurança.".into());
    }
    let signer = status.signer.unwrap_or_default();
    if signer != PUBLISHER {
        drop(guard);
        return refuse(format!("O instalador do driver foi assinado por \"{signer}\", não pelo autor. Ele foi apagado por segurança."));
    }
    let result = crate::shell::run_as_admin_and_wait(path, SILENT_ARGUMENTS, cancel);
    drop(guard);
    try_delete(path);
    match result {
        Ok(code) => {
            log::info(&format!("Instalador do driver de controle virtual terminou com o código {code}."));
            Ok(code)
        }
        Err(crate::shell::RunError::Refused) => Err(DriverError::Cancelled("A permissão de administrador foi recusada.".into())),
        Err(crate::shell::RunError::Cancelled) => Err(DriverError::Cancelled("A instalação do driver foi cancelada.".into())),
        Err(crate::shell::RunError::Windows(code)) => {
            Err(failed(format!("O instalador do driver não abriu ({}).", io::Error::from_raw_os_error(code as i32))))
        }
    }
}
