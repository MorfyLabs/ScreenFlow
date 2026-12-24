//! A atualização pelo próprio app (`Updater` da versão em C#): consulta o último release no GitHub, baixa o instalador,
//! confere o SHA-256 publicado junto e roda o instalador em modo silencioso, que fecha e reabre o ScreenFlow.

use crate::integrity::{self, too_large};
use crate::release::{self, ReleaseInfo, Version};
use crate::{APP_NAME, LATEST_RELEASE_URL};
use screenflow_room::log;
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use ureq::Agent;
use ureq::http::Response;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

/// Quantos redirecionamentos o download segue (o GitHub usa um: github.com → servidor de arquivos).
const MAX_REDIRECTS: usize = 10;

/// O tamanho do pedaço lido de cada vez.
const BUFFER: usize = 128 * 1024;

/// O máximo lido do arquivo .sha256 (o C# corta em 4096 caracteres).
const MAX_CHECKSUM_CHARS: usize = 4096;

/// Por que a verificação ou a atualização não foi adiante.
#[derive(Debug)]
pub enum UpdateError {
    /// Quem usa o app cancelou: o arquivo baixado até aqui foi apagado e nada foi instalado.
    Cancelled,
    /// A explicação para mostrar na tela.
    Failed(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpdateError::Cancelled => f.write_str("Atualização cancelada. Nada foi instalado."),
            UpdateError::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for UpdateError {}

fn failed(message: impl Into<String>) -> UpdateError {
    UpdateError::Failed(message.into())
}

/// Quais endereços servem para baixar (nos testes, um servidor local).
pub type TrustPolicy = fn(Option<&str>) -> bool;

pub struct Updater {
    agent: Agent,
    current: Version,
    latest_url: String,
    trusted: TrustPolicy,
    folder: PathBuf,
}

impl Updater {
    /// O atualizador de verdade: pergunta ao GitHub e só baixa de servidores do GitHub, por HTTPS, conferindo o
    /// certificado pelo Windows.
    pub fn new(current: Version) -> Self {
        // Com o SChannel, "PlatformVerifier" quer dizer: os certificados confiáveis do Windows.
        Self::with(current, LATEST_RELEASE_URL.into(), integrity::is_trusted_url, std::env::temp_dir().join(format!("{APP_NAME}-update")))
    }

    /// Com outro endereço do último release, outra regra de confiança e outra pasta (para os testes).
    pub fn with(current: Version, latest_url: String, trusted: TrustPolicy, folder: PathBuf) -> Self {
        let agent = agent(&format!("{APP_NAME}/{current}"));
        Self { agent, current, latest_url, trusted, folder }
    }

    /// O release, se houver versão mais nova com instalador; senão `None` (também quando ainda não há release).
    pub fn check(&self) -> Result<Option<ReleaseInfo>, UpdateError> {
        // O repositório pode ter mudado de nome: a API responde com um redirecionamento para o endereço novo, que só é
        // seguido se continuar sendo do GitHub.
        let mut response = self.get(&self.latest_url).map_err(|e| match e {
            GetError::Untrusted => failed("A resposta sobre o último release levou para fora do GitHub. Verificação cancelada."),
            GetError::Network(e) => failed(format!("Não deu para falar com o GitHub ({e}).")),
        })?;
        let status = response.status().as_u16();
        if status == 404 {
            return Ok(None); // ainda não há release publicado
        }
        if !(200..300).contains(&status) {
            return Err(failed(format!("O GitHub respondeu com o código {status}.")));
        }
        let body = response
            .body_mut()
            .with_config()
            .limit(16 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| failed(format!("A resposta do GitHub não chegou inteira ({e}).")))?;
        let release = release::parse(&body).map_err(|e| failed(e.to_string()))?;
        let Some(release) = release.filter(|r| r.installer_url.is_some()) else {
            return Ok(None);
        };
        log::info(&format!("Último release: {} (atual {})", release.tag, self.current));
        Ok(release::is_newer(&release, self.current).then_some(release))
    }

    /// (2.1.1) O release da própria versão em uso, para reinstalar. `None`: não há um com instalador.
    pub fn installed_release(&self) -> Result<Option<ReleaseInfo>, UpdateError> {
        let url = self.latest_url.replace("latest", &format!("tags/v{}", self.current.display()));
        let mut response = self.get(&url).map_err(|e| match e {
            GetError::Untrusted => failed(REDIRECTED),
            GetError::Network(e) => failed(format!("Não deu para falar com o GitHub ({e}).")),
        })?;
        let status = response.status().as_u16();
        if status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(failed(format!("O GitHub respondeu com o código {status}.")));
        }
        let body = response
            .body_mut()
            .with_config()
            .limit(16 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| failed(format!("A resposta do GitHub não chegou inteira ({e}).")))?;
        let release = release::parse(&body).map_err(|e| failed(e.to_string()))?;
        Ok(release.filter(|r| r.installer_url.is_some()))
    }

    /// Um GET que segue os redirecionamentos conferindo cada endereço: todos têm que ser HTTPS de um servidor do GitHub.
    /// (O C# confere só o endereço final; conferir cada passo é mais estrito e dá no mesmo para o GitHub.)
    fn get(&self, url: &str) -> Result<Response<ureq::Body>, GetError> {
        get_trusted(&self.agent, url, self.trusted)
    }

    fn get_checksum(&self, url: &str) -> Result<String, UpdateError> {
        let network = |_| failed("Não deu para baixar o SHA-256 do release. Confira a internet e tente de novo.");
        let mut response = self.get(url).map_err(|e| match e {
            GetError::Untrusted => failed(REDIRECTED),
            GetError::Network(e) => network(e),
        })?;
        let status = response.status().as_u16();
        if status == 404 {
            return Err(failed("O arquivo .sha256 do release não foi encontrado. Atualização cancelada."));
        }
        if !(200..300).contains(&status) {
            return Err(failed("Não deu para baixar o SHA-256 do release. Confira a internet e tente de novo."));
        }
        let mut bytes = Vec::new();
        response.body_mut().as_reader().take(64 * 1024).read_to_end(&mut bytes).map_err(|_| failed("Não deu para baixar o SHA-256 do release. Confira a internet e tente de novo."))?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
        Ok(cut_utf16(text, MAX_CHECKSUM_CHARS).to_string())
    }

    /// Baixa o instalador e confere antes de devolver: só HTTPS do GitHub (também nos redirecionamentos), SHA-256
    /// obrigatório e igual ao publicado, tamanho igual ao anunciado e, se o instalador for assinado, assinatura
    /// Authenticode válida. O arquivo é baixado com outro nome e só ganha o nome final depois de conferido; cancelando
    /// ou falhando, nada fica para trás.
    pub fn download(&self, release: &ReleaseInfo, progress: &mut dyn FnMut(f64), cancel: &AtomicBool) -> Result<PathBuf, UpdateError> {
        if let Some(problem) = integrity::problem_with(release, self.trusted) {
            return Err(failed(problem));
        }
        // O SHA-256 vem primeiro: sem ele, nem baixa o instalador.
        let checksum = self.get_checksum(release.sha256_url.as_deref().unwrap_or_default())?;
        let expected = integrity::parse_checksum(Some(&checksum))
            .ok_or_else(|| failed("O arquivo .sha256 do release está num formato que o ScreenFlow não entende. Atualização cancelada."))?;

        fs::create_dir_all(&self.folder).map_err(|e| failed(format!("O download do instalador falhou ({e}). Tente de novo.")))?;
        let path = self.folder.join(installer_file_name(release.installer_name.as_deref()));
        let partial = PathBuf::from(format!("{}.partial", path.display()));
        try_delete(&partial);
        match self.download_to(release, &partial, &expected, progress, cancel) {
            Ok(()) => {
                try_delete(&path);
                if let Err(e) = fs::rename(&partial, &path) {
                    try_delete(&partial);
                    return Err(failed(format!("O download do instalador falhou ({e}). Tente de novo.")));
                }
                Ok(path)
            }
            Err(e) => {
                try_delete(&partial);
                Err(e)
            }
        }
    }

    fn download_to(&self, release: &ReleaseInfo, partial: &Path, expected: &str, progress: &mut dyn FnMut(f64), cancel: &AtomicBool) -> Result<(), UpdateError> {
        let dropped = || failed("A conexão caiu no meio do download. Confira a internet e tente de novo.");
        let io_failed = |e: io::Error| failed(format!("O download do instalador falhou ({e}). Tente de novo."));
        let mut response = self.get(release.installer_url.as_deref().unwrap_or_default()).map_err(|e| match e {
            GetError::Untrusted => failed(REDIRECTED),
            GetError::Network(_) => dropped(),
        })?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(failed(format!("O GitHub respondeu com o código {status} ao baixar o instalador.")));
        }
        let total = response.body().content_length().map(|v| v as i64).unwrap_or(release.installer_size);
        let mut source = response.body_mut().as_reader();
        let mut target = File::create(partial).map_err(io_failed)?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0u8; BUFFER];
        let mut read: i64 = 0;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(UpdateError::Cancelled);
            }
            let n = match source.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(dropped()),
            };
            read += n as i64;
            if too_large(release.installer_size, read) {
                return Err(failed("O download do instalador passou do tamanho anunciado. Atualização cancelada."));
            }
            target.write_all(&buffer[..n]).map_err(io_failed)?;
            hash.update(&buffer[..n]);
            if total > 0 {
                progress((read as f64 / total as f64).min(1.0));
            }
        }
        target.flush().map_err(io_failed)?;
        drop(target);
        if cancel.load(Ordering::SeqCst) {
            return Err(UpdateError::Cancelled);
        }
        if !integrity::size_matches(release.installer_size, read) {
            return Err(failed("O download do instalador veio incompleto (a conexão pode ter caído). Tente de novo."));
        }
        let actual: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if actual != expected {
            return Err(failed("O instalador baixado não confere com o SHA-256 publicado. Atualização cancelada."));
        }
        verify_authenticode(partial)
    }
}

