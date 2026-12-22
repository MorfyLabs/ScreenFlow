//! O KLIPY e o catálogo de emojis em Rust contra a versão em C# 1.8.5 (vetores de `csharp-klipy-1.8.5.txt`).

mod common;

use common::{b, hex, lines, s, text_of};
use screenflow_room::klipy::{self, KlipyError, KlipyKind};
use sha2::{Digest, Sha256};

const VECTORS: &str = include_str!("data/csharp-klipy-1.8.5.txt");

#[test]
fn chave_igual_a_do_csharp() {
    for v in lines(VECTORS, "key") {
        assert_eq!(b(klipy::is_valid_key(text_of(v[0]).as_deref())), v[1], "{:?}", text_of(v[0]));
    }
}

#[test]
fn url_da_busca_igual_a_do_csharp() {
    for v in lines(VECTORS, "search") {
        let key = text_of(v[0]).unwrap();
        let kind = if v[1] == "1" { KlipyKind::Stickers } else { KlipyKind::Gifs };
        let got = klipy::search_url(&key, kind, text_of(v[2]).as_deref(), v[3].parse().unwrap(), &text_of(v[4]).unwrap(), text_of(v[5]).as_deref(), v[6].parse().unwrap());
        let (absolute, original) = v[7].split_once(':').unwrap();
        assert_eq!(absolute, original);
        assert_eq!(s(got.as_deref()), absolute, "{:?}", text_of(v[2]));
    }
    assert!(klipy::search_url("bad", KlipyKind::Gifs, None, 1, "c", None, 24).is_none());
}

/// Endereços que o .NET aceita e o Rust recusa de propósito: host com letras fora do ASCII (o app só baixa do KLIPY, que
/// não usa isso).
const STRICTER: [&str; 1] = ["https://é.klipy.com/a"];

#[test]
fn enderecos_iguais_aos_do_csharp() {
    for v in lines(VECTORS, "url") {
        let input = text_of(v[0]).unwrap();
        let got = klipy::parse_https(&input);
        let https = input.trim().get(..6).is_some_and(|p| p.eq_ignore_ascii_case("https:"));
        match (v[1], got) {
            ("-", got) => assert!(got.is_none(), "{input:?} {got:?}"),
            (want, Some(url)) => {
                let p: Vec<&str> = want.split(':').collect();
                assert_eq!((s(Some(&url.absolute)), s(Some(&url.host)), b(klipy::is_klipy_url(&url))), (p[0].to_owned(), p[1].to_owned(), p[2]), "{input:?}");
            }
            (want, None) => {
                let p: Vec<&str> = want.split(':').collect();
                assert!(!https || p[2] == "0" || STRICTER.contains(&input.as_str()), "{input:?} {:?}", text_of(p[0]));
            }
        }
    }
}

#[test]
fn respostas_iguais_as_do_csharp() {
    for v in lines(VECTORS, "parse") {
        let json = text_of(v[0]).unwrap();
        let got = match klipy::parse(&json) {
            Ok(page) => format!(
                "ok:{}:{},",
                b(page.has_next),
                page.items
                    .iter()
                    .map(|i| format!("{};{};{};{};{};{};{}", s(Some(&i.slug)), s(Some(&i.title)), s(Some(&i.preview)), s(Some(&i.file)), i.width, i.height, i.size))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Err(KlipyError::Json) => "json".into(),
            Err(KlipyError::Refused(m)) => format!("refused:{}", s(Some(&m))),
        };
        assert_eq!(got, v[1], "{json}");
    }
}

#[test]
fn emojis_iguais_aos_do_csharp() {
    let asset = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../screenflow-app/assets/emoji.txt")).unwrap();
    let all = klipy::parse_emojis(&asset);
    let v = &lines(VECTORS, "emojiasset")[0];
    let joined: Vec<String> = all.iter().map(|e| format!("{}\t{}\t{}", e.emoji, e.name, e.group)).collect();
    assert_eq!((all.len().to_string(), hex(&Sha256::digest(joined.join("\n").as_bytes()))), (v[0].to_owned(), v[1].to_owned()));
    for v in lines(VECTORS, "emojisearch") {
        let query = text_of(v[0]).unwrap();
        let found: Vec<String> = klipy::search_emojis(&all, &query).iter().map(|e| all.iter().position(|x| std::ptr::eq(x, *e)).unwrap().to_string()).collect();
        assert_eq!(found.join(","), v.get(1).copied().unwrap_or(""), "{query:?}");
    }
    for v in lines(VECTORS, "emojiparse") {
        let content = text_of(v[0]).unwrap();
        let parsed: Vec<String> = klipy::parse_emojis(&content).iter().map(|e| format!("{}:{}:{}", s(Some(&e.emoji)), s(Some(&e.name)), s(Some(&e.group)))).collect();
        assert_eq!(format!("{},", parsed.join(",")), v[1], "{content:?}");
    }
}
