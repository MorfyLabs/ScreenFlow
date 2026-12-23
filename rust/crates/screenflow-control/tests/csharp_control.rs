//! O controle remoto conferido com vetores gerados pela versão em C# 1.8.5: formato dos eventos, área do mouse, contas
//! de quem assiste, cores das setas, porta de entrada, pedidos e o lado de quem transmite (cenários aleatórios com o
//! que foi injetado, quem está liberado, as setas e os avisos depois de cada passo).

use screenflow_control::area::{RemoteInputArea, ScreenRect};
use screenflow_control::event::{self, GamepadState, RemoteInputEvent, RemoteInputKind};
use screenflow_control::gate::{RemoteControlScope, RemoteInputGate};
use screenflow_control::host::{GrantOutcome, InputInjector, RemoteControlAuthority, RemoteControlHost, VirtualPad, VirtualPadFactory};
use screenflow_control::mapping::{self, GamepadSampler};
use screenflow_control::palette;
use screenflow_control::requests::{RemoteControlRequest, RemoteControlRequests, RequestOutcome};
use screenflow_media::layout::RelativeRect;
use screenflow_net::backoff::DotnetRandom;
use screenflow_security::b64;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

fn text(field: &str) -> String {
    String::from_utf8(b64::decode(field).unwrap()).unwrap()
}

fn opt(field: &str) -> Option<String> {
    (field != "<null>").then(|| text(field))
}

fn ev(e: &RemoteInputEvent) -> String {
    let p = &e.pad;
    format!(
        "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
        e.kind as u8,
        e.x,
        e.y,
        e.button,
        e.down as u8,
        e.delta,
        e.horizontal as u8,
        e.virtual_key,
        e.scan_code,
        e.extended as u8,
        p.buttons,
        p.left_trigger,
        p.right_trigger,
        p.left_x,
        p.left_y,
        p.right_x,
        p.right_y,
        e.virtual_desk as u8
    )
}

fn evs(list: &[RemoteInputEvent]) -> String {
    list.iter().map(ev).collect::<Vec<_>>().join(";")
}

fn parse_ev(text: &str) -> RemoteInputEvent {
    let v: Vec<i64> = text.split(',').map(|x| x.parse().unwrap()).collect();
    RemoteInputEvent {
        kind: RemoteInputKind::from_byte(v[0] as u8).unwrap(),
        x: v[1] as u16,
        y: v[2] as u16,
        button: v[3] as u8,
        down: v[4] == 1,
        delta: v[5] as i16,
        horizontal: v[6] == 1,
        virtual_key: v[7] as u16,
        scan_code: v[8] as u16,
        extended: v[9] == 1,
        pad: GamepadState {
            buttons: v[10] as u16,
            left_trigger: v[11] as u8,
            right_trigger: v[12] as u8,
            left_x: v[13] as i16,
            left_y: v[14] as i16,
            right_x: v[15] as i16,
            right_y: v[16] as i16,
        },
        virtual_desk: v[17] == 1,
    }
}

fn parse_evs(text: &str) -> Vec<RemoteInputEvent> {
    if text.is_empty() { Vec::new() } else { text.split(';').map(parse_ev).collect() }
}

fn rect(text: &str) -> ScreenRect {
    let v: Vec<i32> = text.split(',').map(|x| x.parse().unwrap()).collect();
    ScreenRect::new(v[0], v[1], v[2], v[3])
}

fn rs(r: &ScreenRect) -> String {
    format!("{},{},{},{}", r.x, r.y, r.width, r.height)
}

fn point(p: Option<(u16, u16)>) -> String {
    p.map_or("-".into(), |(x, y)| format!("{x},{y}"))
}

fn bits(text: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(text, 16).unwrap())
}

fn pad_text(g: &GamepadState) -> String {
    format!("{},{},{},{},{},{},{}", g.buttons, g.left_trigger, g.right_trigger, g.left_x, g.left_y, g.right_x, g.right_y)
}

