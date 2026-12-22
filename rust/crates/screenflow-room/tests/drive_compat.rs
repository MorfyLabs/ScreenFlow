//! A busca da pasta do Google Drive em Rust contra a versão em C# 1.8.5 (vetores de `csharp-drive-1.8.5.txt`). Cada
//! cenário recria as mesmas pastas num lugar temporário.

mod common;

use common::{lines, unhex};
use screenflow_room::cloud_folders::{self, DriveInfo};

const VECTORS: &str = include_str!("data/csharp-drive-1.8.5.txt");

#[test]
fn acha_a_mesma_pasta_que_o_csharp() {
    let base = std::env::temp_dir().join(format!("sf-drive-rs-{}", std::process::id()));
    let mut checked = 0;
    for v in lines(VECTORS, "drive") {
        // Os casos foram gerados no Linux, onde "google drive" e "Google Drive" são pastas diferentes. No Windows (sem
        // diferença de maiúsculas no disco) só valem os cenários sem essas variações; os outros são conferidos no Linux.
        if cfg!(windows) && !same_on_windows(v[3]) {
            continue;
        }
        checked += 1;
        let dir = base.join(v[0]);
        for made in v[3].split('|').filter(|m| !m.is_empty()) {
            match made.strip_suffix('*') {
                Some(file) => {
                    std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
                    std::fs::write(dir.join(file), "x").unwrap()
                }
                None => std::fs::create_dir_all(dir.join(made)).unwrap(),
            }
        }
        let drives: Vec<DriveInfo> = v[1]
            .split(';')
            .filter(|d| !d.is_empty())
            .map(|d| {
                let (name, label) = d.split_once('=').unwrap();
                DriveInfo {
                    root: dir.join(format!("{name}/")),
                    label: (label != "-").then(|| String::from_utf8(unhex(label)).unwrap()),
                }
            })
            .collect();
        let profile = match v[2] {
            "-" => None,
            "\"\"" => Some(std::path::PathBuf::new()),
            _ => Some(dir.join("perfil")),
        };
        let found = cloud_folders::find_google_drive(&drives, profile.as_deref());
        let rel = found.map_or("-".to_owned(), |p| p.strip_prefix(&dir).unwrap().to_string_lossy().into_owned());
        // No Windows o caminho junta os pedaços com "\\" (como o .NET de lá); os casos foram gerados no Linux.
        let rel = if cfg!(windows) { rel.replace('\\', "/") } else { rel };
        assert_eq!(rel, v[4], "cenário {}", v[0]);
    }
    std::fs::remove_dir_all(&base).ok();
    assert!(checked >= 50, "poucos cenários conferidos ({checked})");
}

/// O cenário dá o mesmo resultado num disco sem diferença de maiúsculas: nenhum par de caminhos que só muda nelas, e cada
/// nome que o app procura escrito exatamente como ele procura.
fn same_on_windows(made: &str) -> bool {
    let entries: Vec<&str> = made.split('|').filter(|m| !m.is_empty()).map(|m| m.trim_end_matches('*')).collect();
    let known: Vec<&str> = cloud_folders::MY_DRIVE_NAMES
        .iter()
        .copied()
        .chain([".shortcut-targets-by-id", "Drives compartilhados", "Shared drives", "Computadores", "Computers", "$RECYCLE.BIN", "System Volume Information", "Google Drive"])
        .collect();
    for (i, a) in entries.iter().enumerate() {
        if entries[i + 1..].iter().any(|b| a.eq_ignore_ascii_case(b)) {
            return false;
        }
        for part in a.split('/') {
            if known.iter().any(|k| k.eq_ignore_ascii_case(part) && *k != part) {
                return false;
            }
        }
    }
    true
}
