//! Confere os links do chat e as prévias de vídeo com a versão em C# (ScreenFlow 1.8.5). O C# usa o `Uri` do .NET e
//! o Rust o crate `url`. Com letras fora do ASCII no endereço, o .NET mostra o host em Unicode e o `url` em punycode
//! ("bücher.de" e "xn--bcher-kva.de", que abrem o mesmo site): nesses casos só se confere se vira link e o texto dele.

mod common;

use common::{lines, s, text_of};
use screenflow_room::links;
use url::Url;

const VECTORS: &str = include_str!("data/csharp-links-1.8.5.txt");

fn report(failures: Vec<String>) {
    assert!(failures.is_empty(), "{} diferenças:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn embeds_match_csharp() {
    let mut failures = Vec::new();
    for f in lines(VECTORS, "embed") {
        let raw = text_of(f[0]).unwrap();
        let got = match Url::parse(&raw) {
            Err(_) => "!".to_string(),
            Ok(url) => links::resolve(&url).map_or("-".into(), |i| {
                format!("{}:{}:{}:{}:{}", s(Some(i.provider)), s(Some(i.title)), s(Some(&i.embed_url)), i.allowed_hosts.join(","), s(Some(&links::build_host_page(&i))))
            }),
        };
        if got != f[1] {
            failures.push(format!("{raw}: C# {} / Rust {}", &f[1][..f[1].len().min(60)], &got[..got.len().min(60)]));
        }
    }
    for f in lines(VECTORS, "seconds") {
        let t = text_of(f[0]).unwrap();
        if links::parse_seconds(Some(&t)).to_string() != f[1] {
            failures.push(format!("segundos {t:?}: C# {} / Rust {}", f[1], links::parse_seconds(Some(&t))));
        }
    }
    report(failures);
}

#[test]
fn links_match_csharp() {
    let mut failures = Vec::new();
    for f in lines(VECTORS, "parse") {
        let t = text_of(f[0]).unwrap();
        let got = links::parse(Some(&t)).map_or("-".into(), |u| s(Some(u.as_str())));
        let same = if t.is_ascii() { got == f[1] } else { (got == "-") == (f[1] == "-") };
        if !same {
            failures.push(format!("parse {t:?}: C# {} / Rust {}", text_of(f[1]).unwrap_or("-".into()), text_of(&got).unwrap_or("-".into())));
        }
    }
    for f in lines(VECTORS, "split") {
        let t = text_of(f[0]).unwrap();
        let ascii = t.is_ascii();
        let link = |u: Option<String>| if ascii { u.unwrap_or("-".into()) } else { u.map_or("-".into(), |_| "link".into()) };
        let got: Vec<String> = links::split(Some(&t)).iter().map(|p| format!("{}/{}", s(Some(&p.text)), link(p.url.as_ref().map(|u| s(Some(u.as_str())))))).collect();
        let expected: Vec<String> = common::list(f[1])
            .iter()
            .map(|p| {
                let (text, url) = p.split_once('/').unwrap();
                format!("{text}/{}", link((url != "-").then(|| url.to_string())))
            })
            .collect();
        if got != expected {
            failures.push(format!("split {t:?}\n  C# {:?}\n  RS {:?}", expected.iter().map(|x| dec(x)).collect::<Vec<_>>(), got.iter().map(|x| dec(x)).collect::<Vec<_>>()));
        }
    }
    report(failures);
}

fn dec(part: &str) -> String {
    let (a, b) = part.split_once('/').unwrap();
    format!("{}|{}", text_of(a).unwrap(), if b == "-" || b == "link" { b.to_string() } else { text_of(b).unwrap() })
}
