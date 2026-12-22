//! Confere o estado da sala com a versão em C# (ScreenFlow 1.8.5): quem está na sala (caminho preferido, quem sai,
//! ordem da lista), a entrega do chat com reenvio, os ids vistos, o limite por PC e o histórico da sessão. As mesmas
//! operações, na mesma ordem, têm de dar os mesmos resultados.

mod common;

use std::net::{IpAddr, SocketAddr};

use common::{b, hex, lines, s, text_of, unhex};
use screenflow_room::packet::{PresenceFlags, RoomChatMessage, RoomPresence};
use screenflow_room::room_state::{self, ChatHistory, ChatOutbox, RateLimiter, RecentIds, RoomPeerTable};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-state-1.8.5.txt");

fn report(failures: Vec<String>) {
    assert!(failures.is_empty(), "{} diferenças:\n{}", failures.len(), failures.iter().take(30).cloned().collect::<Vec<_>>().join("\n"));
}

fn check(failures: &mut Vec<String>, line: &str, expected: &str, got: &str) {
    if expected != got {
        failures.push(format!("{}: C# {} / Rust {}", &line[..line.len().min(140)], &expected[..expected.len().min(300)], &got[..got.len().min(300)]));
    }
}

fn guid(text: &str) -> Uuid {
    Uuid::parse_str(text).unwrap()
}

fn ep(text: &str) -> SocketAddr {
    let (ip, port) = text.split_once('/').unwrap();
    SocketAddr::new(ip.parse().unwrap(), port.parse().unwrap())
}

fn ep_text(e: SocketAddr) -> String {
    format!("{}/{}", e.ip(), e.port())
}

fn message(author: Uuid, id: u64, time: i64) -> RoomChatMessage {
    RoomChatMessage::new(author, "x", id, time, "t")
}

#[test]
fn peer_tables_match_csharp() {
    let mut failures = Vec::new();
    let mut table = RoomPeerTable::default();
    for line in VECTORS.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "peers" => table = RoomPeerTable::new(f[1].parse().unwrap()),
            "update" => {
                let mut presence = RoomPresence::new(text_of(f[2]).unwrap(), "1.8.5", PresenceFlags(f[3].parse().unwrap()));
                presence.live_address = (f[4] != "-").then(|| f[4].parse::<IpAddr>().unwrap());
                presence.voice_channel = text_of(f[5]);
                let got = table.update(guid(f[1]), presence, ep(f[6]), f[7].parse().unwrap()).map_or("ignored".into(), |u| {
                    let previous = u.previous.map_or("-".into(), |p| format!("{}:{}", s(Some(&p.name)), p.flags.0));
                    format!("{}|{previous}", b(u.is_new))
                });
                check(&mut failures, line, f[8], &got);
            }
            "touch" => {
                let got = table.touch(guid(f[1]), ep(f[2]), f[3].parse().unwrap()).map_or("-".into(), |p| ep_text(p.end_point));
                check(&mut failures, line, f[4], &got);
            }
            "voice" => check(&mut failures, line, f[4], b(table.record_voice(guid(f[1]), f[2].parse().unwrap(), f[3].parse().unwrap()))),
            "expire" => {
                let gone = table.expire(f[1].parse().unwrap());
                check(&mut failures, line, f[2], &gone.iter().map(|p| p.id.simple().to_string()).collect::<Vec<_>>().join(","));
            }
            "remove" => check(&mut failures, line, f[2], &table.remove(guid(f[1])).map_or("-".into(), |p| ep_text(p.end_point))),
            "psnap" => {
                let now: i64 = f[1].parse().unwrap();
                let snapshot = table
                    .snapshot()
                    .iter()
                    .map(|p| {
                        format!(
                            "{}|{}|{}|{}|{}|{}|{}",
                            p.id.simple(),
                            ep_text(p.end_point),
                            s(Some(&p.presence.name)),
                            p.first_seen,
                            p.last_seen,
                            b(p.is_speaking(now)),
                            p.watch_address()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                let all = table.all().map(|p| p.id.simple().to_string()).collect::<Vec<_>>().join(",");
                check(&mut failures, line, &format!("{}\t{}\t{}", f[2], f[3], f[4]), &format!("{}\t{snapshot}\t{all}", table.len()));
            }
            "prefers" => check(&mut failures, line, f[3], b(room_state::prefers(f[1].parse().unwrap(), f[2].parse().unwrap()))),
            _ => {}
        }
    }
    report(failures);
}

#[test]
fn chat_outbox_matches_csharp() {
    let mut failures = Vec::new();
    let mut outbox = ChatOutbox::default();
    for line in VECTORS.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "outbox" => outbox = ChatOutbox::default(),
            "add" => {
                let targets: Vec<Uuid> = if f[4].is_empty() { Vec::new() } else { f[4].split(',').map(guid).collect() };
                let now = f[5].parse().unwrap();
                outbox.add(&message(guid(f[1]), f[2].parse().unwrap(), now), unhex(f[3]), targets, now);
                check(&mut failures, line, f[6], &outbox.len().to_string());
            }
            "ack" => {
                outbox.acknowledge(guid(f[1]), guid(f[2]), f[3].parse().unwrap());
                check(&mut failures, line, f[4], &outbox.len().to_string());
            }
            "cancel" => {
                let got = format!("{}\t{}", b(outbox.cancel(guid(f[1]), f[2].parse().unwrap())), outbox.len());
                check(&mut failures, line, &format!("{}\t{}", f[3], f[4]), &got);
            }
            "pending" => check(&mut failures, line, f[3], b(outbox.is_pending(guid(f[1]), f[2].parse().unwrap()))),
            "forget" => {
                outbox.forget(guid(f[1]));
                check(&mut failures, line, f[2], &outbox.len().to_string());
            }
            "due" => {
                let sends = outbox.due(f[1].parse().unwrap());
                let got = format!("{}\t{}", sends.iter().map(|(p, d)| format!("{}:{}", p.simple(), hex(d))).collect::<Vec<_>>().join(","), outbox.len());
                check(&mut failures, line, &format!("{}\t{}", f[2], f[3]), &got);
            }
            _ => {}
        }
    }
    report(failures);
}

