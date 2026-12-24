//! O chat privado (envio com fila e reenvio, recebimento, confirmação, amizade, troca de chave e sinais de chamada),
//! comparado com o ScreenFlow 1.8.5 em C#. O gerador em C# registra cada operação, os pacotes que saíram, as
//! confirmações, os avisos, o estado da lista e o histórico guardado; aqui as mesmas operações rodam com os mesmos
//! números de mensagem e os pacotes são abertos com a chave da outra pessoa para comparar o conteúdo (a cifra muda a
//! cada envio por causa do nonce).
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use common::{hex, s, text_of, unhex};
use screenflow_room::call::CallSignal;
use screenflow_room::direct::{self, DirectIdentity, DirectPayload};
use screenflow_room::direct_chat::{DirectChat, DirectEvent, DirectTransport};
use screenflow_room::direct_store::{self, DirectStore};
use screenflow_room::net_time::NetTime;
use screenflow_room::packet::{self, RoomPacketType};
use screenflow_security::encrypted_log::EncryptedLog;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-direct-chat-1.8.5.txt");

#[derive(Default)]
struct FakeTransport {
    reach: HashSet<(Uuid, String)>,
    fail: bool,
    sent: Vec<(Uuid, String, Vec<u8>)>,
}

impl DirectTransport for FakeTransport {
    fn can_reach(&self, peer: Uuid, identity_key: &str) -> bool {
        self.reach.contains(&(peer, identity_key.to_string()))
    }

    fn send(&mut self, peer: Uuid, identity_key: &str, packet: Vec<u8>) -> bool {
        self.sent.push((peer, identity_key.to_string(), packet));
        self.can_reach(peer, identity_key) && !self.fail
    }
}

fn h(text: String) -> String {
    format!("h{}", hex(&Sha256::digest(text.as_bytes())))
}

fn z(text: String) -> String {
    if text.len() > 6000 { h(text) } else { text }
}

fn event_text(event: &DirectEvent) -> String {
    match event {
        DirectEvent::MessageChanged(p, r) => format!("msg {} {}", p.simple(), s(Some(&direct_store::record_json(r)))),
        DirectEvent::ContactChanged(p) => format!("contact {}", p.simple()),
        DirectEvent::FriendRequestReceived(p) => format!("freq {}", p.simple()),
        DirectEvent::MessageUpdated(p, r) => format!("upd {} {}", p.simple(), s(Some(&direct_store::record_json(r)))),
        DirectEvent::MessageRemoved(p, a, id) => format!("removed {} {} {id}", p.simple(), a.simple()),
        DirectEvent::CallSignal(p, c) => format!("call {} {}", p.simple(), hex(&c.encode().unwrap())),
        DirectEvent::FriendChangedByPeer(p, a, b) => format!("fchange {} {} {}", p.simple(), *a as u8, *b as u8),
    }
}

/// O que um pacote enviado leva, aberto com a chave da outra pessoa.
fn opened(packet: &[u8], me: Uuid, me_key: &str, peer: Uuid, peer_identity: &DirectIdentity) -> String {
    let (kind, sender) = packet::read_header(packet).unwrap();
    let body = &packet[packet::HEADER_SIZE..];
    let pair = peer_identity.pair_key(me_key, peer, me).unwrap();
    match kind {
        RoomPacketType::Direct => {
            let (id, time, payload) = direct::open_message(&pair, sender, peer, body).unwrap();
            format!("direct {} {id} {time} {}", sender.simple(), hex(&direct::encode_payload(&payload)))
        }
        RoomPacketType::DirectAck => format!("ack {} {}", sender.simple(), direct::open_ack(&pair, sender, peer, body).unwrap()),
        other => panic!("tipo {other:?}"),
    }
}

struct Scenario {
    lines: Vec<Vec<&'static str>>,
}

