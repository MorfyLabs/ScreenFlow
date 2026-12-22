//! Confere os servidores públicos com a versão em C# (ScreenFlow 1.8.5). As assinaturas ECDSA e as chaves descartáveis
//! são sorteadas a cada vez, então: o Rust lê e confere os pacotes que o C# fez (anúncio, pedido, convite cifrado, com
//! mudanças que devem ser recusadas), os pacotes que o Rust faz são iguais aos do C# fora a assinatura e o que é
//! sorteado, e o convite que o Rust cifra o Rust abre. A lista de anúncios e o limite repetem as mesmas operações.

mod common;

use common::{b, hex, lines, s, text_of, unhex};
use screenflow_room::public_servers::{self, EphemeralKey, PublicServerAd, PublicServerBook, PublicServerLimiter};
use screenflow_room::spaces::SpaceInvite;
use screenflow_security::signer::{self, SpaceSigner, SIGNATURE_BYTES};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-public-1.8.5.txt");

fn report(failures: Vec<String>) {
    assert!(failures.is_empty(), "{} diferenças:\n{}", failures.len(), failures.iter().take(30).cloned().collect::<Vec<_>>().join("\n"));
}

fn check(failures: &mut Vec<String>, what: &str, expected: &str, got: &str) {
    if expected != got {
        failures.push(format!("{}: C# {} / Rust {}", &what[..what.len().min(120)], &expected[..expected.len().min(300)], &got[..got.len().min(300)]));
    }
}

fn guid(text: &str) -> Uuid {
    Uuid::parse_str(text).unwrap()
}

fn ad_text(a: Option<&PublicServerAd>) -> String {
    a.map_or("-".into(), |a| format!("{}|{}|{}|{}|{}|{}|{}|{}", a.owner.simple(), hex(&a.owner_key), hex(&a.tag), s(Some(&a.name)), a.members, a.time, a.key(), a.tag_text()))
}

fn parse_ad(text: &str) -> PublicServerAd {
    let p: Vec<&str> = text.split('|').collect();
    PublicServerAd {
        owner: guid(p[0]),
        owner_key: unhex(p[1]),
        tag: unhex(p[2]).try_into().unwrap(),
        name: text_of(p[3]).unwrap(),
        members: p[4].parse().unwrap(),
        time: p[5].parse().unwrap(),
    }
}

fn signers() -> Vec<SpaceSigner> {
    lines(VECTORS, "signer").iter().map(|f| SpaceSigner::import(&unhex(f[1])).unwrap()).collect()
}

#[test]
fn ads_match_csharp() {
    let signers = signers();
    let mut failures = Vec::new();
    for f in lines(VECTORS, "ad") {
        let signer = &signers[f[0].parse::<usize>().unwrap()];
        let (owner, tag, name) = (guid(f[1]), unhex(f[2]), text_of(f[3]).unwrap());
        let packet = unhex(f[6]);
        let mine = public_servers::ad(owner, signer, &tag, &name, f[4].parse().unwrap(), f[5].parse().unwrap()).unwrap();
        check(&mut failures, &format!("anúncio {name:?}"), &hex(&packet[..packet.len() - SIGNATURE_BYTES]), &hex(&mine[..mine.len() - SIGNATURE_BYTES]));
        let now: i64 = f[7].parse().unwrap();
        check(&mut failures, &format!("ler anúncio {name:?}"), f[8], &ad_text(public_servers::read_ad(&packet, now).as_ref()));
        // A assinatura do Rust também vale.
        check(&mut failures, &format!("ler anúncio do Rust {name:?}"), f[8], &ad_text(public_servers::read_ad(&mine, now).as_ref()));
    }
    for f in lines(VECTORS, "readad") {
        check(&mut failures, &format!("ler {}", f[0]), f[2], &ad_text(public_servers::read_ad(&unhex(f[0]), f[1].parse().unwrap()).as_ref()));
    }
    report(failures);
}

#[test]
fn joins_match_csharp() {
    let mut failures = Vec::new();
    for f in lines(VECTORS, "join") {
        let mine = public_servers::join(guid(f[0]), &unhex(f[1]), &unhex(f[2]), f[3].parse().unwrap()).unwrap();
        check(&mut failures, "pedido", f[4], &hex(&mine));
    }
    for f in lines(VECTORS, "readjoin") {
        let got = public_servers::read_join(&unhex(f[0]), f[1].parse().unwrap())
            .map_or("-".into(), |j| format!("{}|{}|{}", j.requester.simple(), hex(&j.tag), hex(&j.ephemeral_key)));
        check(&mut failures, &format!("ler pedido {}", f[0]), f[2], &got);
    }
    report(failures);
}

