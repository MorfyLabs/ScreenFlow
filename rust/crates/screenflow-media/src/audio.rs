//! Regras do áudio: perfil do Opus, apertar para falar, portão de voz, ordem dos quadros, buffer de reprodução, correção
//! do volume do PC e a fila da mistura por app. Porta de `AudioProfile.cs`, `PushToTalk.cs`, `RetryBackoff.cs`,
//! `VoiceGate.cs`, `AudioSequence.cs`, `AudioPlayout.cs`, `VolumeCompensation.cs` e da `MixQueue` de `AppAudio.cs`.

use crate::fmt;
use screenflow_protocol::control::StreamMode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

// ───────────────────────── perfil do Opus ─────────────────────────

pub const SAMPLE_RATE: i32 = 48_000;
pub const CHANNELS: i32 = 2;
pub const MIN_MUSIC_KBPS: i32 = 96;
/// Acima disso o pacote passa do MTU do Radmin.
pub const MAX_MUSIC_KBPS: i32 = 320;
pub const MIN_VOICE_KBPS: i32 = 64;
pub const MAX_VOICE_KBPS: i32 = 256;
pub const MUSIC_BITRATES: [i32; 4] = [128, 192, 256, 320];

/// Perfil do Opus. Tela e câmera: quadros de 10 ms em CBR. Festa de música: modo "audio", VBR restrito e cada quadro
/// junto com o anterior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioProfile {
    pub bitrate_kbps: i32,
    pub frame_ms: i32,
    pub music: bool,
}

impl AudioProfile {
    pub fn frame_samples(&self) -> i32 {
        SAMPLE_RATE * self.frame_ms / 1000
    }

    /// "audio" (música) ou "lowdelay" (tela e câmera).
    pub fn opus_application(&self) -> &'static str {
        if self.music { "audio" } else { "lowdelay" }
    }

    /// Envia o quadro anterior junto com o atual (só na festa de música).
    pub fn redundant(&self) -> bool {
        self.music
    }

    pub fn playback_min_ms(&self) -> i32 {
        if self.music { 40 } else { 25 }
    }

    pub fn playback_max_target_ms(&self) -> i32 {
        if self.music { 160 } else { 90 }
    }

    pub fn voice(kbps: i32) -> Self {
        AudioProfile { bitrate_kbps: kbps.clamp(MIN_VOICE_KBPS, MAX_VOICE_KBPS), frame_ms: 10, music: false }
    }

    pub fn for_music(kbps: i32) -> Self {
        AudioProfile { bitrate_kbps: kbps.clamp(MIN_MUSIC_KBPS, MAX_MUSIC_KBPS), frame_ms: 10, music: true }
    }

    pub fn for_mode(mode: StreamMode, screen_kbps: i32, music_kbps: i32) -> Self {
        if mode == StreamMode::AudioOnly { Self::for_music(music_kbps) } else { Self::voice(screen_kbps) }
    }
}

// ───────────────────────── apertar para falar ─────────────────────────

/// Quanto tempo a voz continua depois de soltar a tecla.
pub const PUSH_TO_TALK_TAIL_MS: i64 = 250;

/// Apertar para falar (1.4.0): com ele ligado, a voz só vai enquanto a tecla está apertada (e um pouquinho depois).
#[derive(Debug, Default)]
pub struct PushToTalk {
    pub enabled: bool,
    released_at: Option<i64>,
    held: bool,
}

impl PushToTalk {
    pub fn new() -> Self {
        Self::default()
    }

    /// A tecla mudou (chamado a cada leitura).
    pub fn set_held(&mut self, held: bool, now_ms: i64) {
        if self.held && !held {
            self.released_at = Some(now_ms);
        }
        self.held = held;
    }

    pub fn held(&self) -> bool {
        self.held
    }

    /// O quadro vai pela rede: com apertar para falar, só com a tecla (ou logo depois); sem ele, pelo portão.
    pub fn should_send(&self, gate_open: bool, now_ms: i64) -> bool {
        if !self.enabled {
            return gate_open;
        }
        self.held || self.released_at.is_some_and(|at| now_ms.wrapping_sub(at) <= PUSH_TO_TALK_TAIL_MS)
    }
}

