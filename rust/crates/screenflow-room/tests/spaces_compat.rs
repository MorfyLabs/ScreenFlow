//! Confere os servidores com a versão em C# (ScreenFlow 1.8.5): nome e chave da rede do Radmin, convites ("SF2-" e
//! "SF3-"), o convite achado no chat, os IPs para chamar direto, a tabela de canais (as mesmas operações na mesma
//! ordem), a lista de quem já passou pelo servidor e o `Normalize` do servidor.

mod common;

use common::{b, hex, lines, s, text_of, unhex};
use screenflow_room::channels::RoomChannelKind;
use screenflow_room::governance::SpaceOwnerHint;
use screenflow_room::net_time::NetTime;
use screenflow_room::spaces::{self, keys, RoomSpace, SpaceChannel, SpaceChannelTable, SpaceInvite, SpaceKnownMember, SpaceMemberDirectory};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-spaces-1.8.5.txt");

fn report(failures: Vec<String>) {
    assert!(failures.is_empty(), "{} diferenças:\n{}", failures.len(), failures.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
}

fn check(failures: &mut Vec<String>, what: impl FnOnce() -> String, expected: &str, got: &str) {
    if expected != got {
        failures.push(format!("{}: C# {} / Rust {}", what(), &expected[..expected.len().min(200)], &got[..got.len().min(200)]));
    }
}

fn guid(text: &str) -> Uuid {
    Uuid::parse_str(text).unwrap()
}

fn kind(text: &str) -> RoomChannelKind {
    RoomChannelKind::from_byte(text.parse().unwrap()).unwrap()
}

fn ch(c: Option<&SpaceChannel>) -> String {
    c.map_or("-".into(), |c| format!("{}|{}|{}|{}|{}|{}", c.id, c.kind as u8, s(Some(&c.name)), c.version, c.author.simple(), b(c.deleted)))
}

fn parse_ch(text: &str) -> SpaceChannel {
    let p: Vec<&str> = text.split('|').collect();
    SpaceChannel { id: p[0].into(), kind: kind(p[1]), name: text_of(p[2]).unwrap(), version: p[3].parse().unwrap(), author: guid(p[4]), deleted: p[5] == "1" }
}

fn mem(m: &SpaceKnownMember) -> String {
    format!("{}|{}|{}|{}|{}", m.id.simple(), s(Some(&m.name)), s(m.signing_key.as_deref()), m.last_seen.to_unix_ms(), b(m.key_changed))
}

fn parse_mem(text: &str) -> SpaceKnownMember {
    let p: Vec<&str> = text.split('|').collect();
    SpaceKnownMember { id: guid(p[0]), name: text_of(p[1]).unwrap(), signing_key: text_of(p[2]), last_seen: NetTime::from_unix_ms(p[3].parse().unwrap()), key_changed: p[4] == "1" }
}

fn list<T>(text: &str, parse: impl Fn(&str) -> T) -> Vec<T> {
    if text.is_empty() { Vec::new() } else { text.split(',').map(parse).collect() }
}

fn inv(invite: Option<&SpaceInvite>) -> String {
    invite.map_or("-".into(), |i| {
        let owner = i.owner.as_ref().map_or("-".into(), |o| format!("{}:{}", o.owner.simple(), hex(&o.key_hash)));
        format!("{}|{}|{}", hex(&i.secret), s(Some(&i.name)), owner)
    })
}

#[test]
fn network_keys_match_csharp() {
    let mut failures = Vec::new();
    for f in lines(VECTORS, "net") {
        let name = text_of(f[0]);
        let got = format!("{}\t{}", s(Some(&keys::clean_network_name(name.as_deref()))), s(Some(&keys::normalize_network_name(name.as_deref()))));
        check(&mut failures, || format!("rede {name:?}"), &format!("{}\t{}", f[1], f[2]), &got);
    }
    for f in lines(VECTORS, "key") {
        let (name, password) = (text_of(f[0]), text_of(f[1]));
        let got = match keys::from_network(name.as_deref(), password.as_deref()) {
            Ok(key) => hex(&key[..]),
            Err(problem) => format!("!{}", s(Some(&problem))),
        };
        check(&mut failures, || format!("chave {name:?}/{password:?}"), f[2], &got);
    }
    for f in lines(VECTORS, "tag") {
        check(&mut failures, || format!("etiqueta {}", f[0]), f[1], &keys::tag_text(&unhex(f[0])));
    }
    report(failures);
}

#[test]
fn invites_match_csharp() {
    let mut failures = Vec::new();
    for f in lines(VECTORS, "invite") {
        let owner = (f[2] != "-").then(|| {
            let (id, hash) = f[2].split_once(':').unwrap();
            SpaceOwnerHint { owner: guid(id), key_hash: unhex(hash) }
        });
        let invite = SpaceInvite { secret: unhex(f[0]), name: text_of(f[1]).unwrap(), owner };
        check(&mut failures, || format!("convite {:?}", invite.name), f[3], &invite.to_code());
    }
    for f in lines(VECTORS, "parse") {
        let code = text_of(f[0]);
        let got = format!("{}\t{}", b(SpaceInvite::looks_like_code(code.as_deref())), inv(SpaceInvite::parse(code.as_deref()).as_ref()));
        check(&mut failures, || format!("abrir {code:?}"), &format!("{}\t{}", f[1], f[2]), &got);
    }
    for f in lines(VECTORS, "find") {
        let text = text_of(f[0]);
        let got = spaces::find_invite(text.as_deref()).map_or("-".into(), |(code, invite)| format!("{}/{}", s(Some(&code)), inv(Some(&invite))));
        check(&mut failures, || format!("chat {text:?}"), f[1], &got);
    }
    report(failures);
}

#[test]
fn peers_match_csharp() {
    let mut failures = Vec::new();
    for f in lines(VECTORS, "peer") {
        let text = text_of(f[0]);
        check(&mut failures, || format!("ip {text:?}"), f[1], &s(spaces::clean_peer(text.as_deref()).as_deref()));
    }
    report(failures);
}

#[test]
fn channel_tables_match_csharp() {
    let mut failures = Vec::new();
    let mut table = SpaceChannelTable::default();
    let mut scenario = "";
    let mut ids: Vec<String> = Vec::new();
    for line in VECTORS.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let at = || format!("cenário {scenario}: {}", &line[..line.len().min(120)]);
        match f[0] {
            "tbl" => {
                table = SpaceChannelTable::default();
                scenario = f[1];
                ids.clear();
            }
            "create" => {
                let expected = f[5];
                let id = if expected.starts_with('!') { String::new() } else { expected.split('|').next().unwrap().to_string() };
                let mut given = Some(id);
                let got = table.create_with_id(kind(f[1]), text_of(f[2]).as_deref(), guid(f[3]), f[4].parse().unwrap(), || given.take().expect("sorteou mais de um id"));
                let got = got.map_or_else(|p| format!("!{}", s(Some(&p))), |c| ch(Some(&c)));
                check(&mut failures, at, expected, &got);
            }
            "rename" => {
                if f[6] == "x" {
                    continue;
                }
                let got = table.rename(kind(f[1]), text_of(f[2]).as_deref(), text_of(f[3]).as_deref(), guid(f[4]), f[5].parse().unwrap());
                check(&mut failures, at, f[6], &got.map_or_else(|p| format!("!{}", s(Some(&p))), |c| ch(Some(&c))));
            }
            "delete" => {
                let got = table.delete(kind(f[1]), text_of(f[2]).as_deref(), guid(f[3]), f[4].parse().unwrap());
                check(&mut failures, at, f[5], &got.map_or_else(|p| format!("!{}", s(Some(&p))), |c| ch(Some(&c))));
            }
            "merge" => {
                let incoming = parse_ch(f[1]);
                if ids.len() < 6 && !ids.contains(&incoming.id) {
                    ids.push(incoming.id.clone());
                }
                check(&mut failures, at, f[3], b(table.merge(&incoming, f[2].parse().unwrap())));
            }
            "expire" => check(&mut failures, at, f[2], &table.expire(f[1].parse().unwrap()).to_string()),
            "snap" => check(&mut failures, at, f[1], &table.snapshot().iter().map(|c| ch(Some(c))).collect::<Vec<_>>().join(",")),
            "vis1" | "vis2" => {
                let kind = if f[0] == "vis1" { RoomChannelKind::Text } else { RoomChannelKind::Voice };
                check(&mut failures, at, f[1], &table.visible(kind).iter().map(|c| ch(Some(c))).collect::<Vec<_>>().join(","));
            }
            _ => {}
        }
    }
    report(failures);
}

