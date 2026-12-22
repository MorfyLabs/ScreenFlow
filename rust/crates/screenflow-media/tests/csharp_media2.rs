//! Lote 2 da mídia contra a versão em C# 1.8.5 (vetores de `csharp-media2-1.8.5.txt`): esticador de tempo, medidor,
//! leitor de trecho, WebP, tratamento de voz e mensagem de voz. Os sinais de áudio são refeitos aqui com o mesmo gerador
//! (a semente vai em cada linha) e as saídas são comparadas pelo FNV-1a dos bits de cada float: igualdade exata.

use screenflow_media::clip::ClipReader;
use screenflow_media::meter::AudioMeter;
use screenflow_media::stretch::{self, TimeStretcher};
use screenflow_media::voice::{self, PeakLimiter, SoftCompressor, UnderrunClassifier, VoiceLeveler, VoiceProcessor};
use screenflow_media::voice_note::{self, EncodeError, VoiceNote, VoiceNoteBuilder};
use screenflow_media::webp::{self, WebPFile};
use std::collections::HashMap;
use std::time::Duration;

const VECTORS: &str = include_str!("data/csharp-media2-1.8.5.txt");

struct Rng(u32);

impl Rng {
    fn next(&mut self, modulo: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1103515245).wrapping_add(12345);
        let high = self.0 >> 16;
        self.0 = self.0.wrapping_mul(1103515245).wrapping_add(12345);
        ((((high as u64) << 16) | (self.0 >> 16) as u64) % modulo as u64) as u32
    }
}

/// O mesmo sinal do gerador em C#.
fn signal(seed: u32, n: usize, kind: u32) -> Vec<f32> {
    let mut rng = Rng(seed);
    let amp = (1 + rng.next(100)) as f32 / 100f32;
    let p = 20 + rng.next(400) as usize;
    let noise = |rng: &mut Rng| (rng.next(65536) as i32 - 32768) as f32 / 32768f32;
    (0..n)
        .map(|i| {
            let v = match kind {
                0 => noise(&mut rng),
                1 => {
                    let t = (i % p) as f32 / p as f32;
                    if t < 0.5 { 4.0 * t - 1.0 } else { 3.0 - 4.0 * t }
                }
                2 => {
                    let t = (i % p) as f32 / p as f32;
                    (if t < 0.5 { 4.0 * t - 1.0 } else { 3.0 - 4.0 * t }) * 0.8 + (rng.next(1001) as i32 - 500) as f32 / 2500f32
                }
                _ => {
                    if (i / p).is_multiple_of(3) { noise(&mut rng) } else { 0.0 }
                }
            };
            v * amp
        })
        .collect()
}

fn fnv(values: &[f32]) -> String {
    let mut h: u64 = 14695981039346656037;
    for x in values {
        let u = if x.is_nan() { 0xffc00000u32 } else { x.to_bits() };
        for k in 0..4 {
            h ^= (u >> (8 * k)) as u8 as u64;
            h = h.wrapping_mul(1099511628211);
        }
    }
    format!("{h:016x}")
}

fn fnv_bytes(values: &[u8]) -> String {
    let mut h: u64 = 14695981039346656037;
    for x in values {
        h ^= *x as u64;
        h = h.wrapping_mul(1099511628211);
    }
    format!("{h:016x}")
}

fn d(field: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(field, 16).unwrap())
}

fn f(field: &str) -> f32 {
    f32::from_bits(u32::from_str_radix(field, 16).unwrap())
}

fn dh(value: f64) -> String {
    if value.is_nan() { "fff8000000000000".into() } else { format!("{:016x}", value.to_bits()) }
}

fn fh(value: f32) -> String {
    if value.is_nan() { "ffc00000".into() } else { format!("{:08x}", value.to_bits()) }
}

/// Igual no Linux (onde os casos foram gerados). No Windows a libm (pow, exp, log, raiz) do .NET e a do Rust são as do
/// sistema e podem diferir nos últimos bits: lá vale uma diferença relativa mínima.
fn same_d(value: f64, expected: &str, at: &str) {
    if cfg!(windows) && !value.is_nan() {
        let wanted = f64::from_bits(u64::from_str_radix(expected, 16).unwrap());
        let close = value == wanted || (value - wanted).abs() <= 1e-9 * wanted.abs().max(1e-300);
        assert!(close, "{at}: {} longe de {expected}", dh(value));
    } else {
        assert_eq!(dh(value), expected, "{at}");
    }
}