fn vid(i: u32) -> Uuid {
    Uuid::parse_str(&format!("00000000-0000-0000-0000-{i:012}")).unwrap()
}

fn last2(id: Uuid) -> String {
    let s = id.to_string();
    s[s.len() - 2..].to_string()
}

fn outcome(o: RequestOutcome) -> &'static str {
    match o {
        RequestOutcome::New => "New",
        RequestOutcome::Duplicate => "Duplicate",
        RequestOutcome::Blocked => "Blocked",
    }
}

fn check_requests(fields: &[&str], failures: &mut Vec<String>) {
    let mut req = RemoteControlRequests::new();
    for step in fields {
        let parts: Vec<&str> = step.split('|').collect();
        let t: i64 = parts[0].parse().unwrap();
        let op: Vec<&str> = parts[1].split(':').collect();
        let v = |i: usize| -> Uuid { vid(op[i].parse().unwrap()) };
        let got = match op[0] {
            "sub" => {
                let request = RemoteControlRequest {
                    viewer_id: v(1),
                    name: text(op[2]),
                    scopes: RemoteControlScope(op[3].parse().unwrap()),
                    at: t,
                    address: opt(op[4]),
                    identity_verified: op[5] == "True",
                    key: None,
                };
                format!("{}:{}", op[..6].join(":"), outcome(req.submit(request)))
            }
            "app" => {
                req.approve(v(1), &text(op[2]), RemoteControlScope(op[3].parse().unwrap()), t);
                parts[1].to_string()
            }
            "deny" => {
                let denied = req.deny(v(1), &text(op[2]), t);
                format!("deny:{}:{}:{}", op[1], op[2], denied.map_or("-".into(), |d| b64::encode(d.name.as_bytes())))
            }
            "forget" => format!("forget:{}:{}", op[1], if req.forget(v(1)) { "True" } else { "False" }),
            "tick" => format!("tick:{}", req.tick(t).iter().map(|x| last2(x.viewer_id)).collect::<Vec<_>>().join(",")),
            "blk" => format!("blk:{}:{}:{}", op[1], op[2], if req.is_blocked(v(1), &text(op[2]), t) { "True" } else { "False" }),
            other => panic!("{other}"),
        };
        let pend = req
            .pending()
            .iter()
            .map(|p| {
                let address = p.address.as_ref().map_or("<null>".into(), |a| b64::encode(a.as_bytes()));
                format!("{}/{}/{}/{}/{}/{}", last2(p.viewer_id), b64::encode(p.name.as_bytes()), p.scopes.0, p.at, address, if p.identity_verified { "True" } else { "False" })
            })
            .collect::<Vec<_>>()
            .join(",");
        let h = req.history();
        let last = h[h.len().saturating_sub(2)..]
            .iter()
            .map(|x| format!("{}/{}/{}/{}/{:?}", x.at, last2(x.viewer_id), b64::encode(x.name.as_bytes()), x.scopes.0, x.action))
            .collect::<Vec<_>>()
            .join(",");
        let line = format!("{t}|{got}|{pend}|{}|{last}", h.len());
        if line != *step {
            failures.push(format!("req\n  rust: {line}\n  c#:   {step}"));
            return;
        }
    }
}

#[derive(Default)]
struct Injected {
    log: Vec<RemoteInputEvent>,
    mode: i32,
    cursor: (u16, u16),
    throw: bool,
    k: i64,
}

#[derive(Clone, Default)]
struct FakeInjector(Arc<Mutex<Injected>>);

impl InputInjector for FakeInjector {
    fn inject(&self, e: &RemoteInputEvent) -> Result<(), String> {
        let mut s = self.0.lock().unwrap();
        s.log.push(*e);
        if s.throw && e.kind == RemoteInputKind::Key { Err("falhou".into()) } else { Ok(()) }
    }

