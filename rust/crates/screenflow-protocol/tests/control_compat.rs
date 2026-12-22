//! Mensagens de controle: o JSON que a versão em C# (1.8.5) escreve, lido e reescrito em Rust, tem de sair idêntico.

use screenflow_protocol::control::{framing, Bye, ControlMessage, ControlRequest, Ping, Received, StreamMode};
use std::io::Cursor;

const VECTORS: &str = include_str!("data/csharp-control-1.8.5.txt");

#[test]
fn every_message_round_trips_byte_for_byte() {
    let mut count = 0;
    for line in VECTORS.lines().filter(|l| !l.is_empty()) {
        let Received::Message(message) = framing::deserialize(line.as_bytes()).unwrap() else { panic!("desconhecida: {line}") };
        assert_eq!(String::from_utf8(framing::to_json(&message)).unwrap(), line);
        count += 1;
    }
    assert_eq!(count, 28);
}

#[test]
fn reads_like_csharp() {
    assert_eq!(framing::deserialize(br#"{"t":"futuro","x":1}"#).unwrap(), Received::Unknown("futuro".into()));
    assert_eq!(framing::deserialize(br#"{"t":"ping"}"#).unwrap(), Received::Message(ControlMessage::Ping(Ping { viewer_time_us: 0 })));
    let Received::Message(ControlMessage::Bye(bye)) = framing::deserialize(br#"{"t":"bye","reason":"x","nextMode":2}"#).unwrap() else { panic!() };
    assert_eq!(bye, Bye { reason: "x".into(), code: None, resume_seconds: 0, next_mode: Some(StreamMode::AudioOnly) });
    assert!(framing::deserialize(br#"{"t":"ping","viewerTimeUs":"x"}"#).is_err());
    assert!(framing::deserialize(b"{nada").is_err());
}

#[test]
fn computed_fields() {
    let removed = Bye { reason: String::new(), code: Some(Bye::REMOVED.into()), resume_seconds: 60, next_mode: None };
    assert!(!removed.can_resume());
    let long = Bye { reason: String::new(), code: None, resume_seconds: 5000, next_mode: None };
    assert!(long.can_resume());
    assert!(String::from_utf8(framing::to_json(&ControlMessage::Bye(long))).unwrap().contains(r#""resumeWindow":"00:10:00""#));
    assert_eq!(ControlRequest { wants_gamepad: false, scope: None }.requested_scope(), 3);
    assert_eq!(ControlRequest { wants_gamepad: true, scope: Some(0xFF) }.requested_scope(), 7);
}

#[test]
fn framing_limits() {
    let message = ControlMessage::Ping(Ping { viewer_time_us: 99 });
    let frame = framing::serialize(&message);
    assert_eq!(&frame[..4], &((frame.len() - 4) as u32).to_be_bytes());
    let mut reader = Cursor::new(frame.clone());
    assert_eq!(framing::read(&mut reader, framing::HANDSHAKE_MAXIMUM_MESSAGE_BYTES).unwrap(), Received::Message(message));

    for header in [0i32, -1, 16 * 1024 + 1] {
        let mut bytes = header.to_be_bytes().to_vec();
        bytes.extend_from_slice(&[b'x'; 64]);
        assert!(framing::read(&mut Cursor::new(bytes), framing::HANDSHAKE_MAXIMUM_MESSAGE_BYTES).is_err());
    }
    // Cortado no meio.
    assert!(framing::read(&mut Cursor::new(frame[..frame.len() - 1].to_vec()), framing::MAXIMUM_MESSAGE_BYTES).is_err());
}
