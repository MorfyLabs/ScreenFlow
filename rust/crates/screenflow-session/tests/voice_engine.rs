//! A voz da sala com o Opus de verdade (o FFmpeg dos testes): um PC fala (quadros entregues à mão, como o microfone), o
//! outro recebe, recupera a perda pela cópia do quadro anterior, mixa e toca pela fonte que a placa lê; mudo, apertar
//! para falar, ensurdecer, volume por pessoa, avisos e quem sai do mix.

mod support;

use screenflow_media::voice_mix::VoiceCue;
use screenflow_session::media::NoticeSink;
use screenflow_session::stream_audio::{OutputOpener, PlaybackSource, SpeakerOutput};
use screenflow_session::voice_engine::{FrameSink, ToneVoiceInput, VoiceEngine, VoiceInput};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// O microfone de mentira: o teste entrega cada quadro.
#[derive(Clone, Default)]
struct ManualInput(Arc<Mutex<Option<FrameSink>>>);

impl ManualInput {
    fn push(&self, frame: &[f32]) {
        (self.0.lock().unwrap().as_mut().expect("microfone ligado"))(frame);
    }
}

impl VoiceInput for ManualInput {
    fn description(&self) -> String {
        "microfone de teste".into()
    }

    fn start(&mut self, frames: FrameSink) {
        *self.0.lock().unwrap() = Some(frames);
    }
}

struct FakeSpeaker;

impl SpeakerOutput for FakeSpeaker {
    fn set_speaker(&mut self, _: Option<&str>) {}
}

fn capturing_output() -> (OutputOpener, Arc<Mutex<Option<PlaybackSource>>>) {
    let source = Arc::new(Mutex::new(None));
    let keep = source.clone();
    let opener: OutputOpener = Arc::new(move |s: PlaybackSource, _: Option<&str>, _: NoticeSink| {
        *keep.lock().unwrap() = Some(s);
        Ok(Box::new(FakeSpeaker) as Box<dyn SpeakerOutput>)
    });
    (opener, source)
}

type Sent = Arc<Mutex<Vec<(u32, u8, Vec<u8>, Vec<u8>)>>>;

fn speaker() -> (VoiceEngine, ManualInput, Sent) {
    let input = ManualInput::default();
    let engine = VoiceEngine::new(Box::new(input.clone()), 1.0, 0.6, None, None, 1.0, 1.0).unwrap();
    let sent: Sent = Arc::default();
    let keep = sent.clone();
    engine.on_frame_encoded(Arc::new(move |sequence, level, current, previous| {
        keep.lock().unwrap().push((sequence, level, current.to_vec(), previous.to_vec()))
    }));
    engine.start();
    (engine, input, sent)
}

fn tone(position: i64, amplitude: f64) -> Vec<f32> {
    let mut frame = vec![0f32; 960];
    ToneVoiceInput::frame_at(amplitude, position, &mut frame);
    frame
}

fn energy(samples: &[f32]) -> f32 {
    samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32
}

/// Lê da placa o equivalente a `ms` (em trechos de 20 ms) e devolve a energia de tudo.
fn listen(source: &PlaybackSource, ms: usize) -> f32 {
    let mut all = Vec::new();
    let mut buffer = vec![0f32; 1920];
    for _ in 0..ms / 20 {
        source.read(&mut buffer);
        all.extend_from_slice(&buffer);
    }
    energy(&all)
}

#[test]
fn voice_goes_out_only_when_speaking_and_not_muted() {
    if !support::ffmpeg_ready() {
        return;
    }
    let (engine, mic, sent) = speaker();
    assert_eq!(engine.input_description(), "microfone de teste");
    // Silêncio: o portão fica fechado, nada sai.
    for _ in 0..10 {
        mic.push(&[0f32; 960]);
    }
    assert!(sent.lock().unwrap().is_empty());
    assert!(!engine.is_speaking());
    // Voz: sai cada quadro, numerado, com o anterior junto (vazio no começo da fala).
    for i in 0..10 {
        mic.push(&tone(i * 960, 0.25));
    }
    {
        let sent = sent.lock().unwrap();
        assert!(sent.len() >= 8, "{}", sent.len());
        assert!(sent[0].3.is_empty());
        for pair in sent.windows(2) {
            assert_eq!(pair[1].0, pair[0].0 + 1);
            assert_eq!(pair[1].3, pair[0].2);
        }
        assert!(sent.iter().all(|s| s.1 > 100), "volume no anel");
    }
    assert!(engine.is_speaking());
    assert!(engine.input_level_db() > -20.0);
    assert_eq!(engine.frames_sent(), sent.lock().unwrap().len() as i64);
    // Mudo: o microfone continua medindo, mas nada sai; ao voltar, a fala recomeça sem o anterior.
    engine.set_muted(true);
    let before = sent.lock().unwrap().len();
    for i in 10..15 {
        mic.push(&tone(i * 960, 0.25));
    }
    assert_eq!(sent.lock().unwrap().len(), before);
    assert!(!engine.is_speaking());
    engine.set_muted(false);
    mic.push(&tone(15 * 960, 0.25));
    assert!(sent.lock().unwrap().last().unwrap().3.is_empty());
    // Apertar para falar: só com a tecla (e um pouquinho depois).
    engine.set_push_to_talk(true);
    let before = sent.lock().unwrap().len();
    mic.push(&tone(16 * 960, 0.25));
    assert_eq!(sent.lock().unwrap().len(), before);
    engine.set_push_to_talk_held(true);
    mic.push(&tone(17 * 960, 0.25));
    assert_eq!(sent.lock().unwrap().len(), before + 1);
    // O ganho do microfone fica no limite (−12 a +24 dB) e vale antes do portão: um microfone baixo com −12 dB não abre.
    engine.set_mic_gain_db(99.0);
    assert_eq!(engine.mic_gain_db(), 24.0);
    engine.set_push_to_talk(false);
    engine.set_mic_gain_db(-12.0);
    // O portão fica aberto um pouco depois da fala: o silêncio fecha antes.
    for _ in 0..20 {
        mic.push(&[0f32; 960]);
    }
    let before = sent.lock().unwrap().len();
    for i in 0..20 {
        mic.push(&tone(i * 960 + 48_000 * 3, 0.02));
    }
    assert_eq!(sent.lock().unwrap().len(), before);
    engine.set_mic_gain_db(0.0);
    mic.push(&tone(20 * 960 + 48_000 * 3, 0.02));
    assert_eq!(sent.lock().unwrap().len(), before + 1);
}

