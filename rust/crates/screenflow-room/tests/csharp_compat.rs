//! Confere com a saída da versão em C# (ScreenFlow 1.8.5): limpeza de nomes e textos, nomes de arquivos, tamanhos em
//! português, os anexos do chat e os pacotes da sala (presença, chat, voz, arquivos, sala privada), inclusive a leitura
//! de pacotes estragados de propósito.

use std::net::IpAddr;

use screenflow_protocol::control::StreamMode;
use screenflow_room::attachments::{self, ChatFile, ChatReply, ChatSticker, ChatVoice};
use screenflow_room::blob::RoomBlobRef;
use screenflow_room::channels::{self, RoomChannel, RoomChannelKind};
use screenflow_room::packet::{self, ChatImage, PresenceFlags, RoomChatMessage, RoomPacketType, RoomPresence};
use screenflow_room::status::{self, UserStatus};
use screenflow_room::{files, text};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-room-1.8.5.txt");

fn lines(tag: &str) -> Vec<Vec<&'static str>> {
    let found: Vec<Vec<&str>> =
        VECTORS.lines().filter(|l| l.split('\t').next() == Some(tag)).map(|l| l.split('\t').skip(1).collect()).collect();
    assert!(!found.is_empty(), "sem linhas {tag}");
    found
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

/// Texto em hexa ("-" é nulo).
fn s(value: Option<&str>) -> String {
    value.map_or("-".into(), |v| hex(v.as_bytes()))
}

fn text_of(field: &str) -> Option<String> {
    (field != "-").then(|| String::from_utf8(unhex(field)).unwrap())
}

