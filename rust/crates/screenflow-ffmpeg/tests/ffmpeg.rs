//! Testes com o FFmpeg 7.1 de verdade. Precisam de `SCREENFLOW_FFMPEG_DIR` apontando para as bibliotecas (no CI do
//! Windows, as DLLs baixadas por `scripts/fetch-ffmpeg.ps1`). Sem a pasta, os testes avisam e passam; no CI, falham.

use screenflow_ffmpeg::audio::{OpusDecoder, OpusEncoder, Resampler, SampleFormat, voice_format};
use screenflow_ffmpeg::image::decode_webp;
use screenflow_ffmpeg::video::{DecodeOutcome, EncoderSettings, VideoDecoder, VideoEncoder};
use screenflow_media::audio::AudioProfile;
use screenflow_media::quality::VideoCodec;

fn ready() -> bool {
    if std::env::var_os("SCREENFLOW_FFMPEG_DIR").is_none() {
        assert!(std::env::var_os("CI").is_none(), "SCREENFLOW_FFMPEG_DIR não definido no CI");
        eprintln!("SCREENFLOW_FFMPEG_DIR não definido: teste do FFmpeg pulado.");
        return false;
    }
    screenflow_ffmpeg::ensure_loaded().expect("FFmpeg carregado");
    true
}

#[test]
fn loads_ffmpeg_7_1() {
    if !ready() {
        return;
    }
    let version = screenflow_ffmpeg::version();
    assert!(!version.is_empty());
    assert!(screenflow_ffmpeg::load_error().is_empty());
}

/// Um quadro NV12 com um degradê que muda com o tempo.
fn nv12(width: usize, height: usize, t: usize) -> (Vec<u8>, Vec<u8>) {
    let y = (0..width * height).map(|i| ((i % width + i / width + t * 3) % 220 + 16) as u8).collect();
    let uv = (0..width * height / 2).map(|i| if i % 2 == 0 { 90 + (t % 40) as u8 } else { 160 }).collect();
    (y, uv)
}

fn encode_decode(encoder_name: &str, codec: VideoCodec) {
    let (width, height) = (320usize, 192usize);
    let settings = EncoderSettings { encoder_name: encoder_name.into(), codec, width: width as i32, height: height as i32, fps: 30, bitrate_kbps: 2000 };
    let mut encoder = VideoEncoder::open(settings, None).expect("encoder aberto");
    assert!(!encoder.zero_copy());
    assert!(!encoder.is_hardware());
    let mut packets = Vec::new();
    for t in 0..12 {
        let (y, uv) = nv12(width, height, t);
        packets.extend(encoder.encode_nv12(&y, width, &uv, width, t as i64 * 33_333).expect("quadro codificado"));
        if t == 6 {
            encoder.request_keyframe();
        }
    }
    assert!(packets.len() >= 10, "pacotes: {}", packets.len());
    assert!(packets[0].keyframe, "o primeiro quadro é chave");
    assert_eq!(packets[0].timestamp_us, 0);
    assert!(packets.iter().skip(1).any(|p| p.keyframe), "o quadro chave pedido saiu");
    assert!(!encoder.try_update_bitrate(1000), "só o NVENC muda o bitrate em tempo real");

    let mut decoder = VideoDecoder::new(codec, std::ptr::null_mut()).expect("decoder aberto");
    // No Linux não há D3D11VA; no Windows do CI o device pode abrir (driver básico) e o quadro cair para a CPU mesmo assim.
    if cfg!(not(windows)) {
        assert!(decoder.description().ends_with("software"), "{}", decoder.description());
    }
    let mut frames = 0;
    let mut last = None;
    for packet in &packets {
        if let DecodeOutcome::Cpu(frame) = decoder.decode(&packet.data, packet.timestamp_us, None) {
            frames += 1;
            last = Some((frame, packet.timestamp_us));
        }
    }
    assert!(frames >= 10, "quadros decodificados: {frames}");
    let (frame, timestamp) = last.unwrap();
    let frame = frame.lock().unwrap();
    assert_eq!((frame.width, frame.height, frame.stride), (width as i32, height as i32, width as i32 * 4));
    assert_eq!(frame.timestamp_us, timestamp);
    assert_eq!(frame.pixels.len(), width * height * 4);
    // O degradê da luminância aparece na imagem: o canto de cima à esquerda é mais escuro que um ponto mais à frente.
    let gray = |x: usize, y: usize| frame.pixels[(y * width + x) * 4 + 1] as i32;
    assert!(gray(100, 20) > gray(2, 2), "{} {}", gray(100, 20), gray(2, 2));
    assert!(frame.pixels.chunks(4).all(|p| p[3] == 255), "alfa opaco");
    // A cor: V (160) acima de U (~90-130) deixa o vermelho acima do azul; U e V trocados inverteriam isso.
    for (x, y) in [(10, 10), (160, 96), (300, 180)] {
        let at = (y * width + x) * 4;
        let (b, r) = (frame.pixels[at] as i32, frame.pixels[at + 2] as i32);
        assert!(r > b + 40, "pixel {x},{y}: r={r} b={b}");
    }
}