// ───────────────────────── esperas entre tentativas ─────────────────────────

/// Reabrir o áudio: 1, 2, 5 e 10 s, e mais duas vezes 10 s (uns 38 s no total) antes de desistir.
pub fn audio_delays() -> Vec<Duration> {
    [1, 2, 5, 10, 10, 10].into_iter().map(Duration::from_secs).collect()
}

/// Esperas crescentes entre tentativas de reabrir algo que falhou.
#[derive(Clone, Debug)]
pub struct RetryBackoff {
    delays: Vec<Duration>,
    next: usize,
}

impl Default for RetryBackoff {
    fn default() -> Self {
        Self::new(None)
    }
}

impl RetryBackoff {
    pub fn new(delays: Option<Vec<Duration>>) -> Self {
        RetryBackoff { delays: delays.unwrap_or_else(audio_delays), next: 0 }
    }

    /// Quantas esperas já foram usadas.
    pub fn retries(&self) -> usize {
        self.next
    }

    pub fn max_retries(&self) -> usize {
        self.delays.len()
    }

    /// A próxima espera; nada quando acabaram as tentativas (desista).
    pub fn try_next(&mut self) -> Option<Duration> {
        let delay = *self.delays.get(self.next)?;
        self.next += 1;
        Some(delay)
    }

    pub fn reset(&mut self) {
        self.next = 0;
    }
}

// ───────────────────────── portão de voz ─────────────────────────

/// Quadros (de 20 ms) que o portão continua aberto depois que a voz some.
pub const HANGOVER_FRAMES: i32 = 15;

/// Portão do microfone: abre quando o volume passa do limiar, fica aberto um pouco depois e fecha no silêncio.
#[derive(Clone, Debug)]
pub struct VoiceGate {
    /// 0 capta só voz alta (−30 dBFS); 1 capta quase tudo (−60 dBFS).
    pub sensitivity: f64,
    hangover: i32,
    is_open: bool,
    level_db: f64,
}

impl Default for VoiceGate {
    fn default() -> Self {
        VoiceGate { sensitivity: 0.6, hangover: 0, is_open: false, level_db: -100.0 }
    }
}

impl VoiceGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn threshold_db(&self) -> f64 {
        -30.0 - fmt::clamp(self.sensitivity, 0.0, 1.0) * 30.0
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// Volume do último quadro em dBFS (−100 no silêncio absoluto).
    pub fn level_db(&self) -> f64 {
        self.level_db
    }

    /// Volume do último quadro de 0 a 255 (−60 dBFS ou menos = 0), para o anel de quem está falando.
    pub fn level_byte(&self) -> u8 {
        fmt::clamp((self.level_db + 60.0) / 60.0 * 255.0, 0.0, 255.0) as u8
    }

    /// Mede o quadro e diz se ele deve ser enviado.
    pub fn process(&mut self, samples: &[f32]) -> bool {
        self.level_db = rms_db(samples);
        if self.level_db >= self.threshold_db() {
            self.is_open = true;
            self.hangover = HANGOVER_FRAMES;
        } else if self.hangover > 0 {
            self.hangover -= 1;
        } else {
            self.is_open = false;
        }
        self.is_open
    }

    pub fn reset(&mut self) {
        self.is_open = false;
        self.hangover = 0;
        self.level_db = -100.0;
    }
}

pub fn rms_db(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return -100.0;
    }
    let sum: f64 = samples.iter().fold(0.0, |sum, &s| sum + s as f64 * s as f64);
    let rms = (sum / samples.len() as f64).sqrt();
    if rms <= 1e-5 { -100.0 } else { 20.0 * rms.log10() }
}

// ───────────────────────── ordem dos quadros ─────────────────────────

/// O que fazer com um quadro de áudio numerado que chegou.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioFrameAction {
    /// O primeiro de alguém, ou o seguinte (ou depois de uma perda grande): toca.
    Play,
    /// Faltou exatamente o anterior: toca a cópia dele que veio junto e depois este.
    RecoverPrevious,
    /// Repetido ou atrasado: descarta.
    Drop,
    /// A pessoa recomeçou a contar do zero: recomeça a voz dela.
    Restart,
}

