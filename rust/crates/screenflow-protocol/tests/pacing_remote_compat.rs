//! Ritmo de envio, orçamento de retransmissão, limitadores, busca de mídia e regras do controle remoto: o mesmo roteiro
//! rodado na versão em C# (1.8.5) e aqui, comparado linha a linha (números em double com todos os dígitos).

use screenflow_protocol::control::{AudioApps, AudioAppsRequest, MediaCommand, MediaCommandResult, MediaState, QualityRequest, RemoteAudioApp,
    RemoteQuality, RemoteState};
use screenflow_protocol::pacing::{rate_bytes_per_second, PacedQueue};
use screenflow_protocol::remote::{self, RequestLimiter};
use screenflow_protocol::retransmit::RetransmitBudget;
use screenflow_protocol::seek::{self, RequestDeduper, SeekPhase, SeekTracker};
use std::fmt::Write;
use std::time::Duration;

const EXPECTED: &str = include_str!("data/csharp-pacing-remote-1.8.5.txt");

struct Lcg(u32);

impl Lcg {
    fn next(&mut self, modulo: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1103515245).wrapping_add(12345);
        (self.0 >> 16) % modulo
    }
}

fn us(value: i64) -> Duration {
    Duration::from_micros(value as u64)
}

/// O formato "R" do .NET para os valores deste roteiro.
fn r(value: f64) -> String {
    if value.is_nan() { "NaN".into() } else { format!("{value}") }
}

