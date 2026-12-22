//! Nível e espectro do áudio para os visualizadores (festa de música, medidor na transmissão). Porta de
//! `Media/AudioMeter.cs`: FFT de 2048 pontos a cada 1024 amostras novas, bandas logarítmicas de 40 Hz a 16 kHz,
//! normalizadas de 0 a 1 (−60 dB a 0 dB). Escrita numa thread e leitura em outra.

use crate::audio::SAMPLE_RATE;
use std::f32::consts::PI;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

pub const FFT_SIZE: usize = 2048;
const HOP: usize = FFT_SIZE / 2;
const FLOOR_DB: f32 = -60.0;

struct State {
    ring: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    bands: Vec<f32>,
    ring_position: usize,
    since_fft: usize,
    sum_squares: f64,
    sum_count: i32,
    level: f32,
    peak: f32,
}

pub struct AudioMeter {
    band_count: usize,
    sample_rate: i32,
    window: Vec<f32>,
    cos: Vec<f32>,
    sin: Vec<f32>,
    reverse: Vec<usize>,
    band_start: Vec<usize>,
    band_end: Vec<usize>,
    state: Mutex<State>,
    updates: AtomicI64,
}

impl Default for AudioMeter {
    fn default() -> Self {
        Self::new(48, SAMPLE_RATE, 40.0, 16_000.0).unwrap()
    }
}

impl AudioMeter {
    /// Nada com menos de 4 ou mais de 256 bandas.
    pub fn new(band_count: usize, sample_rate: i32, min_hz: f32, max_hz: f32) -> Option<Self> {
        if !(4..=256).contains(&band_count) {
            return None;
        }
        let window = (0..FFT_SIZE).map(|i| 0.5 * (1.0 - (2.0 * PI * i as f32 / (FFT_SIZE - 1) as f32).cos())).collect();
        let cos = (0..FFT_SIZE / 2).map(|i| (2.0 * PI * i as f32 / FFT_SIZE as f32).cos()).collect();
        let sin = (0..FFT_SIZE / 2).map(|i| -(2.0 * PI * i as f32 / FFT_SIZE as f32).sin()).collect();
        let bits = FFT_SIZE.trailing_zeros();
        let reverse = (0..FFT_SIZE).map(|i| (0..bits).fold(0, |r, b| r | ((i >> b) & 1) << (bits - 1 - b))).collect();

        let bin_hz = sample_rate as f64 / FFT_SIZE as f64;
        let max_bin = (FFT_SIZE / 2 - 1) as i64;
        let mut previous_end = ((min_hz as f64 / bin_hz) as i64).max(1);
        let (mut band_start, mut band_end) = (Vec::with_capacity(band_count), Vec::with_capacity(band_count));
        for i in 0..band_count {
            let high = min_hz as f64 * ((max_hz / min_hz) as f64).powf((i + 1) as f64 / band_count as f64);
            let start = previous_end.min(max_bin);
            let end = ((high / bin_hz).ceil() as i64).clamp(start + 1, max_bin + 1);
            band_start.push(start as usize);
            band_end.push(end as usize);
            previous_end = end;
        }
        Some(AudioMeter {
            band_count,
            sample_rate,
            window,
            cos,
            sin,
            reverse,
            band_start,
            band_end,
            state: Mutex::new(State {
                ring: vec![0.0; FFT_SIZE],
                re: vec![0.0; FFT_SIZE],
                im: vec![0.0; FFT_SIZE],
                bands: vec![0.0; band_count],
                ring_position: 0,
                since_fft: 0,
                sum_squares: 0.0,
                sum_count: 0,
                level: 0.0,
                peak: 0.0,
            }),
            updates: AtomicI64::new(0),
        })
    }

    pub fn band_count(&self) -> usize {
        self.band_count
    }

    pub fn sample_rate(&self) -> i32 {
        self.sample_rate
    }

    /// Nível RMS suavizado (0 a 1).
    pub fn level(&self) -> f32 {
        self.state.lock().unwrap().level
    }