/// Até quantos quadros para trás ainda é só um pacote fora de ordem.
pub const REORDER_WINDOW: u32 = 50;

pub fn classify_audio_frame(last: Option<u32>, sequence: u32, has_previous: bool) -> AudioFrameAction {
    let Some(previous) = last else { return AudioFrameAction::Play };
    let gap = sequence.wrapping_sub(previous);
    if gap == 0 {
        return AudioFrameAction::Drop;
    }
    if gap > i32::MAX as u32 {
        let behind = previous.wrapping_sub(sequence);
        return if behind <= REORDER_WINDOW { AudioFrameAction::Drop } else { AudioFrameAction::Restart };
    }
    if gap == 2 && has_previous { AudioFrameAction::RecoverPrevious } else { AudioFrameAction::Play }
}

// ───────────────────────── buffer de reprodução ─────────────────────────

pub const CALM_BEFORE_SHRINKING: Duration = Duration::from_secs(15);
pub const SHRINK_EVERY: Duration = Duration::from_secs(5);

/// Quanto áudio o player guarda antes de tocar: começa no mínimo, sobe 10 ms a cada falha e, depois de 15 s sem falha,
/// volta 5 ms por vez.
#[derive(Clone, Debug)]
pub struct PlayoutController {
    min_ms: i32,
    max_target_ms: i32,
    target_ms: i32,
    last_underrun: Option<Duration>,
    last_shrink: Option<Duration>,
    smoothed_ms: f64,
}

impl PlayoutController {
    /// Nada se `min_ms` não for positivo ou `max_target_ms` for menor que ele.
    pub fn new(min_ms: i32, max_target_ms: i32) -> Option<Self> {
        if min_ms <= 0 || max_target_ms < min_ms {
            return None;
        }
        Some(PlayoutController { min_ms, max_target_ms, target_ms: min_ms, last_underrun: None, last_shrink: None, smoothed_ms: f64::NAN })
    }

    pub fn min_ms(&self) -> i32 {
        self.min_ms
    }

    pub fn max_target_ms(&self) -> i32 {
        self.max_target_ms
    }

    pub fn target_ms(&self) -> i32 {
        self.target_ms
    }

    /// Acima disso o buffer pula de volta para o alvo.
    pub fn hard_limit_ms(&self) -> i32 {
        self.target_ms * 3 + 40
    }

    /// O som falhou: guarda um pouco mais daqui para frente.
    pub fn underrun(&mut self, now: Duration) {
        self.target_ms = self.max_target_ms.min(self.target_ms + 10);
        self.last_underrun = Some(now);
    }

    /// A velocidade de leitura: 1 no alvo, um pouco mais rápido acima dele e um pouco mais devagar abaixo.
    pub fn update(&mut self, buffered_ms: f64, now: Duration) -> f64 {
        let calm = self.last_underrun.is_none_or(|u| now.saturating_sub(u) > CALM_BEFORE_SHRINKING);
        let due = self.last_shrink.is_none_or(|s| now.saturating_sub(s) > SHRINK_EVERY);
        if self.target_ms > self.min_ms && calm && due {
            self.target_ms = self.min_ms.max(self.target_ms - 5);
            self.last_shrink = Some(now);
        }
        self.smoothed_ms = if self.smoothed_ms.is_nan() { buffered_ms } else { self.smoothed_ms * 0.98 + buffered_ms * 0.02 };
        let excess = self.smoothed_ms - self.target_ms as f64;
        if excess > 40.0 {
            1.01
        } else if excess > 8.0 {
            1.005
        } else if excess < -8.0 {
            0.995
        } else {
            1.0
        }
    }

    /// Recomeço (outro dispositivo, buffer zerado): a média recomeça junto.
    pub fn reset(&mut self) {
        self.smoothed_ms = f64::NAN;
    }
}

// ───────────────────────── correção do volume do PC ─────────────────────────