/// O H.264 por software que a build tiver: libx264 (builds GPL, como a do Linux dos testes) ou libopenh264 (a build
/// LGPL do app no Windows, que também cobre a entrada I420).
#[test]
fn h264_software_round_trip_by_cpu() {
    if !ready() {
        return;
    }
    let mut tested = Vec::new();
    for name in ["libx264", "libopenh264"] {
        let probe = EncoderSettings { encoder_name: name.into(), codec: VideoCodec::H264, width: 64, height: 64, fps: 30, bitrate_kbps: 500 };
        if VideoEncoder::open(probe, None).is_ok() {
            encode_decode(name, VideoCodec::H264);
            tested.push(name);
        }
    }
    assert!(!tested.is_empty(), "nenhum encoder H.264 por software nesta build do FFmpeg");
    eprintln!("testados: {tested:?}");
}

#[test]
fn missing_encoder_is_an_error_not_a_crash() {
    if !ready() {
        return;
    }
    let settings = EncoderSettings { encoder_name: "nao_existe".into(), codec: VideoCodec::H264, width: 64, height: 64, fps: 30, bitrate_kbps: 500 };
    let error = VideoEncoder::open(settings, None).err().expect("erro");
    assert!(error.contains("nao_existe"), "{error}");
}

#[test]
fn hardware_encoder_without_hardware_fails_cleanly_and_logs_ffmpeg() {
    if !ready() {
        return;
    }
    let api = screenflow_ffmpeg::ensure_loaded().unwrap();
    let settings = EncoderSettings { encoder_name: "h264_nvenc".into(), codec: VideoCodec::H264, width: 320, height: 192, fps: 30, bitrate_kbps: 2000 };
    let (result, lines) = screenflow_ffmpeg::log::capture(api, || VideoEncoder::open(settings, None).err());
    if let Some(error) = result {
        assert!(error.contains("h264_nvenc"), "{error}");
        // Sem GPU NVIDIA, o próprio FFmpeg explica por quê (ou o encoder nem existe nesta build).
        assert!(!lines.is_empty() || error.contains("não existe"), "{error}");
    }
}

