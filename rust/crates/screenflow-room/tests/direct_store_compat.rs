//! As conversas privadas guardadas, comparadas com o ScreenFlow 1.8.5 em C#: as mesmas operações gravam o mesmo JSON
//! (cifrado com a mesma chave) e o que a versão em C# gravou abre igual aqui.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use common::{hex, s, text_of, unhex};
use screenflow_room::direct_store::{self, DirectRecord, DirectStore, FriendState};
use screenflow_room::net_time::NetTime;
use screenflow_security::encrypted_log::EncryptedLog;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-direct-store-1.8.5.txt");

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sf-direct-{name}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Textos grandes vão como o SHA-256 (o gerador faz o mesmo para o arquivo não ficar enorme).
fn z(text: String) -> String {
    if text.len() > 6000 { format!("h{}", hex(&Sha256::digest(text.as_bytes()))) } else { text }
}

fn plain(folder: &Path, file: &str, key: &[u8]) -> String {
    let records = EncryptedLog::new(folder.join(file), key).unwrap().read_all(usize::MAX).unwrap();
    z(records.iter().map(|r| hex(r)).collect::<Vec<_>>().join("\u{1}"))
}

fn contacts(store: &DirectStore) -> String {
    z(s(Some(&direct_store::contacts_json(store.contacts()))))
}

fn json_text(field: &str) -> String {
    text_of(field).unwrap()
}

/// As linhas do gerador agrupadas por cenário.
fn scenarios() -> Vec<Vec<Vec<&'static str>>> {
    let mut out: Vec<Vec<Vec<&'static str>>> = Vec::new();
    for line in VECTORS.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields[0] == "scenario" {
            out.push(Vec::new());
        }
        out.last_mut().unwrap().push(fields);
    }
    out
}

fn bulk(store: &mut DirectStore, peer: Uuid, count: u64, size: usize) {
    for i in 0..count {
        let time = NetTime { utc_ticks: 638_900_000_000_000_000 + i as i64 * 10_000, offset_minutes: 0 };
        store.append(peer, &DirectRecord::new(i + 1, peer, time, format!("{}{i}", "a".repeat(size))));
    }
}