/// O máximo que a correção sobe (o Windows chega a −65 dB no volume 1).
pub const MAX_BOOST_DB: f32 = 60.0;
/// Folga sobre o teto que o volume deixa (+2 dB).
pub const CEILING_MARGIN: f32 = 1.25;
/// Tempo sem mudança de volume antes de aceitar a prova de que o som não baixou.
pub const SETTLE_MS: i64 = 1000;
/// Blocos com som acima do teto para concluir que o Windows não baixou o som.
pub const OVER_BLOCKS_TO_BYPASS: i32 = 10;
const LIMIT_THRESHOLD: f32 = 0.97;
const RELEASE_PER_FRAME: f32 = 0.99958;

struct VolumeState {
    level_db: f32,
    muted: bool,
    known: bool,
    changed_at_ms: i64,
    over_blocks: i32,
    bypassed: bool,
}

/// Desfaz o volume do PC de quem transmite no som que vai para quem assiste (1.3.0), com um limitador para os picos e
/// desligando sozinha quando o Windows não baixa o som antes da captura.
pub struct VolumeCompensation {
    enabled: AtomicBool,
    state: Mutex<VolumeState>,
    run: Mutex<(f32, f32)>,
}

impl Default for VolumeCompensation {
    fn default() -> Self {
        VolumeCompensation {
            enabled: AtomicBool::new(true),
            state: Mutex::new(VolumeState { level_db: 0.0, muted: false, known: false, changed_at_ms: i64::MIN, over_blocks: 0, bypassed: false }),
            run: Mutex::new((1.0, 0.0)),
        }
    }
}

impl VolumeCompensation {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ligada pela configuração "O volume do PC não muda o som da transmissão".
    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, value: bool) {
        self.enabled.store(value, Ordering::Relaxed);
    }

    /// Concluiu que o Windows não baixa o som antes da captura neste dispositivo.
    pub fn bypassed(&self) -> bool {
        self.state.lock().unwrap().bypassed
    }

    /// O ganho aplicado agora (1 = nada).
    pub fn current_gain(&self) -> f32 {
        self.run.lock().unwrap().0
    }

    /// O volume geral do PC em dB (0 = máximo) e se está no mudo.
    pub fn set_volume(&self, level_db: f32, muted: bool, now_ms: i64) {
        let mut state = self.state.lock().unwrap();
        if state.known && (level_db - state.level_db).abs() < 0.01 && muted == state.muted {
            return;
        }
        state.level_db = if level_db.is_finite() { level_db.min(0.0) } else { 0.0 };
        state.muted = muted;
        state.known = true;
        state.changed_at_ms = now_ms;
        state.over_blocks = 0;
    }

    /// Quanto o volume baixa o som (1 = nada), pelo nível em dB.
    pub fn attenuation(level_db: f32) -> f32 {
        10f32.powf(fmt::max_f32(level_db, -MAX_BOOST_DB) / 20.0)
    }

    /// Corrige amostras float intercaladas no lugar.
    pub fn process(&self, samples: &mut [f32], channels: usize, now_ms: i64) {
        if channels == 0 || samples.len() < channels {
            return;
        }
        let enabled = self.enabled();
        let target = {
            let mut state = self.state.lock().unwrap();
            let attenuation = if state.known { Self::attenuation(state.level_db) } else { 1.0 };
            if enabled && state.known && !state.muted && !state.bypassed && attenuation < 0.97 {
                let ceiling = attenuation * CEILING_MARGIN;
                let mut overs = 0;
                for sample in samples.iter() {
                    if sample.abs() > ceiling {
                        overs += 1;
                        if overs >= 16 {
                            break;
                        }
                    }
                }
                if overs >= 16 && now_ms.wrapping_sub(state.changed_at_ms) >= SETTLE_MS {
                    state.over_blocks += 1;
                    if state.over_blocks >= OVER_BLOCKS_TO_BYPASS {
                        state.bypassed = true;
                    }
                } else if overs == 0 {
                    state.over_blocks = (state.over_blocks - 1).max(0);
                }
            }
            if enabled && state.known && !state.muted && !state.bypassed { 1.0 / attenuation } else { 1.0 }
        };

        let mut run = self.run.lock().unwrap();
        let frames = samples.len() / channels;
        let start = run.0;
        if start == 1.0 && target == 1.0 {
            run.1 = 0.0;
            return;
        }
        let step = (target - start) / frames as f32;
        let mut envelope = run.1;
        for frame in 0..frames {
            let gain = start + step * (frame + 1) as f32;
            let offset = frame * channels;
            let mut peak = 0f32;
            for c in 0..channels {
                peak = fmt::max_f32(peak, (samples[offset + c] * gain).abs());
            }
            envelope = fmt::max_f32(peak, envelope * RELEASE_PER_FRAME);
            let limit = if envelope > LIMIT_THRESHOLD { LIMIT_THRESHOLD / envelope } else { 1.0 };
            let total = gain * limit;
            if total == 1.0 {
                continue;
            }
            for c in 0..channels {
                samples[offset + c] *= total;
            }
        }
        *run = (target, envelope);
    }
}