const REDIRECTED: &str = "O download foi redirecionado para fora do GitHub. Atualização cancelada.";

pub(crate) enum GetError {
    Untrusted,
    Network(ureq::Error),
}

/// O cliente HTTPS dos downloads: o HTTPS do Windows, 10 minutos no máximo, sem seguir redirecionamentos sozinho
/// (cada um é conferido por [`get_trusted`]).
pub(crate) fn agent(user_agent: &str) -> Agent {
    agent_with(user_agent, Duration::from_secs(10 * 60))
}

pub(crate) fn agent_with(user_agent: &str, timeout: Duration) -> Agent {
    #[cfg(windows)]
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    // Fora do Windows (só nos testes) o rustls com o ring, que não precisa de compilador C no Windows. O aviso de
    // "sem algoritmos pós-quânticos" não importa para os testes.
    #[cfg(not(windows))]
    #[allow(deprecated)]
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(std::sync::Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(timeout))
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent(user_agent)
        .accept("application/vnd.github+json")
        .build()
        .into()
}

/// Um GET que segue os redirecionamentos conferindo cada endereço com `trusted`.
pub(crate) fn get_trusted(agent: &Agent, url: &str, trusted: TrustPolicy) -> Result<Response<ureq::Body>, GetError> {
    let mut url = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        if !trusted(Some(&url)) {
            return Err(GetError::Untrusted);
        }
        let response = agent.get(&url).call().map_err(GetError::Network)?;
        let status = response.status().as_u16();
        if !matches!(status, 301 | 302 | 303 | 307 | 308) {
            return Ok(response);
        }
        let location = response.headers().get("location").and_then(|v| v.to_str().ok()).ok_or(GetError::Untrusted)?;
        url = resolve(&url, location).ok_or(GetError::Untrusted)?;
    }
    Err(GetError::Untrusted)
}

