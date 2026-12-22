//! As regras de mídia em Rust contra as da versão em C# 1.8.5 (vetores de `csharp-media-1.8.5.txt`, gerados por um
//! programa em C# que usa o `ScreenFlow.Core` da 1.8.5). Os números vão como os bits do double (ou do float), então a
//! comparação é exata.

use chrono::{TimeDelta, TimeZone, Utc};
use screenflow_media::adaptive::{AdaptiveBitrateController, NetworkSample, StreamTarget};
use screenflow_media::app_audio::{self, CaptureKind, MutedApp, ProcessEntry};
use screenflow_media::audio::{self, AudioFrameAction, AudioProfile, MixQueue, PlayoutController, PushToTalk, VoiceGate, VolumeCompensation};
use screenflow_media::capture::CaptureRecoveryPolicy;
use screenflow_media::layout::{self, CaptureArea, PixelRect, RelativeRect};
use screenflow_media::link::{JitterEstimator, LinkAggregator, LinkQuality};
use screenflow_media::media_apps::{self, PlaybackTimeline};
use screenflow_media::quality::{self, Resolution, VideoCodec};
use screenflow_protocol::control::{Stats, StreamMode};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-media-1.8.5.txt");

fn d(field: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(field, 16).unwrap())
}

fn f(field: &str) -> f32 {
    f32::from_bits(u32::from_str_radix(field, 16).unwrap())
}

/// O NaN do .NET (x64) é o negativo; o sinal de um NaN não importa, então todo NaN sai como o dele.
fn dh(value: f64) -> String {
    if value.is_nan() {
        return "fff8000000000000".into();
    }
    format!("{:016x}", value.to_bits())
}

