//! A leitura do release e as regras do download conferidas com vetores gerados pela versão em C# 1.8.5.

use base64::Engine;
use screenflow_update::integrity;
use screenflow_update::release::{self, ReleaseInfo, Version};
use std::collections::BTreeMap;

fn text(field: &str) -> Option<String> {
    (field != "<null>").then(|| String::from_utf8(base64::engine::general_purpose::STANDARD.decode(field).unwrap()).unwrap())
}

fn version(field: &str) -> Version {
    let parts: Vec<u32> = field.split('.').map(|p| p.parse().unwrap()).collect();
    Version::new(parts[0], parts[1], parts.get(2).copied().unwrap_or(0))
}

fn show(value: &Option<String>) -> String {
    value.as_deref().map(|v| format!("{v:?}")).unwrap_or("<null>".into())
}

/// Endereços que o .NET aceita e o Rust recusa de propósito (ver [`integrity::is_trusted_url`]).
const STRICTER: [&str; 3] = ["https://ｇｉｔｈｕｂ.com/x", "https://gith\u{AD}ub.com/x", "https://github\u{3002}com/x"];

#[test]
fn matches_csharp() {
    let data = include_str!("data/csharp-updates-1.8.5.txt");
    let mut counts = BTreeMap::<String, usize>::new();
    for (number, line) in data.lines().enumerate() {
        let f: Vec<&str> = line.split('\t').collect();
        let fail = |got: String| panic!("linha {}: {line}\n  rust: {got}", number + 1);
        match f[0] {
            "tag" => {
                let got = Version::from_tag(text(f[1]).as_deref());
                let want = (f[2] != "-").then(|| version(f[2]));
                if got != want {
                    fail(format!("{:?} -> {got:?}", text(f[1])));
                }
                *counts.entry(format!("tag {}", got.is_some())).or_default() += 1;
            }
            "newer" => {
                let release = ReleaseInfo {
                    version: version(f[1]),
                    tag: "t".into(),
                    name: "t".into(),
                    notes: String::new(),
                    installer_url: None,
                    installer_name: None,
                    installer_size: 0,
                    sha256_url: None,
                };
                let got = release::is_newer(&release, version(f[2]));
                if got != (f[3] == "True") {
                    fail(format!("{got}"));
                }
                *counts.entry("newer".into()).or_default() += 1;
            }
            "rel" => {
                let json = text(f[1]).unwrap();
                let got = release::parse(&json);
                let kind = match (&got, f[2]) {
                    (Err(_), "throw") => "throw",
                    (Ok(None), "none") => "none",
                    (Ok(Some(r)), "ok") => {
                        let same = r.version == version(f[3])
                            && Some(r.tag.clone()) == text(f[4])
                            && Some(r.name.clone()) == text(f[5])
                            && Some(r.notes.clone()) == text(f[6])
                            && r.installer_url == text(f[7])
                            && r.installer_name == text(f[8])
                            && r.installer_size.to_string() == f[9]
                            && r.sha256_url == text(f[10])
                            && integrity::problem(r).map(str::to_string) == text(f[11]);
                        if !same {
                            fail(format!("{json:?}\n  {r:?}\n  problema {:?}", integrity::problem(r)));
                        }
                        "ok"
                    }
                    _ => fail(format!("{json:?} -> {got:?}")),
                };
                *counts.entry(format!("rel {kind}")).or_default() += 1;
            }
            "url" => {
                let url = text(f[1]);
                let got = integrity::is_trusted_url(url.as_deref());
                let want = f[2] == "True";
                let stricter = !got && want && url.as_deref().is_some_and(|u| STRICTER.contains(&u));
                if got != want && !stricter {
                    fail(format!("{} -> {got}", show(&url)));
                }
                *counts.entry(format!("url {got}")).or_default() += 1;
            }
            "sum" => {
                let got = integrity::parse_checksum(text(f[1]).as_deref());
                if got != text(f[2]) {
                    fail(show(&got));
                }
                *counts.entry(format!("sum {}", got.is_some())).or_default() += 1;
            }
            "size" => {
                let (a, b) = (f[1].parse().unwrap(), f[2].parse().unwrap());
                if integrity::size_matches(a, b) != (f[3] == "True") || integrity::too_large(a, b) != (f[4] == "True") {
                    fail(String::new());
                }
                *counts.entry("size".into()).or_default() += 1;
            }
            other => panic!("tipo desconhecido: {other}"),
        }
    }
    for (kind, minimum) in [
        ("tag true", 35),
        ("tag false", 300),
        ("newer", 300),
        ("rel ok", 150),
        ("rel none", 150),
        ("rel throw", 60),
        ("url true", 20),
        ("url false", 35),
        ("sum true", 10),
        ("sum false", 10),
        ("size", 64),
    ] {
        assert!(counts.get(kind).copied().unwrap_or(0) >= minimum, "{kind}: {counts:?}");
    }
}
