//! O chat guardado na pasta, comparado com o ScreenFlow 1.8.5 em C#: os mesmos arquivos byte a byte (BOM, cabeçalho
//! do dia, linhas do texto e do JSON) e as mesmas mensagens ao abrir de novo.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{hex, key_of, lines, parse_file, parse_sticker, parse_voice, s, sticker_desc, text_of, unhex, voice_desc, file_desc};
use screenflow_room::archive::{self, ChatArchive, LocalTime};
use screenflow_room::attachments::ChatReply;
use screenflow_room::packet::{ChatImage, RoomChatMessage};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-archive-1.8.5.txt");

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sf-archive-{name}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn reply_desc(reply: Option<&ChatReply>) -> String {
    let Some(r) = reply else { return "-".into() };
    format!("{}:{}:{}:{}", r.author_id.simple(), r.message_id, s(Some(&r.author_name)), s(Some(&r.snippet)))
}

fn parse_reply(desc: &str) -> Option<ChatReply> {
    if desc == "-" {
        return None;
    }
    let p: Vec<&str> = desc.split(':').collect();
    Some(ChatReply {
        author_id: p[0].parse().unwrap(),
        message_id: p[1].parse().unwrap(),
        author_name: text_of(p[2]).unwrap(),
        snippet: text_of(p[3]).unwrap(),
    })
}

fn msg(m: &RoomChatMessage) -> String {
    let image = m.image.as_ref().map_or("-".into(), |i| format!("{}:{}:{}:{}", i.id, i.size, i.width, i.height));
    [
        m.author_id.simple().to_string(),
        s(Some(&m.author_name)),
        m.message_id.to_string(),
        m.time_ms.to_string(),
        s(Some(&m.text)),
        s(m.channel.as_deref()),
        image,
        file_desc(m.file.as_ref()),
        voice_desc(m.voice.as_ref()),
        sticker_desc(m.sticker.as_ref()),
        reply_desc(m.reply.as_ref()),
        if m.history { "1" } else { "0" }.into(),
    ]
    .join("~")
}

fn parse_msg(desc: &str) -> RoomChatMessage {
    let p: Vec<&str> = desc.split('~').collect();
    let image = (p[6] != "-").then(|| {
        let i: Vec<&str> = p[6].split(':').collect();
        ChatImage { id: i[0].into(), size: i[1].parse().unwrap(), width: i[2].parse().unwrap(), height: i[3].parse().unwrap() }
    });
    RoomChatMessage {
        edited: false,
        author_id: p[0].parse().unwrap(),
        author_name: text_of(p[1]).unwrap(),
        message_id: p[2].parse().unwrap(),
        time_ms: p[3].parse().unwrap(),
        text: text_of(p[4]).unwrap(),
        channel: text_of(p[5]),
        image,
        file: parse_file(p[7]),
        voice: parse_voice(p[8]),
        sticker: parse_sticker(p[9]),
        reply: parse_reply(p[10]),
        history: p[11] == "1",
        forwarded: false,
    }
}

/// Todos os arquivos da pasta, com o caminho relativo em "/" e em ordem ordinal (como o gerador em C#).
fn dump(tag: &str, root: &Path) -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() { walk(&path, out) } else { out.push(path) }
        }
    }
    let mut files = Vec::new();
    walk(root, &mut files);
    let mut named: Vec<(String, PathBuf)> = files
        .into_iter()
        .map(|p| (p.strip_prefix(root).unwrap().components().map(|c| c.as_os_str().to_str().unwrap()).collect::<Vec<_>>().join("/"), p))
        .collect();
    named.sort_by(|a, b| a.0.cmp(&b.0));
    named.into_iter().map(|(name, path)| format!("{tag}\t{}\t{}", s(Some(&name)), hex(&fs::read(path).unwrap()))).collect()
}

/// As linhas do gerador agrupadas por cenário (cada um começa na tag dada).
fn scenarios(start: &str) -> Vec<Vec<Vec<&'static str>>> {
    let mut out: Vec<Vec<Vec<&'static str>>> = Vec::new();
    for line in VECTORS.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields[0] == start {
            out.push(Vec::new());
        }
        if let Some(last) = out.last_mut() {
            last.push(fields);
        }
    }
    assert!(!out.is_empty());
    out
}

fn loaded(messages: &[RoomChatMessage]) -> String {
    messages.iter().map(msg).collect::<Vec<_>>().join("\u{1}")
}