fn same_f(value: f32, expected: &str, at: &str) {
    if cfg!(windows) && !value.is_nan() {
        let bits = u32::from_str_radix(expected, 16).unwrap();
        let ulps = (value.to_bits() as i64 - bits as i64).abs();
        assert!(ulps <= 4, "{at}: {} longe de {expected} ({ulps} ULP)", fh(value));
    } else {
        assert_eq!(fh(value), expected, "{at}");
    }
}

/// O hash de um quadro que passou por ganho calculado na libm: exato no Linux; no Windows o ganho já é conferido com
/// tolerância e o quadro pode sair diferente no último bit.
fn same_frame(hash: String, expected: &str, at: &str) {
    if !cfg!(windows) {
        assert_eq!(hash, expected, "{at}");
    }
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

fn b(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

fn n<T: std::str::FromStr>(field: &str) -> T
where
    T::Err: std::fmt::Debug,
{
    field.parse().unwrap()
}

/// Um TimeSpan (em ticks, pode ser negativo) como Duration: negativo vira zero (nos usos daqui dá no mesmo).
fn ticks(value: i64) -> Duration {
    let value = value.max(0) as u64;
    Duration::new(value / 10_000_000, (value % 10_000_000) as u32 * 100)
}

fn ticks_of(value: Duration) -> i64 {
    (value.as_nanos() / 100) as i64
}

fn floats(field: &str) -> Vec<f32> {
    if field.is_empty() { Vec::new() } else { field.split(',').map(f).collect() }
}

fn encode_error(error: EncodeError) -> &'static str {
    match error {
        EncodeError::FrameCount => "!count",
        EncodeError::Waveform => "!wave",
        EncodeError::TooLarge => "!large",
        EncodeError::Packet => "!packet",
    }
}

#[test]
fn media2_matches_csharp() {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut ts: Option<(TimeStretcher, Vec<f32>, usize)> = None;
    let mut meter: Option<AudioMeter> = None;
    let mut reader: Option<ClipReader> = None;
    let mut processor = VoiceProcessor::new(48_000);
    let mut leveler = VoiceLeveler::new();
    let mut compressor = SoftCompressor::new(48_000, -20.0, 2.0, 5.0, 50.0);
    let mut limiter = PeakLimiter::new(48_000, voice::CEILING, 80.0, 1);
    let mut underrun = UnderrunClassifier::new(None);
    let mut builder = VoiceNoteBuilder::new();
    for (number, line) in VECTORS.lines().enumerate() {
        let p: Vec<&str> = line.split('\t').collect();
        let at = format!("linha {}: {}", number + 1, &line[..line.len().min(200)]);
        let tag = p[0];
        *counts.entry(tag).or_default() += 1;
        match tag {
            "ts" => {
                let (rate, ch, frames, kind, seed): (i32, usize, usize, u32, u32) = (n(p[2]), n(p[3]), n(p[4]), n(p[5]), n(p[6]));
                ts = Some((TimeStretcher::new(rate, ch as i32), signal(seed, frames * ch, kind), n(p[7])));
            }
            "tsr" => ts.as_mut().unwrap().0.reset(),
            "tsp" => ts.as_mut().unwrap().2 = n(p[2]),
            "tsc" => {
                let (stretcher, clip, position) = ts.as_mut().unwrap();
                let mut output = vec![0f32; n(p[3])];
                let written = stretcher.process(clip, position, &mut output, d(p[2]));
                assert_eq!(written, n::<usize>(p[4]), "{at}");
                assert_eq!(*position, n::<usize>(p[5]), "{at}");
                assert_eq!(fnv(&output), p[6], "{at}");
            }
            "tsclean" => same_d(stretch::clean_speed(d(p[1])), p[2], &at),
            "met" => {
                meter = AudioMeter::new(n(p[2]), n(p[3]), f(p[4]), f(p[5]));
                assert_eq!(b(meter.is_some()), p[6], "{at}");
            }
            "metd" => meter.as_ref().unwrap().decay(f(p[2])),
            "metr" => meter.as_ref().unwrap().reset(),
            "meta" => {
                let channels: i32 = n(p[2]);
                let samples = signal(n(p[5]), n(p[3]), n(p[4]));
                meter.as_ref().unwrap().add_interleaved(&samples, channels.max(0) as usize);
            }
            "mets" => {
                let m = meter.as_ref().unwrap();
                let mut bands = vec![0f32; n(p[2])];
                m.copy_bands(&mut bands);
                // As bandas passam por senos e cossenos em f32 (a FFT), que vêm da libm do sistema: o .NET no Windows usa a
                // do Windows, e os casos foram gerados no Linux. Lá o hash das bandas não tem como bater; o nível, o pico e
                // as contagens, sim.
                if cfg!(not(windows)) {
                    assert_eq!(fnv(&bands), p[3], "{at}");
                }
                // O nível e o pico passam por raiz/log/exp em f32 da libm: no Windows podem sair 1 ULP diferentes do Linux.
                for (what, value, expected) in [("nível", m.level(), p[4]), ("pico", m.peak(), p[5])] {
                    if cfg!(windows) {
                        let bits = u32::from_str_radix(expected, 16).unwrap();
                        let ulps = (value.to_bits() as i64 - bits as i64).abs();
                        assert!(ulps <= 4, "{at}: {what} {} longe de {expected} ({ulps} ULP)", fh(value));
                    } else {
                        assert_eq!(fh(value), expected, "{at}: {what}");
                    }
                }
                assert_eq!(m.updates(), n::<i64>(p[6]), "{at}");
            }
            "clip" => {
                let channels: i32 = n(p[2]);
                let frames: usize = n(p[4]);
                let samples = signal(n(p[6]), frames * channels.max(1) as usize, n(p[5]));
                reader = ClipReader::new(samples, channels.max(0) as usize, n(p[3]), d(p[7]), ticks(n(p[8])));
                assert_eq!(b(reader.is_some()), p[9], "{at}");
            }
            "clipi" => {
                let r = reader.as_ref().unwrap();
                assert_eq!(ticks_of(r.duration()), n::<i64>(p[2]), "{at}");
                assert_eq!(ticks_of(r.position()), n::<i64>(p[3]), "{at}");
                same_d(r.speed(), p[4], &at);
                assert_eq!(b(r.is_finished()), p[5], "{at}");
            }
            "clips" => reader.as_ref().unwrap().seek(ticks(n(p[2]))),
            "clipv" => reader.as_ref().unwrap().set_speed(d(p[2])),
            "clipp" => reader.as_ref().unwrap().set_paused(p[2] == "1"),
            "clipx" => reader.as_ref().unwrap().stop(),
            "clipr" => {
                let mut output = vec![0.25f32; n(p[2])];
                let (produced, ended) = reader.as_ref().unwrap().read(&mut output);
                assert_eq!(produced, n::<usize>(p[3]), "{at}");
                assert_eq!(b(ended), p[4], "{at}");
                assert_eq!(fnv(&output), p[5], "{at}");
            }
            "clipq" => {
                let r = reader.as_ref().unwrap();
                assert_eq!(ticks_of(r.position()), n::<i64>(p[2]), "{at}");
                same_d(r.speed(), p[3], &at);
                assert_eq!(b(r.paused()), p[4], "{at}");
                assert_eq!(b(r.is_finished()), p[5], "{at}");
            }
            "webp" => {
                let data = unhex(p[1]);
                assert_eq!(b(webp::is_webp(&data)), p[2], "{at}");
                let result = match WebPFile::try_read(&data) {
                    None => "-".to_string(),
                    Some(w) => {
                        let frames: Vec<String> = w
                            .frames
                            .iter()
                            .map(|fr| {
                                format!(
                                    "{},{},{},{},{},{},{},{}",
                                    fr.x,
                                    fr.y,
                                    fr.width,
                                    fr.height,
                                    fr.duration_ms,
                                    b(fr.blend),
                                    b(fr.dispose_to_background),
                                    hex(&fr.image)
                                )
                            })
                            .collect();
                        format!("{},{},{},{};{}", b(w.is_animated), w.width, w.height, w.loops, frames.join("|"))
                    }
                };
                assert_eq!(result, p[3], "{at}");
            }
            "vp" => processor = VoiceProcessor::new(n(p[2])),
            "vpg" => {
                processor.set_manual_gain_db(d(p[2]));
                same_d(processor.manual_gain_db(), p[3], &at);
            }
            "vpa" => processor.auto_gain = p[2] == "1",
            "vpr" => processor.reset(),
            "vpf" => {
                let mut frame = signal(n(p[4]), n(p[2]), n(p[3]));
                if p[5] == "1" {
                    processor.apply_manual_gain(&mut frame);
                } else {
                    processor.process(&mut frame, p[6] == "1");
                }
                same_frame(fnv(&frame), p[7], &at);
                same_d(processor.auto_gain_db(), p[8], &at);
            }
            "lev" => leveler = VoiceLeveler::new(),
            "leve" => leveler.enabled = p[2] == "1",
            "levf" => {
                let mut frame = signal(n(p[4]), n(p[2]), n(p[3]));
                leveler.process(&mut frame);
                same_frame(fnv(&frame), p[5], &at);
                same_d(leveler.gain_db(), p[6], &at);
            }
            "comp" => compressor = SoftCompressor::new(n(p[2]), d(p[3]), d(p[4]), d(p[5]), d(p[6])),
            "compr" => compressor.reset(),
            "compf" => {
                let mut frame = signal(n(p[4]), n(p[2]), n(p[3]));
                compressor.process(&mut frame);
                same_frame(fnv(&frame), p[5], &at);
                same_d(compressor.reduction_db(), p[6], &at);
            }
            "lim" => limiter = PeakLimiter::new(n(p[2]), f(p[3]), d(p[4]), n(p[5])),
            "limr" => limiter.reset(),
            "limf" => {
                let mut frame = signal(n(p[4]), n(p[2]), n(p[3]));
                let boost = f(p[5]);
                for sample in frame.iter_mut() {
                    *sample *= boost;
                }
                limiter.process(&mut frame);
                same_frame(fnv(&frame), p[6], &at);
                same_f(limiter.gain(), p[7], &at);
                assert_eq!(limiter.engaged(), n::<i64>(p[8]), "{at}");
            }
            "und" => underrun = UnderrunClassifier::new(if p[2] == "-" { None } else { Some(ticks(n(p[2]))) }),
            "undr" => underrun.reset(),
            "undd" => underrun.dry(ticks(n(p[2]))),
            "undw" => {
                let result = underrun.wrote(ticks(n(p[2]))).map_or("-".to_string(), |t| ticks_of(t).to_string());
                assert_eq!(result, p[3], "{at}");
            }
            "mixg" => {
                let percent: i32 = n(p[1]);
                same_f(voice::mixer_gain(percent, false), p[2], &at);
                same_f(voice::mixer_gain(percent, true), p[3], &at);
            }
            "mixp" => assert_eq!(voice::mixer_percent_for(d(p[1])), n::<i32>(p[2]), "{at}"),
            "mixr" => assert_eq!(voice::mixer_percent_for(voice::mixer_gain(n(p[1]), false) as f64), n::<i32>(p[2]), "{at}"),
            "ramp" => {
                let mut frame = signal(n(p[5]), n(p[3]), n(p[4]));
                let mut applied = f(p[6]);
                voice::gain_ramp(&mut frame, &mut applied, f(p[7]), n(p[2]));
                same_frame(fnv(&frame), p[8], &at);
                same_f(applied, p[9], &at);
            }
            "dbg" => same_d(voice::db_to_gain(d(p[1])), p[2], &at),
            "gdb" => same_d(voice::gain_to_db(d(p[1])), p[2], &at),
            "vne" => {
                let count: usize = n(p[2]);
                if p[4] == "*" {
                    continue;
                }
                let packets: Vec<Vec<u8>> = if count == 0 { Vec::new() } else { p[4].split(',').map(unhex).collect() };
                let result = VoiceNote::encode(&packets, &unhex(p[5]));
                let expected = p[6];
                let text = match result {
                    Ok(data) if expected.starts_with('#') => format!("#{}", fnv_bytes(&data)),
                    Ok(data) => hex(&data),
                    Err(error) => encode_error(error).to_string(),
                };
                assert_eq!(text, expected, "{at}");
            }
            "vnebig" => {
                let (count, size, bars): (usize, usize, usize) = (n(p[1]), n(p[2]), n(p[3]));
                let packets: Vec<Vec<u8>> = (0..count).map(|i| vec![i as u8; size]).collect();
                let text = match VoiceNote::encode(&packets, &vec![0u8; bars]) {
                    Ok(data) => format!("#{}", fnv_bytes(&data)),
                    Err(error) => encode_error(error).to_string(),
                };
                assert_eq!(text, p[4], "{at}");
            }
            "vnd" => {
                let text = match VoiceNote::try_decode(&unhex(p[1])) {
                    None => "-".to_string(),
                    Some(note) => format!(
                        "{};{};{}",
                        note.duration_ms,
                        hex(&note.waveform),
                        note.packets.iter().map(|x| hex(x)).collect::<Vec<_>>().join(",")
                    ),
                };
                assert_eq!(text, p[2], "{at}");
            }
            "clock" => assert_eq!(voice_note::clock(n(p[1])), p[2], "{at}"),
            "clockt" => assert_eq!(voice_note::clock_of(ticks(n(p[1]))), p[2], "{at}"),
            "vspeed" => {
                let speed = d(p[1]);
                same_d(voice_note::clean_speed(speed), p[2], &at);
                same_d(voice_note::next_speed(speed), p[3], &at);
                assert_eq!(hex(voice_note::speed_text(speed).as_bytes()), p[4], "{at}");
            }
            "vnb" => builder = VoiceNoteBuilder::new(),
            "vnbc" => builder.clear(),
            "vnbq" => {
                let count: i32 = n(p[2]);
                let recent: Vec<String> = builder.recent_levels(count.max(0) as usize).into_iter().map(fh).collect();
                assert_eq!(recent.join(","), p[3], "{at}");
                let bars: i32 = n(p[4]);
                assert_eq!(hex(&builder.waveform(bars.max(0) as usize)), p[5], "{at}");
            }
            "vnbb" => {
                let text = match builder.build() {
                    Ok(data) => hex(&data),
                    Err(error) => encode_error(error).to_string(),
                };
                assert_eq!(text, p[2], "{at}");
            }
            "vnba" => {
                let samples = signal(n(p[5]), n(p[3]), n(p[4]));
                let added = builder.add(unhex(p[2]), &samples);
                assert_eq!(b(added), p[6], "{at}");
                same_f(builder.last_level(), p[7], &at);
                assert_eq!(builder.frames(), n::<usize>(p[8]), "{at}");
                assert_eq!(builder.duration_ms(), n::<i32>(p[9]), "{at}");
                assert_eq!(b(builder.is_full()), p[10], "{at}");
            }
            "live" => {
                let bars = voice_note::live_bars(&floats(p[1]), n(p[2]), n(p[3]), n(p[4]));
                assert_eq!(hex(&bars), p[5], "{at}");
            }
            "level" => {
                let samples = signal(n(p[3]), n(p[1]), n(p[2]));
                same_f(voice_note::level(&samples), p[4], &at);
            }
            "bars" => {
                let bars: i32 = n(p[2]);
                assert_eq!(hex(&voice_note::bars_of(&floats(p[1]), bars.max(0) as usize)), p[3], "{at}");
            }
            other => panic!("marca desconhecida {other} ({at})"),
        }
    }
    let expected = [
        ("ts", 120),
        ("tsc", 1638),
        ("met", 80),
        ("mets", 989),
        ("clip", 150),
        ("clipr", 1746),
        ("clipq", 2434),
        ("webp", 1129),
        ("vpf", 2157),
        ("levf", 1435),
        ("compf", 622),
        ("limf", 692),
        ("undw", 325),
        ("mixg", 261),
        ("mixp", 400),
        ("ramp", 300),
        ("vne", 300),
        ("vnebig", 6),
        ("vnd", 735),
        ("clock", 300),
        ("clockt", 200),
        ("vnba", 2135),
        ("live", 300),
        ("level", 200),
        ("bars", 200),
    ];
    for (tag, count) in expected {
        assert_eq!(counts.get(tag).copied().unwrap_or(0), count, "quantidade de {tag}");
    }
}
