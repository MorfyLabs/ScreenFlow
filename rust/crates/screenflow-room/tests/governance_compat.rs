//! Confere a governança dos servidores com a versão em C# (ScreenFlow 1.8.5): limpeza de nomes, chaves dos registros,
//! emojis no texto, permissões, o conteúdo de cada registro, a corrente de donos, os registros assinados e os pacotes.

mod common;

use common::{b, hex, lines, s, text_of, unhex};
use screenflow_room::admin::AdminAction;
use screenflow_room::blob::RoomBlobRef;
use screenflow_room::governance::{self as gov, *};
use screenflow_security::signer::SpaceSigner;
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-governance-1.8.5.txt");

fn g(id: Uuid) -> String {
    id.simple().to_string()
}

fn guid(text: &str) -> Uuid {
    text.parse().unwrap()
}

fn list(text: &str) -> Vec<&str> {
    if text.is_empty() { Vec::new() } else { text.split(',').collect() }
}

fn blob_desc(r: Option<&RoomBlobRef>) -> String {
    r.map_or("-".into(), |r| format!("{}/{}", r.id, r.size))
}

fn parse_blob(text: &str) -> Option<RoomBlobRef> {
    let (id, size) = text.split_once('/')?;
    Some(RoomBlobRef { id: id.into(), size: size.parse().unwrap() })
}

#[test]
fn texts_match_csharp() {
    for f in lines(VECTORS, "text") {
        let t = text_of(f[0]).unwrap();
        let got = [
            s(Some(&clean_role_name(Some(&t)))),
            s(Some(&clean_server_name(Some(&t)))),
            s(Some(&clean_emoji_name(Some(&t)))),
            s(Some(&clean_reason(Some(&t)))),
            b(is_valid_role_id(Some(&t))).into(),
            emoji_slot(Some(&t)).map_or("-".into(), |x| x.to_string()),
            parse_decree_key(&t).map_or("-".into(), |(who, action)| format!("{}/{}", g(who), action as u8)),
            SpaceOwnerHint::parse(Some(&t)).map_or("-".into(), |h| h.to_string()),
        ];
        assert_eq!(got.to_vec(), f[1..9].to_vec(), "{:?}", t);
    }
}

#[test]
fn emoji_split_matches_csharp() {
    let known = ["ab", "smile", "x1", "pato_", "aaaaaaaaaaaaaaaaaaaaaaaa", "zz"];
    let lookup = |name: &str| {
        known.iter().position(|k| *k == name).map(|i| SpaceEmoji {
            slot: i as i32 + 1,
            name: name.into(),
            icon: RoomBlobRef { id: format!("{}{i}", "0".repeat(31)), size: 10 },
        })
    };
    for f in lines(VECTORS, "split") {
        let t = text_of(f[0]).unwrap();
        let parts = split_emojis(Some(&t), lookup);
        let got: Vec<String> = parts.iter().map(|(text, e)| format!("{}/{}", s(Some(text)), e.as_ref().map_or("-".into(), |e| e.slot.to_string()))).collect();
        assert_eq!(got.join(","), f[1], "{:?}", t);
    }
}

#[test]
fn permissions_match_csharp() {
    for f in lines(VECTORS, "perm") {
        assert_eq!(permission::expand(f[0].parse().unwrap()).to_string(), f[1]);
    }
    let f = &lines(VECTORS, "permconst")[0];
    assert_eq!([permission::ALL, permission::EVERYONE_DEFAULT, permission::GOVERNING].map(|p| p.to_string()).to_vec(), f[..3].to_vec());
    let catalog: Vec<String> = permission::CATALOG.iter().map(|(p, n, d)| format!("{p}/{}/{}", s(Some(n)), s(Some(d)))).collect();
    assert_eq!(catalog.join(","), f[3]);
}

fn role_desc(r: &RoleDefinition) -> String {
    format!("{}:{}:{}:{}:{}", s(Some(&r.name)), r.color, r.permissions, r.position, b(r.deleted))
}

fn member_desc(m: &MemberGrant) -> String {
    format!("{}:{}", hex(&m.key), m.roles.iter().map(|r| s(Some(r))).collect::<Vec<_>>().join(","))
}

fn sanction_desc(x: &SpaceSanction) -> String {
    format!("{}:{}:{}", x.until, s(Some(&x.reason)), hex(&x.proof))
}

fn decree_desc(d: &SpaceDecree) -> String {
    format!("{}:{}:{}:{}", d.action as u8, d.until, hex(&d.proof), s(Some(&d.text)))
}

fn profile_desc(p: &SpaceProfile) -> String {
    format!("{}:{}:{}", s(Some(&p.name)), blob_desc(p.icon.as_ref()), p.color)
}

fn emoji_desc(e: &EmojiDefinition) -> String {
    format!("{}:{}:{}", s(Some(&e.name)), blob_desc(e.icon.as_ref()), b(e.deleted))
}

