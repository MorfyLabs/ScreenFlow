//! O servidor dedicado conferido com a versão em C# 1.8.5 (vetores de `csharp-dedicated-1.8.5.txt`).

mod common;
use common::*;

use std::collections::HashMap;

use screenflow_server::options::{self, ServerCommandLine, ServerOptions};

const VECTORS: &str = include_str!("data/csharp-dedicated-1.8.5.txt");

fn first(tag: &str) -> String {
    text_of(lines(VECTORS, tag)[0][0]).unwrap()
}

fn unix_separators(path: &str) -> String {
    if cfg!(windows) { path.replace('\\', "/") } else { path.to_string() }
}

/// No Linux o .NET grava o JSON com "\n"; no Windows, com "\r\n" (os dois lados usam a quebra do sistema).
fn unix_newlines(bytes: Vec<u8>) -> Vec<u8> {
    if !cfg!(windows) {
        return bytes;
    }
    let mut out = Vec::with_capacity(bytes.len());
    for (i, b) in bytes.iter().enumerate() {
        if !(*b == b'\r' && bytes.get(i + 1) == Some(&b'\n')) {
            out.push(*b);
        }
    }
    out
}

fn opts(x: &ServerOptions) -> String {
    [
        s(Some(&x.name)),
        x.bind_address.to_string(),
        x.control_port.to_string(),
        x.media_port.to_string(),
        x.room_port.to_string(),
        s(x.password.as_deref()),
        x.max_streams.to_string(),
        x.max_viewers_per_stream.to_string(),
        x.max_members.to_string(),
        // Os casos vêm do .NET no Linux: no Windows o caminho completo sai com "\\" (como o .NET de lá faz).
        s(x.data_directory.as_ref().map(|d| unix_separators(&d.to_string_lossy())).as_deref()),
    ]
    .join("\t")
}

fn env_of(field: &str) -> HashMap<String, String> {
    field.split(',').filter(|e| !e.is_empty()).map(|e| {
        let (k, v) = e.split_once('=').unwrap();
        (k.to_string(), text_of(v).unwrap())
    }).collect()
}

#[test]
fn command_line_matches_csharp() {
    let machine = first("machine");
    let cwd = first("cwd");
    let mut checked = 0;
    for f in lines(VECTORS, "cmd") {
        let (count, list) = f[0].split_once(':').unwrap();
        let args: Vec<String> = if count == "0" { Vec::new() } else { list.split(',').map(|a| text_of(a).unwrap()).collect() };
        let env = env_of(f[1]);
        let default = text_of(f[2]).unwrap();
        let c = ServerCommandLine::parse_with(&args, |k| env.get(k).cloned(), &default, &machine, |p| {
            (!p.is_empty() && !p.contains('\0')).then(|| options::full_path_from(p, &cwd).into())
        });
        if f[3] == "exc" {
            // O C# cai com um erro não tratado (pasta vazia ou com \0); aqui vira uma mensagem.
            assert!(c.error.as_deref().is_some_and(|e| e.starts_with("Pasta inválida")), "{args:?} {env:?}: {c:?}");
            continue;
        }
        let got = format!("{}\t{}\t{}\t{}\t{}", b(c.show_help), b(c.show_version), b(c.verbose), s(c.error.as_deref()),
            if c.error.is_none() { opts(&c.options) } else { "-".into() });
        assert_eq!(got, f[3..].join("\t"), "{args:?} {env:?}");
        checked += 1;
    }
    assert!(checked > 2000);
}

/// A ajuda da 1.8.5, com a versão de agora: só o número muda.
fn help() -> String {
    let text = first("help");
    assert!(text.starts_with("Servidor ScreenFlow 1.8.5:"));
    // (2.1.2) Sem `--max-assistindo`, o programa do servidor passou a aceitar 1000 (antes 64).
    assert!(text.contains("(padrão: 64)"));
    text.replacen("1.8.5", options::DISPLAY_VERSION, 1).replacen("(padrão: 64)", "(padrão: 1000)", 1)
}

#[test]
fn defaults_and_help_match_csharp() {
    let home = first("home");
    if cfg!(windows) {
        // No Windows o .NET usa a pasta de dados do app (LOCALAPPDATA), sem XDG nem HOME: os casos do Linux não valem.
        let root = std::env::temp_dir().join("screenflow-defdir").display().to_string();
        let local = |k: &str| (k == "LOCALAPPDATA").then(|| root.clone());
        assert_eq!(options::default_data_directory(local), format!("{root}\\ScreenFlow\\servidor"));
        assert_eq!(options::help_text(), help());
        return;
    }
    for f in lines(VECTORS, "defdir") {
        let env = env_of(f[0]);
        if env.is_empty() && std::env::var("HOME").ok().as_deref() != Some(home.as_str()) {
            continue; // o C# rodou com outra pasta pessoal
        }
        assert_eq!(s(Some(&options::default_data_directory(|k| env.get(k).cloned()))), f[1], "{env:?}");
    }
    assert_eq!(options::help_text(), help());
    assert_eq!(options::machine_name(), first("machine"));
}