/// O endereço de um redirecionamento: absoluto, ou relativo à raiz do servidor ("/caminho").
fn resolve(base: &str, location: &str) -> Option<String> {
    if location.contains("://") {
        return Some(location.to_string());
    }
    if location.starts_with('/') && !location.starts_with("//") {
        let scheme_end = base.find("://")? + 3;
        let host_end = base[scheme_end..].find(['/', '?', '#']).map(|i| scheme_end + i).unwrap_or(base.len());
        return Some(format!("{}{location}", &base[..host_end]));
    }
    None
}

/// Os primeiros `max` caracteres UTF-16 (como `texto[..4096]` no C#), sem partir um emoji.
fn cut_utf16(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (index, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            return &text[..index];
        }
    }
    text
}

/// O nome do arquivo baixado: o do release (só o nome, sem pastas) se terminar em .exe; senão "ScreenFlow-Setup.exe".
pub fn installer_file_name(name: Option<&str>) -> String {
    let name = name.unwrap_or("ScreenFlow-Setup.exe");
    let name = name.rsplit(['\\', '/', ':']).next().unwrap_or_default();
    if name.len() > 4 && name.to_ascii_lowercase().ends_with(".exe") && !name.contains(['<', '>', '"', '|', '?', '*', '\0']) {
        name.to_string()
    } else {
        "ScreenFlow-Setup.exe".to_string()
    }
}