fn check_reads<T>(tag: &str, read: impl Fn(&[u8]) -> Option<T>, desc: impl Fn(&T) -> String) {
    for f in lines(VECTORS, tag) {
        assert_eq!(read(&unhex(f[0])).as_ref().map_or("-".into(), &desc), f[1], "{tag} {}", f[0]);
    }
}

#[test]
fn payloads_match_csharp() {
    for f in lines(VECTORS, "role") {
        let p: Vec<&str> = f[0].split(':').collect();
        let role = RoleDefinition {
            name: text_of(p[0]).unwrap(),
            color: p[1].parse().unwrap(),
            permissions: p[2].parse().unwrap(),
            position: p[3].parse().unwrap(),
            deleted: p[4] == "1",
        };
        assert_eq!(hex(&role_payload(&role)), f[1], "{}", f[0]);
    }
    check_reads("roleread", read_role, role_desc);

    for f in lines(VECTORS, "member") {
        let (key, roles) = f[0].split_once(':').unwrap();
        let grant = MemberGrant { key: unhex(key), roles: list(roles).into_iter().map(|r| text_of(r).unwrap()).collect() };
        assert_eq!(hex(&member_payload(&grant)), f[1], "{}", f[0]);
    }
    check_reads("memberread", read_member, member_desc);

    for f in lines(VECTORS, "sanction") {
        let p: Vec<&str> = f[0].split(':').collect();
        let sanction = SpaceSanction { until: p[0].parse().unwrap(), reason: text_of(p[1]).unwrap(), proof: unhex(p[2]) };
        assert_eq!(hex(&sanction_payload(&sanction)), f[1], "{}", f[0]);
    }
    check_reads("sanctionread", read_sanction, sanction_desc);

    for f in lines(VECTORS, "decree") {
        let p: Vec<&str> = f[0].split(':').collect();
        let decree = SpaceDecree {
            action: AdminAction::from_byte(p[0].parse().unwrap()).unwrap(),
            until: p[1].parse().unwrap(),
            proof: unhex(p[2]),
            text: text_of(p[3]).unwrap(),
        };
        assert_eq!(hex(&decree_payload(&decree)), f[1], "{}", f[0]);
    }
    check_reads("decreeread", read_decree, decree_desc);

    for f in lines(VECTORS, "profile") {
        let p: Vec<&str> = f[0].split(':').collect();
        let profile = SpaceProfile { name: text_of(p[0]).unwrap(), icon: parse_blob(p[1]), color: p[2].parse().unwrap() };
        assert_eq!(hex(&profile_payload(&profile)), f[1], "{}", f[0]);
    }
    check_reads("profileread", read_profile, profile_desc);

    for f in lines(VECTORS, "emoji") {
        let p: Vec<&str> = f[0].split(':').collect();
        let emoji = EmojiDefinition { name: text_of(p[0]).unwrap(), icon: parse_blob(p[1]), deleted: p[2] == "1" };
        assert_eq!(emoji_payload(&emoji).map_or("!".into(), |d| hex(&d)), f[1], "{}", f[0]);
    }
    check_reads("emojiread", read_emoji, emoji_desc);
}

fn charters(text: &str) -> Vec<SpaceCharter> {
    list(text).into_iter().map(|c| SpaceCharter::read(&unhex(c)).unwrap()).collect()
}

#[test]
fn charters_match_csharp() {
    for f in lines(VECTORS, "chain") {
        let chain = charters(f[1]);
        assert_eq!(chain.iter().map(|c| hex(&c.to_bytes())).collect::<Vec<_>>().join(","), f[1]);
        assert_eq!(b(SpaceCharter::is_valid_chain(&unhex(f[0]), &chain)), f[2], "{}", f[1]);
    }
    for f in lines(VECTORS, "chsigned") {
        let data = SpaceCharter::signed_data(&unhex(f[0]), guid(f[1]), &unhex(f[2]), f[3].parse().unwrap(), f[4].parse().unwrap(), &unhex(f[5]));
        assert_eq!(hex(&data), f[6]);
        assert_eq!(signer_fingerprint(&unhex(f[2])), f[7]);
    }
    check_reads("charterread", SpaceCharter::read, |c| hex(&c.to_bytes()));
    for f in lines(VECTORS, "hint") {
        let hint = SpaceOwnerHint::parse(Some(f[0])).unwrap();
        assert_eq!(hint.to_string(), f[0]);
        assert_eq!(b(hint.matches(&SpaceCharter::read(&unhex(f[1])).unwrap())), f[2]);
    }
}

fn signer_fingerprint(key: &[u8]) -> String {
    SpaceCharter { owner: Uuid::from_u128(1), owner_key: key.to_vec(), created: 1, epoch: 0, signature: vec![0; 64], proof: Vec::new() }.owner_fingerprint()
}