#[test]
fn normalized_options_match_csharp() {
    let machine = first("machine");
    for f in lines(VECTORS, "norm") {
        let mut x = ServerOptions::new(&machine);
        x.name = text_of(f[0]).unwrap_or_default();
        x.password = text_of(f[1]);
        x.control_port = f[2].parse().unwrap();
        x.media_port = f[3].parse().unwrap();
        x.room_port = f[4].parse().unwrap();
        x.max_streams = f[5].parse().unwrap();
        x.max_viewers_per_stream = f[6].parse().unwrap();
        x.max_members = f[7].parse().unwrap();
        let n = x.normalized(&machine);
        // (2.1.2) O teto de pessoas assistindo subiu de 256 para 1000.
        let mut expected: Vec<String> = f[8..].iter().map(ToString::to_string).collect();
        let asked: i32 = f[6].parse().unwrap();
        if asked > 256 {
            expected[7] = asked.min(1000).to_string();
        }
        assert_eq!(format!("{}\t{}", opts(&n), b(n.has_password())), expected.join("\t"), "{f:?}");
    }
}

// ───────────────────────── Canais ─────────────────────────

use screenflow_room::channels::{RoomChannel, RoomChannelKind};
use screenflow_room::server::RoomChannelOperation;
use screenflow_server::channel_store::{self, ChannelStore};

fn chan(c: &RoomChannel) -> String {
    format!("{}:{}", c.kind as u8, s(Some(&c.name)))
}

fn all(list: &[RoomChannel]) -> String {
    list.iter().map(chan).collect::<Vec<_>>().join(",")
}

fn parse_chan(field: &str) -> Option<RoomChannel> {
    let (kind, name) = field.split_once(':')?;
    Some(RoomChannel::new(RoomChannelKind::from_byte(kind.parse().unwrap()).unwrap(), text_of(name).unwrap()))
}

