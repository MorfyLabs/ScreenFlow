//! (1.5.0) Lê um trecho de áudio na memória (mensagem de voz, som de figurinha) para tocar: pausar, continuar, pular,
//! mudar a velocidade sem mudar o tom e parar. A saída é sempre estéreo intercalada. Porta de `Media/ClipReader.cs`.
//! O fim é avisado na mesma leitura em que o trecho acaba (quando ela devolve menos do que foi pedido).

use crate::stretch::{TimeStretcher, clean_speed};
use std::sync::Mutex;
use std::time::Duration;

pub const CHANNELS: usize = 2;

/// Quantos quadros dura a rampa de volta depois de um pulo ou de mudar a velocidade (5 ms a 48 kHz).
const FADE_FRAMES: f32 = 240.0;

struct State {
    stretcher: TimeStretcher,
    scratch: Vec<f32>,
    position: usize,
    speed: f64,
    paused: bool,
    stopped: bool,
    finished: bool,
    ended_raised: bool,
    fade: f32,
}

pub struct ClipReader {
    source: Vec<f32>,
    source_channels: usize,
    sample_rate: i32,
    state: Mutex<State>,
}

/// Segundos (em double) como o `TimeSpan.FromSeconds` do .NET: em ticks de 100 ns, cortando o resto.
fn from_seconds(seconds: f64) -> Duration {
    Duration::from_nanos(((seconds * 10_000_000.0) as u64).saturating_mul(100))
}

fn total_seconds(time: Duration) -> f64 {
    (time.as_nanos() / 100) as f64 / 10_000_000.0
}

impl ClipReader {
    /// `samples` a `sample_rate` (48 kHz), estéreo intercalado (`channels` 2) ou mono (1, sai igual nos dois lados).
    /// Nada com outro número de canais.
    pub fn new(samples: Vec<f32>, channels: usize, sample_rate: i32, speed: f64, start: Duration) -> Option<Self> {
        if channels != 1 && channels != CHANNELS {
            return None;
        }
        let frames = samples.len() / channels;
        let position = ((total_seconds(start) * sample_rate as f64) as i64).clamp(0, frames as i64) as usize;
        Some(ClipReader {
            source: samples,
            source_channels: channels,
            sample_rate,
            state: Mutex::new(State {
                stretcher: TimeStretcher::new(sample_rate, channels as i32),
                scratch: Vec::new(),
                position,
                speed: clean_speed(speed),
                paused: false,
                stopped: false,
                finished: false,
                ended_raised: false,
                fade: 1.0,
            }),
        })
    }

    fn frames(&self) -> usize {
        self.source.len() / self.source_channels
    }

    pub fn duration(&self) -> Duration {
        from_seconds(self.frames() as f64 / self.sample_rate as f64)
    }

    pub fn position(&self) -> Duration {
        from_seconds(self.state.lock().unwrap().position as f64 / self.sample_rate as f64)
    }

    pub fn paused(&self) -> bool {
        self.state.lock().unwrap().paused
    }

    pub fn set_paused(&self, paused: bool) {
        self.state.lock().unwrap().paused = paused;
    }

    /// Chegou ao fim (ou começou nele) ou foi parado: não toca mais nada.
    pub fn is_finished(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.stopped || state.finished || state.position >= self.frames()
    }

    /// Velocidade (0,5 a 2), sem mudar o tom.
    pub fn speed(&self) -> f64 {
        self.state.lock().unwrap().speed
    }

    pub fn set_speed(&self, speed: f64) {
        let mut state = self.state.lock().unwrap();
        state.speed = clean_speed(speed);
        state.stretcher.reset();
        state.fade = 0.0;
    }

    pub fn seek(&self, position: Duration) {
        let mut state = self.state.lock().unwrap();
        state.position = ((total_seconds(position) * self.sample_rate as f64) as i64).clamp(0, self.frames() as i64) as usize;
        state.stretcher.reset();
        state.fade = 0.0;
    }

    pub fn stop(&self) {
        self.state.lock().unwrap().stopped = true;
    }

    /// Enche `output` (estéreo intercalado). Devolve quantas amostras escreveu e se acabou: menos que o pedido só quando
    /// o trecho acabou (ou foi parado), e o fim vem uma única vez. Pausado, devolve silêncio do tamanho pedido.
    pub fn read(&self, output: &mut [f32]) -> (usize, bool) {
        let mut state = self.state.lock().unwrap();
        let done = state.stopped || state.finished;
        if state.paused && !done {
            output.fill(0.0);
            return (output.len(), false);
        }
        let mut produced = 0;
        if !done {
            let whole_length = output.len() - output.len() % CHANNELS;
            let whole = &mut output[..whole_length];
            let written = if self.source_channels == CHANNELS { self.read_stereo(&mut state, whole) } else { self.read_mono(&mut state, whole) };
            let mut f = 0;
            while f < written && state.fade < 1.0 {
                state.fade = (state.fade + 1.0 / FADE_FRAMES).min(1.0);
                for c in 0..CHANNELS {
                    whole[f * CHANNELS + c] *= state.fade;
                }
                f += 1;
            }
            produced = written * CHANNELS;
            if produced == whole_length && whole_length < output.len() {
                output[whole_length..].fill(0.0);
                produced = output.len();
            }
        }
        if produced < output.len() {
            state.finished = true;
        }
        let ended = (state.finished || state.stopped) && !state.ended_raised;
        if ended {
            state.ended_raised = true;
        }
        (produced, ended)
    }

    fn read_stereo(&self, state: &mut State, output: &mut [f32]) -> usize {
        if (state.speed - 1.0).abs() >= 0.001 {
            let speed = state.speed;
            return state.stretcher.process(&self.source, &mut state.position, output, speed);
        }
        let floats = output.len().min((self.frames() - state.position) * CHANNELS);
        let from = state.position * CHANNELS;
        output[..floats].copy_from_slice(&self.source[from..from + floats]);
        let written = floats / CHANNELS;
        state.position += written;
        written
    }

    fn read_mono(&self, state: &mut State, output: &mut [f32]) -> usize {
        let frames = output.len() / CHANNELS;
        if state.scratch.len() < frames {
            state.scratch = vec![0.0; frames];
        }
        let written = if (state.speed - 1.0).abs() >= 0.001 {
            let speed = state.speed;
            let State { stretcher, scratch, position, .. } = state;
            stretcher.process(&self.source, position, &mut scratch[..frames], speed)
        } else {
            let written = frames.min(self.frames().saturating_sub(state.position));
            let position = state.position;
            state.scratch[..written].copy_from_slice(&self.source[position..position + written]);
            state.position += written;
            written
        };
        for f in 0..written {
            output[f * CHANNELS] = state.scratch[f];
            output[f * CHANNELS + 1] = state.scratch[f];
        }
        written
    }
}