#[test]
fn operations_match_csharp() {
    let mut checks = HashMap::<&str, usize>::new();
    for (n, scenario) in scenarios().into_iter().enumerate() {
        let key = unhex(scenario[0][1]);
        let folder = temp_dir(&format!("s{n}"));
        let mut store = DirectStore::new(&folder, &key).unwrap();
        for f in &scenario[1..] {
            *checks.entry(f[0]).or_default() += 1;
            let at = || format!("cenário {n}: {}", f[..2.min(f.len())].join(" "));
            match f[0] {
                "upsert" => {
                    let id: Uuid = f[1].parse().unwrap();
                    let expected = text_of(f[4]);
                    let now = expected
                        .as_deref()
                        .map(|j| direct_store::parse_contacts(format!("[{j}]").as_bytes()).unwrap()[0].last_activity)
                        .unwrap_or(NetTime::MIN);
                    let got = store.upsert(id, &json_text(f[2]), f[3] == "1", now).map(|c| direct_store::contact_json(c));
                    assert_eq!(got, expected, "{}", at());
                }
                "set" => {
                    let c = store.find_mut(f[1].parse().unwrap()).unwrap();
                    let v = f[3];
                    match f[2] {
                        "Unread" => c.unread = v.parse().unwrap(),
                        "LastPreview" => c.last_preview = text_of(v),
                        "HasPending" => c.has_pending = v == "1",
                        "Friend" => c.friend = FriendState::from_value(v.parse().unwrap()).unwrap_or(FriendState::None),
                        "FromRequest" => c.from_request = v == "1",
                        "IdentityKey" => c.identity_key = text_of(v),
                        "ChangedKey" => c.changed_key = text_of(v),
                        "Avatar" => c.avatar = text_of(v),
                        "LastActivity" => c.last_activity = NetTime::parse_json(json_text(v).trim_matches('"')).unwrap(),
                        other => panic!("campo {other}"),
                    }
                }
                "bulk" => bulk(&mut store, f[1].parse().unwrap(), f[2].parse().unwrap(), f[3].parse().unwrap()),
                "append" => {
                    let json = json_text(f[2]);
                    let record = direct_store::parse_record(json.as_bytes()).unwrap();
                    assert_eq!(direct_store::record_json(&record), json, "{}", at());
                    store.append(f[1].parse().unwrap(), &record);
                }
                "load" => {
                    let loaded = store.load(f[1].parse().unwrap(), f[2].parse().unwrap());
                    assert_eq!(z(s(Some(&direct_store::records_json(&loaded)))), f[3], "{}", at());
                }
                "contacts" => {
                    assert_eq!(contacts(&store), f[1], "{}", at());
                    assert_eq!(store.unread().to_string(), f[2], "{}", at());
                }
                "remove" => {
                    store.remove(f[1].parse().unwrap());
                    assert_eq!(plain(&folder, "contacts.dat", &key), f[2], "{}", at());
                }
                "clear" => store.clear_history(f[1].parse().unwrap()),
                "save" => {
                    store.save_contacts();
                    assert_eq!(plain(&folder, "contacts.dat", &key), f[1], "{}", at());
                }
                "reopen" => {
                    store = DirectStore::new(&folder, &key).unwrap();
                    assert_eq!(contacts(&store), f[1], "{}", at());
                    assert_eq!(plain(&folder, "contacts.dat", &key), f[2], "{}", at());
                }
                "plain" => assert_eq!(plain(&folder, &json_text(f[1]), &key), f[2], "{}", at()),
                "raw" => {}
                "final" => {
                    store = DirectStore::new(&folder, &key).unwrap();
                    assert_eq!(contacts(&store), f[1], "{}", at());
                }
                "finalload" => {
                    let loaded = store.load(f[1].parse().unwrap(), direct_store::KEEP);
                    assert_eq!(z(s(Some(&direct_store::records_json(&loaded)))), f[2], "{}", at());
                }
                other => panic!("tag {other}"),
            }
        }
        // Os mesmos arquivos (só os nomes; o conteúdo cifrado muda com o nonce).
        let mut names: Vec<String> = fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        let mut expected: Vec<String> = scenario.iter().filter(|f| f[0] == "plain").map(|f| json_text(f[1])).collect();
        expected.sort();
        assert_eq!(names, expected, "cenário {n}: arquivos");
        assert_eq!(store.last_error, None);
        fs::remove_dir_all(&folder).unwrap();
    }
    for tag in ["upsert", "set", "append", "load", "contacts", "remove", "clear", "save", "reopen", "plain", "final", "finalload", "bulk"] {
        assert!(checks.get(tag).copied().unwrap_or(0) > 0, "sem {tag}");
    }
}

#[test]
fn opens_what_csharp_wrote() {
    let mut opened = 0;
    for (n, scenario) in scenarios().into_iter().enumerate() {
        let key = unhex(scenario[0][1]);
        let folder = temp_dir(&format!("r{n}"));
        let mut present = Vec::new();
        for f in scenario.iter().filter(|f| f[0] == "raw") {
            let name = json_text(f[1]);
            fs::write(folder.join(&name), unhex(f[2])).unwrap();
            present.push(name);
        }
        let mut store = DirectStore::new(&folder, &key).unwrap();
        for f in &scenario {
            match f[0] {
                "final" => assert_eq!(contacts(&store), f[1], "cenário {n}"),
                "finalload" if present.contains(&format!("{}.history", f[1])) => {
                    let loaded = store.load(f[1].parse().unwrap(), direct_store::KEEP);
                    assert_eq!(z(s(Some(&direct_store::records_json(&loaded)))), f[2], "cenário {n}: {}", f[1]);
                    if !loaded.is_empty() {
                        opened += 1;
                    }
                }
                _ => {}
            }
        }
        fs::remove_dir_all(&folder).unwrap();
    }
    assert!(opened > 10, "{opened}");
}
