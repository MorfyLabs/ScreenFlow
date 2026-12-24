//! (2.0.4) Resposta e "encaminhada": os campos novos vão e voltam, e sem eles nada muda nos formatos.

use screenflow_room::attachments::ChatReply;
use screenflow_room::direct::{self, DirectIdentity, DirectPayload};
use screenflow_room::direct_chat::{DirectChat, DirectTransport};
use screenflow_room::direct_store::{self, DirectRecord, DirectStore};
use screenflow_room::net_time::NetTime;
use screenflow_room::packet::{self, RoomChatMessage};
use screenflow_room::{archive, control};
use uuid::Uuid;

fn reply() -> ChatReply {
    ChatReply { author_id: Uuid::from_u128(7), message_id: 42, author_name: "Ana".into(), snippet: "bora jogar?".into() }
}

#[test]
fn a_direct_payload_carries_reply_and_forwarded() {
    let plain = DirectPayload::text("oi");
    assert_eq!(direct::encode_payload(&plain), [&[1, 0, 2][..], b"oi"].concat());
    let marked = DirectPayload { reply: Some(reply()), forwarded: true, ..DirectPayload::text("oi") };
    assert_eq!(direct::decode_payload(&direct::encode_payload(&marked)), Some(marked));
    // O texto é cortado para caber junto da resposta, e a resposta não se perde.
    let long = DirectPayload { reply: Some(reply()), forwarded: true, ..DirectPayload::text("á".repeat(4000)) };
    let back = direct::decode_payload(&direct::encode_payload(&long)).unwrap();
    assert!(!back.text.is_empty() && back.reply == Some(reply()) && back.forwarded);
    // Com a resposta no tamanho máximo, a mensagem cifrada ainda cabe num pacote e abre do outro lado.
    let biggest = ChatReply { author_name: "é".repeat(200), snippet: "ç".repeat(200), ..reply() };
    let long = DirectPayload { reply: Some(biggest), forwarded: true, ..DirectPayload::text("á".repeat(4000)) };
    let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let body = direct::seal_message(&[1; 32], a, b, 1, 0, &long);
    assert!(direct::direct_packet(a, &body).is_some());
    let (_, _, opened) = direct::open_message(&[1; 32], a, b, &body).unwrap();
    assert!(!opened.text.is_empty() && opened.reply.is_some() && opened.forwarded);
}

#[test]
fn a_stored_direct_message_keeps_them() {
    let plain = DirectRecord::new(1, Uuid::from_u128(1), NetTime::from_unix_ms(0), "oi");
    let json = direct_store::record_json(&plain);
    assert!(!json.contains("Reply") && !json.contains("Forwarded"), "{json}");
    let marked = DirectRecord { reply: Some(reply()), forwarded: true, ..plain };
    assert_eq!(direct_store::parse_record(direct_store::record_json(&marked).as_bytes()), Some(marked));
}

#[test]
fn a_channel_message_keeps_the_forwarded_mark() {
    let plain = RoomChatMessage::new(Uuid::from_u128(1), "Ana", 9, 1_000, "oi");
    let marked = RoomChatMessage { forwarded: true, reply: Some(reply()), ..plain.clone() };
    let data = packet::chat(Uuid::from_u128(1), &marked);
    assert_eq!(packet::read_chat(&data[packet::HEADER_SIZE..]), Some(marked.clone()));
    let line = archive::entry_line(&marked);
    assert_eq!(archive::parse_entry(&line), Some(archive::ArchiveEntry::Message(Some(Box::new(marked.clone())))));
    assert!(!archive::entry_line(&plain).contains("\"fw\""));
    let json = serde_json::to_string(&marked).unwrap();
    assert_eq!(serde_json::from_str::<RoomChatMessage>(&json).unwrap(), marked);
    assert!(!serde_json::to_string(&plain).unwrap().contains("Forwarded"));
}

#[derive(Default)]
struct Wire {
    sent: Vec<Vec<u8>>,
}

impl DirectTransport for Wire {
    fn can_reach(&self, _: Uuid, _: &str) -> bool {
        true
    }

    fn send(&mut self, _: Uuid, _: &str, packet: Vec<u8>) -> bool {
        self.sent.push(packet);
        true
    }
}

fn person(id: u128) -> (DirectChat<Wire>, Uuid, String) {
    let id = Uuid::from_u128(id);
    let identity = DirectIdentity::create();
    let key = identity.public_key().to_string();
    let folder = std::env::temp_dir().join(format!("sf-reply-{}", Uuid::new_v4().simple()));
    let store = DirectStore::new(&folder, &[3; 32]).unwrap();
    (DirectChat::new(id, identity, store, Wire::default()).unwrap(), id, key)
}

