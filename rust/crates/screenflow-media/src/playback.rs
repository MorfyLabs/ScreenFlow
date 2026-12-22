//! O buffer de reprodução (o `JitterBuffer` de `AudioPipeline.cs`): guarda o som que chegou com o menor atraso que a
//! rede deixa ([`PlayoutController`]), espera juntar o alvo antes de tocar, volta a juntar depois de um buraco (em vez de
//! estalar), lê 0,5% mais rápido ou mais devagar para voltar ao alvo sem cortes (inclusive a diferença de relógio entre as
//! placas de som) e só pula de uma vez quando o atraso passa muito do alvo. O som entra e sai com uma rampa de 5 ms, o
//! volume muda em rampa e, na voz (`talkspurts`), o fim de uma frase não conta como falha da rede.
//!
//! Sem trava: quem usa guarda atrás de um `Mutex` (a placa de som lê de uma thread, a rede escreve de outra). O relógio
//! vem de fora (o relógio de mídia no app, um relógio controlado nos testes).

use crate::audio::{PlayoutController, CHANNELS, SAMPLE_RATE};
use crate::voice::UnderrunClassifier;
use std::time::Duration;

const STEREO: usize = CHANNELS as usize;
/// Rampa de entrada e de saída do som: 5 ms.
const FADE_FRAMES: i32 = SAMPLE_RATE / 200;

pub struct JitterBuffer {
    ring: Vec<f32>,
    playout: PlayoutController,
    talkspurts: Option<UnderrunClassifier>,
    read: usize,
    count: usize,
    playing: bool,
    fraction: f64,
    applied_volume: f32,
    fade_in: i32,
    /// Volume deste som (o de uma pessoa, o do player). Muda em rampa na próxima leitura.
    pub volume: f32,
    underruns: i64,
    skips: i64,
}

/// Quantos floats (estéreo) cabem em `ms` milissegundos.
fn floats(ms: i32) -> usize {
    (SAMPLE_RATE * ms / 1000).max(0) as usize * STEREO
}

impl JitterBuffer {
    /// `talkspurts`: voz, em que o som só vem enquanto a pessoa fala, então o buffer vazio só conta como falha (e só
    /// aumenta o atraso) quando o som volta logo em seguida. Nada se os limites forem inválidos.
    pub fn new(min_ms: i32, max_target_ms: i32, talkspurts: bool) -> Option<Self> {
        let playout = PlayoutController::new(min_ms, max_target_ms)?;
        let ring = vec![0f32; floats(playout.max_target_ms() * 3 + 40) + floats(200)];
        Some(Self {
            ring,
            playout,
            talkspurts: talkspurts.then(UnderrunClassifier::default),
            read: 0,
            count: 0,
            playing: false,
            fraction: 0.0,
            applied_volume: 1.0,
            fade_in: 0,
            volume: 1.0,
            underruns: 0,
            skips: 0,
        })
    }

    pub fn underruns(&self) -> i64 {
        self.underruns
    }

    pub fn skips(&self) -> i64 {
        self.skips
    }

    /// O alvo de agora (sobe se o som falhar, desce devagar com a rede estável).
    pub fn target_ms(&self) -> i32 {
        self.playout.target_ms()
    }

    /// Quanto som está guardado, em ticks de 100 ns (como o `TimeSpan.FromSeconds` do .NET, truncado).
    pub fn buffered_ticks(&self) -> i64 {
        (self.count as f64 / (SAMPLE_RATE as f64 * STEREO as f64) * 10_000_000.0) as i64
    }

    pub fn buffered(&self) -> Duration {
        Duration::from_nanos(self.buffered_ticks().max(0) as u64 * 100)
    }

    fn buffered_ms(&self) -> f64 {
        self.count as f64 * 1000.0 / (SAMPLE_RATE as f64 * STEREO as f64)
    }