    /// Pico com queda lenta (0 a 1).
    pub fn peak(&self) -> f32 {
        self.state.lock().unwrap().peak
    }

    /// Quantas vezes o espectro foi recalculado (para saber se há áudio chegando).
    pub fn updates(&self) -> i64 {
        self.updates.load(Ordering::Relaxed)
    }

    pub fn add_interleaved(&self, samples: &[f32], channels: usize) {
        if channels < 1 || samples.len() < channels {
            return;
        }
        let mut state = self.state.lock().unwrap();
        let mut i = 0;
        while i + channels - 1 < samples.len() {
            let mono = if channels == 1 { samples[i] } else { (samples[i] + samples[i + 1]) * 0.5 };
            let position = state.ring_position;
            state.ring[position] = mono;
            state.ring_position = (position + 1) & (FFT_SIZE - 1);
            state.sum_squares += (mono * mono) as f64;
            state.sum_count += 1;
            state.since_fft += 1;
            if state.since_fft >= HOP {
                state.since_fft = 0;
                self.analyze(&mut state);
            }
            i += channels;
        }
    }

    /// Copia as bandas atuais (0 a 1) para o destino.
    pub fn copy_bands(&self, destination: &mut [f32]) {
        let state = self.state.lock().unwrap();
        let n = state.bands.len().min(destination.len());
        destination[..n].copy_from_slice(&state.bands[..n]);
    }

    /// Decai tudo até zero quando o áudio para de chegar.
    pub fn decay(&self, factor: f32) {
        let mut state = self.state.lock().unwrap();
        for band in state.bands.iter_mut() {
            *band *= factor;
        }
        state.level *= factor;
        state.peak *= factor;
    }

    pub fn reset(&self) {
        let mut state = self.state.lock().unwrap();
        state.ring.fill(0.0);
        state.bands.fill(0.0);
        state.ring_position = 0;
        state.since_fft = 0;
        state.sum_count = 0;
        state.sum_squares = 0.0;
        state.level = 0.0;
        state.peak = 0.0;
    }

    fn analyze(&self, state: &mut State) {
        for i in 0..FFT_SIZE {
            let sample = state.ring[(state.ring_position + i) & (FFT_SIZE - 1)] * self.window[i];
            let j = self.reverse[i];
            state.re[j] = sample;
            state.im[j] = 0.0;
        }
        self.transform(state);

        let reference = FFT_SIZE as f32 / 4.0;
        for band in 0..self.band_count {
            let mut max = 0f32;
            for bin in self.band_start[band]..self.band_end[band] {
                let magnitude = (state.re[bin] * state.re[bin] + state.im[bin] * state.im[bin]).sqrt();
                if magnitude > max {
                    max = magnitude;
                }
            }
            let value = normalize(max / reference);
            let current = state.bands[band];
            state.bands[band] = if value >= current { value } else { current * 0.82 + value * 0.18 };
        }

        let rms = if state.sum_count == 0 { 0.0 } else { (state.sum_squares / state.sum_count as f64).sqrt() as f32 };
        state.sum_squares = 0.0;
        state.sum_count = 0;
        let level = normalize(rms * 2f32.sqrt());
        state.level = if level >= state.level { level } else { state.level * 0.8 + level * 0.2 };
        state.peak = crate::fmt::max_f32(level, state.peak * 0.95);
        self.updates.fetch_add(1, Ordering::Relaxed);
    }

    fn transform(&self, state: &mut State) {
        let (re, im) = (&mut state.re, &mut state.im);
        let mut size = 2;
        while size <= FFT_SIZE {
            let half = size >> 1;
            let step = FFT_SIZE / size;
            for start in (0..FFT_SIZE).step_by(size) {
                for k in 0..half {
                    let wr = self.cos[k * step];
                    let wi = self.sin[k * step];
                    let a = start + k;
                    let b = a + half;
                    let tr = re[b] * wr - im[b] * wi;
                    let ti = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            size <<= 1;
        }
    }
}

fn normalize(linear: f32) -> f32 {
    if linear <= 1e-6 {
        return 0.0;
    }
    let db = 20.0 * linear.log10();
    ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
}
