//! (2.1.1) "Reparar arquivos": confere os arquivos do programa com a lista que veio no instalador
//! (`scripts/pack-rust.ps1` gera). Com algum faltando ou diferente, o app baixa o instalador da mesma versão.

use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path};

/// A lista, na pasta do programa: uma linha "sha256  caminho" por arquivo.
pub const MANIFEST: &str = "arquivos.sha256";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub checked: usize,
    /// O que falta ou está diferente. Sem a lista, só o nome dela.
    pub bad: Vec<String>,
}

fn hash(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hash.update(&buffer[..n]),
            Err(_) => return None,
        }
    }
    Some(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

pub fn check(folder: &Path) -> Report {
    let text = std::fs::read_to_string(folder.join(MANIFEST)).unwrap_or_default();
    let mut report = Report { checked: 0, bad: Vec::new() };
    for line in text.trim_start_matches('\u{FEFF}').lines() {
        let Some((expected, name)) = line.trim().split_once("  ") else { continue };
        // Só caminhos de dentro da pasta.
        if !Path::new(name).components().all(|part| matches!(part, Component::Normal(_))) {
            continue;
        }
        report.checked += 1;
        if hash(&folder.join(name)).is_none_or(|found| !found.eq_ignore_ascii_case(expected)) {
            report.bad.push(name.to_owned());
        }
    }
    if report.checked == 0 {
        report.bad.push(MANIFEST.to_owned());
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_is_missing_or_changed() {
        let folder = std::env::temp_dir().join(format!("sf-reparo-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("ffmpeg")).unwrap();
        assert_eq!(check(&folder).bad, [MANIFEST], "sem a lista, conta como estragado");
        std::fs::write(folder.join("a.exe"), b"abc").unwrap();
        std::fs::write(folder.join("ffmpeg/b.dll"), b"abc").unwrap();
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        std::fs::write(folder.join(MANIFEST), format!("\u{FEFF}{abc}  a.exe\r\n{abc}  ffmpeg/b.dll\r\n{abc}  ../fora\r\n")).unwrap();
        assert_eq!(check(&folder), Report { checked: 2, bad: vec![] });
        std::fs::write(folder.join("a.exe"), b"abd").unwrap();
        std::fs::remove_file(folder.join("ffmpeg/b.dll")).unwrap();
        assert_eq!(check(&folder).bad, ["a.exe", "ffmpeg/b.dll"]);
        let _ = std::fs::remove_dir_all(folder);
    }
}