fn b(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

fn k(value: &Option<Vec<u8>>) -> String {
    value.as_ref().map_or("-".into(), |v| hex(v))
}

fn key_of(field: &str) -> Option<Vec<u8>> {
    (field != "-").then(|| unhex(field))
}

#[test]
fn text_cleaning_matches_csharp() {
    let mut failures = Vec::new();
    for f in lines("text") {
        let raw = text_of(f[0]).unwrap();
        let input = Some(raw.as_str());
        let got = [
            s(Some(&text::clean_name(input))),
            s(Some(&text::clean_text(input, packet::MAX_TEXT_LENGTH))),
            s(Some(&files::clean(input))),
            s(Some(&attachments::sticker_clean_name(input))),
            s(Some(&attachments::reply_snippet(input))),
            s(Some(&channels::clean_name(RoomChannelKind::Text, input))),
            s(Some(&channels::clean_name(RoomChannelKind::Voice, input))),
            s(Some(&status::clean_custom(input))),
            s(Some(&files::extension(&raw))),
            b(files::is_dangerous(&raw)).into(),
            (files::kind_of(&raw) as u8).to_string(),
        ];
        for (i, value) in got.iter().enumerate() {
            if *value != f[i + 1] {
                failures.push(format!("campo {i} de {:?}: rust {:?} c# {:?}", raw, text_of(value), text_of(f[i + 1])));
            }
        }
    }
    assert!(failures.is_empty(), "{} diferenças:\n{}", failures.len(), failures[..failures.len().min(20)].join("\n"));
}

#[test]
fn sizes_clocks_and_summaries_match_csharp() {
    for f in lines("size") {
        assert_eq!(s(Some(&files::size_text(f[0].parse().unwrap()))), f[1], "tamanho {}", f[0]);
    }
    for f in lines("clock") {
        assert_eq!(s(Some(&attachments::voice_note::clock(f[0].parse().unwrap()))), f[1], "relógio {}", f[0]);
    }
    for f in lines("describe") {
        assert_eq!(s(Some(&attachments::sticker::describe(f[0] == "1", f[1].parse().unwrap()))), f[2]);
    }
    for f in lines("summary") {
        let mode = StreamMode::from_i64(f[0].parse().unwrap()).unwrap();
        assert_eq!(s(Some(&packet::stream_summary(mode, f[1] == "1", f[2] == "1"))), f[3]);
    }
}

// ───────────────── anexos ─────────────────

fn file_desc(file: Option<&ChatFile>) -> String {
    let Some(f) = file else { return "-".into() };
    let addresses = f.addresses.as_ref().map(|a| a.join(","));
    format!(
        "{}:{}:{}:{}:{}:{}:{}:{}:{}",
        f.share,
        s(Some(&f.name)),
        f.size,
        f.hash,
        f.key,
        f.port,
        f.kind,
        f.duration,
        s(addresses.as_deref())
    )
}

fn parse_file(desc: &str) -> Option<ChatFile> {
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

fn voice_desc(voice: Option<&ChatVoice>) -> String {
    let Some(v) = voice else { return "-".into() };
    format!("{}:{}:{}:{}:{}", v.id, v.size, v.duration_ms, hex(&v.waveform), k(&v.key))
}

fn parse_voice(desc: &str) -> Option<ChatVoice> {
    if desc == "-" {
        return None;
    }
    let p: Vec<&str> = desc.split(':').collect();
    Some(ChatVoice { id: p[0].into(), size: p[1].parse().unwrap(), duration_ms: p[2].parse().unwrap(), waveform: unhex(p[3]), key: key_of(p[4]) })
}

fn sticker_desc(sticker: Option<&ChatSticker>) -> String {
    let Some(x) = sticker else { return "-".into() };
    format!("{}:{}:{}:{}:{}:{}:{}:{}", x.id, x.size, x.width, x.height, b(x.animated), x.audio_ms, s(Some(&x.name)), k(&x.key))
}

fn parse_sticker(desc: &str) -> Option<ChatSticker> {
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

fn reply_desc(reply: Option<&ChatReply>) -> String {
    let Some(r) = reply else { return "-".into() };
    format!("{}:{}:{}:{}", r.author_id, r.message_id, s(Some(&r.author_name)), s(Some(&r.snippet)))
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

fn encoded(value: Option<Vec<u8>>) -> String {
    value.map_or("-".into(), |v| hex(&v))
}

#[test]
fn attachments_match_csharp() {
    for f in lines("file") {
        let file = parse_file(f[0]).unwrap();
        assert_eq!(b(file.is_valid()), f[1], "válido {}", f[0]);
        assert_eq!(s(Some(&file.placeholder())), f[2]);
        assert_eq!(encoded(attachments::encode_file(&file)), f[3], "arquivo {}", f[0]);
    }
    for f in lines("voice") {
        let voice = parse_voice(f[0]).unwrap();
        assert_eq!(s(Some(&voice.placeholder())), f[2]);
        assert_eq!(encoded(attachments::encode_voice(&voice, f[1] == "1")), f[3], "voz {}", f[0]);
    }
    for f in lines("sticker") {
        let sticker = parse_sticker(f[0]).unwrap();
        assert_eq!(s(Some(&sticker.placeholder())), f[2]);
        assert_eq!(encoded(attachments::encode_sticker(&sticker, f[1] == "1")), f[3], "figurinha {}", f[0]);
    }
    for f in lines("reply") {
        let reply = parse_reply(f[0]).unwrap();
        assert_eq!(hex(&attachments::encode_reply(&reply)), f[1], "resposta {}", f[0]);
    }
}

#[test]
fn damaged_attachments_read_like_csharp() {
    type Reader = fn(&[u8]) -> String;
    let checks: [(&str, Reader); 6] = [
        ("readfile", |v| file_desc(attachments::decode_file(v).as_ref())),
        ("readvoice", |v| voice_desc(attachments::decode_voice(v, false).as_ref())),
        ("readvoicekey", |v| voice_desc(attachments::decode_voice(v, true).as_ref())),
        ("readsticker", |v| sticker_desc(attachments::decode_sticker(v, false).as_ref())),
        ("readstickerkey", |v| sticker_desc(attachments::decode_sticker(v, true).as_ref())),
        ("readreply", |v| reply_desc(attachments::decode_reply(v).as_ref())),
    ];
    for (tag, read) in checks {
        for f in lines(tag) {
            assert_eq!(read(&unhex(f[0])), f[1], "{tag} {}", f[0]);
        }
    }
}

// ───────────────── pacotes ─────────────────

fn addr(address: Option<&IpAddr>) -> String {
    address.map_or("-".into(), |a| a.to_string())
}

fn presence_desc(p: &RoomPresence) -> String {
    [
        s(Some(&p.name)),
        s(Some(&p.version)),
        p.flags.0.to_string(),
        (p.live_mode as u8).to_string(),
        p.viewers.to_string(),
        p.control_port.to_string(),
        addr(p.live_address.as_ref()),
        p.sequence.to_string(),
        p.avatar.as_ref().map_or("-".into(), |a| format!("{}:{}", a.id, a.size)),
        s(p.voice_channel.as_deref()),
        p.channels.as_ref().map_or("-".into(), |c| c.iter().map(|c| format!("{}:{}", c.kind as u8, s(Some(&c.name)))).collect::<Vec<_>>().join(",")),
        p.exchange_key.clone().unwrap_or("-".into()),
        p.identity_key.clone().unwrap_or("-".into()),
        p.live_addresses.as_ref().map_or("-".into(), |a| a.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(",")),
        p.signing_key.clone().unwrap_or("-".into()),
        (p.status as u8).to_string(),
        s(p.activity.as_deref()),
        s(p.custom_status.as_deref()),
    ]
    .join("|")
}

fn opt(field: &str) -> Option<String> {
    (field != "-").then(|| field.to_string())
}

fn list<T>(field: &str, item: impl Fn(&str) -> T) -> Option<Vec<T>> {
    if field == "-" {
        return None;
    }
    Some(if field.is_empty() { Vec::new() } else { field.split(',').map(item).collect() })
}

fn parse_presence(desc: &str) -> RoomPresence {
    let p: Vec<&str> = desc.split('|').collect();
    let mut presence = RoomPresence::new(text_of(p[0]).unwrap(), text_of(p[1]).unwrap(), PresenceFlags(p[2].parse().unwrap()));
    presence.live_mode = StreamMode::from_i64(p[3].parse().unwrap()).unwrap();
    presence.viewers = p[4].parse().unwrap();
    presence.control_port = p[5].parse().unwrap();
    presence.live_address = opt(p[6]).map(|a| a.parse().unwrap());
    presence.sequence = p[7].parse().unwrap();
    presence.avatar = opt(p[8]).map(|a| {
        let (id, size) = a.split_once(':').unwrap();
        RoomBlobRef { id: id.into(), size: size.parse().unwrap() }
    });
    presence.voice_channel = text_of(p[9]);
    presence.channels = list(p[10], |c| {
        let (kind, name) = c.split_once(':').unwrap();
        RoomChannel::new(RoomChannelKind::from_byte(kind.parse().unwrap()).unwrap(), text_of(name).unwrap())
    });
    presence.exchange_key = opt(p[11]);
    presence.identity_key = opt(p[12]);
    presence.live_addresses = list(p[13], |a| a.parse().unwrap());
    presence.signing_key = opt(p[14]);
    presence.status = UserStatus::from_byte(p[15].parse().unwrap());
    presence.activity = text_of(p[16]);
    presence.custom_status = text_of(p[17]);
    presence
}

fn chat_desc(m: &RoomChatMessage) -> String {
    [
        m.author_id.to_string(),
        s(Some(&m.author_name)),
        m.message_id.to_string(),
        m.time_ms.to_string(),
        s(Some(&m.text)),
        b(m.history).into(),
        m.image.as_ref().map_or("-".into(), |i| format!("{}:{}:{}:{}", i.id, i.size, i.width, i.height)),
        s(m.channel.as_deref()),
        file_desc(m.file.as_ref()),
        voice_desc(m.voice.as_ref()),
        sticker_desc(m.sticker.as_ref()),
        reply_desc(m.reply.as_ref()),
    ]
    .join("|")
}

fn parse_chat(desc: &str) -> RoomChatMessage {
    let p: Vec<&str> = desc.split('|').collect();
    let mut message =
        RoomChatMessage::new(p[0].parse().unwrap(), text_of(p[1]).unwrap(), p[2].parse().unwrap(), p[3].parse().unwrap(), text_of(p[4]).unwrap());
    message.history = p[5] == "1";
    message.image = opt(p[6]).map(|i| {
        let q: Vec<&str> = i.split(':').collect();
        ChatImage { id: q[0].into(), size: q[1].parse().unwrap(), width: q[2].parse().unwrap(), height: q[3].parse().unwrap() }
    });
    message.channel = text_of(p[7]);
    message.file = parse_file(p[8]);
    message.voice = parse_voice(p[9]);
    message.sticker = parse_sticker(p[10]);
    message.reply = parse_reply(p[11]);
    message
}

fn joined<T: ToString>(items: &[T]) -> String {
    items.iter().map(T::to_string).collect::<Vec<_>>().join(",")
}

/// A leitura de um pacote, no mesmo formato do programa em C#.
fn read(data: &[u8]) -> String {
    let Some((kind, sender)) = packet::read_header(data) else { return "-".into() };
    let body = packet::body(data);
    let what = match kind {
        RoomPacketType::Presence => packet::read_presence(body).map_or("-".into(), |p| presence_desc(&p)),
        RoomPacketType::Chat => packet::read_chat(body).map_or("-".into(), |m| chat_desc(&m)),
        RoomPacketType::ChatAck => packet::read_chat_ack(body).map_or("-".into(), |(a, id)| format!("{a}:{id}")),
        RoomPacketType::Voice => packet::read_voice(body)
            .map_or("-".into(), |v| format!("{}:{}:{}:{}", v.sequence, v.level, hex(v.current), hex(v.previous))),
        RoomPacketType::BlobRequest => packet::read_blob_request(body).map_or("-".into(), |(id, missing)| format!("{id}:{}", joined(&missing))),
        RoomPacketType::BlobChunk => {
            packet::read_blob_chunk(body).map_or("-".into(), |c| format!("{}:{}:{}:{}", c.id, c.size, c.index, hex(c.data)))
        }
        RoomPacketType::Rekey => packet::read_rekey(body)
            .map_or("-".into(), |r| format!("{}:{}:{}:{}", r.recipient, r.epoch, r.sender_public_key, hex(&r.wrapped))),
        RoomPacketType::Roster => packet::read_roster(body).map_or("-".into(), |(only, members)| format!("{}:{}", b(only), joined(&members))),
        _ => "?".into(),
    };
    format!("{}:{sender}:{what}", kind as u8)
}

fn check(tag: &str, build: impl Fn(Uuid, &str) -> Vec<u8>) {
    for f in lines(tag) {
        let sender: Uuid = f[0].parse().unwrap();
        let (input, packet, reading) = if f.len() == 4 { (f[1], f[2], f[3]) } else { ("", f[1], f[2]) };
        assert_eq!(hex(&build(sender, input)), packet, "{tag} {input}");
        assert_eq!(read(&unhex(packet)), reading, "leitura {tag} {input}");
    }
}

#[test]
fn packets_match_csharp() {
    check("presence", |sender, input| packet::presence(sender, &parse_presence(input)));
    check("chat", |sender, input| packet::chat(sender, &parse_chat(input)));
    check("chatack", |sender, input| {
        let (author, id) = input.split_once(':').unwrap();
        packet::chat_ack(sender, author.parse().unwrap(), id.parse().unwrap())
    });
    check("voicepkt", |sender, input| {
        let p: Vec<&str> = input.split(':').collect();
        packet::voice(sender, p[0].parse().unwrap(), p[1].parse().unwrap(), &unhex(p[2]), &unhex(p[3])).unwrap()
    });
    check("blobreq", |sender, input| {
        let (id, missing) = input.split_once(':').unwrap();
        let missing = list(missing, |m| m.parse::<i32>().unwrap()).unwrap();
        packet::blob_request(sender, id, &missing).unwrap()
    });
    check("chunk", |sender, input| {
        let p: Vec<&str> = input.split(':').collect();
        packet::blob_chunk(sender, &unhex(p[0]), &unhex(p[1]), p[2].parse().unwrap()).unwrap()
    });
    check("rekey", |sender, input| {
        let p: Vec<&str> = input.split(':').collect();
        packet::rekey(sender, p[0].parse().unwrap(), p[1].parse().unwrap(), p[2], &unhex(p[3])).unwrap()
    });
    check("roster", |sender, input| {
        let (approved, members) = input.split_once(':').unwrap();
        packet::roster(sender, approved == "1", &list(members, |m| m.parse::<Uuid>().unwrap()).unwrap())
    });
    check("leave", |sender, _| packet::leave(sender));
    check("history", |sender, _| packet::history_request(sender));
}

#[test]
fn damaged_packets_read_like_csharp() {
    let mut failures = Vec::new();
    for f in lines("fuzz") {
        let got = read(&unhex(f[0]));
        if got != f[1] {
            failures.push(format!("{}\n  rust {got}\n  c#   {}", f[0], f[1]));
        }
    }
    assert!(failures.is_empty(), "{} diferenças:\n{}", failures.len(), failures[..failures.len().min(5)].join("\n"));
}