    fn cursor_position(&self) -> Result<Option<(u16, u16)>, String> {
        let mut s = self.0.lock().unwrap();
        let last = s.log.iter().rev().find(|e| e.virtual_desk).copied();
        match s.mode {
            0 => Ok(None),
            1 => Ok(Some(s.cursor)),
            2 => Err("cursor".into()),
            3 => Ok(Some(match last {
                Some(m) if m.kind == RemoteInputKind::MouseMove => (m.x, m.y),
                _ => s.cursor,
            })),
            // Perto de onde a seta deixou o ponteiro (dentro ou fora da tolerância), como o `Off()` do gerador.
            _ => Ok(Some(match last {
                Some(m) if m.kind == RemoteInputKind::MouseMove => {
                    let mut off = || {
                        s.k += 1;
                        (s.k * 37) % 401 - 200
                    };
                    let x = (m.x as i64 + off()).clamp(0, 65535) as u16;
                    let y = (m.y as i64 + off()).clamp(0, 65535) as u16;
                    (x, y)
                }
                _ => s.cursor,
            })),
        }
    }
}

struct FakePads(bool);

impl VirtualPadFactory for FakePads {
    fn driver_available(&self) -> bool {
        self.0
    }

    fn create(&self) -> Option<Box<dyn VirtualPad>> {
        None
    }
}

#[derive(Clone, Default)]
struct FakeAuth(Arc<AtomicBool>);

impl RemoteControlAuthority for FakeAuth {
    fn may_request_remote_control(&self, member: Option<Uuid>) -> bool {
        !(self.0.load(Ordering::SeqCst) && member == Some(vid(99)))
    }
}

fn grant_text(o: GrantOutcome) -> String {
    format!("{o:?}")
}