#[test]
fn listener_mixes_recovers_losses_and_respects_volumes() {
    if !support::ffmpeg_ready() {
        return;
    }
    let (talker, mic, sent) = speaker();
    for i in 0..60 {
        mic.push(&tone(i * 960, 0.25));
    }
    let frames = sent.lock().unwrap().clone();
    assert!(frames.len() >= 50);
    drop(talker);

    let (opener, source) = capturing_output();
    let listener = VoiceEngine::new(Box::new(ManualInput::default()), 1.0, 0.6, Some(&opener), None, 1.0, 1.0).unwrap();
    let source = source.lock().unwrap().clone().expect("saída aberta");
    let ana = Uuid::new_v4();
    // Chega tudo menos o quadro 5 (recuperado pela cópia no 6) e o 3 chega de novo (descartado).
    for (sequence, _, current, previous) in frames.iter().take(20) {
        if *sequence == 5 {
            continue;
        }
        listener.receive(ana, *sequence, current, previous);
        if *sequence == 3 {
            listener.receive(ana, *sequence, current, previous);
        }
    }
    assert_eq!(listener.frames_recovered(), 1);
    assert_eq!(listener.frames_decoded(), 20);
    assert!(listener.heard_level_db().is_some_and(|db| db > -30.0), "{:?}", listener.heard_level_db());
    assert!(listener.remote_count() == 1);
    assert!(listener_hears(&source) > 1e-3);

    // Volume da pessoa em 0: silêncio (depois da rampa).
    listener.set_peer_volume(ana, 0.0);
    for (sequence, _, current, previous) in frames.iter().skip(20).take(10) {
        listener.receive(ana, *sequence, current, previous);
    }
    listen(&source, 40);
    assert!(listen(&source, 100) < 1e-9);
    listener.set_peer_volume(ana, 1.0);

    // Ensurdecido: a voz não entra; o aviso toca mesmo assim.
    listener.set_deafened(true);
    let decoded = listener.frames_decoded();
    for (sequence, _, current, previous) in frames.iter().skip(30).take(10) {
        listener.receive(ana, *sequence, current, previous);
    }
    assert_eq!(listener.frames_decoded(), decoded);
    listen(&source, 400);
    listener.play(VoiceCue::Join);
    assert!(listen(&source, 240) > 1e-4);
    listener.set_deafened(false);

    // Quem sai deixa o mix na hora (o que estava guardado dela não toca).
    for (sequence, _, current, previous) in frames.iter().skip(40).take(5) {
        listener.receive(ana, *sequence, current, previous);
    }
    listener.remove_peer(ana);
    assert_eq!(listener.remote_count(), 0);
    assert!(listen(&source, 200) < 1e-9);
    assert_eq!(listener.output_limited(), 0);
}

fn listener_hears(source: &PlaybackSource) -> f32 {
    listen(source, 400)
}

#[test]
fn engine_without_output_still_decodes_and_tone_input_runs_at_real_pace() {
    if !support::ffmpeg_ready() {
        return;
    }
    let tone = ToneVoiceInput::new(0.02);
    assert_eq!(tone.description(), "voz de teste (tom baixo)");
    let engine = VoiceEngine::new(Box::new(tone), 1.0, 0.6, None, None, 1.0, 1.0).unwrap();
    let sent: Sent = Arc::default();
    let keep = sent.clone();
    engine.on_frame_encoded(Arc::new(move |s, l, c, p| keep.lock().unwrap().push((s, l, c.to_vec(), p.to_vec()))));
    engine.start();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let count = sent.lock().unwrap().len();
    // 25 quadros em 0,5 s (com folga para a máquina do CI); o tom baixo (−37 dBFS) passa com a sensibilidade padrão.
    assert!((15..=30).contains(&count), "{count}");
    assert_eq!(engine.volume(), 1.0);
    let other = VoiceEngine::new(Box::new(ManualInput::default()), 1.0, 0.6, None, None, 1.0, 1.0).unwrap();
    for (sequence, _, current, previous) in sent.lock().unwrap().iter() {
        other.receive(Uuid::nil(), *sequence, current, previous);
    }
    assert_eq!(other.frames_decoded(), count as i64);
}