const NAMES: [&str; 24] = ["geral", "Geral", "GERAL", "jogos", "Jogos", "Música", "musica", "MUSICA", "filmes", " filmes ", "a", "b", "c", "", "  ",
    "😀", "x\u{200B}y", "nome bem comprido demais para um canal", "İstanbul", "ıi", "ẞ", "ss", "Ä", "a\u{0308}"];

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("sf-ded-rs-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn channel_store_matches_csharp() {
    let root = temp_dir("canais");
    let cops = lines(VECTORS, "cop");
    let mut at = 0;
    for f in lines(VECTORS, "cfile") {
        let sc = f[0];
        let dir = root.join(format!("c{sc}"));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("canais.json");
        let store = ChannelStore::new(Some(file.clone()));
        while at < cops.len() && cops[at][0] == sc {
            let o = &cops[at];
            at += 1;
            let channel = parse_chan(o[2]).unwrap();
            let renamed = parse_chan(o[3]);
            let problem = match RoomChannelOperation::from_byte(o[1].parse().unwrap()) {
                Some(op) => store.apply(op, &channel, renamed.as_ref()),
                None => Some(channel_store::UNKNOWN_OPERATION.to_string()),
            };
            assert_eq!(s(problem.as_deref()), o[4], "{o:?}");
            assert_eq!(all(&store.all()), o[5], "{o:?}");
            let probes: Vec<&str> = o[6].split(',').collect();
            for (i, name) in NAMES.iter().take(10).enumerate() {
                assert_eq!(s(store.current_text_name(Some(name)).as_deref()), probes[i], "{o:?} {name}");
            }
        }
        let read = |p: &std::path::Path| std::fs::read(p).map(|b| hex(&unix_newlines(b))).unwrap_or_else(|_| "-".into());
        assert_eq!(read(&file), f[1], "canais.json {sc}");
        assert_eq!(read(&dir.join("canais-renomeados.json")), f[2], "renomeados {sc}");
        let again = ChannelStore::new(Some(file));
        assert_eq!(all(&again.all()), f[3]);
        let probes: Vec<String> = NAMES.iter().map(|n| n.to_string()).chain((0..70).map(|z| format!("canal{z}"))).collect();
        let expected: Vec<&str> = f[4].split(',').collect();
        for (p, e) in probes.iter().zip(expected) {
            assert_eq!(s(again.current_text_name(Some(p)).as_deref()), e, "{sc} {p}");
        }
    }
    assert_eq!(at, cops.len());
    let memory = ChannelStore::new(None);
    let c = &lines(VECTORS, "cnull")[0];
    assert_eq!(s(memory.current_text_name(None).as_deref()), c[0]);
    assert_eq!(s(memory.current_text_name(Some("x")).as_deref()), c[1]);
    assert!(memory.apply(RoomChannelOperation::Create, &RoomChannel::new(RoomChannelKind::Text, "x"), None).is_none());
    assert_eq!(c[2], "");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn saved_channel_files_read_like_csharp() {
    let dir = temp_dir("json");
    let probes = ["velho", "Velho", "VELHO", "Velho Nome", "velho nome", "a", "geral", "Musica", "", "canal0", "canal5", "canal69", "\u{FFFD}", "1"];
    let cf = dir.join("canais.json");
    let rf = dir.join("canais-renomeados.json");
    for f in lines(VECTORS, "cload") {
        let _ = std::fs::remove_file(&cf);
        let _ = std::fs::remove_file(&rf);
        let content = text_of(f[1]).unwrap();
        if f[0] == "c" {
            std::fs::write(&cf, &content).unwrap();
        } else {
            std::fs::write(&cf, "[]").unwrap();
            std::fs::write(&rf, &content).unwrap();
        }
        let store = ChannelStore::new(Some(cf.clone()));
        assert_eq!(all(&store.all()), f[2], "{content:?}");
        let got: Vec<String> = probes.iter().map(|p| s(store.current_text_name(Some(p)).as_deref())).collect();
        assert_eq!(got.join(","), f[3], "{content:?}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

// ───────────────────────── Cache de vídeo ─────────────────────────

use screenflow_protocol::media::{MediaHeader, MediaPacketType};
use screenflow_server::track_cache::RelayTrackCache;

#[test]
fn track_cache_matches_csharp() {
    let mut cache: Option<RelayTrackCache> = None;
    let mut count = 0;
    for line in VECTORS.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "rnew" => {
                let data = MediaPacketType::from_u8(f[3].parse().unwrap()).unwrap();
                cache = Some(RelayTrackCache::new(f[2].parse().unwrap(), data));
            }
            "rstore" => {
                let c = cache.as_ref().unwrap();
                let ok = match MediaPacketType::from_u8(f[1].parse().unwrap()) {
                    Some(kind) => {
                        let header = MediaHeader {
                            kind,
                            packet_number: f[2].parse().unwrap(),
                            frame_id: f[3].parse().unwrap(),
                            index: f[4].parse().unwrap(),
                            count: f[5].parse().unwrap(),
                            fec_group_size: f[6].parse().unwrap(),
                            flags: f[7].parse().unwrap(),
                            timestamp_us: f[8].parse().unwrap(),
                            payload_length: f[9].parse().unwrap(),
                        };
                        c.store(&header, &unhex(f[10]))
                    }
                    None => false,
                };
                assert_eq!((b(ok), c.frames().to_string()), (f[11], f[12].to_string()), "{line}");
                count += 1;
            }
            "rfind" => {
                let c = cache.as_ref().unwrap();
                let frame: u32 = f[1].parse().unwrap();
                let wanted: Vec<u16> = f[2].split(',').filter(|w| !w.is_empty()).map(|w| w.parse().unwrap()).collect();
                let r = c.find(frame, &wanted);
                let found: Vec<String> = r.found.iter().map(|p| {
                    let h = &p.header;
                    format!("{}/{}/{}/{}/{}/{}/{}/{}/{}/{}", h.kind as u8, h.packet_number, h.frame_id, h.index, h.count, h.fec_group_size, h.flags,
                        h.timestamp_us, h.payload_length, hex(&p.payload))
                }).collect();
                let found = if found.is_empty() { "-".to_string() } else { found.join(",") };
                let missing = if r.missing.is_empty() { "-".to_string() } else { r.missing.iter().map(|m| m.to_string()).collect::<Vec<_>>().join(",") };
                let has: Vec<&str> = (-1..9).map(|z| b(c.has(frame, z))).collect();
                assert_eq!(format!("{found}\t{missing}\t{}\t{}", b(r.unknown), has.join(",")), f[3..].join("\t"), "{line}");
                count += 1;
            }
            _ => {}
        }
    }
    assert!(count > 10_000);
}

#[test]
fn renaming_back_and_forth_matches_csharp() {
    let dir = temp_dir("fixo");
    let store = ChannelStore::new(Some(dir.join("canais.json")));
    for f in lines(VECTORS, "cfix") {
        let channel = parse_chan(f[1]).unwrap();
        let renamed = parse_chan(f[2]);
        let problem = store.apply(RoomChannelOperation::from_byte(f[0].parse().unwrap()).unwrap(), &channel, renamed.as_ref());
        assert_eq!(s(problem.as_deref()), f[3], "{f:?}");
        assert_eq!(all(&store.all()), f[4], "{f:?}");
        let probes: Vec<String> = ["a", "b", "c", "d", "e"].iter().map(|p| s(store.current_text_name(Some(p)).as_deref())).collect();
        assert_eq!(probes.join(","), f[5], "{f:?}");
    }
    let _ = std::fs::remove_dir_all(dir);
}
