//! Os sons do app (`AppSoundPlayer.cs`): os avisos, feitos de tons curtos, e os trechos de áudio do chat (mensagens de
//! voz, som das figurinhas). A caixa de som só abre quando algo toca e fecha sozinha depois de um tempo parada, para não
//! segurar o dispositivo o dia inteiro.

use screenflow_media::clip::ClipReader;
use screenflow_media::voice_mix::{cue_samples, soft_tones, Note, VoiceCue};
use screenflow_room::log;
use screenflow_room::notifications::NotificationKind;
use screenflow_session::stream_audio::{OutputOpener, PlaybackSource, SpeakerOutput};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

const SAMPLE_RATE: usize = 48_000;
/// Parado por este tempo, a caixa de som fecha.
const IDLE: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppSound {
    Message,
    DirectMessage,
    /// Pedido de amizade, controle remoto e o que mais pede a sua atenção.
    Alert,
    /// Alguém está chamando.
    Ringing,
    CallEnded,
    Done,
}

impl AppSound {
    /// O som de cada tipo de aviso.
    pub fn of(kind: NotificationKind) -> Self {
        match kind {
            NotificationKind::DIRECT_MESSAGE => AppSound::DirectMessage,
            NotificationKind::CHANNEL_MESSAGE | NotificationKind::MENTION => AppSound::Message,
            _ => AppSound::Alert,
        }
    }

    /// As notas (frequência, começo e duração em ms) e o volume.
    fn notes(self) -> (&'static [Note], f64) {
        const C5: f64 = 523.25;
        const D5: f64 = 587.33;
        const E5: f64 = 659.25;
        const G4: f64 = 392.0;
        const G5: f64 = 783.99;
        const A5: f64 = 880.0;
        const C6: f64 = 1046.5;
        match self {
            AppSound::Message => (&[(G5, 0, 220), (C6, 70, 300)], 0.11),
            AppSound::DirectMessage => (&[(E5, 0, 240), (G5, 75, 260), (C6, 150, 380)], 0.10),
            AppSound::Alert => (&[(C5, 0, 320), (E5, 110, 320), (G5, 220, 480)], 0.11),
            AppSound::Ringing => (&[(E5, 0, 420), (A5, 140, 420), (E5, 520, 420), (A5, 660, 560)], 0.11),
            AppSound::CallEnded => (&[(G5, 0, 260), (D5, 110, 280), (G4, 220, 460)], 0.11),
            AppSound::Done => (&[(C5, 0, 260), (G5, 80, 420)], 0.11),
        }
    }

    /// O som pronto: mono, 48 kHz.
    pub fn samples(self) -> Vec<f32> {
        let (notes, amplitude) = self.notes();
        soft_tones(notes, amplitude)
    }
}

enum Order {
    Play(Arc<ClipReader>),
    Speaker(Option<String>),
}

struct Mix {
    clips: Vec<Arc<ClipReader>>,
    gain: f32,
}

/// Uma caixa de som para os sons do app. As cópias são a mesma.
#[derive(Clone)]
pub struct SoundPlayer {
    orders: Option<Sender<Order>>,
    mix: Arc<Mutex<Mix>>,
}

fn lock(mix: &Mutex<Mix>) -> MutexGuard<'_, Mix> {
    mix.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SoundPlayer {
    /// Sem `opener` (os testes) nada toca.
    pub fn new(opener: Option<OutputOpener>) -> Self {
        let mix = Arc::new(Mutex::new(Mix { clips: Vec::new(), gain: 1.0 }));
        let orders = opener.and_then(|opener| {
            let (sender, orders) = channel();
            let mix = mix.clone();
            let spawned = std::thread::Builder::new().name("ScreenFlow sons".into()).spawn(move || run(&opener, &mix, &orders));
            if let Err(error) = &spawned {
                log::warn(&format!("Os sons do app não vão tocar: {error}"));
            }
            spawned.is_ok().then_some(sender)
        });
        SoundPlayer { orders, mix }
    }

    pub fn play(&self, sound: AppSound) {
        if let Some(clip) = ClipReader::new(sound.samples(), 1, SAMPLE_RATE as i32, 1.0, Duration::ZERO) {
            self.play_clip(Arc::new(clip));
        }
    }

    /// Toca um trecho; quem chamou fica com ele para pausar, pular e saber onde está.
    /// Os sons de microfone e fone fora da chamada (nela quem toca é a própria voz).
    pub fn play_cue(&self, cue: VoiceCue) {
        if let Some(clip) = ClipReader::new(cue_samples(cue), 2, SAMPLE_RATE as i32, 1.0, Duration::ZERO) {
            self.play_clip(Arc::new(clip));
        }
    }

    pub fn play_clip(&self, clip: Arc<ClipReader>) {
        if let Some(orders) = &self.orders {
            let _ = orders.send(Order::Play(clip));
        } else {
            clip.stop();
        }
    }

    /// A caixa de som (nada: a padrão do Windows) e o volume.
    pub fn configure(&self, speaker: Option<&str>, gain: f32) {
        lock(&self.mix).gain = gain;
        if let Some(orders) = &self.orders {
            let _ = orders.send(Order::Speaker(speaker.map(str::to_owned)));
        }
    }
}

fn run(opener: &OutputOpener, mix: &Arc<Mutex<Mix>>, orders: &Receiver<Order>) {
    let mut speaker: Option<String> = None;
    let mut output: Option<Box<dyn SpeakerOutput>> = None;
    loop {
        let order = if output.is_some() {
            orders.recv_timeout(IDLE)
        } else {
            orders.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match order {
            Ok(Order::Speaker(next)) => {
                if next != speaker {
                    speaker = next;
                    if let Some(output) = &mut output {
                        output.set_speaker(speaker.as_deref());
                    }
                }
            }
            Ok(Order::Play(clip)) => {
                lock(mix).clips.push(clip);
                if output.is_none() {
                    let source = mix.clone();
                    let reader = PlaybackSource::new(Arc::new(move |out: &mut [f32]| fill(&source, out)));
                    match opener(reader, speaker.as_deref(), Box::new(|_| {})) {
                        Ok(opened) => output = Some(opened),
                        Err(error) => {
                            log::warn(&format!("O som do app não tocou: {error}"));
                            // Quem espera o fim do trecho fica sabendo que ele não vai tocar.
                            lock(mix).clips.drain(..).for_each(|clip| clip.stop());
                        }
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if lock(mix).clips.is_empty() {
                    output = None;
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Soma o que está tocando (na thread da placa de som).
fn fill(mix: &Mutex<Mix>, out: &mut [f32]) -> usize {
    out.fill(0.0);
    let mut mix = lock(mix);
    let gain = mix.gain;
    let mut buffer = vec![0.0; out.len()];
    mix.clips.retain(|clip| {
        let (read, ended) = clip.read(&mut buffer);
        for (o, s) in out.iter_mut().zip(&buffer[..read]) {
            *o += s * gain;
        }
        !ended && !clip.is_finished()
    });
    for sample in out.iter_mut() {
        *sample = sample.clamp(-1.0, 1.0);
    }
    out.len()
}
