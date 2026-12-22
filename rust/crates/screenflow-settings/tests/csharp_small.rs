//! As colunas do chat, os monitores ("Todos os monitores"), o alvo da captura e o .ico do tema conferidos com vetores
//! gerados pela versão em C# 1.8.5.

use screenflow_media::app_audio::CaptureKind;
use screenflow_media::display::{self, CaptureTarget, DisplayMonitor};
use screenflow_security::b64;
use screenflow_settings::{chat_columns, ico};
use std::collections::BTreeMap;

fn bits(text: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(text, 16).unwrap())
}

fn optional(text: &str) -> Option<f64> {
    (text != "-").then(|| bits(text))
}

fn same(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan()),
        (None, None) => true,
        _ => false,
    }
}

fn text(field: &str) -> String {
    String::from_utf8(b64::decode(field).unwrap()).unwrap()
}

fn show_monitor(m: &DisplayMonitor) -> String {
    format!(
        "{},{},{},{},{},{},{},{}",
        m.device_name,
        b64::encode(m.friendly_name.as_bytes()),
        m.width,
        m.height,
        m.refresh_rate_hz,
        if m.is_primary { "True" } else { "False" },
        m.x,
        m.y
    )
}

#[test]
fn matches_csharp() {
    let data = include_str!("data/csharp-small-1.8.5.txt");
    let mut counts = BTreeMap::<&str, usize>::new();
    for (number, line) in data.lines().enumerate() {
        let f: Vec<&str> = line.split('\t').collect();
        let fail = |got: String| panic!("linha {}: {}\n  rust: {got}", number + 1, &line[..line.len().min(300)]);
        *counts.entry(f[0]).or_default() += 1;
        match f[0] {
            "clean" => {
                let width = optional(f[1]);
                let (c, m) = (chat_columns::clean_channels(width), chat_columns::clean_members(width));
                if !same(c, optional(f[2])) || !same(m, optional(f[3])) {
                    fail(format!("{c:?} {m:?}"));
                }
            }
            "fit" => {
                let (c, m) = chat_columns::fit(bits(f[1]), bits(f[2]), bits(f[3]));
                if !same(Some(c), Some(bits(f[4]))) || !same(Some(m), Some(bits(f[5]))) {
                    fail(format!("{c} {m}"));
                }
            }
            "mon" => {
                let monitors: Vec<DisplayMonitor> = if f[1].is_empty() {
                    vec![]
                } else {
                    f[1].split(';')
                        .map(|m| {
                            let p: Vec<&str> = m.split(',').collect();
                            DisplayMonitor {
                                device_name: p[0].into(),
                                friendly_name: text(p[1]),
                                width: p[2].parse().unwrap(),
                                height: p[3].parse().unwrap(),
                                refresh_rate_hz: p[4].parse().unwrap(),
                                is_primary: p[5] == "True",
                                x: p[6].parse().unwrap(),
                                y: p[7].parse().unwrap(),
                                handle: 0,
                            }
                        })
                        .collect()
                };
                let (x, y, w, h) = display::bounding_box(&monitors);
                let offsets: Vec<String> = monitors.iter().map(|m| display::offset_of(m, &monitors)).map(|(x, y)| format!("{x},{y}")).collect();
                let labels: Vec<String> = monitors.iter().map(|m| b64::encode(m.display_label().as_bytes())).collect();
                let mut got = vec![
                    f[1].to_string(),
                    if display::can_combine(&monitors) { "True" } else { "False" }.to_string(),
                    format!("{x},{y},{w},{h}"),
                    offsets.join(";"),
                    labels.join(";"),
                ];
                for id in [None, Some(display::ALL_ID), Some("\\\\.\\DISPLAY1"), Some("\\\\.\\DISPLAY3"), Some("x")] {
                    got.push(display::find(&monitors, id).map(|m| show_monitor(&m)).unwrap_or("-".into()));
                }
                if let Some(first) = monitors.first() {
                    let all = CaptureTarget::all_monitors(&monitors);
                    let one = CaptureTarget::from_monitor(first);
                    got.push(format!("{},{},{},{}", b64::encode(all.label.as_bytes()), all.width, all.height, all.refresh_rate_hz));
                    got.push(format!("{},{}", b64::encode(one.label.as_bytes()), one.id));
                }
                if got.join("\t") != f[1..].join("\t") {
                    fail(got.join("\t"));
                }
            }
            "cam" => {
                let camera = CaptureTarget::from_camera("dev", "Logitech", 1280, 720, 30);
                assert_eq!(camera.kind, CaptureKind::Camera);
                assert_eq!(camera.label, text(f[1]));
                assert_eq!(camera.refresh_rate_hz.to_string(), f[3]);
                assert_eq!(camera.to_string(), text(f[4]));
            }
            "ico" => {
                let images: Vec<(i32, Vec<u8>)> = if f[1].is_empty() {
                    vec![]
                } else {
                    f[1].split(';').map(|i| {
                        let (size, png) = i.split_once(',').unwrap();
                        (size.parse().unwrap(), b64::decode(png).unwrap())
                    }).collect()
                };
                let refs: Vec<(i32, &[u8])> = images.iter().map(|(s, p)| (*s, p.as_slice())).collect();
                let got = match ico::build(&refs) {
                    Ok(bytes) => b64::encode(&bytes),
                    Err(e) => format!("ERR {}", b64::encode(e.0.as_bytes())),
                };
                if got != f[2] {
                    fail(got);
                }
            }
            "iconame" => {
                assert_eq!(ico::name_for(0x22, 0xC5, 0x5E), f[1]);
                assert_eq!(ico::name_for(0, 0, 255), f[2]);
            }
            other => panic!("tipo desconhecido: {other}"),
        }
    }
    assert_eq!(counts.get("mon"), Some(&600));
    assert_eq!(counts.get("fit"), Some(&3000));
}
