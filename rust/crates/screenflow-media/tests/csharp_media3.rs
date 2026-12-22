//! Lote 3 da mídia contra a versão em C# 1.8.5 (vetores de `csharp-media3-1.8.5.txt`): o contêiner da figurinha
//! (SFS1), o tamanho que PNG e JPEG dizem ter e as contas de pixels do criador de figurinhas.

use screenflow_media::layout::PixelRect;
use screenflow_media::sticker::{self, Sticker, StickerFrame, StickerFrameFormat, WriteError};
use screenflow_media::sticker_pixels::{self as pixels, AnimationCanvas, BgraFrame, FrameDisposal};
use std::collections::HashMap;

const VECTORS: &str = include_str!("data/csharp-media3-1.8.5.txt");

fn d(field: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(field, 16).unwrap())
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

fn ints(field: &str) -> Vec<i32> {
    if field.is_empty() { Vec::new() } else { field.split(',').map(n).collect() }
}

fn size(value: Option<(i32, i32)>) -> String {
    value.map_or("-".into(), |(w, h)| format!("{w},{h}"))
}

fn fnv_bytes(values: &[u8]) -> String {
    let mut h: u64 = 14695981039346656037;
    for x in values {
        h ^= *x as u64;
        h = h.wrapping_mul(1099511628211);
    }
    format!("{h:016x}")
}

fn frames_text(frames: &[StickerFrame]) -> String {
    frames
        .iter()
        .map(|f| format!("{},{},{},{},{},{},{},{}", f.delay_ms, f.x, f.y, f.width, f.height, f.format as u8, hex(&f.color), hex(&f.alpha)))
        .collect::<Vec<_>>()
        .join("|")
}

/// Os quadros como o gerador os escreveu. Um formato que não existe (0, 4, 255) volta como nada: o C# recusa esse
/// quadro, e o Rust nem consegue montá-lo.
fn parse_frames(field: &str) -> Option<Vec<StickerFrame>> {
    if field.is_empty() {
        return Some(Vec::new());
    }
    field
        .split('|')
        .map(|text| {
            let p: Vec<&str> = text.split(',').collect();
            Some(StickerFrame {
                delay_ms: n(p[0]),
                x: n(p[1]),
                y: n(p[2]),
                width: n(p[3]),
                height: n(p[4]),
                format: StickerFrameFormat::from_byte(n(p[5]))?,
                color: unhex(p[6]),
                alpha: unhex(p[7]),
            })
        })
        .collect()
}

fn write_error(error: WriteError) -> String {
    match error {
        WriteError::Size => "!width".into(),
        WriteError::FrameCount => "!frames".into(),
        WriteError::Loops => "!loops".into(),
        WriteError::AudioDelay => "!audioDelayMs".into(),
        WriteError::Frame(i) => format!("!frame{}", i + 1),
        WriteError::Duration => "!duration".into(),
        WriteError::Audio => "!audio".into(),
        WriteError::TooLarge => "!large".into(),
    }
}

fn read_text(data: &[u8]) -> String {
    match Sticker::try_read(data) {
        None => "-".into(),
        Some(s) => format!(
            "{},{},{},{},{},{},{},{},{},{};{}",
            s.width,
            s.height,
            s.loops,
            s.audio_delay_ms,
            s.duration_ms(),
            b(s.is_animated()),
            b(s.has_alpha()),
            b(s.has_audio()),
            s.audio_ms(),
            hex(&s.audio_bytes),
            frames_text(&s.frames)
        ),
    }
}

fn rect_of(text: &str) -> PixelRect {
    let v = ints(text);
    PixelRect::new(v[0], v[1], v[2], v[3])
}

fn color_of(text: &str) -> (u8, u8, u8) {
    let v = ints(text);
    (v[0] as u8, v[1] as u8, v[2] as u8)
}

