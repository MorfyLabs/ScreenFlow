//! Os sons do app (`AppSoundPlayer.cs`): os avisos, feitos de tons curtos, e os trechos de áudio do chat (mensagens de
//! voz, som das figurinhas). A caixa de som só abre quando algo toca e fecha sozinha depois de um tempo parada, para não
//! segurar o dispositivo o dia inteiro.

use screenflow_media::clip::ClipReader;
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

    /// As notas: frequência (0 é silêncio) e duração em milissegundos.
    fn notes(self) -> &'static [(f64, usize)] {
        match self {
            AppSound::Message => &[(783.99, 55), (1174.66, 110)],
            AppSound::DirectMessage => &[(659.25, 70), (987.77, 70), (1318.51, 130)],
            AppSound::Alert => &[(523.25, 110), (659.25, 110), (783.99, 180)],
            AppSound::Ringing => &[(880.0, 180), (0.0, 90), (880.0, 180), (0.0, 90), (659.25, 260)],
            AppSound::CallEnded => &[(783.99, 110), (587.33, 110), (392.0, 220)],
            AppSound::Done => &[(1046.50, 70), (1567.98, 140)],
        }
    }

    /// O som pronto: mono, 48 kHz.
    pub fn samples(self) -> Vec<f32> {
        let mut out = Vec::new();
        for (frequency, ms) in self.notes() {
            let count = SAMPLE_RATE * ms / 1000;
            let (attack, release) = (SAMPLE_RATE as f64 * 0.005, SAMPLE_RATE as f64 * 0.040);
            for i in 0..count {
                if *frequency == 0.0 {
                    out.push(0.0);
                    continue;
                }
                let t = std::f64::consts::TAU * frequency * i as f64 / SAMPLE_RATE as f64;
                // Sobe em 5 ms e some nos últimos 40: sem estalo entre as notas.
                let envelope = (i as f64 / attack).min(1.0) * ((count - i) as f64 / release).min(1.0);
                out.push(((t.sin() + 0.2 * (2.0 * t).sin()) * 0.14 * envelope) as f32);
            }
        }
        out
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
