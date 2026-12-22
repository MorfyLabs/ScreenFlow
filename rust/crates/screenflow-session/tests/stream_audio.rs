//! O som de quem assiste com o Opus de verdade (o FFmpeg dos testes): descarta o atrasado, recupera a perda pelo par da
//! festa de música, ignora o repetido, respeita o som desligado e toca pela fonte que a placa lê.

mod support;

use screenflow_ffmpeg::audio::OpusEncoder;
use screenflow_media::audio::AudioProfile;
use screenflow_protocol::control::StreamMode;
use screenflow_protocol::media::audio_pair;
use screenflow_session::media::{AudioPlayer, PlaybackBackend};
use screenflow_session::stream_audio::{DecodingPlayback, PlaybackSource, SpeakerOutput, StreamAudio};
use std::sync::{Arc, Mutex};

/// Pacotes Opus de um tom (o encoder segura os primeiros quadros, então codifica até sair o pedido).
fn packets(profile: &AudioProfile, count: usize) -> Vec<Vec<u8>> {
    let mut encoder = OpusEncoder::for_stream(profile).expect("encoder Opus");
    let frame = encoder.frame_samples() as usize;
    let mut phase = 0f32;
    let mut out = Vec::new();
    while out.len() < count {
        let samples: Vec<f32> = (0..frame * 2)
            .map(|i| {
                if i % 2 == 0 {
                    phase += 2.0 * std::f32::consts::PI * 440.0 / 48_000.0;
                }
                0.5 * phase.sin()
            })
            .collect();
        if let Some(packet) = encoder.encode(&samples) {
            out.push(packet);
        }
    }
    out
}

fn screen() -> AudioProfile {
    AudioProfile::for_mode(StreamMode::Screen, 128, 256)
}

fn music() -> AudioProfile {
    AudioProfile::for_mode(StreamMode::AudioOnly, 128, 256)
}

fn energy(samples: &[f32]) -> f32 {
    samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32
}

#[test]
fn screen_audio_drops_late_packets_and_plays_the_rest() {
    if !support::ffmpeg_ready() {
        return;
    }
    let profile = screen();
    let packets = packets(&profile, 20);
    let mut player = StreamAudio::new(1.0, &profile, true).unwrap();
    let source = player.source();
    assert!(!player.is_music());

    // Atrasado demais em relação ao vídeo: nem decodifica.
    player.play(&packets[0], 80.5);
    assert_eq!(player.packets_decoded(), 0);
    assert_eq!(player.buffered_ms(), 0.0);

    // No limite ainda toca.
    for packet in &packets[..10] {
        player.play(packet, 80.0);
    }
    assert_eq!(player.packets_decoded(), 10);
    assert!(player.buffered_ms() > 0.0);
    assert!(player.meter().updates() > 0 || player.meter().level() > 0.0);

    // A placa lê o tom (depois de juntar o alvo do buffer).
    let mut out = vec![0f32; 960];
    assert_eq!(source.read(&mut out), 960);
    assert!(energy(&out) > 0.001, "energia {}", energy(&out));

    // Volume fica entre 0 e 1 (o resto é do mixer).
    player.set_volume(3.0);
    assert_eq!(player.volume(), 1.0);
    player.set_volume(-1.0);
    assert_eq!(player.volume(), 0.0);
}

#[test]
fn music_pairs_recover_one_loss_and_ignore_repeats() {
    if !support::ffmpeg_ready() {
        return;
    }
    let profile = music();
    let p = packets(&profile, 8);
    let mut player = StreamAudio::new(1.0, &profile, true).unwrap();
    assert!(player.is_music());
    let pair = |i: usize| audio_pair::pack(&p[i], if i == 0 { &[] } else { &p[i - 1] });

    player.play_pair(10, &pair(0));
    player.play_pair(11, &pair(1));
    assert_eq!((player.packets_decoded(), player.packets_recovered()), (2, 0));

    // Repetido e atrasado: fora.
    player.play_pair(11, &pair(1));
    player.play_pair(10, &pair(0));
    assert_eq!(player.packets_decoded(), 2);

    // Perdeu o 12: o 13 traz a cópia dele, que toca antes.
    player.play_pair(13, &pair(3));
    assert_eq!((player.packets_decoded(), player.packets_recovered()), (4, 1));

    // Payload quebrado: ignorado.
    player.play_pair(14, &[0]);
    assert_eq!(player.packets_decoded(), 4);

    // Uma conexão nova recomeça a numeração: o 1 toca.
    player.new_stream();
    player.play_pair(1, &pair(4));
    assert_eq!(player.packets_decoded(), 5);
}

#[test]
fn muted_output_keeps_the_meter_and_buffers_nothing() {
    if !support::ffmpeg_ready() {
        return;
    }
    let profile = screen();
    let mut player = StreamAudio::new(1.0, &profile, false).unwrap();
    for packet in packets(&profile, 6) {
        player.play(&packet, 0.0);
    }
    assert_eq!(player.packets_decoded(), 6);
    assert_eq!(player.buffered_ms(), 0.0);
    assert!(player.meter().level() > 0.0);
}

#[derive(Default)]
struct Opened {
    speakers: Vec<Option<String>>,
    source: Option<PlaybackSource>,
}

struct FakeOutput(Arc<Mutex<Opened>>);

impl SpeakerOutput for FakeOutput {
    fn set_speaker(&mut self, speaker_id: Option<&str>) {
        self.0.lock().unwrap().speakers.push(speaker_id.map(str::to_string));
    }
}

#[test]
fn backend_opens_the_output_only_when_sound_is_on() {
    if !support::ffmpeg_ready() {
        return;
    }
    let opened = Arc::new(Mutex::new(Opened::default()));
    let opens = Arc::new(Mutex::new(0));
    let backend = DecodingPlayback::new({
        let (opened, opens) = (opened.clone(), opens.clone());
        Arc::new(move |source, speaker, _notice| {
            *opens.lock().unwrap() += 1;
            let mut o = opened.lock().unwrap();
            o.speakers.push(speaker.map(str::to_string));
            o.source = Some(source);
            Ok(Box::new(FakeOutput(opened.clone())) as Box<dyn SpeakerOutput>)
        })
    });
    let profile = screen();
    let muted = backend.open_player(1.0, &profile, false, None, Box::new(|_| {})).unwrap();
    drop(muted);
    assert_eq!(*opens.lock().unwrap(), 0);

    let mut player = backend.open_player(0.5, &profile, true, Some("fone"), Box::new(|_| {})).unwrap();
    assert_eq!(*opens.lock().unwrap(), 1);
    player.set_speaker(None);
    assert_eq!(opened.lock().unwrap().speakers, [Some("fone".to_string()), None]);
    for packet in packets(&profile, 10) {
        player.play(&packet, 0.0);
    }
    let source = opened.lock().unwrap().source.clone().unwrap();
    let mut out = vec![0f32; 960];
    source.read(&mut out);
    assert!(energy(&out) > 0.0005, "energia {}", energy(&out));

    // Saída que não abre: o erro chega a quem pediu (a sessão avisa e segue sem som).
    let failing = DecodingPlayback::new(Arc::new(|_, _, _| Err("sem placa".into())));
    assert_eq!(failing.open_player(1.0, &profile, true, None, Box::new(|_| {})).err().as_deref(), Some("sem placa"));
}
