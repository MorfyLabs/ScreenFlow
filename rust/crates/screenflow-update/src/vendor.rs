//! Baixar e rodar o instalador de outro fabricante (o Radmin VPN e o Tailscale): só por HTTPS, com o tamanho conferido e
//! a assinatura digital certa. Só roda depois que a pessoa clicou para instalar, e o Windows ainda pede permissão.

use crate::APP_NAME;
use crate::updater::{GetError, get_trusted};
use screenflow_room::log;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use ureq::Agent;

/// O que deu errado: a explicação para mostrar, ou a pessoa desistiu (ou recusou a permissão do Windows).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VendorError {
    Cancelled,
    Failed(String),
}

fn failed(message: impl Into<String>) -> VendorError {
    VendorError::Failed(message.into())
}

/// O que está acontecendo agora, e quanto já baixou (de 0 a 1).
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub text: String,
    pub progress: Option<f64>,
}

impl Step {
    pub fn text(text: impl Into<String>) -> Self {
        Self { text: text.into(), progress: None }
    }
}

pub(crate) struct Vendor {
    pub product: &'static str,
    /// Quem assina: o nome começa assim.
    pub publisher: &'static str,
    pub min: u64,
    pub max: u64,
}

fn https_only(url: Option<&str>) -> bool {
    url.is_some_and(|url| url.starts_with("https://"))
}

pub(crate) fn try_delete(path: &Path) {
    let _ = fs::remove_file(path);
}

/// O texto de uma página (nada se não abriu).
pub(crate) fn page(agent: &Agent, url: &str) -> Option<String> {
    let mut response = get_trusted(agent, url, https_only).ok().filter(|r| r.status().is_success())?;
    response.body_mut().with_config().limit(8 * 1024 * 1024).read_to_string().ok()
}

impl Vendor {
    fn offline(&self) -> VendorError {
        failed(format!("Não deu para baixar o {}. Confira a internet e tente de novo, ou baixe pelo site.", self.product))
    }

    /// Onde o instalador fica enquanto é conferido.
    pub fn temporary(&self, folder: &str, name: &str) -> Result<PathBuf, VendorError> {
        let folder = std::env::temp_dir().join(format!("{APP_NAME}-{folder}"));
        fs::create_dir_all(&folder).map_err(|error| failed(format!("O download do {} falhou ({error}). Tente de novo.", self.product)))?;
        Ok(folder.join(name))
    }

    /// Baixa para `path`; devolve o SHA-256 em hexadecimal.
    pub fn download(&self, agent: &Agent, url: &str, path: &Path, version: &str, cancel: &AtomicBool, step: &mut dyn FnMut(Step)) -> Result<String, VendorError> {
        let product = self.product;
        let too_large = || failed(format!("O arquivo do {product} veio grande demais."));
        let mut response = get_trusted(agent, url, https_only).map_err(|error| match error {
            GetError::Untrusted => failed(format!("O download do {product} foi desviado para um endereço sem HTTPS.")),
            GetError::Network(_) => self.offline(),
        })?;
        if !response.status().is_success() {
            return Err(self.offline());
        }
        let total = response.body().content_length().unwrap_or(0);
        if total > self.max {
            return Err(too_large());
        }
        let mut source = response.body_mut().with_config().limit(self.max + 1).reader();
        let mut target = File::create(path).map_err(|error| failed(format!("O download do {product} falhou ({error}). Tente de novo.")))?;
        let (mut buffer, mut read, mut hash, mut last) = (vec![0u8; 128 * 1024], 0u64, Sha256::new(), -1);
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(VendorError::Cancelled);
            }
            let n = source.read(&mut buffer).map_err(|_| self.offline())?;
            if n == 0 {
                break;
            }
            read += n as u64;
            if read > self.max {
                return Err(too_large());
            }
            hash.update(&buffer[..n]);
            target.write_all(&buffer[..n]).map_err(|error| failed(format!("O download do {product} falhou ({error}). Tente de novo.")))?;
            if total > 0 {
                let part = (read as f64 / total as f64).min(1.0);
                let percent = (part * 100.0) as i32;
                if std::mem::replace(&mut last, percent) != percent {
                    step(Step { text: format!("Baixando o {product} {version}… {percent}%"), progress: Some(part) });
                }
            }
        }
        if read < self.min || (total > 0 && read != total) {
            return Err(failed(format!("O download do {product} veio incompleto. Tente de novo.")));
        }
        log::info(&format!("{product} baixado: {url} ({read} bytes)."));
        Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Confere a assinatura e roda como administrador (`program` é quem abre o arquivo, ou nada para o próprio arquivo).
    /// O arquivo fica aberto sem deixar ninguém trocá-lo da conferência até o fim. Devolve o código de saída.
    #[cfg(windows)]
    pub fn run(&self, path: &Path, program: Option<&Path>, arguments: &str, cancel: &AtomicBool, step: &mut dyn FnMut(Step)) -> Result<i32, VendorError> {
        use crate::authenticode::{Kind, verify};
        use crate::shell::{RunError, run_as_admin_and_wait};
        use std::os::windows::fs::OpenOptionsExt;
        let (product, publisher) = (self.product, self.publisher);
        step(Step::text(format!("Conferindo a assinatura digital da {publisher}…")));
        let guard = fs::OpenOptions::new().read(true).share_mode(1).open(path).map_err(|_| failed(format!("O instalador do {product} não abriu.")))?;
        let signature = verify(path);
        if signature.kind != Kind::Valid {
            log::warn(&format!("Assinatura do instalador do {product} não conferiu (0x{:08X}).", signature.code));
            return Err(failed(if signature.kind == Kind::Unsigned {
                "O instalador baixado não tem assinatura digital. Ele foi apagado por segurança."
            } else {
                "A assinatura digital do instalador baixado não confere. Ele foi apagado por segurança."
            }));
        }
        let signer = signature.signer.unwrap_or_default();
        if !signer.to_ascii_lowercase().starts_with(&publisher.to_ascii_lowercase()) {
            return Err(failed(format!("O instalador baixado foi assinado por \"{signer}\", não pela {publisher}. Ele foi apagado por segurança.")));
        }
        if cancel.load(Ordering::SeqCst) {
            return Err(VendorError::Cancelled);
        }
        step(Step::text(format!("Instalando o {product}… Aceite o pedido de permissão do Windows.")));
        let code = run_as_admin_and_wait(program.unwrap_or(path), arguments, cancel);
        drop(guard);
        match code {
            Ok(code) => {
                log::info(&format!("Instalador do {product} terminou com o código {code}."));
                Ok(code as i32)
            }
            Err(RunError::Refused | RunError::Cancelled) => Err(VendorError::Cancelled),
            Err(RunError::Windows(_)) => Err(failed(format!("O instalador do {product} não abriu."))),
        }
    }

    #[cfg(not(windows))]
    pub fn run(&self, _: &Path, _: Option<&Path>, _: &str, _: &AtomicBool, _: &mut dyn FnMut(Step)) -> Result<i32, VendorError> {
        Err(failed(format!("O {} da {} só instala no Windows.", self.product, self.publisher)))
    }
}