#[test]
fn media3_matches_csharp() {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut canvas: Option<AnimationCanvas> = None;
    for (number, line) in VECTORS.lines().enumerate() {
        let p: Vec<&str> = line.split('\t').collect();
        let at = format!("linha {}: {}", number + 1, &line[..line.len().min(200)]);
        let tag = p[0];
        *counts.entry(tag).or_default() += 1;
        match tag {
            "png" => assert_eq!(size(sticker::png_size(&unhex(p[1]))), p[2], "{at}"),
            "jpeg" => assert_eq!(size(sticker::jpeg_size(&unhex(p[1]))), p[2], "{at}"),
            "sw" => {
                let expected = p[7];
                let Some(frames) = parse_frames(p[6]) else {
                    // Um quadro com formato inválido: o C# só recusa se nada antes dele já tiver recusado.
                    assert!(expected.starts_with('!'), "{at}");
                    continue;
                };
                let result = Sticker::write(n(p[1]), n(p[2]), &frames, n(p[3]), &unhex(p[5]), n(p[4]));
                let text = match result {
                    Ok(data) => {
                        assert_ne!(read_text(&data), "-", "{at}");
                        hex(&data)
                    }
                    Err(error) => write_error(error),
                };
                assert_eq!(text, expected, "{at}");
            }
            "swbig" => {
                let pad: usize = n(p[1]);
                let mut png = unhex(p[2]);
                png.resize(33 + pad, 0);
                let frame = StickerFrame { delay_ms: 0, x: 0, y: 0, width: 64, height: 64, format: StickerFrameFormat::Png, color: png, alpha: Vec::new() };
                let (text, read) = match Sticker::write(64, 64, &[frame], 0, &[], 0) {
                    Ok(data) => (format!("#{}", fnv_bytes(&data)), b(Sticker::try_read(&data).is_some()).to_string()),
                    Err(error) => (write_error(error), "-".to_string()),
                };
                assert_eq!(text, p[3], "{at}");
                assert_eq!(read, p[4], "{at}");
            }
            "sr" => assert_eq!(read_text(&unhex(p[1])), p[2], "{at}"),
            "fat" => assert_eq!(sticker::frame_at(&ints(p[1]), n(p[2]), n(p[3])), n::<usize>(p[4]), "{at}"),
            "desc" => assert_eq!(hex(sticker::describe(p[1] == "1", n(p[2])).as_bytes()), p[3], "{at}"),
            "rs" => {
                let source = BgraFrame::with_pixels(n(p[1]), n(p[2]), unhex(p[4]), n(p[3])).unwrap();
                let result = pixels::resample(&source, d(p[5]), d(p[6]), d(p[7]), d(p[8]), n(p[9]), n(p[10]));
                let text = result.map_or("!".to_string(), |frame| {
                    assert_eq!(frame.delay_ms, source.delay_ms, "{at}");
                    hex(&frame.pixels)
                });
                assert_eq!(text, p[11], "{at}");
            }
            "fit" => {
                let (w, h) = pixels::fit(d(p[1]), d(p[2]), n(p[3]));
                assert_eq!((w, h), (n(p[4]), n(p[5])), "{at}");
            }
            "bg" => {
                let (w, h): (i32, i32) = (n(p[1]), n(p[2]));
                let original = unhex(p[3]);
                let mut frame = BgraFrame::with_pixels(w, h, original.clone(), 0).unwrap();
                let border = pixels::border_color(&frame).map_or("-".to_string(), |(b, g, r)| format!("{b},{g},{r}"));
                assert_eq!(border, p[4], "{at}");
                pixels::remove_background(&mut frame, color_of(p[5]), n(p[6]));
                assert_eq!(hex(&frame.pixels), p[7], "{at}");
                assert_eq!(b(pixels::has_transparency(&frame)), p[8], "{at}");
                assert_eq!(b(pixels::has_transparency(&BgraFrame::with_pixels(w, h, original, 0).unwrap())), p[9], "{at}");
            }
            "chg" => {
                let (w, h): (i32, i32) = (n(p[1]), n(p[2]));
                let previous = BgraFrame::with_pixels(w, h, unhex(p[3]), 0).unwrap();
                let current = BgraFrame::with_pixels(n(p[4]), h, unhex(p[5]), 0).unwrap();
                let rect = pixels::changed_rect(&previous, &current, n(p[6]));
                assert_eq!(format!("{},{},{},{}", rect.x, rect.y, rect.width, rect.height), p[7], "{at}");
                if current.width() == w && !rect.is_empty() {
                    let next = VECTORS.lines().nth(number + 1).unwrap();
                    let q: Vec<&str> = next.split('\t').collect();
                    assert_eq!(q[0], "cut", "{at}");
                    let cut = pixels::crop(&BgraFrame::with_pixels(w, h, current.pixels.clone(), 33).unwrap(), rect).unwrap();
                    assert_eq!(hex(&cut.pixels), q[1], "{at}");
                    assert_eq!(cut.delay_ms, n::<i32>(q[2]), "{at}");
                    let mut target = previous.clone();
                    pixels::paste(&mut target, &cut, n(q[3]), n(q[4]));
                    assert_eq!(hex(&target.pixels), q[5], "{at}");
                }
            }
            "cut" => {}
            "pick" => {
                let picked = pixels::pick_frames(&ints(p[1]), n(p[2]), n(p[3]), d(p[4]));
                let text: Vec<String> = picked.iter().map(|(i, delay)| format!("{i}:{delay}")).collect();
                assert_eq!(text.join(","), p[5], "{at}");
            }
            "can" => canvas = AnimationCanvas::new(n(p[2]), n(p[3])),
            "cand" => {
                let c = canvas.as_mut().unwrap();
                let disposal = match p[5] {
                    "0" => FrameDisposal::Keep,
                    "1" => FrameDisposal::Clear,
                    _ => FrameDisposal::Restore,
                };
                let frame = c.draw(&unhex(p[2]), rect_of(p[3]), p[4] == "1", disposal, n(p[6]));
                assert_eq!(hex(&frame.pixels), p[7], "{at}");
                assert_eq!(frame.delay_ms, n::<i32>(p[8]), "{at}");
            }
            other => panic!("marca desconhecida {other} ({at})"),
        }
    }
    let expected = [
        ("png", 340),
        ("jpeg", 545),
        ("sw", 710),
        ("swbig", 2),
        ("sr", 2221),
        ("fat", 400),
        ("desc", 7),
        ("rs", 500),
        ("fit", 300),
        ("bg", 400),
        ("chg", 300),
        ("cut", 199),
        ("pick", 400),
        ("can", 200),
        ("cand", 1098),
    ];
    for (tag, count) in expected {
        assert_eq!(counts.get(tag).copied().unwrap_or(0), count, "quantidade de {tag}");
    }
}