#[test]
fn channel_names_match_csharp() {
    // As sondas do C# são os 6 primeiros ids sorteados do cenário (que não aparecem no arquivo) e depois null, "geral"
    // e "Geral"; aqui só dá para conferir as três últimas.
    let mut failures = Vec::new();
    let mut table = SpaceChannelTable::default();
    for line in VECTORS.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "tbl" => table = SpaceChannelTable::default(),
            "create" if !f[5].starts_with('!') => {
                let id = f[5].split('|').next().unwrap().to_string();
                let mut given = Some(id);
                table.create_with_id(kind(f[1]), text_of(f[2]).as_deref(), guid(f[3]), f[4].parse().unwrap(), || given.take().unwrap()).unwrap();
            }
            "rename" if f[6] != "x" => {
                let _ = table.rename(kind(f[1]), text_of(f[2]).as_deref(), text_of(f[3]).as_deref(), guid(f[4]), f[5].parse().unwrap());
            }
            "delete" => {
                let _ = table.delete(kind(f[1]), text_of(f[2]).as_deref(), guid(f[3]), f[4].parse().unwrap());
            }
            "merge" => {
                table.merge(&parse_ch(f[1]), f[2].parse().unwrap());
            }
            "expire" => {
                table.expire(f[1].parse().unwrap());
            }
            "names" => {
                let probes: Vec<&str> = f[1].split(',').collect();
                for (probe, id) in probes[6..].iter().zip([None, Some("geral"), Some("Geral")]) {
                    let got = format!(
                        "{}/{}/{}",
                        s(table.name_of(RoomChannelKind::Text, id).as_deref()),
                        s(table.name_of(RoomChannelKind::Voice, id).as_deref()),
                        ch(table.find(RoomChannelKind::Voice, id))
                    );
                    check(&mut failures, || format!("nome de {id:?}"), probe, &got);
                }
            }
            _ => {}
        }
    }
    report(failures);
}