#[test]
fn the_other_person_receives_the_reply() {
    let (mut ana, ana_id, ana_key) = person(1);
    let (mut bia, bia_id, bia_key) = person(2);
    ana.open(bia_id, "Bia", Some(&bia_key)).unwrap();
    let payload = DirectPayload { reply: Some(reply()), forwarded: true, ..DirectPayload::text("vamos") };
    let sent = ana.send(bia_id, &payload, NetTime::now()).unwrap();
    assert_eq!((sent.reply.clone(), sent.forwarded), (Some(reply()), true));
    let packet = ana.transport().sent.last().unwrap().clone();
    let (kind, sender) = packet::read_header(&packet).unwrap();
    bia.receive(kind, sender, "Ana", Some(&ana_key), &packet[packet::HEADER_SIZE..], NetTime::now(), &mut |_| true);
    assert_eq!(sender, ana_id);
    let (mut store, _) = bia.into_parts();
    let got = store.load(ana_id, 10);
    let got = got.last().expect("a mensagem chegou");
    assert_eq!((got.text.as_str(), got.reply.clone(), got.forwarded), ("vamos", Some(reply()), true));
}

/// Entrega para `to` tudo o que `from` mandou desde a última vez.
fn deliver(from: &mut DirectChat<Wire>, to: &mut DirectChat<Wire>, from_key: &str) {
    for packet in std::mem::take(&mut from.transport_mut().sent) {
        let (kind, sender) = packet::read_header(&packet).unwrap();
        let mut acks = Vec::new();
        to.receive(kind, sender, "Alguém", Some(from_key), &packet[packet::HEADER_SIZE..], NetTime::now(), &mut |ack| {
            acks.push(ack);
            true
        });
        to.transport_mut().sent.extend(acks);
    }
}

#[test]
fn a_private_message_is_read_edited_and_deleted_on_both_sides() {
    let (mut ana, ana_id, ana_key) = person(3);
    let (mut bia, bia_id, bia_key) = person(4);
    ana.open(bia_id, "Bia", Some(&bia_key)).unwrap();
    let sent = ana.send(bia_id, &DirectPayload::text("vamos as 8"), NetTime::now()).unwrap();
    deliver(&mut ana, &mut bia, &ana_key);
    deliver(&mut bia, &mut ana, &bia_key);

    bia.mark_read(ana_id);
    deliver(&mut bia, &mut ana, &bia_key);
    assert!(ana.store_mut().load(bia_id, 10)[0].read, "quem mandou fica sabendo que foi lida");

    ana.edit_message(bia_id, sent.id, "vamos as 9", NetTime::now()).unwrap();
    deliver(&mut ana, &mut bia, &ana_key);
    let got = bia.store_mut().load(ana_id, 10);
    assert_eq!((got.len(), got[0].text.as_str(), got[0].edited), (1, "vamos as 9", true));

    bia.toggle_reaction(ana_id, ana_id, sent.id, 2, NetTime::now()).unwrap();
    deliver(&mut bia, &mut ana, &bia_key);
    assert_eq!(ana.store_mut().load(bia_id, 10)[0].reactions, vec![(bia_id, 2)]);
    assert_eq!(bia.store_mut().load(ana_id, 10)[0].reactions, vec![(bia_id, 2)]);

    // Só quem escreveu muda ou apaga.
    assert!(bia.edit_message(ana_id, sent.id, "nada disso", NetTime::now()).is_err());

    ana.delete_message(bia_id, sent.id, NetTime::now()).unwrap();
    deliver(&mut ana, &mut bia, &ana_key);
    assert!(ana.store_mut().load(bia_id, 10).is_empty());
    assert!(bia.store_mut().load(ana_id, 10).is_empty());
}

#[test]
fn an_edited_channel_message_stays_edited() {
    let author = Uuid::from_u128(1);
    let mut history = screenflow_room::room_state::ChatHistory::default();
    history.add(RoomChatMessage::new(author, "Ana", 9, 1_000, "oi"));
    let edited = history.edit(author, 9, "olá").unwrap();
    assert!(edited.edited);
    assert!(history.edit(Uuid::from_u128(2), 9, "x").is_none());
    let data = packet::chat(author, &edited);
    assert_eq!(packet::read_chat(&data[packet::HEADER_SIZE..]), Some(edited.clone()));
    let line = archive::entry_line(&edited);
    assert_eq!(archive::parse_entry(&line), Some(archive::ArchiveEntry::Message(Some(Box::new(edited.clone())))));
    let update = control::ChatControlMessage::Edit { message_id: 9, time: 5, text: "olá".into(), signature: vec![7; 64] };
    let data = control::chat_control(author, &update).unwrap();
    assert_eq!(control::read_chat_control(&data[packet::HEADER_SIZE..]), Some(update));
}
