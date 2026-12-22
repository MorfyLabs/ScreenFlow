//! Tratamento da voz (1.5.0): ganho manual e automático do microfone, compressão, limitador de pico, o nivelador de quem
//! fala na recepção, buraco de rede ou fim de fala, a curva do mixer e as rampas de volume. Porta de
//! `Media/VoiceProcessing.cs`.

use crate::audio::rms_db;
use crate::fmt;
use std::time::Duration;

/// Nível da fala que o AGC procura (RMS em dBFS).
pub const TARGET_DB: f64 = -20.0;
/// O AGC sobe no máximo isto.
pub const MAX_BOOST_DB: f64 = 24.0;
/// O AGC desce no máximo isto.
pub const MAX_CUT_DB: f64 = -12.0;
pub const MIN_MANUAL_GAIN_DB: f64 = -12.0;
pub const MAX_MANUAL_GAIN_DB: f64 = 24.0;
/// Teto do limitador: −1 dBFS.
pub const CEILING: f32 = 0.891;
/// Quando o ganho precisa descer, desce em 1 ms (48 amostras).
const FAST_RAMP_SAMPLES: usize = 48;

pub fn db_to_gain(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

pub fn gain_to_db(gain: f64) -> f64 {
    if gain <= 1e-6 { -120.0 } else { 20.0 * gain.log10() }
}

/// Tratamento do microfone antes do Opus: ganho manual, controle automático de ganho (só aprende com a fala),
/// compressão leve e limitador de pico, com o ganho em rampa (sem estalos).
pub struct VoiceProcessor {
    compressor: SoftCompressor,
    limiter: PeakLimiter,
    manual_gain_db: f64,
    manual_gain: f32,
    speech_db: Option<f64>,
    agc_db: f64,
    applied_gain: f32,
    speech_frames: i32,
    /// Controle automático de ganho ligado (padrão).
    pub auto_gain: bool,
}

impl Default for VoiceProcessor {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl VoiceProcessor {
    pub fn new(sample_rate: i32) -> Self {
        VoiceProcessor {
            compressor: SoftCompressor::new(sample_rate, -10.0, 3.0, 3.0, 100.0),
            limiter: PeakLimiter::new(sample_rate, CEILING, 60.0, 1),
            manual_gain_db: 0.0,
            manual_gain: 1.0,
            speech_db: None,
            agc_db: 0.0,
            applied_gain: 1.0,
            speech_frames: 0,
            auto_gain: true,
        }
    }

    pub fn manual_gain_db(&self) -> f64 {
        self.manual_gain_db
    }

    /// O ganho manual do microfone em dB (de −12 a +24).
    pub fn set_manual_gain_db(&mut self, value: f64) {
        self.manual_gain_db = fmt::clamp(if value.is_finite() { value } else { 0.0 }, MIN_MANUAL_GAIN_DB, MAX_MANUAL_GAIN_DB);
        self.manual_gain = db_to_gain(self.manual_gain_db) as f32;
    }

    /// O ganho que o AGC está usando agora (dB).
    pub fn auto_gain_db(&self) -> f64 {
        self.agc_db
    }

    /// Primeiro passo, antes do portão de voz: aplica o ganho manual.
    pub fn apply_manual_gain(&self, frame: &mut [f32]) {
        if (self.manual_gain - 1.0).abs() < 0.0001 {
            return;
        }
        for sample in frame.iter_mut() {
            *sample *= self.manual_gain;
        }
    }

    /// Segundo passo, no quadro que vai pela rede: AGC (que só aprende com `speech`), compressão e limitador.
    pub fn process(&mut self, frame: &mut [f32], speech: bool) {
        if frame.is_empty() {
            return;
        }
        if self.auto_gain && speech {
            let measured = rms_db(frame);
            if measured > -60.0 {
                self.speech_frames += 1;
                let current = self.speech_db.unwrap_or(measured);
                let alpha = if measured > current { 0.18 } else { 0.04 };
                let speech_db = current + alpha * (measured - current);
                self.speech_db = Some(speech_db);
                let wanted = fmt::clamp(TARGET_DB - speech_db, MAX_CUT_DB, MAX_BOOST_DB);
                let up = if self.speech_frames < 100 { 0.5 } else { 0.15 };
                let step = fmt::clamp(wanted - self.agc_db, -1.0, up);
                self.agc_db += step;
            }
        } else if !self.auto_gain {
            self.agc_db = 0.0;
        }

        let mut target = db_to_gain(self.agc_db) as f32;
        let peak = frame.iter().fold(0f32, |peak, s| fmt::max_f32(peak, s.abs()));
        if peak * target > CEILING {
            target = CEILING / peak;
            if self.auto_gain {
                self.agc_db = fmt::max(MAX_CUT_DB, gain_to_db(target as f64));
            }
        }
        let start = self.applied_gain;
        let count = frame.len();
        let ramp = if target < start { count.min(FAST_RAMP_SAMPLES) } else { count };
        for (i, sample) in frame.iter_mut().enumerate() {
            let gain = if i < ramp { start + (target - start) * (i + 1) as f32 / ramp as f32 } else { target };
            *sample *= gain;
        }
        self.applied_gain = target;
        self.compressor.process(frame);
        self.limiter.process(frame);
    }

    /// Começa de novo (outro microfone, entrou de novo na voz). Mantém o ganho manual.
    pub fn reset(&mut self) {
        self.speech_db = None;
        self.agc_db = 0.0;
        self.applied_gain = 1.0;
        self.speech_frames = 0;
        self.compressor.reset();
        self.limiter.reset();
    }
}

pub const LEVELER_MAX_BOOST_DB: f64 = 12.0;
pub const LEVELER_MAX_CUT_DB: f64 = -6.0;

/// Nivelador de quem fala (na recepção): quem chega baixo sobe até +12 dB; quem chega alto desce até −6 dB.
pub struct VoiceLeveler {
    pub enabled: bool,
    speech_db: Option<f64>,
    gain_db: f64,
    applied: f32,
}

impl Default for VoiceLeveler {
    fn default() -> Self {
        VoiceLeveler { enabled: true, speech_db: None, gain_db: 0.0, applied: 1.0 }
    }
}

impl VoiceLeveler {
    pub fn new() -> Self {
        Self::default()
    }

    /// O ganho que está sendo usado agora (dB).
    pub fn gain_db(&self) -> f64 {
        self.gain_db
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        if samples.is_empty() {
            return;
        }
        if self.enabled {
            let measured = rms_db(samples);
            if measured > -50.0 {
                let current = self.speech_db.unwrap_or(measured);
                let alpha = if measured > current { 0.12 } else { 0.03 };
                let speech_db = current + alpha * (measured - current);
                self.speech_db = Some(speech_db);
                let wanted = fmt::clamp(TARGET_DB - speech_db, LEVELER_MAX_CUT_DB, LEVELER_MAX_BOOST_DB);
                self.gain_db += fmt::clamp(wanted - self.gain_db, -0.8, 0.2);
            }
        } else {
            self.gain_db = 0.0;
        }
        let target = db_to_gain(self.gain_db) as f32;
        if (target - 1.0).abs() < 0.0005 && (self.applied - 1.0).abs() < 0.0005 {
            return;
        }
        let start = self.applied;
        let length = samples.len() as f32;
        for (i, sample) in samples.iter_mut().enumerate() {
            *sample *= start + (target - start) * (i + 1) as f32 / length;
        }
        self.applied = target;
    }
}

const KNEE: f64 = 6.0;

/// Compressor suave (joelho de 6 dB), com envelope de pico, amostra a amostra.
pub struct SoftCompressor {
    threshold: f64,
    ratio: f64,
    attack: f64,
    release: f64,
    envelope_db: f64,
    reduction_db: f64,
}

impl SoftCompressor {
    pub fn new(sample_rate: i32, threshold_db: f64, ratio: f64, attack_ms: f64, release_ms: f64) -> Self {
        SoftCompressor {
            threshold: threshold_db,
            ratio: fmt::max(1.0, ratio),
            attack: (-1.0 / (sample_rate as f64 * attack_ms / 1000.0)).exp(),
            release: (-1.0 / (sample_rate as f64 * release_ms / 1000.0)).exp(),
            envelope_db: -120.0,
            reduction_db: 0.0,
        }
    }

    /// Quanto o compressor está tirando agora (dB, ≥ 0).
    pub fn reduction_db(&self) -> f64 {
        self.reduction_db
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        for sample in samples.iter_mut() {
            let x = *sample;
            let db = gain_to_db(x.abs() as f64);
            let coefficient = if db > self.envelope_db { self.attack } else { self.release };
            self.envelope_db = coefficient * self.envelope_db + (1.0 - coefficient) * db;
            let over = self.envelope_db - self.threshold;
            let reduction = if over <= -KNEE / 2.0 {
                0.0
            } else if over >= KNEE / 2.0 {
                over * (1.0 - 1.0 / self.ratio)
            } else {
                let k = over + KNEE / 2.0;
                (1.0 - 1.0 / self.ratio) * k * k / (2.0 * KNEE)
            };
            self.reduction_db = reduction;
            if reduction > 0.001 {
                *sample = (x as f64 * db_to_gain(-reduction)) as f32;
            }
        }
    }

    pub fn reset(&mut self) {
        self.envelope_db = -120.0;
        self.reduction_db = 0.0;
    }
}

/// Limitador de pico: o ganho cai na hora em que um pico passaria do teto e volta devagar. Com 2 canais, os dois lados
/// usam o mesmo ganho.
pub struct PeakLimiter {
    ceiling: f32,
    release: f32,
    channels: usize,
    gain: f32,
    engaged: i64,
}

impl PeakLimiter {
    pub fn new(sample_rate: i32, ceiling: f32, release_ms: f64, channels: i32) -> Self {
        PeakLimiter {
            ceiling: ceiling.clamp(0.05, 1.0),
            release: (-1.0 / (sample_rate as f64 * release_ms / 1000.0)).exp() as f32,
            channels: channels.max(1) as usize,
            gain: 1.0,
            engaged: 0,
        }
    }

    /// O ganho de agora (1 = sem limitar).
    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// Quantas vezes o limitador precisou agir.
    pub fn engaged(&self) -> i64 {
        self.engaged
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        let channels = self.channels;
        let mut i = 0;
        while i + channels <= samples.len() {
            let peak = samples[i..i + channels].iter().fold(0f32, |peak, s| fmt::max_f32(peak, s.abs()));
            self.gain = 1.0 - (1.0 - self.gain) * self.release;
            if peak * self.gain > self.ceiling {
                self.gain = self.ceiling / peak;
                self.engaged += 1;
            }
            if self.gain < 0.99999 {
                for sample in &mut samples[i..i + channels] {
                    *sample *= self.gain;
                }
            }
            i += channels;
        }
    }

    pub fn reset(&mut self) {
        self.gain = 1.0;
    }
}

/// (1.5.0) Separa um buraco de rede de um fim de fala: o buffer vazio só vira falha se a voz voltar logo depois.
pub struct UnderrunClassifier {
    window: Duration,
    dry_at: Option<Duration>,
}

impl Default for UnderrunClassifier {
    fn default() -> Self {
        Self::new(None)
    }
}

impl UnderrunClassifier {
    pub fn new(window: Option<Duration>) -> Self {
        UnderrunClassifier { window: window.unwrap_or(Duration::from_millis(120)), dry_at: None }
    }

    /// O buffer esvaziou agora (no relógio de mídia).
    pub fn dry(&mut self, now: Duration) {
        self.dry_at.get_or_insert(now);
    }

    /// Chegou som de novo. Devolve o momento da falha quando o buffer vazio era um buraco da rede.
    pub fn wrote(&mut self, now: Duration) -> Option<Duration> {
        let dry = self.dry_at.take()?;
        (now.saturating_sub(dry) <= self.window).then_some(dry)
    }

    pub fn reset(&mut self) {
        self.dry_at = None;
    }
}

pub const MIXER_EXPONENT: f64 = 1.66;

/// Curva dos controles de volume do mixer: 0 a 100% vira ganho de 0 a 1 numa curva que acompanha o ouvido.
pub fn mixer_gain(percent: i32, muted: bool) -> f32 {
    if muted || percent <= 0 {
        return 0.0;
    }
    if percent >= 100 {
        return 1.0;
    }
    (percent as f64 / 100.0).powf(MIXER_EXPONENT) as f32
}

/// A porcentagem que dá o mesmo volume que um ganho linear antigo (acima de 1 fica em 100%).
pub fn mixer_percent_for(gain: f64) -> i32 {
    if !gain.is_finite() || gain <= 0.0 {
        return 0;
    }
    if gain >= 1.0 {
        return 100;
    }
    fmt::to_int(fmt::round(100.0 * gain.powf(1.0 / MIXER_EXPONENT)))
}

/// Multiplica o trecho (intercalado) por um ganho que vai de `applied` até `target`, sem degrau.
pub fn gain_ramp(samples: &mut [f32], applied: &mut f32, target: f32, channels: usize) {
    let channels = channels.max(1);
    let frames = samples.len() / channels;
    if frames == 0 {
        return;
    }
    let start = *applied;
    *applied = target;
    if (target - start).abs() < 1e-6 {
        if (target - 1.0).abs() < 1e-6 {
            return;
        }
        for sample in &mut samples[..frames * channels] {
            *sample *= target;
        }
        return;
    }
    for f in 0..frames {
        let gain = start + (target - start) * (f + 1) as f32 / frames as f32;
        for sample in &mut samples[f * channels..(f + 1) * channels] {
            *sample *= gain;
        }
    }
}
