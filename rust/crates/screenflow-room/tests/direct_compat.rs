//! Confere o chat privado e os sinais de chamada com a versão em C# (ScreenFlow 1.8.5): identidade guardada, chave da
//! conversa, código de segurança, conteúdo da mensagem, mensagens e confirmações cifradas (inclusive estragadas),
//! arquivos cifrados, sinais de chamada e a proteção contra sinais repetidos.

mod common;

use common::*;
use screenflow_room::call::{self, CallAction, CallReplayGuard, CallSignal, CallSignalVerdict};
use screenflow_room::direct::{self, DirectIdentity, DirectImage, DirectPayload, FriendAction};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-direct-1.8.5.txt");

fn rows(tag: &str) -> Vec<Vec<&'static str>> {
    lines(VECTORS, tag)
}

fn call_desc(c: Option<&CallSignal>) -> String {
    let Some(c) = c else { return "-".into() };
    format!(
        "{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
        c.action as u8,
        c.call_id,
        c.sequence,
        c.issued_ms,
        c.space.map_or("-".into(), |s| s.to_string()),
        k(&c.secret),
        c.invite_id,
        c.audience,
        k(&c.audience_key),
        s(c.title.as_deref())
    )
}

/// `None` quando a ação não existe no Rust (o C# guarda qualquer número; esses sinais nunca são bem formados).
fn parse_call(desc: &str) -> Option<Option<CallSignal>> {
    if desc == "-" {
        return Some(None);
    }
    let p: Vec<&str> = desc.split(':').collect();
    let action = CallAction::from_byte(p[0].parse().ok()?)?;
    let mut signal = CallSignal::new(action, p[1].parse().unwrap(), p[2].parse().unwrap(), p[3].parse().unwrap());
    signal.space = (p[4] != "-").then(|| p[4].parse().unwrap());
    signal.secret = key_of(p[5]);
    signal.invite_id = p[6].parse().unwrap();
    signal.audience = p[7].parse().unwrap();
    signal.audience_key = key_of(p[8]);
    signal.title = text_of(p[9]);
    Some(Some(signal))
}

fn image_desc(i: Option<&DirectImage>) -> String {
    i.map_or("-".into(), |i| format!("{}:{}:{}:{}:{}", i.blob_id, i.size, i.width, i.height, hex(&i.key)))
}

fn payload_desc(p: &DirectPayload) -> String {
    [
        s(Some(&p.text)),
        image_desc(p.image.as_ref()),
        file_desc(p.file.as_ref()),
        voice_desc(p.voice.as_ref()),
        sticker_desc(p.sticker.as_ref()),
        (p.friend as u8).to_string(),
        call_desc(p.call.as_ref()),
    ]
    .join("|")
}

/// `None` quando o conteúdo tem algo que o Rust não representa (uma ação de chamada desconhecida).
fn parse_payload(desc: &str) -> Option<DirectPayload> {
    let p: Vec<&str> = desc.split('|').collect();
    let image = (p[1] != "-").then(|| {
        let q: Vec<&str> = p[1].split(':').collect();
        DirectImage { blob_id: q[0].into(), size: q[1].parse().unwrap(), width: q[2].parse().unwrap(), height: q[3].parse().unwrap(), key: unhex(q[4]) }
    });
    let friend = [FriendAction::None, FriendAction::Request, FriendAction::Accept, FriendAction::Remove][p[5].parse::<usize>().unwrap()];
    Some(DirectPayload {
        text: text_of(p[0]).unwrap(),
        image,
        file: parse_file(p[2]),
        voice: parse_voice(p[3]),
        sticker: parse_sticker(p[4]),
        friend,
        call: parse_call(p[6])?,
        ..DirectPayload::default()
    })
}

fn key32(text: &str) -> [u8; 32] {
    unhex(text).try_into().unwrap()
}

fn opened(result: Option<(u64, i64, DirectPayload)>) -> String {
    result.map_or("-".into(), |(id, time, p)| format!("{id}:{time}:{}", payload_desc(&p)))
}

#[test]
fn identity_and_pair_keys_match_csharp() {
    for f in rows("identity") {
        let der = unhex(f[0]);
        let a = DirectIdentity::import(&der).unwrap();
        assert_eq!(a.public_key(), f[1]);
        assert_eq!(hex(&a.export()), f[0], "o .NET precisa abrir a chave exportada");
        let (ga, gb): (Uuid, Uuid) = (f[3].parse().unwrap(), f[4].parse().unwrap());
        assert_eq!(hex(&*a.pair_key(f[2], ga, gb).unwrap()), f[5]);
        assert_eq!(f[5], f[6], "a mesma chave dos dois lados");
        assert_eq!(direct::safety_code(f[1], f[2]), f[7]);
        assert_eq!(direct::safety_code(f[2], f[1]), f[7]);
    }
    for f in rows("safety") {
        assert_eq!(direct::safety_code(&text_of(f[0]).unwrap(), &text_of(f[1]).unwrap()), f[2]);
    }
    assert!(DirectIdentity::import(&[]).is_none());
    assert!(DirectIdentity::import(&[1, 2, 3]).is_none());
}

#[test]
fn payloads_match_csharp() {
    let mut checked = 0;
    for f in rows("payload") {
        let Some(payload) = parse_payload(f[0]) else { continue };
        checked += 1;
        assert_eq!(direct::text_budget(&payload).to_string(), f[1], "{}", f[0]);
        let encoded = direct::encode_payload(&payload);
        assert_eq!(hex(&encoded), f[2], "{}", f[0]);
        assert_eq!(direct::decode_payload(&encoded).map_or("-".into(), |p| payload_desc(&p)), f[3]);
    }
    assert!(checked > 150);
    for f in rows("readpayload") {
        assert_eq!(direct::decode_payload(&unhex(f[0])).map_or("-".into(), |p| payload_desc(&p)), f[1], "{}", f[0]);
    }
}