#[test]
fn rust_charters_form_a_valid_chain() {
    let tag = [7u8; 16];
    let signers: Vec<SpaceSigner> = (0..3).map(|_| SpaceSigner::create()).collect();
    let mut chain = vec![SpaceCharter::create(&tag, &signers[0], Uuid::from_u128(10), 1_700_000_000_000)];
    for i in 1..3 {
        let next = SpaceCharter::transfer(&tag, &chain[i - 1], &signers[i - 1], Uuid::from_u128(10 + i as u128), signers[i].public_key().to_vec(), 1_600_000_000_000);
        chain.push(next);
    }
    assert!(SpaceCharter::is_valid_chain(&tag, &chain));
    assert!(chain.windows(2).all(|w| w[1].created == w[0].created + 1));
    let step = SpaceCharter::transfer_by_proof(&tag, &chain[2], &signers[0], Uuid::from_u128(99), signers[1].public_key().to_vec(), vec![1, 2, 3], 5, 1_800_000_000_000);
    assert_eq!((step.epoch, step.created), (3, 1_800_000_000_000));
    assert_eq!(SpaceCharter::read(&step.to_bytes()), Some(step.clone()));
    chain.push(step);
    assert!(!SpaceCharter::is_valid_chain(&tag, &chain), "troca por enquete só vale conferida com o estado do servidor");
    let entry = GovernanceEntry::create(&tag, &signers[1], GovernanceKind::Profile, PROFILE_KEY, 5, Uuid::from_u128(3), vec![9; 10]);
    assert!(entry.verify_with(&tag, signers[1].public_key()));
    assert!(!entry.verify_with(&tag, signers[0].public_key()));
    assert_eq!(GovernanceEntry::from_bytes(&entry.to_bytes()), Some(entry));
}

#[test]
fn entries_match_csharp() {
    for f in lines(VECTORS, "entry") {
        let (tag, key) = (unhex(f[0]), unhex(f[1]));
        let entry = GovernanceEntry {
            kind: GovernanceKind::from_byte(f[2].parse().unwrap()).unwrap(),
            key: text_of(f[3]).unwrap(),
            version: f[4].parse().unwrap(),
            author: guid(f[5]),
            payload: unhex(f[6]),
            signature: unhex(f[7]),
        };
        let signed = GovernanceEntry::signed_data(&tag, entry.kind, &entry.key, entry.version, entry.author, &entry.payload);
        assert_eq!(hex(&signed), f[8]);
        assert_eq!(hex(&entry.to_bytes()), f[9]);
        assert_eq!(entry.id(), f[10]);
        assert_eq!(entry.target().map_or("-".into(), g), f[11], "{}", entry.key);
        assert_eq!(b(entry.has_valid_key()), f[12], "{}", entry.key);
        assert_eq!(b(entry.verify_with(&tag, &key)), f[13]);
        assert_eq!(entry.wire_length().to_string(), f[14]);
    }
    for f in lines(VECTORS, "entryread") {
        let data = unhex(f[0]);
        let mut offset = 0;
        let read = GovernanceEntry::read(&data, &mut offset);
        assert_eq!(read.map_or("-".into(), |e| hex(&e.to_bytes())), f[1], "{}", f[0]);
        assert_eq!(offset.to_string(), f[2], "{}", f[0]);
        assert_eq!(GovernanceEntry::from_bytes(&data).map_or("-".into(), |e| hex(&e.to_bytes())), f[3]);
    }
}

#[test]
fn packets_match_csharp() {
    let all: Vec<GovernanceEntry> = lines(VECTORS, "entry")
        .iter()
        .map(|f| GovernanceEntry {
            kind: GovernanceKind::from_byte(f[2].parse().unwrap()).unwrap(),
            key: text_of(f[3]).unwrap(),
            version: f[4].parse().unwrap(),
            author: guid(f[5]),
            payload: unhex(f[6]),
            signature: unhex(f[7]),
        })
        .collect();
    for f in lines(VECTORS, "charterpk") {
        let chain = charters(f[1]);
        assert_eq!(hex(&gov::charter_chain(guid(f[0]), &chain)), f[2]);
        assert_eq!(gov::charter_steps(guid(f[0]), &chain).iter().map(|p| hex(p)).collect::<Vec<_>>().join(","), f[3]);
    }
    for f in lines(VECTORS, "entrypk") {
        let (skip, count): (usize, usize) = (f[1].parse().unwrap(), f[2].parse().unwrap());
        let batch = gov::entry_batch(guid(f[0]), &all[skip..skip + count]);
        assert_eq!(batch.iter().map(|p| hex(p)).collect::<Vec<_>>().join(","), f[3]);
    }
    for f in lines(VECTORS, "govread") {
        let read = gov::read_governance(&unhex(f[0]));
        let (charters, entries) = match &read {
            Some(GovernancePacket::Charters(c)) => (c.iter().map(|c| hex(&c.to_bytes())).collect::<Vec<_>>().join(","), String::new()),
            Some(GovernancePacket::Entries(e)) => (String::new(), e.iter().map(|e| hex(&e.to_bytes())).collect::<Vec<_>>().join(",")),
            None => (String::new(), String::new()),
        };
        assert_eq!((b(read.is_some()), charters.as_str(), entries.as_str()), (f[1], f[2], f[3]), "{}", f[0]);
    }
}