fn check_host(fields: &[&str], failures: &mut Vec<String>) {
    let injector = FakeInjector::default();
    let auth = FakeAuth::default();
    let area: Arc<Mutex<Option<RemoteInputArea>>> =
        Arc::new(Mutex::new(Some(RemoteInputArea::new(ScreenRect::new(0, 0, 1920, 1080), ScreenRect::new(-1920, 0, 3840, 1080)))));
    let use_area = fields[1] == "True";
    let source = area.clone();
    let host = RemoteControlHost::new(
        Box::new(injector.clone()),
        Box::new(FakePads(fields[0] == "True")),
        Some(Box::new(auth.clone())),
        use_area.then(|| Box::new(move || *source.lock().unwrap()) as Box<dyn Fn() -> Option<RemoteInputArea> + Send + Sync>),
    );
    let changed = Arc::new(AtomicUsize::new(0));
    let counter = changed.clone();
    host.on_changed(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    let member = |m: &str| (m != "-").then(|| vid(m.parse().unwrap()));
    for step in &fields[2..] {
        let parts: Vec<&str> = step.split('|').collect();
        let op: Vec<&str> = parts[0].split(':').collect();
        let v = |i: usize| -> u32 { op[i].parse().unwrap() };
        let got = match op[0] {
            "grant" => {
                let expires = (op[4] != "-").then(|| op[4].parse::<i64>().unwrap());
                let o = host.grant(vid(v(1)), &format!("P{}", v(1)), RemoteControlScope(op[2].parse().unwrap()), member(op[3]), expires);
                format!("{}:{}", op[..5].join(":"), grant_text(o))
            }
            "pad" => {
                let o = host.set_gamepad(vid(v(1)), &format!("P{}", v(1)), op[2] == "True", member(op[3]));
                format!("{}:{}", op[..4].join(":"), grant_text(o))
            }
            "rev" => {
                host.revoke(vid(v(1)), op[2] == "True");
                parts[0].to_string()
            }
            "all" => {
                host.revoke_all();
                parts[0].to_string()
            }
            "forget" => {
                host.forget(vid(v(1)));
                parts[0].to_string()
            }
            "tick" => {
                let expired = host.tick(op[1].parse().unwrap());
                format!("tick:{}:{}", op[1], expired.iter().map(|x| format!("{}/{}/{}", last2(x.viewer_id), x.name, x.scope.0)).collect::<Vec<_>>().join(","))
            }
            "area" => {
                *area.lock().unwrap() = (op[1] != "-").then(|| {
                    let (c, s) = op[1].split_once('/').unwrap();
                    RemoteInputArea::new(rect(c), rect(s))
                });
                parts[0].to_string()
            }
            "cur" => {
                let mut s = injector.0.lock().unwrap();
                s.mode = op[1].parse().unwrap();
                let (x, y) = op[2].split_once(',').unwrap();
                s.cursor = (x.parse().unwrap(), y.parse().unwrap());
                parts[0].to_string()
            }
            "auth" => {
                auth.0.store(op[1] == "True", Ordering::SeqCst);
                parts[0].to_string()
            }
            "throw" => {
                injector.0.lock().unwrap().throw = op[1] == "True";
                parts[0].to_string()
            }
            "apply" => {
                let events = parse_evs(op[4]);
                let n = host.apply(vid(v(1)), &events, op[3].parse().unwrap(), member(op[2]));
                format!("{}:{n}", op[..5].join(":"))
            }
            other => panic!("{other}"),
        };
        let log = std::mem::take(&mut injector.0.lock().unwrap().log);
        let grants = host.grants().iter().map(|g| format!("{}/{}/{}", last2(g.viewer_id), g.name, g.scope.0)).collect::<Vec<_>>().join(",");
        let all = host.all_grants().iter().map(|g| format!("{}/{}/{}", last2(g.viewer_id), g.name, g.scope.0)).collect::<Vec<_>>().join(",");
        let ptrs = host
            .pointers()
            .iter()
            .map(|p| format!("{}/{}/{}/{}", last2(p.viewer_id), p.x, p.y, if p.holding { "True" } else { "False" }))
            .collect::<Vec<_>>()
            .join(",");
        let info = (0..4).map(|i| format!("{}/{}", host.scope_of(vid(i)).0, host.expires_at(vid(i)).map_or("-".into(), |x| x.to_string()))).collect::<Vec<_>>().join(",");
        let line = format!("{got}|{}|{grants}|{all}|{ptrs}|{info}|{}|{}", evs(&log), host.pointer_version(), changed.load(Ordering::SeqCst));
        if line != *step {
            failures.push(format!("host\n  rust: {line}\n  c#:   {step}"));
            return;
        }
    }
}

#[test]
fn control_matches_csharp() {
    let data = include_str!("data/csharp-control-1.8.5.txt");
    let mut failures = Vec::new();
    let mut counts = std::collections::BTreeMap::new();
    for line in data.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        *counts.entry(f[0]).or_insert(0) += 1;
        let (got, want) = match f[0] {
            "codec" => {
                let bytes = b64::decode(f[1]).unwrap();
                (event::try_read(&bytes).map_or("bad\t".into(), |e| format!("ok\t{}", evs(&e))), format!("{}\t{}", f[2], f[3]))
            }
            "write" => (b64::encode(event::write(&parse_evs(f[1])).unwrap()), f[2].to_string()),
            "area" => {
                let a = RemoteInputArea::new(rect(f[1]), rect(f[2]));
                let m = a.map(f[3].parse().unwrap(), f[4].parse().unwrap());
                let px = m.map_or((0, 0), |(x, y)| a.to_pixels(x, y));
                (format!("{}\t{}\t{},{}", rs(&a.allowed()), point(m), px.0, px.1), format!("{}\t{}\t{}", f[5], f[6], f[7]))
            }
            "crop" => {
                let region = (f[2] != "-").then(|| {
                    let v: Vec<f64> = f[2].split(',').map(bits).collect();
                    RelativeRect::new(v[0], v[1], v[2], v[3])
                });
                (rs(&RemoteInputArea::crop(rect(f[1]), region.as_ref())), f[3].to_string())
            }
            "vp" => {
                let p = mapping::video_point(f[1].parse().unwrap(), f[2].parse().unwrap(), rect(f[3]), f[4].parse().unwrap(), f[5].parse().unwrap());
                (point(p), f[6].to_string())
            }
            "key" => {
                let (scan, code, ext) = mapping::key_plan(f[1].parse().unwrap(), f[2].parse().unwrap(), f[3] == "True");
                let b = |x: bool| if x { "True" } else { "False" };
                (format!("{},{code},{}", b(scan), b(ext)), f[4].to_string())
            }
            "sampler" => {
                let mut sampler = GamepadSampler::default();
                let mut out = String::new();
                for item in f[1].split(';').filter(|s| !s.is_empty()) {
                    if item == "R" {
                        sampler.reset();
                        out.push_str("R;");
                        continue;
                    }
                    let (read, _) = item.split_once('>').unwrap();
                    let state = (read != "-").then(|| {
                        let v: Vec<i32> = read.split(',').map(|x| x.parse().unwrap()).collect();
                        GamepadState {
                            buttons: v[0] as u16,
                            left_trigger: v[1] as u8,
                            right_trigger: v[2] as u8,
                            left_x: v[3] as i16,
                            left_y: v[4] as i16,
                            right_x: v[5] as i16,
                            right_y: v[6] as i16,
                        }
                    });
                    let next = sampler.next(state);
                    out.push_str(&format!("{}>{};", read, next.map_or("-".into(), |s| pad_text(&s))));
                }
                (out, f[1].to_string())
            }
            "palette" => {
                let mut random = DotnetRandom::new(f[1].parse().unwrap());
                let used: HashSet<u32> = f[2].split(',').filter(|s| !s.is_empty()).map(|c| u32::from_str_radix(c, 16).unwrap()).collect();
                let mut next = |n: usize| (random.next_double() * n as f64) as usize;
                let a = palette::pick(&used, &mut next);
                let b = palette::pick(&used, &mut next);
                (format!("{a:08X}\t{b:08X}"), format!("{}\t{}", f[3], f[4]))
            }
            "gate" => {
                let mut gate = RemoteInputGate::with_rate(RemoteControlScope(f[1].parse().unwrap()), f[2].parse().unwrap(), f[3].parse().unwrap());
                let mut out = Vec::new();
                for step in &f[4..] {
                    let parts: Vec<&str> = step.split(':').collect();
                    let b = |x: bool| if x { "True" } else { "False" };
                    out.push(match parts[0] {
                        "RA" => format!("RA:{}", evs(&gate.release_all())),
                        "RB" => {
                            let released = gate.release_buttons();
                            format!("RB:{}:{}", evs(&released), b(gate.any_button_held()))
                        }
                        "S" => {
                            gate.set_scope(RemoteControlScope(parts[1].parse().unwrap()));
                            step.to_string()
                        }
                        _ => {
                            let accepted = gate.filter(&parse_evs(parts[2]), parts[1].parse().unwrap());
                            format!("F:{}:{}:{}:{}", parts[1], parts[2], evs(&accepted), b(gate.any_button_held()))
                        }
                    });
                }
                (out.join("\t"), f[4..].join("\t"))
            }
            "req" => {
                check_requests(&f[1..], &mut failures);
                continue;
            }
            "host" => {
                check_host(&f[1..], &mut failures);
                continue;
            }
            other => panic!("linha desconhecida: {other}"),
        };
        if got != want {
            failures.push(format!("{}\n  rust: {got}\n  c#:   {want}", &line[..line.len().min(200)]));
        }
    }
    assert!(failures.is_empty(), "{} diferenças:\n{}", failures.len(), failures.iter().take(8).cloned().collect::<Vec<_>>().join("\n"));
    assert!(counts["host"] >= 100 && counts["req"] >= 40 && counts["codec"] > 1000 && counts["gate"] >= 100 && counts["area"] > 2000);
}
