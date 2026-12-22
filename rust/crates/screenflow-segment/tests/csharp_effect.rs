//! O fundo da câmera dá os mesmos bytes da 1.8.5. Os hashes em `data/csharp_fake.txt` saíram do `CameraBackground.cs`
//! original, com o mesmo roteiro e um modelo falso no lugar do ONNX (a conta do modelo de verdade depende da CPU; a
//! do resto, não). Com `SCREENFLOW_ONNXRUNTIME_DIR`, o mesmo roteiro também roda com o modelo de verdade e confere com
//! `data/csharp_real.txt` (saído do C# num PC Linux; o CI do Windows dá os mesmos bytes).

use screenflow_segment::effect::{CameraBackgroundProcessor, CameraEffectMode, Frame, SIDE, Segmenter};
use screenflow_segment::onnx::OnnxSegmenter;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

struct Fake;

impl Segmenter for Fake {
    fn segment(&mut self, input: &[f32]) -> Result<Vec<f32>, String> {
        Ok(input[..SIDE * SIDE].iter().map(|v| v * 1.2 - 0.1).collect())
    }
}

fn px(x: usize, y: usize, t: usize, c: usize) -> u8 {
    let (x, y, t, c) = (x as i32, y as i32, t as i32, c as i32);
    let blob = if (x - 160) * (x - 160) + (y - 120) * (y - 120) < 6000 { 120 } else { 0 };
    ((x * (3 + c) + y * (5 - c) + t * 17 + blob) & 255) as u8
}

fn image(w: usize, h: usize) -> Option<Vec<u8>> {
    Some((0..w * h * 4).map(|i| (i * 7 % 251) as u8).collect())
}

/// O roteiro do teste em C#: (largura, altura, sobra no fim da linha, modo, versão da imagem).
const STEPS: [(usize, usize, usize, CameraEffectMode, i32); 9] = [
    (320, 240, 0, CameraEffectMode::Blur, 0),
    (320, 240, 0, CameraEffectMode::Blur, 0),
    (320, 240, 0, CameraEffectMode::Blur, 0),
    (320, 240, 0, CameraEffectMode::Image, 1),
    (320, 240, 0, CameraEffectMode::Image, 1),
    (320, 240, 0, CameraEffectMode::None, 1),
    (333, 187, 12, CameraEffectMode::Blur, 1),
    (333, 187, 12, CameraEffectMode::Image, 2),
    (64, 640, 0, CameraEffectMode::Blur, 2),
];

fn run(mut processor: CameraBackgroundProcessor) -> Vec<String> {
    let start = Instant::now();
    let mut lines = Vec::new();
    for (t, &(w, h, pad, mode, version)) in STEPS.iter().enumerate() {
        let stride = w * 4 + pad;
        let mut source = vec![0u8; stride * h];
        for y in 0..h {
            for x in 0..w {
                for c in 0..4 {
                    source[y * stride + x * 4 + c] = px(x, y, t, c);
                }
            }
        }
        let mut destination = vec![0u8; w * h * 4];
        // 60 ms entre os quadros, como o `Thread.Sleep(60)` do teste em C#: cada quadro passa pelo modelo.
        let applied = processor.process_at(start + Duration::from_millis(60 * t as u64), Frame { data: &source, stride, width: w, height: h }, &mut destination, mode, version);
        let hash: String = Sha256::digest(&destination).iter().map(|b| format!("{b:02x}")).collect();
        lines.push(format!("{t} {} {hash}", if applied { "True" } else { "False" }));
    }
    lines
}

#[test]
fn the_same_bytes_as_the_csharp_version() {
    let expected: Vec<String> = include_str!("data/csharp_fake.txt").lines().map(str::to_string).collect();
    let got = run(CameraBackgroundProcessor::new(|| Ok(Box::new(Fake) as Box<dyn Segmenter>), Some(Box::new(image))));
    assert_eq!(got, expected);
}

#[test]
fn without_the_model_frames_pass_untouched() {
    let mut processor = CameraBackgroundProcessor::new(|| Err("sem o ONNX Runtime".into()), None);
    let source: Vec<u8> = (0..64 * 48 * 4).map(|i| i as u8).collect();
    let mut destination = vec![0u8; source.len()];
    assert!(!processor.process(Frame { data: &source, stride: 64 * 4, width: 64, height: 48 }, &mut destination, CameraEffectMode::Blur, 0));
    assert_eq!(destination, source);
    assert!(!processor.available());
}

#[test]
fn a_model_that_fails_stops_the_effect() {
    struct Broken;
    impl Segmenter for Broken {
        fn segment(&mut self, _: &[f32]) -> Result<Vec<f32>, String> {
            Err("quebrou".into())
        }
    }
    let mut processor = CameraBackgroundProcessor::new(|| Ok(Box::new(Broken) as Box<dyn Segmenter>), None);
    let source = vec![9u8; 64 * 48 * 4];
    let mut destination = vec![0u8; source.len()];
    assert!(!processor.process(Frame { data: &source, stride: 64 * 4, width: 64, height: 48 }, &mut destination, CameraEffectMode::Blur, 0));
    assert_eq!(destination, source);
    assert!(!processor.available());
}

#[test]
fn the_real_model_when_the_library_is_there() {
    if std::env::var_os("SCREENFLOW_ONNXRUNTIME_DIR").is_none() {
        eprintln!("PULADO: sem SCREENFLOW_ONNXRUNTIME_DIR");
        return;
    }
    let mut model = OnnxSegmenter::open().unwrap();
    let mask = model.segment(&vec![0.5; 3 * SIDE * SIDE]).unwrap();
    assert!(mask.len() >= SIDE * SIDE);
    let got = run(CameraBackgroundProcessor::new(|| OnnxSegmenter::open().map(|s| Box::new(s) as Box<dyn Segmenter>), Some(Box::new(image))));
    for line in &got {
        eprintln!("{line}");
    }
    // Os hashes do C# com o modelo de verdade (num PC Linux); o CI do Windows deu os mesmos.
    let expected: Vec<String> = include_str!("data/csharp_real.txt").lines().map(str::to_string).collect();
    assert_eq!(got, expected);
}
