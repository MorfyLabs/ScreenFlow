//! Compara a lista de servidores guardada (servers.json) com a versão em C# 1.8.5: o mesmo arquivo de entrada (gravado
//! por ela e às vezes mexido à mão) tem de abrir igual, gravar os mesmos bytes e reagir igual a adicionar, remover e mudar
//! de posição. O protetor das chaves é um de teste (XOR), registrado nas duas versões.

mod common;

use std::sync::Arc;

use common::{hex, s, text_of, unhex};
use screenflow_room::net_time::NetTime;
use screenflow_room::space_store::SpaceStore;
use screenflow_room::spaces::{RoomSpace, SpaceKeySource};
use screenflow_security::secret::{self, SecretProtector};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

const VECTORS: &str = include_str!("data/csharp-space-store-1.8.5.txt");

struct Xor;

impl SecretProtector for Xor {
    fn scheme(&self) -> &str {
        "teste"
    }

    fn protect(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        Ok(data.iter().map(|b| b ^ 0x5A).collect())
    }

    fn unprotect(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        Ok(data.iter().map(|b| b ^ 0x5A).collect())
    }
}

fn text(field: &str) -> String {
    String::from_utf8(unhex(field)).unwrap()
}

fn describe(space: &RoomSpace) -> String {
    let key = |k: &Option<Zeroizing<Vec<u8>>>| k.as_ref().map_or("-".into(), |k| hex(k));
    [
        space.id.simple().to_string(),
        s(Some(&space.name)),
        s(space.network_name.as_deref()),
        (space.key_source as i32).to_string(),
        key(&space.secret),
        key(&space.history_key),
        s(space.adapter.as_deref()),
        space.manual_peers.iter().map(|p| s(Some(p))).collect::<Vec<_>>().join(","),
        if space.connected { "1" } else { "0" }.into(),
        s(Some(&format!("\"{}\"", space.created.to_json()))),
        s(space.last_text_channel.as_deref()),
        s(space.last_voice_channel.as_deref()),
        space.color.to_string(),
        if space.public_listing { "1" } else { "0" }.into(),
    ]
    .join("|")
}

fn build(desc: &str) -> RoomSpace {
    let p: Vec<&str> = desc.split('|').collect();
    let key = |f: &str| (f != "-").then(|| Zeroizing::new(unhex(f)));
    let created = text(p[9]);
    let mut space = RoomSpace::new(NetTime::parse_json(created.trim_matches('"')).unwrap());
    space.id = Uuid::parse_str(p[0]).unwrap();
    space.name = text_of(p[1]).unwrap();
    space.network_name = text_of(p[2]);
    space.key_source = if p[3] == "0" { SpaceKeySource::Network } else { SpaceKeySource::Invite };
    space.secret = key(p[4]);
    space.history_key = key(p[5]);
    space.adapter = text_of(p[6]);
    space.manual_peers = p[7].split(',').filter(|x| !x.is_empty()).map(text).collect();
    space.connected = p[8] == "1";
    space.last_text_channel = text_of(p[10]);
    space.last_voice_channel = text_of(p[11]);
    space.color = p[12].parse().unwrap();
    space.public_listing = p[13] == "1";
    space
}

/// O arquivo como os vetores guardam: em hex, ou o resumo ("h" + SHA-256) quando passa de 6000 letras.
fn z(path: &std::path::Path) -> String {
    let bytes = std::fs::read(path).unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    if text.encode_utf16().count() > 6000 { format!("h{}", hex(&Sha256::digest(&bytes))) } else { hex(&bytes) }
}

fn file_hash(path: &std::path::Path) -> String {
    match std::fs::read(path) {
        Ok(bytes) => hex(&Sha256::digest(&bytes)),
        Err(_) => "-".into(),
    }
}

#[test]
#[cfg_attr(windows, ignore = "vetores gerados no Linux: no Windows o JSON indentado quebra linha com \\r\\n")]
fn space_store_matches_csharp() {
    secret::register(Some(Arc::new(Xor)));
    let root = std::env::temp_dir().join(format!("sf-space-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let rows: Vec<Vec<&str>> = VECTORS.lines().map(|l| l.split('\t').collect()).collect();
    let mut store: Option<SpaceStore> = None;
    let mut path = root.clone();
    let (mut scenarios, mut ops) = (0, 0);
    for row in &rows {
        let context = row.iter().map(|f| &f[..f.len().min(80)]).collect::<Vec<_>>().join(" ");
        match row[0] {
            "scenario" => {
                let dir = root.join(row[1]);
                std::fs::create_dir_all(&dir).unwrap();
                path = dir.join("servers.json");
                std::fs::write(&path, unhex(row[2])).unwrap();
                store = Some(SpaceStore::open(&path));
                scenarios += 1;
            }
            "loaded" => {
                let store = store.as_ref().unwrap();
                let invalid = std::fs::read_dir(path.parent().unwrap())
                    .unwrap()
                    .any(|e| e.unwrap().file_name().to_string_lossy().starts_with("servers.json.invalido-"));
                assert_eq!(if invalid { "1" } else { "0" }, row[1], "arquivo inválido? {context}");
                let got: Vec<String> =
                    store.spaces().iter().map(|sp| format!("{}|{}", describe(sp), s(Some(&sp.tag())))).collect();
                assert_eq!(got.join(";"), row.get(2).copied().unwrap_or(""), "{context}");
            }
            "saved" => {
                assert!(store.as_mut().unwrap().save());
                assert_eq!(z(&path), row[1], "arquivo gravado, {context}");
            }
            "add" => {
                let result = store.as_mut().unwrap().add(build(row[1]));
                assert_eq!(s(result.err().as_deref()), row[2], "{context}");
                ops += 1;
            }
            "remove" => {
                let got = store.as_mut().unwrap().remove(Uuid::parse_str(row[1]).unwrap());
                assert_eq!(if got { "1" } else { "0" }, row[2], "{context}");
                ops += 1;
            }
            "move" => {
                store.as_mut().unwrap().move_to(Uuid::parse_str(row[1]).unwrap(), row[2].parse().unwrap());
                ops += 1;
            }
            "findtag" => {
                let got = store.as_ref().unwrap().find_by_tag(&text(row[1])).map_or("-".into(), |sp| sp.id.simple().to_string());
                assert_eq!(got, row[2], "{context}");
                ops += 1;
            }
            "find" => {
                let got = store.as_ref().unwrap().find(Uuid::parse_str(row[1]).unwrap()).map_or("-".into(), describe);
                assert_eq!(got, row[2], "{context}");
                ops += 1;
            }
            "file" => assert_eq!(file_hash(&path), row[1], "arquivo depois de {context}"),
            "final" => {
                assert_eq!(z(&path), row[1], "arquivo no fim, {context}");
                let ids: Vec<String> = store.as_ref().unwrap().spaces().iter().map(|sp| sp.id.simple().to_string()).collect();
                assert_eq!(ids.join(";"), row.get(2).copied().unwrap_or(""));
            }
            other => panic!("linha {other}"),
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(scenarios, 201);
    assert!(ops > 2000);
}
