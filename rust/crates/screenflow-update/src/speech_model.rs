//! O modelo de reconhecimento de fala (Parakeet TDT 0.6b v3, da NVIDIA, licença CC-BY-4.0), convertido pelo projeto
//! sherpa-onnx. É baixado na primeira transcrição, só do endereço abaixo, e precisa ter o tamanho e o SHA-256 fixos.

use crate::APP_NAME;
use crate::release::Version;
use crate::updater::{TrustPolicy, agent_with, get_trusted};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2";
pub const SHA256: &str = "a2bc508667e1016024d4a335627c1f3d866a0b9e70a2279fed299b18e756e3d1";
pub const BYTES: u64 = 488_251_891;

/// Um pacote para baixar: de onde, o que precisa ser e quais endereços valem (os testes usam outros).
pub struct Package {
    pub url: String,
    pub sha256: String,
    pub bytes: u64,
    pub trusted: TrustPolicy,
}

impl Package {
    pub fn parakeet() -> Self {
        Package { url: URL.into(), sha256: SHA256.into(), bytes: BYTES, trusted: crate::integrity::is_trusted_url }
    }

    /// Baixa para `path`; `progress` recebe os bytes já baixados. Cancelando ou falhando, o arquivo é apagado.
    pub fn download(&self, current: Version, path: &Path, progress: &mut dyn FnMut(u64), cancel: &AtomicBool) -> Result<(), String> {
        let result = self.download_to(current, path, progress, cancel);
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        result
    }

    fn download_to(&self, current: Version, path: &Path, progress: &mut dyn FnMut(u64), cancel: &AtomicBool) -> Result<(), String> {
        const DROPPED: &str = "A conexão caiu no meio do download. Confira a internet e tente de novo.";
        let io_failed = |e: io::Error| format!("Não deu para gravar o download ({e}).");
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(io_failed)?;
        }
        // Duas horas: são quase 500 MB.
        let agent = agent_with(&format!("{APP_NAME}/{current}"), Duration::from_secs(2 * 60 * 60));
        let mut response = get_trusted(&agent, &self.url, self.trusted).map_err(|_| DROPPED)?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(format!("O GitHub respondeu com o código {status}."));
        }
        let mut source = response.body_mut().with_config().limit(self.bytes + 1).reader();
        let mut target = File::create(path).map_err(io_failed)?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0u8; 256 * 1024];
        let mut read = 0u64;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err("Cancelado.".into());
            }
            let n = match source.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(DROPPED.into()),
            };
            read += n as u64;
            if read > self.bytes {
                return Err("O arquivo veio maior do que devia.".into());
            }
            hash.update(&buffer[..n]);
            target.write_all(&buffer[..n]).map_err(io_failed)?;
            progress(read);
        }
        target.flush().map_err(io_failed)?;
        let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if read != self.bytes || found != self.sha256 {
            return Err("O download veio incompleto ou diferente do esperado. Tente de novo.".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn serve(body: &'static [u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/modelo", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else { return };
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            while lines.next().is_some_and(|line| line.is_ok_and(|line| !line.is_empty())) {}
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(body);
        });
        url
    }

    #[test]
    fn only_the_exact_file_stays_on_disk() {
        const BODY: &[u8] = b"um modelo de mentira";
        let sha256: String = Sha256::digest(BODY).iter().map(|b| format!("{b:02x}")).collect();
        let path = std::env::temp_dir().join(format!("sf-modelo-{}", std::process::id())).join("modelo.tar.bz2");
        let package = |sha256: &str| Package { url: serve(BODY), sha256: sha256.into(), bytes: BODY.len() as u64, trusted: |_| true };
        let get = |package: Package, cancel: bool| package.download(Version::new(1, 0, 0), &path, &mut |_| {}, &AtomicBool::new(cancel));
        get(package(&sha256), false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), BODY);
        assert!(get(package(&"0".repeat(64)), false).is_err());
        assert!(!path.exists(), "um arquivo diferente não fica");
        assert!(get(package(&sha256), true).is_err() && !path.exists());
        // O de verdade só aceita endereços do GitHub.
        assert!((Package::parakeet().trusted)(Some(URL)) && !(Package::parakeet().trusted)(Some("http://exemplo.com/x")));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