#[test]
fn opus_stream_round_trip() {
    if !ready() {
        return;
    }
    let profile = AudioProfile { bitrate_kbps: 128, frame_ms: 10, music: true };
    let mut encoder = OpusEncoder::for_stream(&profile).expect("encoder Opus");
    assert_eq!(encoder.frame_samples(), 480);
    let mut decoder = OpusDecoder::new(2, "audio").expect("decoder Opus");
    let mut decoded = Vec::new();
    for frame in 0..50 {
        let samples: Vec<f32> = (0..480 * 2)
            .map(|i| {
                let n = (frame * 480 + i / 2) as f32;
                (n * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5
            })
            .collect();
        if let Some(packet) = encoder.encode(&samples) {
            assert!(!packet.is_empty() && packet.len() < 1500);
            decoded.extend(decoder.decode_stereo(&packet));
        }
    }
    assert!(decoded.len() >= 40 * 480 * 2, "amostras: {}", decoded.len());
    let tail = &decoded[decoded.len() - 4800..];
    let rms = (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt();
    assert!((0.25..0.45).contains(&rms), "rms {rms}");
    // Garbage in: o decoder não cai.
    let _ = decoder.decode_stereo(&[0xFF, 0x00, 0x13]);
    decoder.reset();
}

#[test]
fn opus_voice_round_trip_is_mono_duplicated() {
    if !ready() {
        return;
    }
    let mut encoder = OpusEncoder::for_voice(voice_format::BITRATE_KBPS, 10, "voip").expect("encoder de voz");
    assert_eq!(encoder.frame_samples(), voice_format::FRAME_SAMPLES);
    let mut decoder = OpusDecoder::new(1, "voz").expect("decoder de voz");
    let mut out = Vec::new();
    for frame in 0..25 {
        let samples: Vec<f32> = (0..960).map(|i| (((frame * 960 + i) as f32) * 0.05).sin() * 0.3).collect();
        if let Some(packet) = encoder.encode(&samples) {
            out = decoder.decode_voice(&packet);
        }
    }
    assert_eq!(out.len(), 960 * 2);
    assert!(out.chunks(2).all(|p| p[0] == p[1]), "esquerda = direita");
    assert!(out.iter().any(|s| s.abs() > 0.05));
}

#[test]
fn resampler_converts_44100_s16_mono_to_48000_stereo_float() {
    if !ready() {
        return;
    }
    let mut resampler = Resampler::new(44_100, 1, SampleFormat::S16, 48_000, 2).expect("swresample");
    let mut total = 0;
    for block in 0..10 {
        let input: Vec<u8> = (0..4410)
            .flat_map(|i| ((((block * 4410 + i) as f32 * 0.03).sin() * 16000.0) as i16).to_le_bytes())
            .collect();
        let out = resampler.convert(&input);
        assert_eq!(out.len() % 2, 0);
        assert!(out.chunks(2).all(|p| p[0] == p[1]));
        total += out.len() / 2;
    }
    // 1 s de áudio vira ~48000 amostras por canal (o que sobra fica no atraso do filtro).
    assert!((47_800..=48_000).contains(&total), "{total}");
    assert_eq!(SampleFormat::F32.bytes(), 4);
}

#[test]
fn webp_lossless_decodes_to_exact_bgra() {
    if !ready() {
        return;
    }
    let file = include_bytes!("data/tiny-lossless.webp");
    let frame = decode_webp(file).expect("WebP aberto");
    assert_eq!((frame.width(), frame.height(), frame.delay_ms), (5, 3, 0));
    let colors: [[u8; 4]; 5] = [[0, 0, 255, 255], [0, 255, 0, 255], [255, 0, 0, 255], [255, 255, 255, 128], [30, 20, 10, 255]];
    for y in 0..3 {
        for x in 0..5 {
            let at = (y * 5 + x) * 4;
            assert_eq!(frame.pixels[at..at + 4], colors[(x + y) % 5], "pixel {x},{y}");
        }
    }
    assert!(decode_webp(b"RIFF\x10\x00\x00\x00WEBPVP8 nope").is_none());
    assert!(decode_webp(&[]).is_none());
}

#[test]
fn cpu_input_format_follows_the_encoder() {
    use screenflow_ffmpeg::sys::{AV_PIX_FMT_NV12, AV_PIX_FMT_YUV420P};
    use screenflow_ffmpeg::video::cpu_pixel_format;
    assert_eq!(cpu_pixel_format("libopenh264"), AV_PIX_FMT_YUV420P);
    assert_eq!(cpu_pixel_format("libsvtav1"), AV_PIX_FMT_YUV420P);
    assert_eq!(cpu_pixel_format("libx264"), AV_PIX_FMT_NV12);
    assert_eq!(cpu_pixel_format("h264_qsv"), AV_PIX_FMT_NV12);
}