    pub fn write(&mut self, samples: &[f32], now: Duration) {
        if let Some(dry_at) = self.talkspurts.as_mut().and_then(|t| t.wrote(now)) {
            // O buffer tinha esvaziado no meio da fala (a voz voltou logo): foi a rede, então guarda um pouco mais.
            self.underruns += 1;
            self.playout.underrun(dry_at);
        }
        let length = self.ring.len();
        let samples = if samples.len() > length { &samples[samples.len() - length..] } else { samples };
        let overflow = (self.count + samples.len()) as i64 - length as i64;
        if overflow > 0 {
            self.drop_floats(overflow as usize);
        }
        let write = (self.read + self.count) % length;
        let first = samples.len().min(length - write);
        self.ring[write..write + first].copy_from_slice(&samples[..first]);
        self.ring[..samples.len() - first].copy_from_slice(&samples[first..]);
        self.count += samples.len();
        if self.count > floats(self.playout.hard_limit_ms()) {
            let target = floats(self.playout.target_ms());
            self.drop_floats(self.count - target);
            self.playout.reset();
            self.skips += 1;
        }
    }

    fn drop_floats(&mut self, floats: usize) {
        let floats = self.count.min(floats + (floats & 1)); // mantém L/R alinhados
        self.read = (self.read + floats) % self.ring.len();
        self.count -= floats;
    }

    pub fn clear(&mut self) {
        self.read = 0;
        self.count = 0;
        self.playing = false;
        self.fraction = 0.0;
        self.playout.reset();
        if let Some(talkspurts) = self.talkspurts.as_mut() {
            talkspurts.reset();
        }
    }

    fn at(&self, frame: usize, channel: usize) -> f32 {
        self.ring[(self.read + frame * STEREO + channel) % self.ring.len()]
    }

    /// Enche `buffer[offset..offset + count]` (estéreo intercalado). Sempre devolve `count`: o que falta é silêncio.
    pub fn read(&mut self, buffer: &mut [f32], offset: usize, count: usize, now: Duration) -> usize {
        if !self.playing {
            if self.count < floats(self.playout.target_ms()) {
                buffer[offset..offset + count].fill(0.0);
                return count;
            }
            self.playing = true;
            self.fraction = 0.0;
            self.fade_in = FADE_FRAMES;
        }

        // Lê com interpolação linear na velocidade que o controle pede (1 ± 0,5%), com o volume em rampa.
        let rate = self.playout.update(self.buffered_ms(), now);
        let start = self.applied_volume;
        let volume = self.volume.clamp(0.0, 4.0);
        let frames = count / STEREO;
        let mut written = 0usize;
        while written < frames {
            let available = self.count / STEREO;
            if available < 2 {
                break;
            }
            let t = self.fraction as f32;
            let mut gain = start + (volume - start) * (written + 1) as f32 / frames as f32;
            if self.fade_in > 0 {
                gain *= (FADE_FRAMES - self.fade_in + 1) as f32 / FADE_FRAMES as f32;
                self.fade_in -= 1;
            }
            for c in 0..STEREO {
                let a = self.at(0, c);
                let b = self.at(1, c);
                buffer[offset + written * STEREO + c] = (a + (b - a) * t) * gain;
            }
            self.fraction += rate;
            let advance = self.fraction as i32;
            self.fraction -= f64::from(advance);
            if advance > 0 {
                let floats = self.count.min(advance as usize * STEREO);
                self.drop_floats(floats);
            }
            written += 1;
        }
        self.applied_volume = volume;
        if written < frames {
            // Acabou o som: o fim do que tocou desce em rampa (sem estalo) e o resto é silêncio.
            let fade = written.min(FADE_FRAMES as usize);
            for i in 0..fade {
                let g = (fade - 1 - i) as f32 / fade as f32;
                let frame = written - fade + i;
                for c in 0..STEREO {
                    buffer[offset + frame * STEREO + c] *= g;
                }
            }
            buffer[offset + written * STEREO..offset + count].fill(0.0);
            self.playing = false;
            match self.talkspurts.as_mut() {
                Some(talkspurts) => talkspurts.dry(now),
                None => {
                    self.underruns += 1;
                    self.playout.underrun(now);
                }
            }
        }
        count
    }
}
