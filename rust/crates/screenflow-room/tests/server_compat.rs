//! Confere os pacotes do servidor com a versão em C# (ScreenFlow 1.8.5): envelope, sondagem, resposta do servidor (o
//! JSON e a leitura de JSONs estranhos), prova da senha, operação em canal, lista de pares e tabela de canais.

mod common;

use std::net::{IpAddr, SocketAddr};

use common::{b, hex, lines, s, text_of, unhex};
use screenflow_room::channels::{RoomChannel, RoomChannelKind};
use screenflow_room::server::{self, RoomChannelOperation, RoomPeerHint, RoomServerInfo};
use screenflow_room::spaces::SpaceChannel;
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-server-1.8.5.txt");
const HEADER: usize = screenflow_room::packet::HEADER_SIZE;

fn g(id: Uuid) -> String {
    id.simple().to_string()
}

fn guid(text: &str) -> Uuid {
    text.parse().unwrap()
}

#[test]
fn relay_matches_csharp() {
    for f in lines(VECTORS, "relay") {
        let targets: Option<Vec<Uuid>> = (f[2] != "-").then(|| if f[2].is_empty() { Vec::new() } else { f[2].split(',').map(guid).collect() });
        assert_eq!(hex(&server::relay(guid(f[0]), &unhex(f[1]), targets.as_deref())), f[3]);
    }
    for f in lines(VECTORS, "relayread") {
        let body = unhex(f[1]);
        let read = server::read_relay(&body, guid(f[0]));
        let ok = read.is_some();
        let (targets, inner) = read.map_or((String::new(), String::new()), |(t, i)| (t.into_iter().map(g).collect::<Vec<_>>().join(","), hex(i)));
        assert_eq!((b(ok), targets.as_str()), (f[2], f[3]), "{}", f[1]);
        if ok {
            assert_eq!(inner, f[4]);
        }
    }
}

#[test]
fn probe_matches_csharp() {
    for f in lines(VECTORS, "probe") {
        let version = text_of(f[1]).unwrap();
        assert_eq!(hex(&server::server_probe(guid(f[0]), &version, &unhex(f[2]))), f[3]);
    }
    for f in lines(VECTORS, "proberead") {
        let read = server::read_server_probe(&unhex(f[0]));
        assert_eq!(b(read.is_some()), f[1], "{}", f[0]);
        if let Some((version, proof)) = read {
            assert_eq!(s(Some(&version)), f[2]);
            assert_eq!(proof.map_or("-".into(), |p| hex(&p)), f[3]);
        }
    }
}

fn info_desc(x: &RoomServerInfo) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}:{}:{}",
        s(Some(&x.name)),
        s(Some(&x.version)),
        s(Some(&x.nonce)),
        b(x.password_required),
        b(x.authorized),
        x.members,
        x.streams,
        x.control_port
    )
}

