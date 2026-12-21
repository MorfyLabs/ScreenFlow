//! O atualizador contra um servidor HTTP local (em 127.0.0.1): verificação, download conferido, redirecionamentos,
//! cancelamento e as recusas. A regra de confiança dos testes aceita só esse servidor local; a de verdade (só HTTPS do
//! GitHub) está nos vetores da versão em C#.

use screenflow_update::release::{ReleaseInfo, Version};
use screenflow_update::updater::{UpdateError, Updater};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

type Routes = Arc<Mutex<HashMap<String, (u16, Vec<(String, String)>, Vec<u8>)>>>;

struct Server {
    base: String,
    routes: Routes,
}

impl Server {
    fn start() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let routes: Routes = Arc::default();
        let shared = routes.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let routes = shared.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let path = line.split(' ').nth(1).unwrap_or("/").to_string();
                    loop {
                        let mut header = String::new();
                        if reader.read_line(&mut header).unwrap() <= 2 {
                            break;
                        }
                    }
                    let (status, headers, body) = routes.lock().unwrap().get(&path).cloned().unwrap_or((404, vec![], b"nada".to_vec()));
                    let mut head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
                    for (k, v) in headers {
                        head.push_str(&format!("{k}: {v}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                });
            }
        });
        Server { base, routes }
    }

    fn route(&self, path: &str, status: u16, headers: &[(&str, &str)], body: impl Into<Vec<u8>>) {
        let headers = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        self.routes.lock().unwrap().insert(path.into(), (status, headers, body.into()));
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }
}

/// Nos testes, só o servidor local é "confiável".
fn local(url: Option<&str>) -> bool {
    url.is_some_and(|u| u.starts_with("http://127.0.0.1:"))
}

fn folder(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("screenflow-update-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    path
}

fn updater(server: &Server, name: &str) -> (Updater, PathBuf) {
    let dir = folder(name);
    (Updater::with(Version::new(1, 8, 5), server.url("/latest"), local, dir.clone()), dir)
}

fn sha_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn release(server: &Server, size: i64) -> ReleaseInfo {
    ReleaseInfo {
        version: Version::new(1, 9, 0),
        tag: "v1.9.0".into(),
        name: "ScreenFlow 1.9.0".into(),
        notes: String::new(),
        installer_url: Some(server.url("/x-Setup-win-x64.exe")),
        installer_name: Some("ScreenFlow-1.9.0-Setup-win-x64.exe".into()),
        installer_size: size,
        sha256_url: Some(server.url("/x-Setup-win-x64.exe.sha256")),
    }
}

fn message(result: Result<PathBuf, UpdateError>) -> String {
    match result {
        Ok(path) => panic!("baixou {}", path.display()),
        Err(error) => error.to_string(),
    }
}

fn leftovers(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir).map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
}

#[test]
fn checks_the_latest_release() {
    let server = Server::start();
    let (updater, _) = updater(&server, "check");
    let json = |tag: &str| {
        format!(
            "{{\"tag_name\":\"{tag}\",\"name\":\"ScreenFlow\",\"assets\":[{{\"name\":\"ScreenFlow-Setup-win-x64.exe\",\"browser_download_url\":\"https://github.com/a\",\"size\":5}},{{\"name\":\"ScreenFlow-Setup-win-x64.exe.sha256\",\"browser_download_url\":\"https://github.com/b\"}}]}}"
        )
    };
    assert!(updater.check().unwrap().is_none(), "sem release publicado (404)");
    server.route("/latest", 200, &[], json("v1.9.0"));
    let found = updater.check().unwrap().expect("versão nova");
    assert_eq!(found.version, Version::new(1, 9, 0));
    assert_eq!(found.installer_size, 5);
    server.route("/latest", 200, &[], json("v1.8.5"));
    assert!(updater.check().unwrap().is_none(), "mesma versão");
    server.route("/latest", 200, &[], "{\"tag_name\":\"v2.0.0\"}");
    assert!(updater.check().unwrap().is_none(), "sem instalador");
    // O repositório mudou de nome: a API manda para o endereço novo.
    server.route("/latest", 301, &[("Location", &server.url("/repositories/1/releases/latest"))], "{\"message\":\"Moved Permanently\"}");
    server.route("/repositories/1/releases/latest", 200, &[], json("v1.9.0"));
    assert_eq!(updater.check().unwrap().expect("versão nova no endereço novo").version, Version::new(1, 9, 0));
    // Mas só enquanto for um endereço de confiança.
    server.route("/latest", 301, &[("Location", "https://example.com/latest")], "");
    assert!(updater.check().unwrap_err().to_string().contains("fora do GitHub"));
    server.route("/latest", 403, &[], "limite");
    assert!(updater.check().unwrap_err().to_string().contains("403"));
    server.route("/latest", 200, &[], "{");
    assert!(updater.check().is_err());
}