fn fh(value: f32) -> String {
    format!("{:08x}", value.to_bits())
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

fn s(value: Option<&str>) -> String {
    value.map_or("-".into(), |v| hex(v.as_bytes()))
}

fn text_of(field: &str) -> Option<String> {
    (field != "-").then(|| String::from_utf8((0..field.len()).step_by(2).map(|i| u8::from_str_radix(&field[i..i + 2], 16).unwrap()).collect()).unwrap())
}

fn b(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

fn flag(field: &str) -> bool {
    field == "1"
}

fn n<T: std::str::FromStr>(field: &str) -> T
where
    T::Err: std::fmt::Debug,
{
    field.parse().unwrap()
}

fn rect(r: &PixelRect) -> String {
    format!("{},{},{},{}", r.x, r.y, r.width, r.height)
}

fn rects(list: &[PixelRect], sep: &str) -> String {
    list.iter().map(rect).collect::<Vec<_>>().join(sep)
}

fn rel(text: &str) -> RelativeRect {
    let v: Vec<f64> = text.split(',').map(d).collect();
    RelativeRect::new(v[0], v[1], v[2], v[3])
}

fn rel_text(r: &RelativeRect) -> String {
    format!("{},{},{},{}", dh(r.x), dh(r.y), dh(r.width), dh(r.height))
}

fn codec(field: &str) -> VideoCodec {
    VideoCodec::from_i64(n(field)).unwrap()
}

fn floats(field: &str) -> Vec<f32> {
    if field.is_empty() { Vec::new() } else { field.split(',').map(f).collect() }
}

fn floats_text(values: &[f32]) -> String {
    values.iter().map(|v| fh(*v)).collect::<Vec<_>>().join(",")
}

fn gid(i: u32) -> Uuid {
    Uuid::parse_str(&format!("00000000-0000-0000-0000-{i:012}")).unwrap()
}

fn list(field: &str) -> Vec<&str> {
    if field.is_empty() { Vec::new() } else { field.split(',').collect() }
}

#[derive(Default)]
struct Counts(HashMap<&'static str, usize>);

impl Counts {
    fn hit(&mut self, tag: &'static str) {
        *self.0.entry(tag).or_default() += 1;
    }
}

#[test]
fn media_rules_match_csharp() {
    let mut counts = Counts::default();
    let mut abr: Option<AdaptiveBitrateController> = None;
    let mut jitter = (u32::MAX, JitterEstimator::new());
    let mut agg = LinkAggregator::new();
    let mut ptt = (u32::MAX, PushToTalk::new());
    let mut gate = VoiceGate::new();
    let mut gate_lines = 0;
    let mut playout: Option<PlayoutController> = None;
    let mut volume = VolumeCompensation::new();
    let mut mix: Option<MixQueue> = None;
    let mut mix_counter = 0f32;
    let mut mix_channels = 1usize;
    let mut recovery = CaptureRecoveryPolicy::new(1);
    let known: Vec<MutedApp> = [("spotify.exe", "Spotify"), ("chrome.exe", "Google Chrome"), ("discord.exe", "Discord"), ("Ábaco.exe", "ábaco"), ("zeta.exe", "Zeta"), ("ALFA.exe", "alfa")]
        .iter()
        .map(|(e, n)| MutedApp::new(e, n))
        .collect();

    for line in VECTORS.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let tag = fields[0];
        let v = &fields[1..];
        match tag {
            "q" => {
                let resolution = Resolution { label: text_of(v[0]).unwrap(), width: n(v[1]), height: n(v[2]) };
                let (fps, c, sw, sh): (i32, VideoCodec, i32, i32) = (n(v[3]), codec(v[4]), n(v[5]), n(v[6]));
                let target = quality::target_bitrate_kbps(&resolution, fps, c);
                let fit = resolution.fit_to(sw, sh);
                let fitp = resolution.fit_to_pixels(sw, sh);
                let got = [
                    target.to_string(),
                    s(Some(quality::tier_label(&resolution, fps))),
                    quality::camera_overlay_bitrate_kbps(sw, sh, fps, c).to_string(),
                    format!("{},{}", fit.0, fit.1),
                    format!("{},{}", fitp.0, fitp.1),
                ];
                assert_eq!(got.as_slice(), &v[7..12], "{line}");
                assert_eq!(quality::per_viewer_bitrate_kbps(target, d(v[13]), n(v[14])).to_string(), v[15], "{line}");
                assert_eq!(s(Some(quality::codec_label(c))), v[16]);
                counts.hit("q");
            }
            "within" => {
                let r = quality::fit_within(n(v[0]), n(v[1]), n(v[2]), n(v[3]));
                assert_eq!(format!("{},{}", r.0, r.1), v[4], "{line}");
                counts.hit("within");
            }
            "label" => {
                assert_eq!(s(Some(&Resolution::from_label(text_of(v[0]).as_deref()).label)), v[1], "{line}");
                counts.hit("label");
            }
            "codec" => {
                let set = |mask: u32| (0..3).filter(|c| mask >> c & 1 == 1).map(|c| VideoCodec::from_i64(c as i64).unwrap()).collect::<Vec<_>>();
                let pref: i64 = n(v[2]);
                let mut host = set(n(v[0]));
                host.reverse();
                let chosen = quality::choose_codec(&host, &set(n(v[1])), VideoCodec::from_i64(pref));
                assert_eq!(chosen.map_or(-1, |c| c as i64), n::<i64>(v[3]), "{line}");
                counts.hit("codec");
            }
            "abrnew" => {
                let resolution = Resolution::from_label(text_of(v[1]).as_deref());
                abr = Some(AdaptiveBitrateController::new(StreamTarget { bitrate_kbps: n(v[3]), fps: n(v[2]), resolution }, codec(v[4])));
            }
            "abr" => {
                let controller = abr.as_mut().unwrap();
                let sample = NetworkSample {
                    loss_rate: d(v[0]),
                    round_trip_ms: d(v[1]),
                    received_kbps: d(v[2]),
                    decode_fps: d(v[3]),
                    sent_fps: d(v[4]),
                    sent_kbps: d(v[5]),
                    jitter_ms: d(v[6]),
                    rtt_excess_ms: d(v[7]),
                };
                let changed = controller.update(&sample).is_some();
                let c = controller.current();
                let got = [
                    b(changed).to_string(),
                    s(Some(&c.resolution.label)),
                    c.fps.to_string(),
                    c.bitrate_kbps.to_string(),
                    s(Some(controller.last_reason())),
                    controller.up_threshold().to_string(),
                    s(Some(&c.to_string())),
                ];
                assert_eq!(got.as_slice(), &v[8..15], "{line}");
                counts.hit("abr");
            }
            "lq" => {
                let q = LinkQuality::from(d(v[0]), d(v[1]));
                let got = [dh(q.loss_percent), dh(q.ping_ms), b(q.poor()).into(), b(q.severe()).into(), s(Some(&q.describe()))];
                assert_eq!(got.as_slice(), &v[2..7], "{line}");
                counts.hit("lq");
            }
            "jit" => {
                let run: u32 = n(v[0]);
                if jitter.0 != run {
                    jitter = (run, JitterEstimator::new());
                }
                jitter.1.add(n(v[1]), n(v[2]));
                assert_eq!(dh(jitter.1.jitter_ms()), v[3], "{line}");
                counts.hit("jit");
            }
            "aggnew" => agg = LinkAggregator::new(),
            "agg" => {
                let now = Duration::from_millis(n(v[1]));
                match v[0] {
                    "rep" => {
                        let viewer = gid(n(v[2]));
                        let stats = Stats {
                            loss_rate: d(v[3]),
                            round_trip_ms: d(v[4]),
                            received_kbps: d(v[5]),
                            decode_fps: d(v[6]),
                            latency_ms: d(v[7]),
                            jitter_ms: d(v[8]),
                        };
                        agg.report(viewer, &stats, now);
                        assert_eq!(dh(agg.baseline_rtt(viewer)), v[9], "{line}");
                        assert_eq!(agg.count().to_string(), v[10], "{line}");
                    }
                    "rem" => {
                        agg.remove(gid(n(v[2])));
                        assert_eq!(agg.count().to_string(), v[3], "{line}");
                    }
                    _ => {
                        let mask: u32 = n(v[2]);
                        let active = (0..4).filter(|x| mask >> x & 1 == 1).map(gid);
                        let worst = agg.worst(now, active, d(v[3]), d(v[4]));
                        let text = worst.map_or("-".into(), |w| {
                            [w.loss_rate, w.round_trip_ms, w.received_kbps, w.decode_fps, w.sent_fps, w.sent_kbps, w.jitter_ms, w.rtt_excess_ms]
                                .map(dh)
                                .join(",")
                        });
                        assert_eq!(text, v[5], "{line}");
                    }
                }
                counts.hit("agg");
            }
            "aprof" => {
                let voice = AudioProfile::voice(n(v[0]));
                let got = [
                    voice.bitrate_kbps.to_string(),
                    voice.frame_samples().to_string(),
                    s(Some(voice.opus_application())),
                    voice.playback_min_ms().to_string(),
                    voice.playback_max_target_ms().to_string(),
                ];
                assert_eq!(got.as_slice(), &v[1..6], "{line}");
                // O modo e a música vêm de sorteios que o programa não escreve: confere a coerência do perfil.
                let music = flag(v[7]);
                let profile = if music { AudioProfile::for_mode(StreamMode::AudioOnly, 0, n(v[6])) } else { AudioProfile::for_mode(StreamMode::Screen, n(v[6]), 0) };
                let got = [
                    profile.bitrate_kbps.to_string(),
                    b(profile.music).into(),
                    b(profile.redundant()).into(),
                    profile.playback_min_ms().to_string(),
                    profile.playback_max_target_ms().to_string(),
                    s(Some(profile.opus_application())),
                ];
                assert_eq!(got.as_slice(), &v[6..12], "{line}");
                counts.hit("aprof");
            }
            "ptt" => {
                let run: u32 = n(v[0]);
                if ptt.0 != run {
                    ptt = (run, PushToTalk::new());
                }
                let p = &mut ptt.1;
                p.enabled = flag(v[1]);
                let now: i64 = n(v[2]);
                p.set_held(flag(v[4]), now);
                assert_eq!(b(p.should_send(flag(v[3]), now)), v[5], "{line}");
                counts.hit("ptt");
            }
            "gate" => {
                if gate_lines % 40 == 0 {
                    gate = VoiceGate::new();
                }
                gate_lines += 1;
                gate.sensitivity = d(v[0]);
                let open = gate.process(&floats(v[1]));
                // O nível em dB passa por log10, que vem da libm do sistema: os casos foram gerados com a do Linux, e a do
                // Windows (a mesma que o .NET usa lá) pode diferir em 1 ULP, que a multiplicação por 20 leva a 2. O resto
                // tem de bater exato.
                let expected = u64::from_str_radix(v[3], 16).unwrap();
                let ulps = gate.level_db().to_bits().abs_diff(expected);
                assert!(ulps <= 4, "{line}: nível {} ({ulps} ULP)", dh(gate.level_db()));
                let got = [b(open).to_string(), gate.level_byte().to_string(), dh(gate.threshold_db())];
                assert_eq!(got.as_slice(), &[v[2], v[4], v[5]], "{line}");
                counts.hit("gate");
            }
            "gatereset" => {
                gate.reset();
                assert_eq!([b(gate.is_open()).to_string(), dh(gate.level_db())].as_slice(), &v[0..2]);
            }
            "aseq" => {
                let last = (v[0] != "-").then(|| n::<u32>(v[0]));
                let action = audio::classify_audio_frame(last, n(v[1]), flag(v[2]));
                let expected = [AudioFrameAction::Play, AudioFrameAction::RecoverPrevious, AudioFrameAction::Drop, AudioFrameAction::Restart][n::<usize>(v[3])];
                assert_eq!(action, expected, "{line}");
                counts.hit("aseq");
            }
            "playnew" => playout = PlayoutController::new(n(v[0]), n(v[1])),
            "play" => {
                let p = playout.as_mut().unwrap();
                let now = Duration::from_millis(n(v[1]));
                match v[0] {
                    "under" => {
                        p.underrun(now);
                        assert_eq!([p.target_ms().to_string(), p.hard_limit_ms().to_string()].as_slice(), &v[2..4], "{line}");
                    }
                    "reset" => p.reset(),
                    _ => {
                        let speed = p.update(d(v[2]), now);
                        assert_eq!([dh(speed), p.target_ms().to_string()].as_slice(), &v[3..5], "{line}");
                    }
                }
                counts.hit("play");
            }
            "volnew" => {
                volume = VolumeCompensation::new();
                volume.set_enabled(flag(v[0]));
            }
            "vol" => {
                let ms: i64 = n(v[1]);
                if v[0] == "set" {
                    volume.set_volume(f(v[2]), flag(v[3]), ms);
                } else {
                    let mut samples = floats(v[3]);
                    volume.process(&mut samples, n(v[2]), ms);
                    let got = [floats_text(&samples), fh(volume.current_gain()), b(volume.bypassed()).into()];
                    assert_eq!(got.as_slice(), &v[4..7], "{line}");
                }
                counts.hit("vol");
            }
            "mixnew" => {
                mix_channels = n(v[0]);
                mix = MixQueue::new(mix_channels, n(v[1]), n(v[2]));
                mix_counter = 0.0;
            }
            "mix" => {
                let q = mix.as_mut().unwrap();
                if v[0] == "push" {
                    let count: usize = n(v[1]);
                    let samples: Vec<f32> = (0..count)
                        .map(|_| {
                            mix_counter += 1.0;
                            mix_counter
                        })
                        .collect();
                    q.push(&samples);
                    let got = [q.buffered_frames().to_string(), q.dropped_frames().to_string(), b(q.playing()).into()];
                    assert_eq!(got.as_slice(), &v[2..5], "{line}");
                } else {
                    let frames: usize = n(v[1]);
                    let mut output = vec![0.5f32; frames * mix_channels];
                    let got = q.mix_into(&mut output, frames);
                    let got = [got.to_string(), floats_text(&output), q.buffered_frames().to_string(), b(q.playing()).into()];
                    assert_eq!(got.as_slice(), &v[2..6], "{line}");
                }
                counts.hit("mix");
            }
            "exe" => {
                let exe = text_of(v[0]);
                assert_eq!(s(Some(&MutedApp::normalize_exe(exe.as_deref()))), v[1], "{line}");
                assert_eq!(exe.map_or("-".into(), |e| s(Some(&MutedApp::default_name(&e)))), v[2], "{line}");
                counts.hit("exe");
            }
            "norm" => {
                let apps: Vec<Option<MutedApp>> = list(v[0])
                    .into_iter()
                    .map(|item| {
                        (item != "~").then(|| {
                            let (exe, name) = item.split_once(':').unwrap();
                            MutedApp { exe: text_of(exe).unwrap(), name: text_of(name).unwrap() }
                        })
                    })
                    .collect();
                let result: Vec<String> = MutedApp::normalize(&apps).iter().map(|a| format!("{}:{}", s(Some(&a.exe)), s(Some(&a.name)))).collect();
                assert_eq!(result.join(","), v[1], "{line}");
                counts.hit("norm");
            }
            "join" => {
                let names: Vec<String> = (0..n::<usize>(v[0])).map(|x| format!("App{x}")).collect();
                assert_eq!(s(Some(&MutedApp::join_names(&names))), v[1]);
                counts.hit("join");
            }
            "plan" => {
                let processes: HashMap<i32, ProcessEntry> = list(v[0])
                    .into_iter()
                    .map(|p| {
                        let parts: Vec<&str> = p.split(':').collect();
                        let entry = ProcessEntry { id: n(parts[0]), parent_id: n(parts[1]), exe: parts[2].to_string(), started_at: n(parts[3]) };
                        (entry.id, entry)
                    })
                    .collect();
                let sessions: Vec<i32> = list(v[1]).into_iter().map(n).collect();
                let own: i32 = n(v[2]);
                let muted: HashSet<String> = list(v[3]).into_iter().map(String::from).collect();
                let only: HashSet<String> = list(v[4]).into_iter().map(String::from).collect();
                let join = |ids: Vec<i32>, sep: &str| ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(sep);
                assert_eq!(join(app_audio::choose_processes(&sessions, &processes, own, &muted), ","), v[5], "{line}");
                assert_eq!(join(app_audio::choose_only(&sessions, &processes, own, &only), ","), v[6], "{line}");
                for item in list(v[7]) {
                    let (id, chain) = item.split_once(':').unwrap();
                    assert_eq!(join(app_audio::ancestors(n(id), &processes), "."), chain, "{line}");
                }
                counts.hit("plan");
            }
            "pick" => {
                let kind = [CaptureKind::Monitor, CaptureKind::Window, CaptureKind::Camera][n::<usize>(v[0])];
                let window = text_of(v[1]);
                let apps: Vec<MutedApp> = list(v[2]).into_iter().map(|e| known.iter().find(|k| k.exe == e).unwrap().clone()).collect();
                let sound = app_audio::default_sound(kind, window.as_deref(), &apps, flag(v[3]), flag(v[4]));
                assert_eq!(s(Some(&sound.label())), v[5], "{line}");
                let running: Vec<(MutedApp, bool)> = list(v[6])
                    .into_iter()
                    .map(|r| {
                        let parts: Vec<&str> = r.split(':').collect();
                        (MutedApp { exe: text_of(parts[0]).unwrap(), name: text_of(parts[1]).unwrap() }, flag(parts[2]))
                    })
                    .collect();
                let options = app_audio::sound_options(&running, flag(v[3]), flag(v[7]));
                assert_eq!(options.iter().map(|o| s(Some(&o.label()))).collect::<Vec<_>>().join(","), v[8], "{line}");
                counts.hit("pick");
            }
            "area" => {
                let region = (v[1] != "-").then(|| rel(v[1]));
                let masks: Vec<RelativeRect> = if v[2] == "-" || v[2].is_empty() { Vec::new() } else { v[2].split(';').map(rel).collect() };
                let area = CaptureArea { show_cursor: flag(v[0]), region, masks };
                let (sw, sh): (i32, i32) = (n(v[3]), n(v[4]));
                let clean = region.and_then(|r| r.clean());
                let got = [
                    clean.map_or("-".into(), |c| rel_text(&c)),
                    clean.map_or("-".into(), |c| rect(&c.to_pixels(sw, sh))),
                    rect(&area.region_in(sw, sh)),
                    rects(&area.masks_in(sw, sh), ";"),
                    s(Some(&area.describe())),
                ];
                assert_eq!(got.as_slice(), &v[5..10], "{line}");
                counts.hit("area");
            }
            "grid" => {
                let (count, w, h, gap): (i32, i32, i32, i32) = (n(v[0]), n(v[1]), n(v[2]), n(v[3]));
                let shape = layout::grid_shape(count, w, h);
                let got = [format!("{},{}", shape.0, shape.1), rects(&layout::grid_cells(count, w, h), ";"), rects(&layout::fit_cells(count, w, h, gap), ";")];
                assert_eq!(got.as_slice(), &v[4..7], "{line}");
                counts.hit("grid");
            }
            "pip" => {
                let (aw, ah, aspect, fraction) = (d(v[0]), d(v[1]), d(v[2]), d(v[3]));
                let width = layout::pip_width(aw, ah, aspect, fraction);
                assert_eq!(dh(width), v[4], "{line}");
                assert_eq!(dh(layout::pip_fraction_of(width, aw)), v[5], "{line}");
                let height = d(v[6]);
                let place = layout::pip_place(aw, ah, width, height, d(v[7]), d(v[8]), n(v[9]));
                assert_eq!(format!("{},{}", dh(place.0), dh(place.1)), v[10], "{line}");
                let fr = layout::pip_fractions(aw, ah, width, height, d(v[11]), d(v[12]));
                assert_eq!(format!("{},{}", dh(fr.0), dh(fr.1)), v[13], "{line}");
                counts.hit("pip");
            }
            "recnew" => {
                recovery = CaptureRecoveryPolicy::for_target(flag(v[0]));
                assert_eq!(recovery.max_failures().to_string(), v[1]);
            }
            "rec" => {
                let ms: i64 = n(v[1]);
                match v[0] {
                    "start" => recovery.started(ms),
                    "reset" => recovery.reset(),
                    _ => {
                        let step = recovery.failed(ms);
                        let got = [b(step.give_up).to_string(), step.wait.as_millis().to_string(), step.failures.to_string(), recovery.failures().to_string()];
                        assert_eq!(got.as_slice(), &v[2..6], "{line}");
                    }
                }
                counts.hit("rec");
            }
            "mapp" => {
                let (id, exe) = (text_of(v[0]), text_of(v[1]));
                let got = [
                    s(Some(&media_apps::key(id.as_deref()))),
                    s(Some(&media_apps::display_name(id.as_deref()))),
                    b(media_apps::matches(id.as_deref(), exe.as_deref())).into(),
                ];
                assert_eq!(got.as_slice(), &v[2..5], "{line}");
                counts.hit("mapp");
            }
            "ftime" => {
                let ticks: i64 = n(v[0]);
                assert_eq!(s(Some(&media_apps::format_time(TimeDelta::nanoseconds(ticks * 100)))), v[1], "{line}");
                counts.hit("ftime");
            }
            "tline" => {
                let base = Utc.with_ymd_and_hms(2026, 12, 17, 10, 0, 0).unwrap();
                let tick = |t: &str| TimeDelta::nanoseconds(n::<i64>(t) * 100);
                let timeline = PlaybackTimeline { position: tick(v[0]), duration: tick(v[1]), updated_at: base, playing: flag(v[2]) };
                let at = timeline.position_at(base + tick(v[3]));
                assert_eq!((at.num_nanoseconds().unwrap() / 100).to_string(), v[4], "{line}");
                counts.hit("tline");
            }
            "bind" => {
                let sessions: Vec<(String, String, bool, bool)> = list(v[0])
                    .into_iter()
                    .map(|x| {
                        let parts: Vec<&str> = x.split(':').collect();
                        (parts[0].to_string(), text_of(parts[1]).unwrap(), flag(parts[2]), flag(parts[3]))
                    })
                    .collect();
                let opt = |field: &str| (field != "-").then(|| field.to_string());
                let shared = text_of(v[2]);
                let (current, pinned, keep) = (opt(v[1]), opt(v[3]), opt(v[4]));
                let (info, bound) = media_apps::bind(
                    &sessions,
                    |s| s.0.as_str(),
                    |s| s.1.as_str(),
                    current.as_deref(),
                    shared.as_deref(),
                    pinned.as_deref(),
                    |s| s.2,
                    |s| s.3,
                    keep.as_deref(),
                );
                assert_eq!([info.map_or("-", |i| i.0.as_str()), b(bound)].as_slice(), &v[5..7], "{line}");
                counts.hit("bind");
            }
            other => panic!("linha desconhecida: {other}"),
        }
    }
    let expected = [
        ("q", 600),
        ("within", 200),
        ("codec", 300),
        ("abr", 29250),
        ("lq", 400),
        ("jit", 2000),
        ("agg", 1600),
        ("aprof", 100),
        ("ptt", 604),
        ("gate", 400),
        ("aseq", 410),
        ("play", 3007),
        ("vol", 504),
        ("mix", 960),
        ("exe", 500),
        ("norm", 150),
        ("plan", 200),
        ("pick", 200),
        ("area", 507),
        ("grid", 300),
        ("pip", 400),
        ("rec", 600),
        ("mapp", 700),
        ("ftime", 204),
        ("tline", 200),
        ("bind", 400),
    ];
    for (tag, count) in expected {
        assert_eq!(counts.0.get(tag).copied().unwrap_or(0), count, "{tag}");
    }
}

#[test]
fn small_rules() {
    let mut retry = audio::RetryBackoff::default();
    let waits: Vec<u64> = std::iter::from_fn(|| retry.try_next()).map(|d| d.as_secs()).collect();
    assert_eq!(waits, [1, 2, 5, 10, 10, 10]);
    assert_eq!(retry.retries(), retry.max_retries());
    retry.reset();
    assert_eq!(retry.try_next(), Some(Duration::from_secs(1)));
    assert!(PlayoutController::new(0, 10).is_none());
    assert!(MixQueue::new(0, 1, 1).is_none());
    assert!(MixQueue::new(2, 10, 5).is_none());
    // O `Path.GetFileName` do Windows tira a unidade de um nome sem barras.
    assert_eq!(MutedApp::normalize_exe(Some("C:Spotify.EXE")), "spotify.exe");
}