// ───────────────────────── fila da mistura ─────────────────────────

/// Fila de um app na mistura do som do PC (áudio intercalado): só começa a entregar com `prebuffer_frames` guardados; se
/// esvaziar, volta a esperar; se acumular demais, joga fora o mais antigo.
pub struct MixQueue {
    channels: usize,
    prebuffer: usize,
    max: usize,
    samples: Vec<f32>,
    start: usize,
    count: usize,
    playing: bool,
    dropped_frames: u64,
}

impl MixQueue {
    /// Nada com menos de um canal ou um máximo menor que o prebuffer (e que 1).
    pub fn new(channels: usize, prebuffer_frames: usize, max_frames: usize) -> Option<Self> {
        if channels < 1 || max_frames < prebuffer_frames.max(1) {
            return None;
        }
        Some(MixQueue {
            channels,
            prebuffer: prebuffer_frames,
            max: max_frames,
            samples: vec![0.0; max_frames * channels],
            start: 0,
            count: 0,
            playing: false,
            dropped_frames: 0,
        })
    }

    pub fn buffered_frames(&self) -> usize {
        self.count / self.channels
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Quadros descartados por excesso (para o log).
    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames
    }

    pub fn push(&mut self, samples: &[f32]) {
        let mut frames = samples.len() / self.channels;
        if frames == 0 {
            return;
        }
        let mut samples = samples;
        if frames > self.max {
            self.dropped_frames += (frames - self.max) as u64;
            samples = &samples[(frames - self.max) * self.channels..];
            frames = self.max;
        }
        if self.buffered_frames() + frames > self.max {
            let keep = self.prebuffer.saturating_sub(frames).min(self.buffered_frames());
            let drop = self.buffered_frames() - keep;
            self.skip(drop);
            self.dropped_frames += drop as u64;
        }
        let length = frames * self.channels;
        let capacity = self.samples.len();
        let end = (self.start + self.count) % capacity;
        let first = length.min(capacity - end);
        self.samples[end..end + first].copy_from_slice(&samples[..first]);
        self.samples[..length - first].copy_from_slice(&samples[first..length]);
        self.count += length;
    }

    /// Soma até `frames` quadros em `output`. Devolve quantos vieram da fila.
    pub fn mix_into(&mut self, output: &mut [f32], frames: usize) -> usize {
        if !self.playing {
            if self.buffered_frames() < self.prebuffer.max(1) {
                return 0;
            }
            self.playing = true;
        }
        let take = frames.min(self.buffered_frames());
        let length = take * self.channels;
        let first = length.min(self.samples.len() - self.start);
        add(output, &self.samples[self.start..self.start + first]);
        add(&mut output[first..], &self.samples[..length - first]);
        self.skip(take);
        if take < frames {
            self.playing = false;
        }
        take
    }

    fn skip(&mut self, frames: usize) {
        let length = frames * self.channels;
        self.start = (self.start + length) % self.samples.len();
        self.count -= length;
        if self.count == 0 {
            self.start = 0;
        }
    }
}

fn add(destination: &mut [f32], source: &[f32]) {
    for (d, s) in destination.iter_mut().zip(source) {
        *d += s;
    }
}