fn try_delete(path: &Path) {
    if path.exists()
        && let Err(e) = fs::remove_file(path)
    {
        log::debug(&format!("Não apagou {}: {e}", path.display()));
    }
}

/// Assinatura Authenticode: um instalador assinado precisa ter a assinatura válida para o Windows (adulterado ou com o
/// certificado revogado, é recusado). Os instaladores ainda saem sem assinatura; nesse caso vale o SHA-256 conferido.
/// Fora do Windows (testes), não confere.
fn verify_authenticode(path: &Path) -> Result<(), UpdateError> {
    #[cfg(windows)]
    {
        use crate::authenticode::{Kind, verify};
        let status = verify(path);
        match status.kind {
            Kind::Valid => log::info(&format!("Instalador assinado por {}.", status.signer.unwrap_or_default())),
            Kind::Unsigned => log::info("Instalador sem assinatura Authenticode: conferido só pelo SHA-256 publicado."),
            Kind::Invalid => {
                log::warn(&format!("Assinatura do instalador não confere (0x{:08X}).", status.code as u32));
                return Err(failed("A assinatura digital do instalador baixado não confere. Ele foi apagado por segurança."));
            }
        }
    }
    #[cfg(not(windows))]
    let _ = path;
    Ok(())
}

/// Roda o instalador silencioso; ele fecha este processo e abre a nova versão no fim. Se o Windows não deixar (pedido
/// de permissão recusado, antivírus), explica em vez de deixar o app parado.
pub fn launch_installer(path: &Path) -> Result<(), UpdateError> {
    log::info(&format!("Iniciando instalador {}", path.display()));
    log::flush();
    #[cfg(windows)]
    {
        crate::shell::open(path, crate::INSTALLER_ARGUMENTS).map_err(|code| {
            if code == 1223 {
                failed("O pedido de permissão do Windows foi recusado, então a atualização não foi instalada.")
            } else {
                failed(format!("O Windows não deixou abrir o instalador ({}). Um antivírus pode ter bloqueado.", io::Error::from_raw_os_error(code as i32)))
            }
        })
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(failed("A atualização pelo app só existe no Windows."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        assert_eq!(installer_file_name(Some("ScreenFlow-1.9.0-Setup-win-x64.exe")), "ScreenFlow-1.9.0-Setup-win-x64.exe");
        assert_eq!(installer_file_name(Some("..\\..\\Windows\\x-Setup-win-x64.EXE")), "x-Setup-win-x64.EXE");
        assert_eq!(installer_file_name(Some("../x.exe")), "x.exe");
        assert_eq!(installer_file_name(Some("c:x.exe")), "x.exe");
        assert_eq!(installer_file_name(Some("x.zip")), "ScreenFlow-Setup.exe");
        assert_eq!(installer_file_name(Some(".exe")), "ScreenFlow-Setup.exe");
        assert_eq!(installer_file_name(None), "ScreenFlow-Setup.exe");
    }

    #[test]
    fn redirects() {
        assert_eq!(resolve("https://github.com/a/b?x", "/c").as_deref(), Some("https://github.com/c"));
        assert_eq!(resolve("https://github.com/a", "https://objects.githubusercontent.com/x").as_deref(), Some("https://objects.githubusercontent.com/x"));
        assert_eq!(resolve("https://github.com/a", "//evil.com/x"), None);
        assert_eq!(resolve("https://github.com/a", "b"), None);
    }

    #[test]
    fn cuts_like_csharp() {
        assert_eq!(cut_utf16("abc", 2), "ab");
        assert_eq!(cut_utf16("a😀b", 2), "a");
        assert_eq!(cut_utf16("a😀b", 3), "a😀");
        assert_eq!(cut_utf16("ab", 5), "ab");
    }
}