fn scenarios() -> Vec<Scenario> {
    let mut out: Vec<Scenario> = Vec::new();
    for line in VECTORS.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields[0] == "scenario" {
            out.push(Scenario { lines: Vec::new() });
        }
        out.last_mut().unwrap().lines.push(fields);
    }
    out
}

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sf-dchat-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn chat_matches_csharp() {
    let mut outcomes: HashMap<String, usize> = HashMap::new();
    for (n, scenario) in scenarios().into_iter().enumerate() {
        let head = &scenario.lines[0];
        let me_id: Uuid = head[1].parse().unwrap();
        let me_export = unhex(head[2]);
        let store_key = unhex(head[3]);
        let me = DirectIdentity::import(&me_export).unwrap();
        let me_key = me.public_key().to_string();
        let mut identities: HashMap<String, (Uuid, DirectIdentity)> = HashMap::new();
        let mut peers = Vec::new();
        for f in scenario.lines.iter().filter(|f| f[0] == "peer") {
            let peer: Uuid = f[1].parse().unwrap();
            peers.push(peer);
            for export in &f[2..4] {
                let identity = DirectIdentity::import(&unhex(export)).unwrap();
                identities.insert(identity.public_key().to_string(), (peer, identity));
            }
        }
        let folder = temp_dir();
        let ids: Arc<Mutex<VecDeque<u64>>> = Arc::default();
        let clock: Arc<Mutex<VecDeque<NetTime>>> = Arc::default();
        let build = |store: DirectStore, transport: FakeTransport| {
            let (ids, clock) = (Arc::clone(&ids), Arc::clone(&clock));
            DirectChat::new(me_id, DirectIdentity::import(&me_export).unwrap(), store, transport)
                .unwrap()
                .without_read_receipts()
                .with_id_source(move || ids.lock().unwrap().pop_front().expect("faltou id"))
                .with_clock(move || clock.lock().unwrap().pop_front().expect("faltou hora"))
        };
        let mut chat = build(DirectStore::new(&folder, &store_key).unwrap(), FakeTransport::default());
        // Agrupa as linhas por operação (cada uma começa em "now").
        let mut groups: Vec<Vec<&Vec<&str>>> = Vec::new();
        for f in scenario.lines.iter().skip(1) {
            match f[0] {
                "peer" | "history" => {}
                "now" => groups.push(vec![f]),
                _ => groups.last_mut().unwrap().push(f),
            }
        }
        for (g, group) in groups.iter().enumerate() {
            let now = NetTime::from_unix_ms(group[0][1].parse().unwrap());
            let op = group[1];
            let at = format!("cenário {n}, operação {g}: {}", op[0]);
            for f in group.iter().filter(|f| f[0] == "ids") {
                ids.lock().unwrap().extend(f[1].split(',').map(|x| x.parse::<u64>().unwrap()));
            }
            for f in group.iter().filter(|f| f[0] == "created") {
                clock.lock().unwrap().push_back(NetTime::parse_json(text_of(f[2]).unwrap().trim_matches('"')).unwrap());
            }
            chat.transport_mut().sent.clear();
            let mut replies: Vec<Vec<u8>> = Vec::new();
            let peer = |i: usize| op[i].parse::<Uuid>().unwrap();
            match op[0] {
                "open" => {
                    chat.open(peer(1), &text_of(op[2]).unwrap(), text_of(op[3]).as_deref()).unwrap();
                }
                "notice" => chat.notice_key(peer(1), &text_of(op[2]).unwrap(), &text_of(op[3]).unwrap()),
                "reach" => {
                    let key = (peer(1), text_of(op[2]).unwrap());
                    if op[3] == "1" {
                        chat.transport_mut().reach.insert(key);
                    } else {
                        chat.transport_mut().reach.remove(&key);
                    }
                }
                "fail" => chat.transport_mut().fail = op[1] == "1",
                "appeared" => chat.peer_appeared(peer(1), now),
                "acceptkey" => chat.accept_key(peer(1), now),
                "keepkey" => chat.keep_key(peer(1)),
                "read" => chat.mark_read(peer(1)),
                "remove" => chat.remove(peer(1)),
                "nothing" => {}
                "request" => {
                    let result = chat.request_friend(peer(1), &text_of(op[2]).unwrap(), text_of(op[3]).as_deref(), now);
                    assert_eq!(s(result.as_deref()), op[4], "{at}");
                }
                "friend" => match op[2] {
                    "0" => chat.accept_friend(peer(1), now),
                    "1" => chat.end_friend(peer(1), now),
                    "2" => chat.block_friend(peer(1), now),
                    _ => chat.unblock_friend(peer(1)),
                },
                "send" => {
                    let r = direct_store::parse_record(text_of(op[2]).unwrap().as_bytes()).unwrap();
                    let payload = DirectPayload { text: r.text, image: r.image, file: r.file, voice: r.voice, sticker: r.sticker, ..DirectPayload::default() };
                    let record = chat.send(peer(1), &payload, now);
                    assert_eq!(s(record.as_ref().map(direct_store::record_json).as_deref()), op[3], "{at}");
                }
                "tick" => chat.tick(now),
                "sendcall" => {
                    let signal = CallSignal::decode(&unhex(op[2])).unwrap();
                    assert_eq!(if chat.send_call(peer(1), &signal, now) { "1" } else { "0" }, op[3], "{at}");
                }
                "query" => {
                    let p = peer(1);
                    let got = [
                        if chat.allows_calls(p) { "1" } else { "0" }.to_string(),
                        if chat.can_call(p) { "1" } else { "0" }.to_string(),
                        s(chat.safety_code(p).as_deref()),
                        chat.pending_count().to_string(),
                        chat.store().unread().to_string(),
                    ];
                    assert_eq!(got.join("\t"), op[2..].join("\t"), "{at}");
                }
                "restart" => {
                    let (_, transport) = std::mem::replace(&mut chat, build(DirectStore::new(&folder, &store_key).unwrap(), FakeTransport::default()))
                        .into_parts();
                    chat = build(DirectStore::new(&folder, &store_key).unwrap(), transport);
                    chat.restore_outbox();
                }
                "receive" => {
                    let kind = RoomPacketType::from_byte(op[1].parse().unwrap()).unwrap();
                    let announced = text_of(op[4]);
                    let outcome = chat.receive(kind, peer(2), &text_of(op[3]).unwrap(), announced.as_deref(), &unhex(op[5]), now, &mut |r| {
                        replies.push(r);
                        true
                    });
                    assert_eq!(format!("{outcome:?}"), op[6], "{at}");
                    *outcomes.entry(op[6].to_string()).or_default() += 1;
                }
                other => panic!("operação {other}"),
            }
            assert!(ids.lock().unwrap().is_empty(), "{at}: sobrou id");
            assert!(clock.lock().unwrap().is_empty(), "{at}: sobrou hora");
            // Os pacotes que saíram.
            let expected: Vec<&&Vec<&str>> = group.iter().filter(|f| f[0] == "sent").collect();
            let sent = std::mem::take(&mut chat.transport_mut().sent);
            assert_eq!(sent.len(), expected.len(), "{at}: pacotes");
            for ((p, k, packet), f) in sent.iter().zip(&expected) {
                assert_eq!((p.simple().to_string(), s(Some(k))), (f[1].to_string(), f[2].to_string()), "{at}");
                let identity = &identities[k].1;
                assert_eq!(opened(packet, me_id, &me_key, *p, identity), opened(&unhex(f[3]), me_id, &me_key, *p, identity), "{at}");
            }
            // As confirmações.
            let expected: Vec<&&Vec<&str>> = group.iter().filter(|f| f[0] == "reply").collect();
            assert_eq!(replies.len(), expected.len(), "{at}: confirmações");
            if let Some(f) = expected.first() {
                let announced = text_of(op[4]).unwrap();
                let (p, identity) = &identities[&announced];
                assert_eq!(opened(&replies[0], me_id, &me_key, *p, identity), opened(&unhex(f[1]), me_id, &me_key, *p, identity), "{at}");
            }
            // Os avisos e o estado.
            let events: Vec<String> = chat.take_events().iter().map(event_text).collect();
            let expected: Vec<String> = group.iter().filter(|f| f[0] == "event").map(|f| f[1].to_string()).collect();
            assert_eq!(events, expected, "{at}");
            let state = group.iter().find(|f| f[0] == "state").unwrap();
            assert_eq!(h(s(Some(&direct_store::contacts_json(chat.store().contacts())))), state[1], "{at}: lista");
            assert_eq!(chat.pending_count().to_string(), state[2], "{at}: fila");
        }
        // O que ficou guardado de cada conversa.
        for f in scenario.lines.iter().filter(|f| f[0] == "history") {
            let path = folder.join(format!("{}.history", f[1]));
            let records = if path.exists() { EncryptedLog::new(path, &store_key).unwrap().read_all(usize::MAX).unwrap() } else { Vec::new() };
            assert_eq!(z(records.iter().map(|r| hex(r)).collect::<Vec<_>>().join("\u{1}")), f[2], "cenário {n}: histórico {}", f[1]);
        }
        assert_eq!(chat.store().last_error, None);
        fs::remove_dir_all(&folder).unwrap();
    }
    for outcome in ["Ignored", "Message", "Duplicate", "Delivered", "KeyChanged", "Friend", "Call"] {
        assert!(outcomes.get(outcome).copied().unwrap_or(0) > 0, "sem {outcome}");
    }
}