#[test]
fn invites_match_csharp() {
    let mut failures = Vec::new();
    let all = VECTORS.lines().collect::<Vec<_>>();
    let mut requester: Option<EphemeralKey> = None;
    let mut opened = 0;
    for line in &all {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "invite" => {
                let key = EphemeralKey::from_scalar(&unhex(f[4])).unwrap();
                check(&mut failures, "chave descartável", f[5], &hex(key.public_key()));
                // O convite que o Rust cifra, para o mesmo pedido, abre com o mesmo resultado que o do C#.
                let signer = SpaceSigner::import(&unhex(f[1])).unwrap();
                let (owner, me, tag, code, time) = (guid(f[2]), guid(f[3]), unhex(f[6]), text_of(f[7]).unwrap(), f[8].parse::<i64>().unwrap());
                let ours = public_servers::invite(owner, &signer, me, &tag, key.public_key(), &code, time).unwrap();
                let theirs = unhex(f[9]);
                check(&mut failures, "tamanho do convite", &theirs.len().to_string(), &ours.len().to_string());
                let ad = PublicServerAd { owner, owner_key: signer.public_key().to_vec(), tag: tag.clone().try_into().unwrap(), name: "Srv".into(), members: 3, time };
                let a = public_servers::open_invite(&theirs, time, &ad, me, &key).map(|(i, c)| (i.secret, c));
                let b = public_servers::open_invite(&ours, time, &ad, me, &key).map(|(i, c)| (i.secret, c));
                check(&mut failures, "convite do Rust", &format!("{a:?}"), &format!("{b:?}"));
                requester = Some(key);
            }
            "open" => {
                let ad = PublicServerAd { owner: guid(f[2]), owner_key: unhex(f[3]), tag: unhex(f[4]).try_into().unwrap(), name: "Srv".into(), members: 3, time: 0 };
                let got = public_servers::open_invite(&unhex(f[1]), f[6].parse().unwrap(), &ad, guid(f[5]), requester.as_ref().unwrap())
                    .map_or("-".into(), |(invite, code)| format!("{}|{}", hex(&invite.secret), s(Some(&code))));
                if got != "-" {
                    opened += 1;
                }
                check(&mut failures, &format!("abrir {}", &f[1][..60]), f[7], &got);
            }
            _ => {}
        }
    }
    assert!(opened > 10, "poucos convites abertos: {opened}");
    report(failures);
}

#[test]
fn invite_round_trip() {
    let signer = SpaceSigner::create();
    let (owner, me) = (Uuid::new_v4(), Uuid::new_v4());
    let invite = SpaceInvite::create(Some("Amigos"));
    let tag = screenflow_room::private_room::room_tag(&invite.secret);
    let owned = SpaceInvite { owner: Some(screenflow_room::governance::SpaceOwnerHint { owner, key_hash: signer::short_hash(signer.public_key()).to_vec() }), ..invite };
    let code = owned.to_code();
    let requester = EphemeralKey::new();
    let now = 1_800_000_000_000;
    let packet = public_servers::invite(owner, &signer, me, &tag, requester.public_key(), &code, now).unwrap();
    let ad = PublicServerAd { owner, owner_key: signer.public_key().to_vec(), tag, name: "Amigos".into(), members: 1, time: now };
    let (opened, text) = public_servers::open_invite(&packet, now, &ad, me, &requester).unwrap();
    assert_eq!(text, code);
    assert_eq!(opened.secret, owned.secret);
    // Outra chave descartável não abre.
    assert!(public_servers::open_invite(&packet, now, &ad, me, &EphemeralKey::new()).is_none());
}

#[test]
fn book_matches_csharp() {
    let mut failures = Vec::new();
    let mut book = PublicServerBook::default();
    for line in VECTORS.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "book" => book = PublicServerBook::default(),
            "accept" => check(&mut failures, line, f[4], b(book.accept(&parse_ad(f[1]), f[2], f[3].parse().unwrap()))),
            "find" => {
                let got = book.find(f[1], f[2].parse().unwrap()).map_or("-".into(), |(a, source)| format!("{}~{source}", ad_text(Some(&a))));
                check(&mut failures, line, f[3], &got);
            }
            "current" => {
                let got = book.current(f[1].parse().unwrap()).iter().map(|(a, source)| format!("{}~{source}~{}", a.key(), a.members)).collect::<Vec<_>>().join(",");
                check(&mut failures, line, if f.len() > 2 { f[2] } else { "" }, &got);
            }
            _ => {}
        }
    }
    report(failures);
}

#[test]
fn limiter_matches_csharp() {
    let mut failures = Vec::new();
    for f in lines(VECTORS, "limit") {
        let mut limiter = PublicServerLimiter::new(f[0].parse().unwrap(), f[1].parse().unwrap(), f[2].parse().unwrap());
        let mut got = String::new();
        for op in f[3].split(',').filter(|o| !o.is_empty()) {
            let (source, rest) = op.split_once('@').unwrap();
            let now: i64 = rest.split_once('=').unwrap().0.parse().unwrap();
            got.push_str(&format!("{source}@{now}={},", b(limiter.allow(source, now))));
        }
        check(&mut failures, "limite", f[3], &got);
    }
    report(failures);
}
