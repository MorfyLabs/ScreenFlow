//! As regras de rede conferidas com vetores gerados pela versão em C# 1.8.5: a ordem dos endereços, a rede preferida,
//! os endereços e o download do Radmin VPN, o estado, o login e o download do Tailscale, o script do firewall e o
//! backoff.

use screenflow_net::backoff::{Backoff, DotnetRandom};
use screenflow_net::local_networks::{LocalNetworkAddress, NetworkKind};
use screenflow_net::{candidates, firewall, preference, radmin, tailscale, weblink};
use std::collections::BTreeMap;
use std::net::IpAddr;

fn decode(field: &str) -> Option<String> {
    if field == "<null>" {
        return None;
    }
    let table = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits = 0u32;
    let mut count = 0;
    let mut out = Vec::new();
    for c in field.bytes().filter(|c| *c != b'=') {
        bits = (bits << 6) | table.iter().position(|t| *t == c).unwrap() as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(String::from_utf8(out).unwrap())
}

fn kind(text: &str) -> NetworkKind {
    match text {
        "Tailscale" => NetworkKind::Tailscale,
        "Radmin" => NetworkKind::Radmin,
        "Local" => NetworkKind::Local,
        _ => NetworkKind::Other,
    }
}

fn kind_name(kind: NetworkKind) -> &'static str {
    match kind {
        NetworkKind::Tailscale => "Tailscale",
        NetworkKind::Radmin => "Radmin",
        NetworkKind::Local => "Local",
        NetworkKind::Other => "Other",
    }
}

fn list(text: &str) -> Vec<&str> {
    if text.is_empty() { vec![] } else { text.split(',').collect() }
}

fn show(value: &Option<String>) -> String {
    value.as_deref().map(|v| format!("{v:?}")).unwrap_or("<null>".into())
}