#[test]
fn server_info_matches_csharp() {
    for f in lines(VECTORS, "info") {
        let p: Vec<&str> = f[1].split(':').collect();
        let info = RoomServerInfo {
            name: text_of(p[0]).unwrap(),
            version: text_of(p[1]).unwrap(),
            nonce: text_of(p[2]).unwrap(),
            password_required: p[3] == "1",
            authorized: p[4] == "1",
            members: p[5].parse().unwrap(),
            streams: p[6].parse().unwrap(),
            control_port: p[7].parse().unwrap(),
        };
        let packet = server::server_info(guid(f[0]), &info);
        assert_eq!(packet.map_or("!".into(), |p| hex(&p)), f[2], "{}", f[1]);
    }
    let mut failures = Vec::new();
    for f in lines(VECTORS, "inforead") {
        let read = server::read_server_info(&unhex(f[0]));
        let got = (b(read.is_some()), read.as_ref().map_or("-".into(), info_desc));
        if got != (f[1], f[2].to_string()) {
            failures.push(format!("{} => C# {} {} / Rust {} {}", String::from_utf8_lossy(&unhex(f[0])), f[1], f[2], got.0, got.1));
        }
    }
    assert!(failures.is_empty(), "{} diferenças:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn proof_matches_csharp() {
    for f in lines(VECTORS, "proof") {
        let (password, nonce, member) = (text_of(f[0]).unwrap(), text_of(f[1]).unwrap(), guid(f[2]));
        let proof = server::server_proof(&password, &nonce, member);
        assert_eq!(hex(&proof), f[3]);
        let mut bad = proof;
        bad[member.as_bytes()[0] as usize % bad.len()] ^= 1;
        assert_eq!(b(server::verify_server_proof(&password, &nonce, member, &proof)), f[4]);
        assert_eq!(b(server::verify_server_proof(&password, &nonce, member, &bad)), f[5]);
        assert_eq!(b(server::verify_server_proof(&password, &nonce, member, &proof[..31])), f[6]);
    }
}

fn channel_desc(c: Option<&RoomChannel>) -> String {
    c.map_or("-".into(), |c| format!("{}:{}", c.kind as u8, s(Some(&c.name))))
}

#[test]
fn channel_op_matches_csharp() {
    for f in lines(VECTORS, "chop") {
        let operation = RoomChannelOperation::from_byte(f[1].parse().unwrap()).unwrap();
        let kind = RoomChannelKind::from_byte(f[2].parse().unwrap()).unwrap();
        let packet = server::channel_op(guid(f[0]), operation, kind, &text_of(f[3]).unwrap(), text_of(f[4]).as_deref());
        assert_eq!(hex(&packet), f[5]);
    }
    for f in lines(VECTORS, "chopread") {
        let read = server::read_channel_op(&unhex(f[0]));
        let got = read.as_ref().map_or(("-".to_string(), "-".to_string(), "-".to_string()), |(op, ch, renamed)| {
            ((*op as u8).to_string(), channel_desc(Some(ch)), channel_desc(renamed.as_ref()))
        });
        assert_eq!((b(read.is_some()), got.0.as_str(), got.1.as_str(), got.2.as_str()), (f[1], f[2], f[3], f[4]), "{}", f[0]);
    }
}

fn peer_desc(p: &RoomPeerHint) -> String {
    format!("{}:{}:{}", g(p.id), p.end_point.ip(), p.end_point.port())
}

#[test]
fn peer_list_matches_csharp() {
    for f in lines(VECTORS, "peers") {
        let peers: Vec<RoomPeerHint> = if f[1].is_empty() {
            Vec::new()
        } else {
            f[1].split(',')
                .map(|p| {
                    let (id, rest) = p.split_once(':').unwrap();
                    let (address, port) = rest.rsplit_once(':').unwrap();
                    RoomPeerHint { id: guid(id), end_point: SocketAddr::new(address.parse::<IpAddr>().unwrap(), port.parse().unwrap()) }
                })
                .collect()
        };
        assert_eq!(hex(&server::peer_list(guid(f[0]), &peers)), f[2], "{}", f[1]);
    }
    for f in lines(VECTORS, "peerread") {
        let read = server::read_peer_list(&unhex(f[0]));
        let got = read.as_ref().map_or(String::new(), |l| l.iter().map(peer_desc).collect::<Vec<_>>().join(","));
        assert_eq!((b(read.is_some()), got.as_str()), (f[1], f[2]), "{}", f[0]);
    }
}

fn entry_desc(c: &SpaceChannel) -> String {
    format!("{}:{}:{}:{}:{}:{}", c.id, c.kind as u8, s(Some(&c.name)), c.version, g(c.author), b(c.deleted))
}

#[test]
fn channel_table_matches_csharp() {
    for f in lines(VECTORS, "table") {
        let entries: Vec<SpaceChannel> = if f[1].is_empty() {
            Vec::new()
        } else {
            f[1].split(',')
                .map(|e| {
                    let p: Vec<&str> = e.split(':').collect();
                    SpaceChannel {
                        id: p[0].into(),
                        kind: RoomChannelKind::from_byte(p[1].parse().unwrap()).unwrap(),
                        name: text_of(p[2]).unwrap(),
                        version: p[3].parse().unwrap(),
                        author: guid(p[4]),
                        deleted: p[5] == "1",
                    }
                })
                .collect()
        };
        let packets: Vec<String> = server::channel_table(guid(f[0]), &entries).iter().map(|p| hex(p)).collect();
        assert_eq!(packets.join(","), f[2]);
        assert!(packets.iter().all(|p| p.len() / 2 <= screenflow_room::packet::MAXIMUM_SIZE && p.len() / 2 > HEADER));
    }
    for f in lines(VECTORS, "tableread") {
        let read = server::read_channel_table(&unhex(f[0]));
        let got = read.as_ref().map_or(String::new(), |l| l.iter().map(entry_desc).collect::<Vec<_>>().join(","));
        assert_eq!((b(read.is_some()), got.as_str()), (f[1], f[2]), "{}", f[0]);
    }
}