#[test]
fn member_directories_match_csharp() {
    let mut failures = Vec::new();
    let mut directory = SpaceMemberDirectory::default();
    let mut scenario = "";
    for line in VECTORS.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let at = || format!("cenário {scenario}: {}", &line[..line.len().min(120)]);
        match f[0] {
            "dir" => {
                directory = SpaceMemberDirectory::default();
                scenario = f[1];
            }
            "accept" => check(&mut failures, at, f[3], b(directory.accept_key(guid(f[1]), &text_of(f[2]).unwrap_or_default()))),
            "observe" => {
                let got = directory.observe(guid(f[1]), text_of(f[2]).as_deref(), text_of(f[3]).as_deref(), NetTime::from_unix_ms(f[4].parse().unwrap()));
                check(&mut failures, at, f[5], b(got));
            }
            "all" => {
                check(&mut failures, at, f[1], &directory.all().iter().map(mem).collect::<Vec<_>>().join(","));
                check(&mut failures, at, f[3], &directory.key_of(guid(f[2])).map_or("-".into(), |k| hex(&k)));
            }
            _ => {}
        }
    }
    report(failures);
}

#[test]
fn spaces_normalize_like_csharp() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let mut failures = Vec::new();
    for f in lines(VECTORS, "space") {
        let mut space = RoomSpace::new(NetTime::MIN);
        space.id = guid(f[0]);
        space.name = text_of(f[1]).unwrap();
        space.network_name = text_of(f[2]);
        space.adapter = text_of(f[4]);
        space.manual_peers = list(f[5], |p| text_of(p).unwrap());
        space.color = f[6].parse().unwrap();
        space.last_text_channel = text_of(f[7]);
        space.last_voice_channel = text_of(f[8]);
        space.channels = list(f[9], parse_ch);
        space.members = list(f[10], parse_mem);
        let empty = space.id.is_nil();
        space.normalize(now);
        let got = [
            if empty { "new".to_string() } else { space.id.simple().to_string() },
            s(Some(&space.name)),
            s(space.network_name.as_deref()),
            s(space.adapter.as_deref()),
            space.manual_peers.iter().map(|p| s(Some(p))).collect::<Vec<_>>().join(","),
            space.color.to_string(),
            s(space.last_text_channel.as_deref()),
            s(space.last_voice_channel.as_deref()),
            space.channels.iter().map(|c| ch(Some(c))).collect::<Vec<_>>().join(","),
            space.members.iter().map(mem).collect::<Vec<_>>().join(","),
        ]
        .join("\t");
        check(&mut failures, || format!("servidor {}", f[0]), &f[11..].join("\t"), &got);
        assert!(!space.id.is_nil());
    }
    report(failures);
}