#[test]
fn matches_csharp() {
    let data = include_str!("data/csharp-network-1.8.5.txt");
    let mut counts = BTreeMap::<&str, usize>::new();
    for (number, line) in data.lines().enumerate() {
        let f: Vec<&str> = line.split('\t').collect();
        let fail = |got: String| panic!("linha {}: {line}\n  rust: {got}", number + 1);
        *counts.entry(f[0]).or_default() += 1;
        match f[0] {
            "order" => {
                let hosts: Vec<IpAddr> = list(f[1]).iter().map(|a| a.parse().unwrap()).collect();
                let locals: Vec<LocalNetworkAddress> = list(f[2])
                    .iter()
                    .map(|l| {
                        let p: Vec<&str> = l.split('/').collect();
                        LocalNetworkAddress { adapter: "a".into(), address: p[0].parse().unwrap(), kind: kind(p[1]), is_up: p[2] == "True" }
                    })
                    .collect();
                let last = (f[3] != "-").then(|| f[3].parse().unwrap());
                let got: Vec<String> = candidates::order(&hosts, &locals, last).iter().map(|a| a.to_string()).collect();
                if got.join(",") != f[4] {
                    fail(got.join(","));
                }
            }
            "pref" => {
                let value = decode(f[1]);
                let value = value.as_deref();
                let got = (preference::clean(value), preference::kind_of(value).map(kind_name).unwrap_or("-"), preference::label(value));
                if got != (f[2], f[3], decode(f[4]).unwrap().as_str()) {
                    fail(format!("{got:?}"));
                }
                for case in &f[5..] {
                    let (options, want) = case.split_once('=').unwrap();
                    let options = list(options);
                    let picked = preference::pick(value, &options, |o| kind(o.split('#').next().unwrap()));
                    if picked.copied().unwrap_or("-") != want {
                        fail(format!("{case}: {picked:?}"));
                    }
                }
            }
            "rank" => {
                if preference::rank(kind(f[1])).to_string() != f[2] {
                    fail(String::new());
                }
            }
            "host" => {
                let got = radmin::try_parse_host(decode(f[1]).as_deref());
                let text = got.map(|a| a.to_string()).unwrap_or("-".into());
                let is = got.is_some_and(|a| radmin::is_radmin(IpAddr::V4(a)));
                if text != f[2] || is.to_string() != f[3].to_lowercase() {
                    fail(format!("{text} {is}"));
                }
            }
            "bcast" => {
                let mask = (f[2] != "-").then(|| f[2].parse().unwrap());
                let got = radmin::broadcast_for(f[1].parse().unwrap(), mask);
                if got.to_string() != f[3] {
                    fail(got.to_string());
                }
            }
            "aname" => {
                let name = decode(f[1]);
                let got = (radmin::is_radmin_adapter_name(name.as_deref()), tailscale::is_tailscale_adapter_name(name.as_deref()));
                if (got.0.to_string(), got.1.to_string()) != (f[2].to_lowercase(), f[3].to_lowercase()) {
                    fail(format!("{got:?}"));
                }
            }
            "rfind" => {
                let got = radmin::find_installer(&decode(f[1]).unwrap(), radmin::HOME_PAGE);
                let absolute = got.as_ref().map(|u| u.absolute.clone());
                let version = got.as_ref().map(radmin::version_of).unwrap_or_default();
                if absolute != decode(f[2]) || version != f[3] {
                    fail(format!("{} {version}", show(&absolute)));
                }
            }
            "rknown" => {
                let link = weblink::parse(radmin::KNOWN_INSTALLER).unwrap();
                if link.absolute != f[1] || radmin::version_of(&link) != f[2] || !radmin::is_allowed(&link) {
                    fail(link.absolute);
                }
            }
            "rexit" => {
                let got = radmin::explain_exit_code(f[1].parse().unwrap());
                if got != decode(f[2]) {
                    fail(show(&got));
                }
            }
            "ts" => {
                let json = decode(f[1]).unwrap();
                let got = tailscale::TailscaleStatus::parse(&json);
                match (&got, f[2]) {
                    (None, "-" | "throw") => {}
                    (Some(s), _) if f.len() > 3 => {
                        let peers: Vec<String> = s
                            .peers
                            .iter()
                            .map(|p| format!("{};{};{};{};{}", p.host_name, p.dns_name, p.address, p.os, if p.online { "True" } else { "False" }))
                            .collect();
                        let same = Some(s.backend_state.clone()) == decode(f[2])
                            && s.self_address.map(|a| a.to_string()).unwrap_or("-".into()) == f[3]
                            && s.self_name == decode(f[4])
                            && s.auth_url == decode(f[5])
                            && s.running().to_string() == f[6].to_lowercase()
                            && s.needs_login().to_string() == f[7].to_lowercase()
                            && s.peers.len().to_string() == f[8]
                            && Some(peers.join("|")) == decode(f[9]);
                        if !same {
                            fail(format!("{s:?}"));
                        }
                    }
                    _ => fail(format!("{got:?}")),
                }
            }
            "login" => {
                let got = tailscale::is_login_url(decode(f[1]).as_deref());
                if got.to_string() != f[2].to_lowercase() {
                    fail(got.to_string());
                }
            }
            "find" => {
                let got = tailscale::find_login_url(&decode(f[1]).unwrap());
                if got != decode(f[2]) {
                    fail(show(&got));
                }
            }
            "tfind" => {
                let got = tailscale::find_installer(&decode(f[1]).unwrap(), tailscale::PACKAGES_PAGE, f[2]);
                let absolute = got.as_ref().map(|u| u.absolute.clone());
                let version = got.as_ref().map(tailscale::version_of).unwrap_or_default();
                if absolute != decode(f[3]) || version != f[4] {
                    fail(format!("{} {version}", show(&absolute)));
                }
            }
            "tallow" => {
                let got = weblink::parse(&decode(f[1]).unwrap()).is_some_and(|u| tailscale::is_allowed(&u));
                if got.to_string() != f[2].to_lowercase() {
                    fail(got.to_string());
                }
            }
            "tknown" => {
                if tailscale::known_installer(f[1]) != f[2] {
                    fail(tailscale::known_installer(f[1]));
                }
            }
            "tsha" => {
                let got = tailscale::parse_sha256(&decode(f[1]).unwrap());
                if got != decode(f[2]) {
                    fail(show(&got));
                }
            }
            "texit" => {
                let got = tailscale::explain_exit_code(f[1].parse().unwrap());
                if got != decode(f[2]) {
                    fail(show(&got));
                }
            }
            "targs" => {
                if Some(tailscale::silent_arguments("C:\\x y\\t.msi", true)) != decode(f[1]) || Some(tailscale::silent_arguments("t.msi", false)) != decode(f[2]) {
                    fail(String::new());
                }
            }
            "fw" => {}
            "backoff" | "backoff2" => {
                let seed: i32 = f[1].parse().unwrap();
                let mut backoff = if f[0] == "backoff" {
                    Backoff::new(None, None, Some(seed))
                } else {
                    Backoff::new(Some(std::time::Duration::from_millis(100)), Some(std::time::Duration::from_secs(60)), Some(seed))
                };
                for want in f[2].split(',') {
                    let ticks = backoff.next_delay().as_nanos() / 100;
                    let got = ticks as f64 / 10_000.0;
                    if got.to_bits() != u64::from_str_radix(want, 16).unwrap() {
                        fail(format!("{got}"));
                    }
                }
            }
            "rand" => {
                let mut random = DotnetRandom::new(f[1].parse().unwrap());
                for want in f[2].split(',') {
                    let got = random.next_double();
                    if got.to_bits() != u64::from_str_radix(want, 16).unwrap() {
                        fail(format!("{got}"));
                    }
                }
            }
            other => panic!("tipo desconhecido: {other}"),
        }
    }
    // O script do firewall, na ordem em que o gerador os escreveu.
    let scripts: Vec<Option<String>> = data.lines().filter(|l| l.starts_with("fw\t")).map(|l| decode(&l[3..])).collect();
    let rule = |name: &str, protocol: &str, port| firewall::FirewallRule { name: name.into(), protocol: protocol.into(), port };
    let cases: Vec<Result<String, firewall::InvalidRule>> = vec![
        firewall::script(&firewall::default_app(), None, "C:\\Program Files\\ScreenFlow\\ScreenFlow.exe"),
        firewall::script(&firewall::default_app(), Some(&firewall::default_server()), "C:\\Users\\O'Neil\\ScreenFlow.exe"),
        firewall::script(&firewall::app(1, 2, 3, 4), Some(&firewall::server(5, 6, 7)), "C:\\a.exe"),
        firewall::script(&firewall::app(47800, 47801, 47802, 47803), Some(&firewall::server(47810, 47811, 47812)), "C:\\a.exe"),
        firewall::script(&firewall::app(0, 2, 3, 4), None, "C:\\a.exe"),
        firewall::script(&firewall::app(65536, 2, 3, 4), None, "C:\\a.exe"),
        firewall::script(&firewall::default_app(), None, "C:\\a\"b.exe"),
        firewall::script(&firewall::default_app(), None, "  "),
        firewall::script(&[rule("Outro x", "TCP", 5)], None, "C:\\a.exe"),
        firewall::script(&[rule("ScreenFlow x", "tcp", 5)], None, "C:\\a.exe"),
        firewall::script(&[rule("ScreenFlowx", "TCP", 5)], None, "C:\\a.exe"),
        firewall::script(&[], Some(&[]), "C:\\a.exe"),
    ];
    assert_eq!(scripts.len(), cases.len());
    for (index, (want, got)) in scripts.iter().zip(cases).enumerate() {
        let want = want.clone().unwrap();
        match got {
            Ok(script) => assert_eq!(script, want, "script {index}"),
            Err(_) => assert!(want.starts_with("ERR "), "script {index}: o C# fez {want}"),
        }
    }
    for (kind, minimum) in [("order", 1500), ("pref", 16), ("host", 31), ("rfind", 27), ("ts", 26), ("tfind", 36), ("fw", 12), ("rand", 3)] {
        assert!(counts.get(kind).copied().unwrap_or(0) >= minimum, "{kind}: {counts:?}");
    }
}
