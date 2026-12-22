//! O instalador do driver do controle virtual (ViGEmBus): o endereço oficial, o arquivo fixo e o download contra um
//! servidor HTTP local (127.0.0.1), com as mesmas recusas da 1.8.5. A instalação (assinatura do autor e permissão de
//! administrador) só existe no Windows.

use screenflow_update::gamepad_driver::*;
use screenflow_update::release::Version;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

#[test]
fn only_the_official_installer_is_allowed() {
    assert_eq!(installer_url(), "https://github.com/nefarius/ViGEmBus/releases/download/v1.22.0/ViGEmBus_1.22.0_x64_x86_arm64.exe");
    assert!(is_allowed(&installer_url()));
    assert!(is_allowed("HTTPS://GitHub.com:443/nefarius/ViGEmBus/releases/download/v1.21.442/ViGEmBus.EXE"));
    for url in [
        "http://github.com/nefarius/ViGEmBus/releases/download/v1/x.exe",
        "https://github.com:444/nefarius/ViGEmBus/releases/download/v1/x.exe",
        "https://user@github.com/nefarius/ViGEmBus/releases/download/v1/x.exe",
        "https://github.com.evil.com/nefarius/ViGEmBus/releases/download/v1/x.exe",
        "https://objects.githubusercontent.com/nefarius/ViGEmBus/releases/download/v1/x.exe",
        "https://github.com/Nefarius/ViGEmBus/releases/download/v1/x.exe",
        "https://github.com/someone/ViGEmBus/releases/download/v1/x.exe",
        "https://github.com/nefarius/ViGEmBus/releases/download/v1/x.msi",
        "https://github.com/nefarius/ViGEmBus/releases/download/../../../evil/x.exe",
        "https://github.com/nefarius/ViGEmBus/releases/download/v1/%2e%2e/x.exe",
        "https://github.com/nefarius/ViGEmBus/releases/download/v1\\x.exe",
        "https://github.com",
        "",
    ] {
        assert!(!is_allowed(url), "{url}");
    }
    // A pergunta depois do caminho não conta para o ".exe".
    assert!(is_allowed("https://github.com/nefarius/ViGEmBus/releases/download/v1/x.exe?x=1"));
}

#[test]
fn only_the_pinned_file_matches() {
    assert_eq!(SHA256.len(), 64);
    assert!(!matches_pinned(&[0u8; 1000][..]).unwrap());
    assert!(!matches_pinned(&vec![0u8; EXPECTED_BYTES as usize][..]).unwrap());
    assert!(!matches_pinned(&vec![0u8; EXPECTED_BYTES as usize + 1][..]).unwrap());
    assert!(!matches_pinned(&[][..]).unwrap());
}

/// Um caminho e a resposta: código, cabeçalhos e corpo.
type Route = (&'static str, u16, Vec<(String, String)>, Vec<u8>);

/// Um servidor que responde cada caminho.
fn serve(routes: Vec<Route>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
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
            let (status, headers, body) =
                routes.iter().find(|r| r.0 == path).map(|r| (r.1, r.2.clone(), r.3.clone())).unwrap_or((404, vec![], b"nada".to_vec()));
            let mut head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
            for (k, v) in headers {
                head.push_str(&format!("{k}: {v}\r\n"));
            }
            head.push_str("\r\n");
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    base
}

fn local(url: Option<&str>) -> bool {
    url.is_some_and(|u| u.starts_with("http://127.0.0.1:"))
}

fn folder(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("screenflow-gamepad-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    path
}

fn downloader(url: String, dir: &Path) -> DriverDownloader {
    DriverDownloader::with(Version::new(1, 8, 5), url, local, dir.to_path_buf())
}

fn leftovers(dir: &Path) -> usize {
    std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0)
}

#[test]
fn downloads_the_installer_through_a_redirect() {
    let body: Vec<u8> = (0..600_000u32).map(|i| (i * 7) as u8).collect();
    let base = serve(vec![
        ("/nefarius/ViGEmBus/releases/download/v1.22.0/ViGEmBus_1.22.0_x64_x86_arm64.exe", 302, vec![("Location".into(), "/files/x".into())], vec![]),
        ("/files/x", 200, vec![], body.clone()),
    ]);
    let dir = folder("ok");
    let mut seen = Vec::new();
    let path = downloader(format!("{base}/nefarius/ViGEmBus/releases/download/v1.22.0/ViGEmBus_1.22.0_x64_x86_arm64.exe"), &dir)
        .download(&mut |p| seen.push(p), &AtomicBool::new(false))
        .unwrap();
    assert_eq!(path, dir.join("ViGEmBus_1.22.0_x64_x86_arm64.exe"));
    assert_eq!(std::fs::read(&path).unwrap(), body);
    assert_eq!(seen.last().copied(), Some(1.0));
    // Não é o arquivo oficial: a instalação recusaria.
    assert!(!matches_pinned(std::fs::File::open(&path).unwrap()).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn refuses_and_deletes_what_is_wrong() {
    let base = serve(vec![
        ("/small.exe", 200, vec![], vec![1u8; 1000]),
        ("/away.exe", 302, vec![("Location".into(), "http://localhost:1/x.exe".into())], vec![]),
        ("/big.exe", 200, vec![], vec![0u8; MAX_BYTES as usize + 10]),
        ("/gone.exe", 404, vec![], b"nada".to_vec()),
    ]);
    let run = |name: &str| {
        let dir = folder(name);
        let result = downloader(format!("{base}/{name}.exe"), &dir).download(&mut |_| {}, &AtomicBool::new(false));
        let left = leftovers(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        (result.unwrap_err(), left)
    };
    assert_eq!(run("small"), (DriverError::Failed("O download do driver veio incompleto. Tente de novo.".into()), 0));
    assert_eq!(run("away"), (DriverError::Failed("O download do driver foi desviado para um endereço sem HTTPS.".into()), 0));
    assert_eq!(run("big"), (DriverError::Failed("O arquivo do driver veio grande demais.".into()), 0));
    assert_eq!(run("gone"), (DriverError::Failed("O GitHub respondeu com o código 404 ao baixar o driver.".into()), 0));

    // Cancelado: nada fica para trás.
    let dir = folder("cancel");
    let result = downloader(format!("{base}/small.exe"), &dir).download(&mut |_| {}, &AtomicBool::new(true));
    assert_eq!(result.unwrap_err(), DriverError::Cancelled("O download do driver foi cancelado.".into()));
    assert_eq!(leftovers(&dir), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// No Windows: um arquivo que não é o oficial nunca chega a pedir permissão de administrador e é apagado.
#[cfg(windows)]
#[test]
fn install_refuses_a_file_that_is_not_the_official_one() {
    eprintln!("ViGEmBus instalado: {}", is_installed());
    let dir = folder("install");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ViGEmBus.exe");
    std::fs::write(&path, vec![0u8; 600_000]).unwrap();
    let result = install(&path, &AtomicBool::new(false));
    assert_eq!(result.unwrap_err(), DriverError::Failed("O instalador do driver não é o arquivo oficial esperado. Ele foi apagado por segurança.".into()));
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