fn b(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

fn opt(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("-")
}

fn cmd(command: &str, position: f64, key: Option<&str>, delta: f64) -> MediaCommand {
    MediaCommand { command: command.into(), position_seconds: position, session_key: key.map(Into::into), delta_seconds: delta, ..Default::default() }
}

#[allow(clippy::too_many_arguments)]
fn media(can_seek: bool, duration: f64, s0: f64, s1: f64, live: bool, no_seek: Option<&str>, volume: Option<f64>, key: Option<&str>) -> MediaState {
    MediaState {
        app_name: "App".into(), title: "Song".into(), artist: "Art".into(), playing: true, position_seconds: 10.0, duration_seconds: duration,
        can_previous: true, can_next: false, can_play_pause: true, can_seek, cover: None, session_key: key.map(Into::into),
        seek_start_seconds: s0, seek_end_seconds: s1, live, no_seek: no_seek.map(Into::into), volume,
    }
}

fn script() -> String {
    let mut o = String::new();
    let mut rng = Lcg(4242);

    for (avg, up) in [(0.0, 0.0), (5.0, 0.0), (20.0, 0.0), (20.0, 25.0), (50.0, 40.0), (8.0, 100.0)] {
        writeln!(o, "rate {} {} {}", r(avg), r(up), r(rate_bytes_per_second(avg, up))).unwrap();
    }

    let mut q: PacedQueue<i32> = PacedQueue::new(rate_bytes_per_second(20.0, 0.0), us(0));
    let mut item = 0;
    let mut now = 0i64;
    let mut batch = Vec::new();
    for _ in 0..400 {
        now += rng.next(3000) as i64 + 1;
        let roll = rng.next(100);
        if roll < 8 {
            let n = rng.next(60) as i32 + 1;
            let mut items = Vec::new();
            for _ in 0..n {
                items.push((item, 1200 + rng.next(32) as i32));
                item += 1;
            }
            q.enqueue_burst(items, us(now));
            writeln!(o, "burst {now} {n}").unwrap();
        } else if roll < 14 {
            q.enqueue_urgent(item, 1150, us(now));
            item += 1;
        } else if roll < 15 {
            writeln!(o, "trimu {}", q.trim_urgent_to(1000)).unwrap();
        } else if roll < 16 {
            writeln!(o, "trim {}", q.trim_to(20000)).unwrap();
        } else if roll < 17 {
            q.set_bytes_per_second(rate_bytes_per_second(rng.next(80) as f64, 0.0));
        }
        batch.clear();
        q.take(us(now), &mut batch);
        let wait = match q.wait(us(now)) {
            None => "inf".to_string(),
            Some(w) => (w.as_nanos() / 100).to_string(),
        };
        let list: Vec<String> = batch.iter().map(i32::to_string).collect();
        writeln!(o, "take {now} [{}] {} {} {} {} {wait}", list.join(","), q.count(), q.queued_bytes(), q.urgent_bytes(), r(q.required_rate(us(now))))
            .unwrap();
    }

    let mut budget = RetransmitBudget::default();
    now = 0;
    for _ in 0..200 {
        now += rng.next(20000) as i64;
        let bytes = rng.next(40000) as i32;
        let kbps = rng.next(30000) as i32;
        let ok = budget.try_take(bytes, us(now), kbps);
        writeln!(o, "budget {} {} {} {}", b(ok), budget.allowed_bytes, budget.dropped_bytes, budget.dropped_packets).unwrap();
    }

    let mut limiter = RequestLimiter::default();
    let mut ms = 0i64;
    for _ in 0..100 {
        ms += rng.next(900) as i64 - 100;
        o.push(if limiter.try_take(ms) { '1' } else { '0' });
    }
    o.push('\n');

    let mut dedup = RequestDeduper::new(4);
    for id in [0, 0, 1, 2, 1, 3, 4, 5, 6, 1, 2, 6] {
        o.push(if dedup.is_new(id) { '1' } else { '0' });
    }
    o.push('\n');

    let state = RemoteState {
        can_change_quality: true, can_control_media: true, can_choose_apps: true, resolutions: vec!["720p".into(), "1080p".into()],
        frame_rates: vec![30, 60], camera_qualities: vec![], resolution: "1080p".into(), fps: 60, adaptive: true,
    };
    let camera = RemoteState { camera_qualities: vec![RemoteQuality { resolution: "720p".into(), fps: 30 }], ..state.clone() };
    for (res, fps) in [("720p", 30), ("720P", 60), ("1440p", 60), ("", 30), ("720p", 0), ("1080p", 45)] {
        let request = QualityRequest { resolution: res.into(), fps, adaptive: false, from: None };
        writeln!(o, "quality {res} {fps} {} {}", b(remote::accepts_quality(&state, &request)), b(remote::accepts_quality(&camera, &request))).unwrap();
    }

    let medias = [
        media(true, 200.0, 0.0, 0.0, false, None, Some(0.5), Some("k")),
        media(true, 0.0, 0.0, 0.0, false, None, None, None),
        media(true, 3600.0, 3000.0, 3600.0, true, None, None, Some("k")),
        media(false, 200.0, 0.0, 0.0, false, Some("unbound"), None, None),
        media(false, 0.0, 0.0, 0.0, false, None, None, None),
        media(false, 200.0, 0.0, 0.0, false, Some("no-timeline"), None, None),
        media(true, f64::NAN, f64::NAN, 5.0, false, None, Some(f64::INFINITY), None),
        media(true, 100.0, 10.0, 90.0, false, None, Some(1.5), Some("x")),
        MediaState::default(),
    ];
    let commands = [
        cmd("playpause", 0.0, None, 0.0), cmd("previous", 0.0, None, 0.0), cmd("next", 0.0, None, 0.0), cmd("seek", 50.0, None, 0.0),
        cmd("seek", 3500.0, Some("k"), 0.0), cmd("seek", -1.0, None, 0.0), cmd("seek", 201.0, None, 0.0), cmd("seek", 205.0, None, 0.0),
        cmd("volume", 0.3, None, 0.0), cmd("volume", 1.2, None, 0.0), cmd("skip", 0.0, None, 10.0), cmd("skip", 0.0, None, -130.0),
        cmd("skip", 0.0, None, 0.0), cmd("seek", 50.0, Some("z"), 0.0), cmd("outro", 0.0, None, 0.0),
    ];
    for (m, item) in medias.iter().enumerate() {
        let range = seek::range(item);
        writeln!(o, "media {m} {} {} {} {} {} {}", r(range.start), r(range.end), b(range.is_empty()), r(range.length()), b(seek::is_partial(item)),
            seek::explain(item).unwrap_or("-")).unwrap();
        let mut accepts = String::new();
        for c in &commands {
            accepts.push(if remote::accepts_command(&state, item, c) { '1' } else { '0' });
            match seek::target(item, c, 42.0) {
                None => accepts.push_str("(-)"),
                Some(t) => write!(accepts, "({})", r(t)).unwrap(),
            }
        }
        writeln!(o, "accept {m} {accepts}").unwrap();
        let t = remote::trim(item);
        writeln!(o, "trim {m} {} {} {} {} {} {} {}", r(t.position_seconds), r(t.duration_seconds), r(t.seek_start_seconds), r(t.seek_end_seconds),
            t.volume.map(r).unwrap_or("-".into()), opt(&t.session_key), opt(&t.no_seek)).unwrap();
        let moved = MediaState { position_seconds: 20.0, ..item.clone() };
        writeln!(o, "pos {m} {} {} {} {} {} {}", r(remote::position_at(item, 5.0)), r(remote::position_at(item, 500.0)),
            b(remote::should_publish(None, 1.0, item)), b(remote::should_publish(Some(item), 1.0, item)),
            b(remote::should_publish(Some(item), 15.0, item)), b(remote::should_publish(Some(&moved), 1.0, item))).unwrap();
        for other in &medias {
            o.push(if remote::same_track(item, other) { '1' } else { '0' });
        }
        o.push('\n');
    }
    for (duration, a, z) in [(100.0, 0.0, 0.0), (100.0, 10.0, 200.0), (0.0, 5.0, 50.0), (100.0, f64::NAN, 50.0), (0.0, 0.0, 0.0), (100.0, 60.0, 50.0)] {
        let range = seek::from_timeline(duration, a, z);
        writeln!(o, "timeline {} {}", r(range.start), r(range.end)).unwrap();
    }
    let big = MediaState {
        app_name: "á".repeat(200), title: "t".into(), artist: "a".into(), playing: true, position_seconds: -5.0, duration_seconds: 10.0,
        can_previous: true, can_next: true, can_play_pause: true, can_seek: true, cover: Some("A".repeat(90000)), session_key: Some("k".repeat(65)),
        no_seek: Some("n".repeat(33)), volume: Some(-1.0), ..Default::default()
    };
    let tb = remote::trim(&big);
    writeln!(o, "trimbig {} {} {} {} {} {}", tb.app_name.encode_utf16().count(), b(tb.cover.is_none()), b(tb.session_key.is_none()),
        b(tb.no_seek.is_none()), r(tb.volume.unwrap()), r(tb.position_seconds)).unwrap();

    let app = |exe: &str, excluded: bool, playing: bool| RemoteAudioApp { exe: exe.into(), name: exe[..1].to_uppercase(), excluded, playing };
    let apps = AudioApps { apps: vec![app("a.exe", false, true), app("B.exe", true, true), app("c.exe", false, false)] };
    let request = |list: &[&str]| AudioAppsRequest { excluded: list.iter().map(|s| s.to_string()).collect(), from: None };
    writeln!(o, "excl {}", remote::exclusion(&apps, ["b.exe", "x.exe", "X.EXE"], &request(&["A.EXE", "c.exe", "z.exe"])).join(",")).unwrap();
    let no_apps = RemoteState { can_choose_apps: false, ..state.clone() };
    writeln!(o, "apps {} {} {} {}", b(remote::accepts_apps(&state, &request(&["a.exe"]))), b(remote::accepts_apps(&state, &request(&[" "]))),
        b(remote::accepts_apps(&state, &request(&["a"; 25]))), b(remote::accepts_apps(&no_apps, &request(&[])))).unwrap();

    let mut tr = SeekTracker::default();
    let phase = |p: SeekPhase| format!("{p:?}");
    macro_rules! t {
        ($what:literal) => {
            writeln!(o, "seek {} {} {} {} {}", $what, phase(tr.phase), r(tr.target), tr.request_id, opt(&tr.outcome)).unwrap()
        };
    }
    let begin = |v: Option<i64>| v.map(|x| x.to_string()).unwrap_or("null".into());
    let result = |id: i64, outcome: &str| MediaCommandResult { request_id: id, command: "seek".into(), outcome: outcome.into(), position_seconds: 0.0 };
    writeln!(o, "begin {}", begin(tr.begin(30.0, 0))).unwrap();
    t!("a");
    writeln!(o, "begin {}", begin(tr.begin(30.2, 100))).unwrap();
    t!("b");
    writeln!(o, "resolve {}", b(tr.resolve(&result(99, "done"), 200))).unwrap();
    t!("c");
    let first = tr.observe(40.0, 300);
    writeln!(o, "observe {} {}", b(first), b(tr.observe(31.0, 400))).unwrap();
    t!("d");
    let first = tr.tick(4300);
    writeln!(o, "tick {} {}", b(first), b(tr.tick(4500))).unwrap();
    t!("e");
    writeln!(o, "begin {}", begin(tr.begin(60.0, 5000))).unwrap();
    let first = tr.tick(10999);
    writeln!(o, "tick {} {}", b(first), b(tr.tick(11000))).unwrap();
    t!("f");
    writeln!(o, "begin {}", begin(tr.begin(70.0, 12000))).unwrap();
    writeln!(o, "resolve {}", b(tr.resolve(&result(3, "rejected"), 12100))).unwrap();
    t!("g");
    tr.fail("x", 12200);
    t!("h");
    writeln!(o, "begin {}", begin(tr.begin(80.0, 12300))).unwrap();
    tr.fail("unavailable", 12400);
    t!("i");
    tr.reset();
    t!("j");
    writeln!(o, "describe {}|{}|{}|{}|{}", seek::describe("done"), seek::describe("rejected"), seek::describe("unconfirmed"), seek::describe("stale"),
        seek::describe("??")).unwrap();
    o
}

#[test]
fn matches_csharp_script() {
    let actual = script();
    for (n, (a, e)) in actual.lines().zip(EXPECTED.lines()).enumerate() {
        assert_eq!(a, e, "linha {}", n + 1);
    }
    assert_eq!(actual.lines().count(), EXPECTED.lines().count());
}