#[test]
fn downloads_and_checks_the_installer() {
    let server = Server::start();
    // No Windows a assinatura Authenticode é conferida de verdade: o "instalador" é um executável sem assinatura (o
    // próprio teste), que passa só pelo SHA-256, como os instaladores de hoje. Fora do Windows, bytes quaisquer.
    let installer: Vec<u8> = if cfg!(windows) {
        std::fs::read(std::env::current_exe().unwrap()).unwrap()
    } else {
        (0..400_000u32).map(|i| (i * 7 % 251) as u8).collect()
    };
    server.route("/x-Setup-win-x64.exe.sha256", 200, &[], format!("\u{FEFF}{}  ScreenFlow-Setup.exe\n", sha_hex(&installer).to_uppercase()));
    server.route("/x-Setup-win-x64.exe", 302, &[("Location", "/files/installer")], "");
    server.route("/files/installer", 200, &[], installer.clone());
    let (updater, dir) = updater(&server, "ok");
    let mut last = 0.0;
    let path = updater.download(&release(&server, installer.len() as i64), &mut |p| last = p, &AtomicBool::new(false)).unwrap();
    assert_eq!(path, dir.join("ScreenFlow-1.9.0-Setup-win-x64.exe"));
    assert_eq!(std::fs::read(&path).unwrap(), installer);
    assert_eq!(last, 1.0);
    assert_eq!(leftovers(&dir), vec!["ScreenFlow-1.9.0-Setup-win-x64.exe".to_string()]);
    // Baixar de novo troca o arquivo antigo.
    updater.download(&release(&server, 0), &mut |_| {}, &AtomicBool::new(false)).unwrap();
    assert_eq!(leftovers(&dir).len(), 1);
}

#[test]
fn refuses_what_does_not_match() {
    let server = Server::start();
    let installer = b"instalador de verdade".to_vec();
    server.route("/x-Setup-win-x64.exe", 200, &[], installer.clone());
    let (updater, dir) = updater(&server, "refuse");
    let none = AtomicBool::new(false);

    // Sem o .sha256 publicado.
    assert!(message(updater.download(&release(&server, 0), &mut |_| {}, &none)).contains("não foi encontrado"));
    // .sha256 num formato estranho.
    server.route("/x-Setup-win-x64.exe.sha256", 200, &[], "sha256: abc");
    assert!(message(updater.download(&release(&server, 0), &mut |_| {}, &none)).contains("formato"));
    // Hash diferente.
    server.route("/x-Setup-win-x64.exe.sha256", 200, &[], "0".repeat(64));
    assert!(message(updater.download(&release(&server, 0), &mut |_| {}, &none)).contains("não confere com o SHA-256"));
    // Tamanho anunciado maior: veio incompleto.
    server.route("/x-Setup-win-x64.exe.sha256", 200, &[], sha_hex(&installer));
    assert!(message(updater.download(&release(&server, installer.len() as i64 + 1), &mut |_| {}, &none)).contains("incompleto"));
    // Tamanho anunciado menor: passou do tamanho.
    assert!(message(updater.download(&release(&server, 3), &mut |_| {}, &none)).contains("passou do tamanho"));
    // Redirecionado para fora (localhost não é o servidor "confiável" dos testes).
    let port = server.base.rsplit(':').next().unwrap().to_string();
    server.route("/x-Setup-win-x64.exe", 302, &[("Location", &format!("http://localhost:{port}/files/installer"))], "");
    assert!(message(updater.download(&release(&server, 0), &mut |_| {}, &none)).contains("redirecionado para fora"));
    server.route("/x-Setup-win-x64.exe", 302, &[("Location", "//localhost/x")], "");
    assert!(message(updater.download(&release(&server, 0), &mut |_| {}, &none)).contains("redirecionado para fora"));
    // Release sem .sha256 ou com endereço fora da regra.
    let mut no_sha = release(&server, 0);
    no_sha.sha256_url = None;
    assert!(message(updater.download(&no_sha, &mut |_| {}, &none)).contains("não tem o arquivo .sha256"));
    let mut outside = release(&server, 0);
    outside.installer_url = Some("https://example.com/x.exe".into());
    assert!(message(updater.download(&outside, &mut |_| {}, &none)).contains("não vem por HTTPS do GitHub"));
    // Nada ficou para trás.
    assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
}

#[test]
fn cancelling_leaves_nothing() {
    let server = Server::start();
    let installer = vec![7u8; 1_000_000];
    server.route("/x-Setup-win-x64.exe.sha256", 200, &[], sha_hex(&installer));
    server.route("/x-Setup-win-x64.exe", 200, &[], installer.clone());
    let (updater, dir) = updater(&server, "cancel");
    let cancel = AtomicBool::new(false);
    let result = updater.download(&release(&server, installer.len() as i64), &mut |_| cancel.store(true, Ordering::SeqCst), &cancel);
    assert!(matches!(result, Err(UpdateError::Cancelled)));
    assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
}
