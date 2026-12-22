//! Confere a sala privada com a versão em C# (ScreenFlow 1.8.5): código do convite (e a leitura de códigos digitados
//! errado), etiqueta, chave e resumo do segredo, pacotes lacrados (abrir e lacrar com o mesmo nonce) e a troca de chave.

use std::time::{Duration, Instant};

use screenflow_room::packet;
use screenflow_room::private_room::{self, RoomInvite, RoomKeyExchange, RoomKeyring};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-private-room-1.8.5.txt");

fn lines(tag: &str) -> Vec<Vec<&'static str>> {
    VECTORS.lines().filter(|l| l.split('\t').next() == Some(tag)).map(|l| l.split('\t').skip(1).collect()).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn invites_match_csharp() {
    for f in lines("invite") {
        let invite = RoomInvite { secret: unhex(f[0]), owner: f[1].parse().unwrap(), epoch: f[2].parse().unwrap() };
        assert_eq!(invite.to_code(), f[3]);
    }
    let parses = lines("parse");
    assert!(parses.len() > 500);
    for f in parses {
        let code = String::from_utf8(unhex(f[0])).unwrap();
        let got = RoomInvite::parse(Some(&code)).map_or("-".into(), |i| format!("{}:{}:{}", hex(&i.secret), i.owner, i.epoch));
        assert_eq!(got, f[1], "código {code:?}");
    }
}

#[test]
fn keys_match_csharp() {
    for f in lines("keys") {
        let secret = unhex(f[0]);
        let epoch = f[1].parse().unwrap();
        assert_eq!(hex(&private_room::room_tag(&secret)), f[2]);
        assert_eq!(hex(&*private_room::room_key(&secret, epoch)), f[3]);
        assert_eq!(private_room::fingerprint(&secret, epoch), f[4]);
    }
}

#[test]
fn sealed_packets_match_csharp() {
    for f in lines("seal") {
        let sender: Uuid = f[0].parse().unwrap();
        let secret = unhex(f[1]);
        let epoch: u32 = f[2].parse().unwrap();
        let plain = unhex(f[3]);
        let sealed = unhex(f[4]);
        let key = private_room::room_key(&secret, epoch);
        let tag = private_room::room_tag(&secret);
        let nonce = sealed[private_room::PREFIX_BYTES..private_room::PREFIX_BYTES + private_room::NONCE_BYTES].try_into().unwrap();
        assert_eq!(hex(&private_room::seal_with_nonce(&plain, sender, &tag, epoch, &key, nonce)), f[4]);
        assert_eq!(packet::read_header(&sealed).map(|(_, s)| s), Some(sender));
        assert_eq!(private_room::read_prefix(&sealed), Some((tag, epoch)));
        assert_eq!(private_room::open(&sealed, sender, &key).map_or("-".into(), |p| hex(&p)), f[5]);
        assert_eq!(private_room::open(&unhex(f[6]), sender, &key).map_or("-".into(), |p| hex(&p)), f[7]);
    }
}

#[test]
fn key_exchange_matches_csharp() {
    for f in lines("exchange") {
        let a = RoomKeyExchange::from_scalar(&unhex(f[0])).unwrap();
        assert_eq!(a.public_key(), f[1]);
        let (secret, epoch, recipient): (Vec<u8>, u32, Uuid) = (unhex(f[3]), f[4].parse().unwrap(), f[5].parse().unwrap());
        let to_b = unhex(f[6]);
        let nonce = to_b[..private_room::NONCE_BYTES].try_into().unwrap();
        assert_eq!(hex(&a.wrap_with_nonce(f[2], &secret, epoch, recipient, nonce).unwrap()), f[6]);
        let to_a = unhex(f[7]);
        assert_eq!(a.unwrap(f[2], &to_a, epoch, recipient).map(|s| s.to_vec()), Some(secret.clone()));
        assert!(a.unwrap(f[2], &to_a, epoch + 1, recipient).is_none(), "outra geração não abre");
        assert!(a.unwrap(f[2], &to_a, epoch, Uuid::new_v4()).is_none(), "outra pessoa não abre");
    }
}

#[test]
fn keyring_keeps_previous_key_for_a_while() {
    let me = Uuid::new_v4();
    let ring = RoomKeyring::new();
    let start = Instant::now();
    assert!(ring.seal(&packet::leave(me), me).is_none());
    let old = RoomInvite::create(me);
    ring.use_secret(Some(&old.secret), 0, start, false);
    let sealed_old = ring.seal(&packet::leave(me), me).unwrap();
    assert_eq!(ring.open(&sealed_old, me, start), Some((packet::leave(me), true)));
    let new = RoomInvite::create(me);
    ring.use_secret(Some(&new.secret), 1, start, true);
    assert_eq!(ring.epoch(), 1);
    assert_eq!(ring.open(&sealed_old, me, start + Duration::from_secs(60)), Some((packet::leave(me), false)));
    assert!(ring.matches(&private_room::room_tag(&old.secret), start + Duration::from_secs(60)));
    assert!(ring.open(&sealed_old, me, start + Duration::from_secs(121)).is_none());
    assert!(!ring.matches(&private_room::room_tag(&old.secret), start + Duration::from_secs(121)));
    let sealed_new = ring.seal(&packet::leave(me), me).unwrap();
    assert!(ring.open(&sealed_new, Uuid::new_v4(), start).is_none(), "quem lacrou é quem mandou");
    let round = RoomInvite::parse(Some(&new.to_code())).unwrap();
    assert_eq!(round, RoomInvite { epoch: 0, ..new });
}

#[test]
fn access_rules() {
    let (owner, member, stranger) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let roster = [member];
    assert!(private_room::allows(stranger, owner, false, None, &[]));
    assert!(!private_room::allows(stranger, owner, false, None, &[stranger]));
    assert!(private_room::allows(owner, owner, true, None, &[]));
    assert!(private_room::allows(member, owner, true, Some(&roster), &[]));
    assert!(!private_room::allows(stranger, owner, true, Some(&roster), &[]));
    assert!(!private_room::allows(member, owner, true, None, &[]));
}