#[test]
fn recent_ids_and_limits_match_csharp() {
    let mut failures = Vec::new();
    for f in lines(VECTORS, "recent") {
        let mut recent = RecentIds::new(f[0].parse().unwrap());
        let mut got = String::new();
        for op in f[1].split(',').filter(|o| !o.is_empty()) {
            let id: i32 = op[1..op.find('=').unwrap()].parse().unwrap();
            let result = if op.starts_with('c') { recent.contains(&id) } else { recent.add(id) };
            got.push_str(&format!("{}{id}={},", &op[..1], b(result)));
        }
        check(&mut failures, "recent", f[1], &got);
    }
    for f in lines(VECTORS, "limit") {
        let mut limiter = RateLimiter::new(f[0].parse().unwrap(), f[1].parse().unwrap());
        let mut got = String::new();
        for op in f[2].split(',').filter(|o| !o.is_empty()) {
            let (key, rest) = op.split_once('@').unwrap();
            let now: i64 = rest.split_once('=').unwrap().0.parse().unwrap();
            let key: i32 = key.parse().unwrap();
            got.push_str(&format!("{key}@{now}={},", b(limiter.try_take(key, now))));
        }
        check(&mut failures, "limit", f[2], &got);
    }
    report(failures);
}

#[test]
fn chat_history_matches_csharp() {
    let mut failures = Vec::new();
    let mut history = ChatHistory::default();
    for line in VECTORS.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "history" => history = ChatHistory::default(),
            "hadd" => {
                let got = history.add(message(guid(f[1]), f[2].parse().unwrap(), f[3].parse().unwrap())).map_or("-1".into(), |i| i.to_string());
                check(&mut failures, line, f[4], &got);
            }
            "hremove" => {
                let removed = history.remove(guid(f[1]), f[2].parse().unwrap()).map_or("-".into(), |m| m.time_ms.to_string());
                check(&mut failures, line, &format!("{}\t{}", f[3], f[4]), &format!("{removed}\t{}", history.len()));
            }
            "hask" => {
                let (author, id) = (guid(f[1]), f[2].parse().unwrap());
                check(&mut failures, line, &format!("{}\t{}", f[3], f[4]), &format!("{}\t{}", b(history.contains(author, id)), b(history.is_deleted(author, id))));
            }
            "hsnap" => {
                let recent = history.recent(8).iter().map(|m| format!("{}:{}", m.author_id.simple(), m.message_id)).collect::<Vec<_>>().join(",");
                let all = history.all().iter().map(|m| format!("{}:{}:{}", m.author_id.simple(), m.message_id, m.time_ms)).collect::<Vec<_>>().join(",");
                let got = format!("{}\t{recent}\t{}", history.len(), hex(&Sha256::digest(all.as_bytes())));
                check(&mut failures, line, &format!("{}\t{}\t{}", f[1], f[2], f[3]), &got);
            }
            _ => {}
        }
    }
    report(failures);
}
