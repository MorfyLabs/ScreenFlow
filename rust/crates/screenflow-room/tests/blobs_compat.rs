//! Compara os arquivos da sala com a versão em C# 1.8.5: os downloads (pedidos, pedaços, desistências), a pasta guardada
//! (memória, disco estragado, limpeza) e a lista de mensagens de voz ouvidas (o arquivo cifrado da versão em C# abre aqui
//! e o daqui grava o mesmo conteúdo).

mod common;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use common::{hex, text_of, unhex};
use screenflow_room::blob;
use screenflow_room::blob_store::{PlayedVoiceNotes, RoomBlobDownloads, RoomBlobStore};
use screenflow_room::net_time::NetTime;
use screenflow_security::encrypted_log::EncryptedLog;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-blobs-1.8.5.txt");

/// O conteúdo de um arquivo a partir de (semente, tamanho), igual ao gerador em C#.
fn content(seed: i64, length: usize) -> Vec<u8> {
    let mut x = (seed as u32).wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..length)
        .map(|_| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (x >> 16) as u8
        })
        .collect()
}

fn sha(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

#[test]
fn downloads_match_csharp() {
    let mut downloads = RoomBlobDownloads::new();
    let mut blobs: HashMap<i64, (usize, String)> = HashMap::new();
    let (mut scenarios, mut steps) = (0, 0);
    for row in VECTORS.lines().map(|l| l.split('\t').collect::<Vec<_>>()) {
        let now = || NetTime::from_unix_ms(row[1].parse().unwrap());
        match row[0] {
            "dscenario" => {
                downloads = RoomBlobDownloads::new();
                blobs = row[1]
                    .split(',')
                    .map(|b| {
                        let (seed, size) = b.split_once(':').unwrap();
                        let (seed, size): (i64, usize) = (seed.parse().unwrap(), size.parse().unwrap());
                        (seed, (size, blob::id_of(&content(seed, size))))
                    })
                    .collect();
                scenarios += 1;
            }
            "start" => {
                let sources: Vec<Uuid> = row[4].split(',').filter(|s| !s.is_empty()).map(|s| Uuid::parse_str(s).unwrap()).collect();
                let id = text_of(row[2]).unwrap();
                let ok = downloads.start(&id, row[3].parse().unwrap(), &sources, now());
                assert_eq!((if ok { "1" } else { "0" }, downloads.len().to_string()), (row[5], row[6].to_string()), "{row:?}");
                steps += 1;
            }
            "chunks" => {
                let seed: i64 = row[2].parse().unwrap();
                let (size, id) = blobs[&seed].clone();
                let from = Uuid::parse_str(row[3]).unwrap();
                let full = content(seed, size);
                let count = blob::chunk_count(size as i32);
                for part in row[5].split(',') {
                    let p: Vec<&str> = part.split(':').collect();
                    let (index, sent, said): (i32, usize, i32) = (p[0].parse().unwrap(), p[1].parse().unwrap(), p[2].parse().unwrap());
                    let clamped = index.clamp(0, count - 1);
                    let length = blob::chunk_length(size as i32, clamped) as usize;
                    let candidate = if row[4] == "g" {
                        content(seed * 7 + index as i64 + 13, length)
                    } else {
                        full[clamped as usize * blob::CHUNK_BYTES..][..length].to_vec()
                    };
                    let result = downloads.accept(&id, from, said, index, &candidate[..sent], now());
                    assert_eq!(result.map(|r| sha(&r)).as_deref(), p.get(3).copied(), "{part} em {}", row[..5].join(" "));
                }
                assert_eq!(downloads.len().to_string(), row[6]);
                steps += 1;
            }
            "due" => {
                let (asks, failed) = downloads.due(now());
                let asks: Vec<String> = asks
                    .iter()
                    .map(|a| {
                        let missing: Vec<String> = a.missing.iter().map(i32::to_string).collect();
                        format!("{}|{}|{}", a.id, a.source.simple(), missing.join(","))
                    })
                    .collect();
                assert_eq!(asks.join(";"), row[2], "pedidos em {}", row[1]);
                assert_eq!(failed.join(","), row[3], "desistências em {}", row[1]);
                assert_eq!(downloads.len().to_string(), row[4]);
                steps += 1;
            }
            "forget" => {
                downloads.forget(Uuid::parse_str(row[2]).unwrap(), now());
                steps += 1;
            }
            _ => {}
        }
    }
    assert_eq!(scenarios, 40);
    assert!(steps > 4000);
}

/// Uma hora do arquivo como o C# registrou: os ticks do `DateTime` em UTC (8 bytes, little-endian, em hexa).
fn time_of(ticks_hex: &str) -> SystemTime {
    let ticks = i64::from_le_bytes(unhex(ticks_hex).try_into().unwrap());
    let since_unix = ticks - 621_355_968_000_000_000;
    SystemTime::UNIX_EPOCH + Duration::from_nanos(since_unix as u64 * 100)
}

fn set_time(path: &std::path::Path, ticks_hex: &str) {
    fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(time_of(ticks_hex)).unwrap();
}

#[test]
fn store_matches_csharp() {
    let root = std::env::temp_dir().join(format!("sf-blobs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    // 2026-06-01 00:00 UTC, a hora da limpeza nos vetores.
    let trim_now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_780_272_000);
    let mut store: Option<RoomBlobStore> = None;
    let mut dir = PathBuf::new();
    let mut known: HashMap<String, (i64, usize)> = HashMap::new();
    let mut steps = 0;
    for row in VECTORS.lines().map(|l| l.split('\t').collect::<Vec<_>>()) {
        let id = || text_of(row[1]).unwrap();
        match row[0] {
            "sscenario" => {
                dir = root.join(row[1]);
                store = Some(RoomBlobStore::new(&dir).unwrap());
                known.clear();
            }
            "put" => {
                let (seed, size): (i64, usize) = (row[1].parse().unwrap(), row[2].parse().unwrap());
                let got = store.as_ref().unwrap().put(content(seed, size)).unwrap_or("err".into());
                assert_eq!(got, row[3]);
                if got != "err" {
                    known.entry(got).or_insert((seed, size));
                }
                steps += 1;
            }
            "save" => {
                let (seed, size): (i64, usize) = (row[2].parse().unwrap(), row[3].parse().unwrap());
                let ok = store.as_ref().unwrap().save(&id(), content(seed, size));
                assert_eq!(if ok { "1" } else { "0" }, row[4], "{row:?}");
                if ok {
                    known.entry(id()).or_insert((seed, size));
                }
                steps += 1;
            }
            "get" => {
                let got = store.as_ref().unwrap().get(&id()).map_or("-".into(), |d| sha(&d));
                assert_eq!(got, row[2], "{row:?}");
                steps += 1;
            }
            "has" => {
                let store = store.as_ref().unwrap();
                let got = (if store.has(&id()) { "1" } else { "0" }, store.size_of(&id()).map_or("-".into(), |s| s.to_string()));
                assert_eq!(got, (row[2], row[3].to_string()), "{row:?}");
                steps += 1;
            }
            "delete" => store.as_ref().unwrap().delete(&id()),
            "sreopen" => store = Some(RoomBlobStore::new(&dir).unwrap()),
            "disk" => {
                let path = dir.join(format!("{}.blob", id()));
                if path.exists() {
                    let (seed, size) = known[&id()];
                    match row[2] {
                        "0" => fs::write(&path, content(seed + 1, size)).unwrap(),
                        "1" => fs::remove_file(&path).unwrap(),
                        "2" => fs::write(&path, []).unwrap(),
                        _ => fs::write(&path, &content(seed, size)[..size / 2]).unwrap(),
                    }
                }
            }
            "age" => {
                let path = dir.join(format!("{}.blob", id()));
                assert_eq!(path.exists(), row[2] != "-", "{row:?}");
                if row[2] != "-" {
                    set_time(&path, row[2]);
                }
            }
            "temp" => {
                let path = dir.join(row[1]);
                fs::write(&path, [1, 2, 3]).unwrap();
                set_time(&path, row[2]);
            }
            "trim" => {
                let keep: Vec<&str> = row[1].split(',').filter(|k| !k.is_empty()).collect();
                let removed = store.as_ref().unwrap().trim(keep, trim_now);
                assert_eq!(removed.to_string(), row[2], "{row:?}");
                steps += 1;
            }
            "files" => {
                let mut names: Vec<String> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
                names.sort();
                assert_eq!(names.join(","), row.get(1).copied().unwrap_or(""), "arquivos na pasta");
            }
            _ => {}
        }
    }
    let _ = fs::remove_dir_all(&root);
    assert!(steps > 700);
}

#[test]
fn played_voice_notes_match_csharp() {
    let root = std::env::temp_dir().join(format!("sf-voz-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let mut path = PathBuf::new();
    let mut key = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    let mut notes: Option<PlayedVoiceNotes> = None;
    let mut scenarios = 0;
    let marks = |notes: &PlayedVoiceNotes, ids: &[String]| ids.iter().map(|i| if notes.contains(i) { "1" } else { "0" }).collect::<Vec<_>>().join(",");
    for row in VECTORS.lines().map(|l| l.split('\t').collect::<Vec<_>>()) {
        match row[0] {
            "vscenario" => {
                let dir = root.join(scenarios.to_string());
                fs::create_dir_all(&dir).unwrap();
                path = dir.join("ouvidas.dat");
                key = unhex(row[1]);
                ids = row[2].split(',').map(String::from).collect();
                if row[3] != "-" {
                    fs::write(&path, unhex(row[3])).unwrap();
                }
                scenarios += 1;
            }
            "open" => {
                let opened = PlayedVoiceNotes::new(Some(&path), Some(&key), row[1].parse().unwrap());
                assert_eq!(marks(&opened, &ids), row[2], "ao abrir {row:?}");
                notes = Some(opened);
            }
            "add" => {
                let notes = notes.as_mut().unwrap();
                let ok = notes.add(row[1]);
                assert_eq!(if ok { "1" } else { "0" }, row[2]);
                assert_eq!(marks(notes, &ids), row[3]);
                let plain = if path.exists() { EncryptedLog::new(&path, &key).unwrap().read_all(1).unwrap() } else { Vec::new() };
                assert_eq!(plain.first().map_or("-".into(), |p| hex(p)), row[4], "o que ficou gravado");
            }
            "reopen" => {
                let again = PlayedVoiceNotes::new(Some(&path), Some(&key), row[1].parse().unwrap());
                assert_eq!(marks(&again, &ids), row[2], "ao abrir de novo");
            }
            _ => {}
        }
    }
    let _ = fs::remove_dir_all(&root);
    assert_eq!(scenarios, 30);
}