#[test]
#[cfg_attr(windows, ignore = "vetores gerados no Linux: no Windows o texto do dia quebra linha com \\r\\n")]
fn written_folder_matches_csharp() {
    for (n, scenario) in scenarios("scenario").into_iter().enumerate() {
        let offset: i32 = scenario[0][1].parse().unwrap();
        let root = temp_dir(&format!("w{n}"));
        let chat = ChatArchive::with_local_time(&root, move |ms| LocalTime::with_offset(ms, offset)).unwrap();
        let mut expected_files = Vec::new();
        let mut expected_loaded = None;
        for f in &scenario[1..] {
            match f[0] {
                "add" => chat.add(&parse_msg(f[1]), key_of(f[2])),
                "delete" => chat.delete(f[1].parse().unwrap(), f[2].parse().unwrap(), f[3].parse().unwrap()),
                "media" => {
                    let data = unhex(f[3]);
                    match f[1] {
                        "0" => chat.add_voice(f[2], data),
                        "1" => chat.add_sticker(f[2], data),
                        _ => chat.add_image(f[2], data),
                    }
                }
                "file" => expected_files.push(f.join("\t")),
                "loaded" => expected_loaded = Some((f[1].parse::<usize>().unwrap(), f[2])),
                _ => {}
            }
        }
        assert!(chat.flush(Duration::from_secs(30)));
        assert_eq!(chat.error(), None);
        drop(chat);
        let files = dump("file", &root);
        assert_eq!(files.len(), expected_files.len(), "cenário {n}: quantos arquivos");
        for (got, want) in files.iter().zip(&expected_files) {
            if got != want {
                let text = |l: &str| l.split('\t').map(|f| String::from_utf8_lossy(&unhex(f)).into_owned()).collect::<Vec<_>>().join(" | ");
                let (g, w) = (text(&got[5..]), text(&want[5..]));
                let at = g.chars().zip(w.chars()).take_while(|(a, b)| a == b).count();
                let around = |x: &str| x.chars().skip(at.saturating_sub(200)).take(400).collect::<String>();
                panic!("cenário {n} em {at}\n rust: {}\n   c#: {}", around(&g), around(&w));
            }
        }
        let (max, want) = expected_loaded.unwrap();
        let again = ChatArchive::new(&root).unwrap();
        assert_eq!(loaded(&again.load_recent(max)), want, "cenário {n}: ao abrir");
        drop(again);
        fs::remove_dir_all(&root).unwrap();
    }
}

#[test]
fn loading_crafted_files_matches_csharp() {
    let mut opened = 0;
    for (n, scenario) in scenarios("load").into_iter().enumerate() {
        let max: usize = scenario[0][1].parse().unwrap();
        let root = temp_dir(&format!("r{n}"));
        let mut result = None;
        for f in &scenario[1..] {
            match f[0] {
                "lfile" => {
                    let path = root.join(text_of(f[1]).unwrap());
                    fs::create_dir_all(path.parent().unwrap()).unwrap();
                    fs::write(path, unhex(f[2])).unwrap();
                }
                "lresult" => result = Some(f[1]),
                _ => {}
            }
        }
        let want = result.unwrap();
        assert!(!want.starts_with('!'), "o C# falhou no cenário {n}");
        let chat = ChatArchive::new(&root).unwrap();
        let got = loaded(&chat.load_recent(max));
        if !got.is_empty() {
            opened += 1;
        }
        for (g, w) in got.split('\u{1}').zip(want.split('\u{1}')) {
            assert_eq!(g, w, "cenário {n}");
        }
        assert_eq!(got, want, "cenário {n}");
        drop(chat);
        fs::remove_dir_all(&root).unwrap();
    }
    assert!(opened > 20);
}

#[test]
fn safe_names_match_csharp() {
    for f in lines(VECTORS, "safe") {
        assert_eq!(s(Some(&archive::safe_name(&text_of(f[0]).unwrap()))), f[1], "{}", f[0]);
    }
}

#[test]
fn media_round_trip() {
    let root = temp_dir("media");
    let chat = ChatArchive::new(&root).unwrap();
    let data = b"voz de teste".to_vec();
    let id = screenflow_room::blob::id_of(&data);
    chat.add_voice(&id, data.clone());
    chat.add_sticker(&id, data.clone());
    chat.add_image(&id, data.clone());
    chat.add_voice(&screenflow_room::blob::id_of(b"outro"), data.clone());
    assert!(chat.flush(Duration::from_secs(30)));
    assert_eq!(chat.read_voice(&id), Some(data.clone()));
    assert_eq!(chat.read_sticker(&id), Some(data.clone()));
    assert_eq!(chat.read_image(&id), Some(data));
    assert_eq!(chat.read_voice(&screenflow_room::blob::id_of(b"outro")), None);
    drop(chat);
    fs::remove_dir_all(&root).unwrap();
}
