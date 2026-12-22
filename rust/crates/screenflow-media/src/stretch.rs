//! (1.5.0) Velocidade sem mudar o tom (WSOLA), para o 1,5× e o 2× das mensagens de voz. Porta de
//! `Media/TimeStretcher.cs`: pedaços de 30 ms com metade sobreposta, juntados com uma janela de Hann, e o ponto de corte
//! ajustado (até 7,5 ms para os lados) para o pedaço que mais combina com a continuação natural do anterior.

pub const MIN_SPEED: f64 = 0.5;
pub const MAX_SPEED: f64 = 2.0;

/// A velocidade aceita: entre 0,5 e 2 (1 se não for um número).
pub fn clean_speed(speed: f64) -> f64 {
    if speed.is_finite() { speed.clamp(MIN_SPEED, MAX_SPEED) } else { 1.0 }
}

pub struct TimeStretcher {
    channels: usize,
    hop: usize,
    search: i64,
    hann: Vec<f32>,
    pending: Vec<f32>,
    ready: Vec<f32>,
    ready_frames: usize,
    ready_offset: usize,
    has_pending: bool,
    last_start: i64,
    nominal: f64,
    flushed: bool,
}

impl TimeStretcher {
    pub fn new(sample_rate: i32, channels: i32) -> Self {
        let channels = channels.max(1) as usize;
        let window = ((sample_rate * 30 / 1000).max(64) & !1) as usize;
        let hop = window / 2;
        let hann = (0..window).map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / window as f64).cos()) as f32).collect();
        TimeStretcher {
            channels,
            hop,
            search: (sample_rate * 75 / 10_000) as i64,
            hann,
            pending: vec![0.0; hop * channels],
            ready: vec![0.0; hop * channels],
            ready_frames: 0,
            ready_offset: 0,
            has_pending: false,
            last_start: -1,
            nominal: -1.0,
            flushed: false,
        }
    }

    /// Recomeça (depois de um pulo ou de mudar a velocidade): o próximo pedaço sai do ponto pedido.
    pub fn reset(&mut self) {
        self.has_pending = false;
        self.last_start = -1;
        self.nominal = -1.0;
        self.ready_frames = 0;
        self.ready_offset = 0;
        self.flushed = false;
    }

    /// Enche `output` (intercalado) com `clip` a partir de `position` (em quadros), na velocidade pedida; `position`
    /// anda o equivalente no original. Devolve quantos quadros escreveu (0 = acabou).
    pub fn process(&mut self, clip: &[f32], position: &mut usize, output: &mut [f32], speed: f64) -> usize {
        let speed = clean_speed(speed);
        let clip_frames = clip.len() / self.channels;
        if self.nominal < 0.0 {
            self.nominal = *position as f64;
        }
        let out_frames = output.len() / self.channels;
        let mut written = 0;
        while written < out_frames {
            if self.ready_offset < self.ready_frames {
                let n = (out_frames - written).min(self.ready_frames - self.ready_offset);
                let from = self.ready_offset * self.channels;
                output[written * self.channels..(written + n) * self.channels].copy_from_slice(&self.ready[from..from + n * self.channels]);
                self.ready_offset += n;
                written += n;
                continue;
            }
            if !self.next_hop(clip, clip_frames, speed) {
                break;
            }
        }
        *position = (clip_frames as f64).min(self.nominal.max(0.0)) as usize;
        written
    }

    fn next_hop(&mut self, clip: &[f32], clip_frames: usize, speed: f64) -> bool {
        let (hop, channels) = (self.hop, self.channels);
        if self.nominal >= clip_frames as f64 {
            if !self.has_pending || self.flushed {
                return false;
            }
            self.ready.copy_from_slice(&self.pending);
            self.ready_frames = hop;
            self.ready_offset = 0;
            self.has_pending = false;
            self.flushed = true;
            return true;
        }
        let mut start = self.nominal as i64;
        if self.last_start >= 0 {
            start = self.best_start(clip, clip_frames as i64, start, self.last_start + hop as i64);
        }
        for f in 0..hop {
            let w1 = self.hann[f];
            let w2 = self.hann[f + hop];
            for c in 0..channels {
                let first = self.sample(clip, clip_frames, start + f as i64, c) * w1;
                let second = self.sample(clip, clip_frames, start + (hop + f) as i64, c) * w2;
                let index = f * channels + c;
                self.ready[index] = (if self.has_pending { self.pending[index] } else { 0.0 }) + first;
                self.pending[index] = second;
            }
        }
        if !self.has_pending {
            for f in 0..hop {
                for c in 0..channels {
                    self.ready[f * channels + c] = self.sample(clip, clip_frames, start + f as i64, c);
                }
            }
        }
        self.has_pending = true;
        self.last_start = start;
        self.ready_frames = hop;
        self.ready_offset = 0;
        self.nominal += hop as f64 * speed;
        true
    }

    fn best_start(&self, clip: &[f32], clip_frames: i64, nominal: i64, natural: i64) -> i64 {
        let from = (nominal - self.search).max(0);
        let to = from.max(clip_frames - self.hop as i64).min(nominal + self.search);
        if to <= from {
            return nominal.clamp(0, (clip_frames - 1).max(0));
        }
        let mut best = nominal;
        let mut best_score = f64::NEG_INFINITY;
        let mut candidate = from;
        while candidate <= to {
            let score = self.similarity(clip, clip_frames, candidate, natural, 3);
            if score > best_score {
                best_score = score;
                best = candidate;
            }
            candidate += 2;
        }
        let coarse = best;
        for candidate in from.max(coarse - 2)..=to.min(coarse + 2) {
            let score = self.similarity(clip, clip_frames, candidate, natural, 1);
            if score > best_score {
                best_score = score;
                best = candidate;
            }
        }
        best
    }

    fn similarity(&self, clip: &[f32], clip_frames: i64, candidate: i64, natural: i64, step: usize) -> f64 {
        let (mut cross, mut energy) = (0.0f64, 1e-9f64);
        for i in (0..self.hop).step_by(step) {
            let a = self.mono(clip, clip_frames, candidate + i as i64);
            let b = self.mono(clip, clip_frames, natural + i as i64);
            cross += (a * b) as f64;
            energy += (a * a) as f64;
        }
        cross / energy.sqrt()
    }

    fn mono(&self, clip: &[f32], clip_frames: i64, frame: i64) -> f32 {
        if frame < 0 || frame >= clip_frames {
            return 0.0;
        }
        let base = frame as usize * self.channels;
        let sum: f32 = clip[base..base + self.channels].iter().fold(0.0, |sum, s| sum + s);
        sum / self.channels as f32
    }

    fn sample(&self, clip: &[f32], clip_frames: usize, frame: i64, channel: usize) -> f32 {
        if frame >= 0 && (frame as usize) < clip_frames { clip[frame as usize * self.channels + channel] } else { 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A posição do original fica guardada depois da primeira chamada, mesmo quando ela começou no 0: quem chama mexer
    /// no `position` depois não muda de onde o trecho continua (como o `_nominal` do C#, que só é lido quando é -1).
    #[test]
    fn keeps_the_start_after_the_first_call_at_zero() {
        let clip: Vec<f32> = (0..48_000).map(|i| ((i as f32) * 0.01).sin()).collect();
        let mut fresh = TimeStretcher::new(48_000, 1);
        let mut position = 0;
        let mut expected = vec![0f32; 4800];
        fresh.process(&clip, &mut position, &mut [], 1.5);
        fresh.process(&clip, &mut position, &mut expected, 1.5);
        let expected_position = position;

        let mut moved = TimeStretcher::new(48_000, 1);
        let mut position = 0;
        moved.process(&clip, &mut position, &mut [], 1.5);
        position = 5_000;
        let mut output = vec![0f32; 4800];
        moved.process(&clip, &mut position, &mut output, 1.5);
        assert_eq!(position, expected_position);
        assert_eq!(output, expected);
    }
}