#[test]
fn messages_and_acks_match_csharp() {
    let identities = rows("identity");
    let key_of_pair = |a: &str, b: &str| {
        let row = identities.iter().find(|r| (r[3] == a && r[4] == b) || (r[3] == b && r[4] == a)).unwrap();
        key32(row[5])
    };
    for f in rows("message") {
        let (ga, gb): (Uuid, Uuid) = (f[0].parse().unwrap(), f[1].parse().unwrap());
        let key = key_of_pair(f[0], f[1]);
        let body = unhex(f[5]);
        if let Some(payload) = parse_payload(f[4]) {
            let nonce = body[32..44].try_into().unwrap();
            let sealed = direct::seal_message_with_nonce(&key, ga, gb, f[2].parse().unwrap(), f[3].parse().unwrap(), &payload, nonce);
            assert_eq!(hex(&sealed), f[5]);
        }
        assert_eq!(opened(direct::open_message(&key, ga, gb, &body)), f[6]);
        assert_eq!(opened(direct::open_message(&key, gb, gb, &body)), f[7], "de mim para mim");
        assert_eq!(opened(direct::open_message(&key, ga, ga, &body)), f[8], "para outra pessoa");
    }
    for f in rows("readmessage") {
        let got = opened(direct::open_message(&key32(f[2]), f[0].parse().unwrap(), f[1].parse().unwrap(), &unhex(f[3])));
        assert_eq!(got, f[4]);
    }
    for f in rows("ack") {
        let (sender, author): (Uuid, Uuid) = (f[0].parse().unwrap(), f[1].parse().unwrap());
        let key = key_of_pair(f[0], f[1]);
        let body = unhex(f[3]);
        let nonce = body[24..36].try_into().unwrap();
        assert_eq!(hex(&direct::seal_ack_with_nonce(&key, sender, author, f[2].parse().unwrap(), nonce)), f[3]);
        assert_eq!(direct::open_ack(&key, sender, author, &body).map_or("-".into(), |id| id.to_string()), f[4]);
    }
    for f in rows("readack") {
        let got = direct::open_ack(&key32(f[2]), f[0].parse().unwrap(), f[1].parse().unwrap(), &unhex(f[3]));
        assert_eq!(got.map_or("-".into(), |id| id.to_string()), f[4]);
    }
    let body = unhex(rows("message")[0][5]);
    let packet = direct::direct_packet(Uuid::new_v4(), &body).unwrap();
    assert_eq!(screenflow_room::packet::read_header(&packet).map(|(k, _)| k), Some(screenflow_room::packet::RoomPacketType::Direct));
    assert!(direct::direct_packet(Uuid::new_v4(), &[]).is_none());
}

#[test]
fn blobs_match_csharp() {
    for f in rows("blob") {
        let (plain, key, sealed) = (unhex(f[0]), key32(f[1]), unhex(f[2]));
        assert_eq!(direct::open_blob(&sealed, &key), Some(plain.clone()));
        assert_eq!(hex(&direct::seal_blob_with(&plain, &key, sealed[..12].try_into().unwrap())), f[2]);
        assert_eq!(k(&direct::open_blob(&unhex(f[4]), &key)), f[3]);
    }
    let (sealed, key) = direct::seal_blob(b"foto");
    assert_eq!(direct::open_blob(&sealed, &*key), Some(b"foto".to_vec()));
}

#[test]
fn call_signals_match_csharp() {
    let mut checked = 0;
    for f in rows("call") {
        let Some(Some(signal)) = parse_call(f[0]) else {
            assert_eq!(f[1], "0", "ação desconhecida nunca é bem formada");
            continue;
        };
        checked += 1;
        assert_eq!(b(signal.is_well_formed()), f[1], "{}", f[0]);
        assert_eq!(signal.encode().map_or("-".into(), |e| hex(&e)), f[2], "{}", f[0]);
        if f[2] != "-" {
            assert_eq!(call_desc(CallSignal::decode(&unhex(f[2])).as_ref()), f[3]);
        }
        assert_eq!(signal.channel(), f[4]);
    }
    assert!(checked > 250);
    for f in rows("readcall") {
        assert_eq!(call_desc(CallSignal::decode(&unhex(f[0])).as_ref()), f[1], "{}", f[0]);
    }
    for f in rows("keyhash") {
        assert_eq!(hex(&CallSignal::key_hash(&text_of(f[0]).unwrap())), f[1]);
    }
    for f in rows("iscall") {
        assert_eq!(b(call::is_call_channel(text_of(f[0]).as_deref())), f[1], "{:?}", text_of(f[0]));
    }
}

#[test]
fn replay_guard_matches_csharp() {
    let mut guard = CallReplayGuard::new();
    let verdicts = [CallSignalVerdict::Accepted, CallSignalVerdict::Expired, CallSignalVerdict::Replay];
    for (i, f) in rows("guard").iter().enumerate() {
        let signal = CallSignal::new(CallAction::Ringing, f[1].parse().unwrap(), f[2].parse().unwrap(), f[3].parse().unwrap());
        let verdict = guard.check(f[0].parse().unwrap(), &signal, f[4].parse().unwrap());
        assert_eq!(verdict, verdicts[f[5].parse::<usize>().unwrap()], "passo {i}");
    }
}
