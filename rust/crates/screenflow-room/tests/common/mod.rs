//! Ajudantes dos testes de compatibilidade: hexa e o formato de texto dos anexos usado pelos programas em C#.
#![allow(dead_code)]

use screenflow_room::attachments::{ChatFile, ChatSticker, ChatVoice};

pub fn lines(vectors: &'static str, tag: &str) -> Vec<Vec<&'static str>> {
    let found: Vec<Vec<&str>> =
        vectors.lines().filter(|l| l.split('\t').next() == Some(tag)).map(|l| l.split('\t').skip(1).collect()).collect();
    assert!(!found.is_empty(), "sem linhas {tag}");
    found
}

pub fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

pub fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

/// Texto em hexa ("-" é nulo).
pub fn s(value: Option<&str>) -> String {
    value.map_or("-".into(), |v| hex(v.as_bytes()))
}

pub fn text_of(field: &str) -> Option<String> {
    (field != "-").then(|| String::from_utf8(unhex(field)).unwrap())
}

pub fn b(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

pub fn k(value: &Option<Vec<u8>>) -> String {
    value.as_ref().map_or("-".into(), |v| hex(v))
}

pub fn key_of(field: &str) -> Option<Vec<u8>> {
    (field != "-").then(|| unhex(field))
}

pub fn file_desc(file: Option<&ChatFile>) -> String {
    let Some(f) = file else { return "-".into() };
    let addresses = f.addresses.as_ref().map(|a| a.join(","));
    format!("{}:{}:{}:{}:{}:{}:{}:{}:{}", f.share, s(Some(&f.name)), f.size, f.hash, f.key, f.port, f.kind, f.duration, s(addresses.as_deref()))
}

pub fn parse_file(desc: &str) -> Option<ChatFile> {
    if desc == "-" {
        return None;
    }
    let p: Vec<&str> = desc.split(':').collect();
    Some(ChatFile {
        share: p[0].into(),
        name: text_of(p[1]).unwrap(),
        size: p[2].parse().unwrap(),
        hash: p[3].into(),
        key: p[4].into(),
        port: p[5].parse().unwrap(),
        kind: p[6].parse().unwrap(),
        duration: p[7].parse().unwrap(),
        addresses: text_of(p[8]).map(|a| if a.is_empty() { Vec::new() } else { a.split(',').map(String::from).collect() }),
    })
}

pub fn voice_desc(voice: Option<&ChatVoice>) -> String {
    let Some(v) = voice else { return "-".into() };
    format!("{}:{}:{}:{}:{}", v.id, v.size, v.duration_ms, hex(&v.waveform), k(&v.key))
}

pub fn parse_voice(desc: &str) -> Option<ChatVoice> {
    if desc == "-" {
        return None;
    }
    let p: Vec<&str> = desc.split(':').collect();
    Some(ChatVoice { id: p[0].into(), size: p[1].parse().unwrap(), duration_ms: p[2].parse().unwrap(), waveform: unhex(p[3]), key: key_of(p[4]) })
}

pub fn sticker_desc(sticker: Option<&ChatSticker>) -> String {
    let Some(x) = sticker else { return "-".into() };
    format!("{}:{}:{}:{}:{}:{}:{}:{}", x.id, x.size, x.width, x.height, b(x.animated), x.audio_ms, s(Some(&x.name)), k(&x.key))
}

pub fn parse_sticker(desc: &str) -> Option<ChatSticker> {
    if desc == "-" {
        return None;
    }
    let p: Vec<&str> = desc.split(':').collect();
    Some(ChatSticker {
        id: p[0].into(),
        size: p[1].parse().unwrap(),
        width: p[2].parse().unwrap(),
        height: p[3].parse().unwrap(),
        animated: p[4] == "1",
        audio_ms: p[5].parse().unwrap(),
        name: text_of(p[6]).unwrap(),
        key: key_of(p[7]),
    })
}

/// Uma lista separada por vírgulas (vazia: nenhum item).
pub fn list(text: &str) -> Vec<&str> {
    if text.is_empty() { Vec::new() } else { text.split(',').collect() }
}
