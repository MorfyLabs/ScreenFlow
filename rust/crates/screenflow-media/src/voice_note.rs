//! (1.5.0) A mensagem de voz gravada: quadros Opus de 20 ms (48 kHz, mono, ~24 kbps) no contêiner "SFV1", com a forma da
//! onda junto. Porta de `Media/VoiceNote.cs` (`VoiceNote` e `VoiceNoteBuilder`).
//!
//! Formato: [SFV1][versão][ms por quadro][reservado (2)][duração em ms (4)][quadros (4)][barras (1)][barras...] e depois
//! cada quadro como [tamanho (2)][Opus], tudo em big-endian.

use crate::fmt;

pub const SAMPLE_RATE: i32 = 48_000;
pub const FRAME_MS: i32 = 20;
pub const FRAME_SAMPLES: i32 = SAMPLE_RATE * FRAME_MS / 1000;
pub const BITRATE_KBPS: i32 = 24;
pub const MAX_DURATION_MS: i32 = 5 * 60 * 1000;
pub const MAX_FRAMES: usize = (MAX_DURATION_MS / FRAME_MS) as usize;
/// O maior pacote Opus que existe (RFC 6716).
pub const MAX_PACKET_BYTES: usize = 1275;
pub const WAVEFORM_BARS: usize = 48;
/// A mais curta que vale mandar.
pub const MIN_DURATION_MS: i32 = 500;
/// O maior arquivo possível.
pub const MAX_BYTES: usize = 2 * 1024 * 1024 - 64;
/// As velocidades do botão do player, em ordem.
pub const SPEEDS: [f64; 3] = [1.0, 1.5, 2.0];

const VERSION: u8 = 1;
const HEADER_BYTES: usize = 4 + 1 + 1 + 2 + 4 + 4 + 1;
const MAGIC: &[u8; 4] = b"SFV1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceNote {
    pub duration_ms: i32,
    /// A forma da onda: até [`WAVEFORM_BARS`] alturas de 0 a 255.
    pub waveform: Vec<u8>,
    /// Os quadros Opus, em ordem (cada um é 20 ms).
    pub packets: Vec<Vec<u8>>,
}

/// Por que uma mensagem de voz não pôde ser montada.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeError {
    /// Nenhum quadro, ou mais que 5 minutos.
    FrameCount,
    /// Forma da onda com barras demais.
    Waveform,
    /// A mensagem de voz passou do tamanho máximo.
    TooLarge,
    /// Quadro Opus inválido (vazio ou maior que o maior pacote).
    Packet,
}

impl VoiceNote {
    pub fn encode(packets: &[Vec<u8>], waveform: &[u8]) -> Result<Vec<u8>, EncodeError> {
        if packets.is_empty() || packets.len() > MAX_FRAMES {
            return Err(EncodeError::FrameCount);
        }
        if waveform.len() > WAVEFORM_BARS {
            return Err(EncodeError::Waveform);
        }
        let total = HEADER_BYTES + waveform.len() + packets.iter().map(|p| 2 + p.len()).sum::<usize>();
        if total > MAX_BYTES {
            return Err(EncodeError::TooLarge);
        }
        let mut data = vec![0u8; total];
        data[..4].copy_from_slice(MAGIC);
        data[4] = VERSION;
        data[5] = FRAME_MS as u8;
        data[8..12].copy_from_slice(&(packets.len() as i32 * FRAME_MS).to_be_bytes());
        data[12..16].copy_from_slice(&(packets.len() as i32).to_be_bytes());
        data[16] = waveform.len() as u8;
        data[HEADER_BYTES..HEADER_BYTES + waveform.len()].copy_from_slice(waveform);
        let mut offset = HEADER_BYTES + waveform.len();
        for packet in packets {
            if packet.is_empty() || packet.len() > MAX_PACKET_BYTES {
                return Err(EncodeError::Packet);
            }
            data[offset..offset + 2].copy_from_slice(&(packet.len() as u16).to_be_bytes());
            data[offset + 2..offset + 2 + packet.len()].copy_from_slice(packet);
            offset += 2 + packet.len();
        }
        Ok(data)
    }

    /// Lê o contêiner (o que veio de outro PC passa por aqui). Nada se qualquer coisa estiver fora do lugar.
    pub fn try_decode(data: &[u8]) -> Option<VoiceNote> {
        if data.len() < HEADER_BYTES || data.len() > MAX_BYTES || &data[..4] != MAGIC || data[4] != VERSION || data[5] != FRAME_MS as u8 {
            return None;
        }
        let duration = i32::from_be_bytes(data[8..12].try_into().unwrap());
        let count = i32::from_be_bytes(data[12..16].try_into().unwrap());
        let bars = data[16] as usize;
        if count <= 0 || count as usize > MAX_FRAMES || duration != count * FRAME_MS || bars > WAVEFORM_BARS || HEADER_BYTES + bars > data.len() {
            return None;
        }
        let waveform = data[HEADER_BYTES..HEADER_BYTES + bars].to_vec();
        let mut packets = Vec::with_capacity(count as usize);
        let mut offset = HEADER_BYTES + bars;
        for _ in 0..count {
            if offset + 2 > data.len() {
                return None;
            }
            let length = u16::from_be_bytes([data[offset], data[offset + 1]]) as usize;
            offset += 2;
            if length == 0 || length > MAX_PACKET_BYTES || offset + length > data.len() {
                return None;
            }
            packets.push(data[offset..offset + length].to_vec());
            offset += length;
        }
        (offset == data.len()).then_some(VoiceNote { duration_ms: duration, waveform, packets })
    }
}

/// "0:07", "1:32" (o meio segundo arredonda para cima).
pub fn clock(milliseconds: i32) -> String {
    let seconds = ((milliseconds as f64 / 1000.0).round() as i32).max(0);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// O mesmo, de um tempo (o que passa de 2^31 ms fica no máximo).
pub fn clock_of(time: std::time::Duration) -> String {
    let milliseconds = (time.as_nanos() / 100) as f64 / 10_000.0;
    clock(milliseconds.min(i32::MAX as f64) as i32)
}

/// A velocidade mais perto da pedida, entre as do botão (1 se vier lixo).
pub fn clean_speed(speed: f64) -> f64 {
    if !speed.is_finite() {
        return 1.0;
    }
    let mut best = SPEEDS[0];
    for s in SPEEDS {
        if (s - speed).abs() < (best - speed).abs() {
            best = s;
        }
    }
    best
}

/// A próxima velocidade do botão (depois do 2× volta para 1×).
pub fn next_speed(speed: f64) -> f64 {
    let clean = clean_speed(speed);
    let index = SPEEDS.iter().rposition(|s| (s - clean).abs() < 0.001).map_or(0, |i| i + 1);
    SPEEDS[index % SPEEDS.len()]
}

/// "1×", "1,5×", "2×".
pub fn speed_text(speed: f64) -> String {
    format!("{}×", fmt::one_decimal(clean_speed(speed)))
}

const FLOOR_DB: f64 = -52.0;

/// Junta a gravação de uma mensagem de voz: cada quadro de 20 ms (o Opus e o volume dele) e, no fim, o contêiner.
#[derive(Default)]
pub struct VoiceNoteBuilder {
    packets: Vec<Vec<u8>>,
    levels: Vec<f32>,
    bytes: usize,
    last_level: f32,
}

impl VoiceNoteBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn frames(&self) -> usize {
        self.packets.len()
    }

    pub fn duration_ms(&self) -> i32 {
        self.packets.len() as i32 * FRAME_MS
    }

    /// Chegou nos 5 minutos (ou no tamanho máximo).
    pub fn is_full(&self) -> bool {
        self.packets.len() >= MAX_FRAMES || self.bytes + 2 + MAX_PACKET_BYTES > MAX_BYTES - 64 - WAVEFORM_BARS
    }

    /// O volume do último quadro, de 0 a 1.
    pub fn last_level(&self) -> f32 {
        self.last_level
    }

    /// Guarda um quadro: o Opus dele e as amostras (para o volume). Falso quando chegou no limite.
    pub fn add(&mut self, packet: Vec<u8>, samples: &[f32]) -> bool {
        if self.is_full() || packet.is_empty() || packet.len() > MAX_PACKET_BYTES {
            return false;
        }
        self.bytes += 2 + packet.len();
        self.packets.push(packet);
        let level = level(samples);
        self.levels.push(level);
        self.last_level = level;
        true
    }

    /// Os volumes das últimas gravações (de 0 a 1), para desenhar a onda ao vivo.
    pub fn recent_levels(&self, count: usize) -> Vec<f32> {
        self.levels[self.levels.len().saturating_sub(count)..].to_vec()
    }

    /// A forma da onda com `bars` barras (o pico de cada pedaço, de 0 a 255).
    pub fn waveform(&self, bars: usize) -> Vec<u8> {
        bars_of(&self.levels, bars)
    }

    pub fn build(&self) -> Result<Vec<u8>, EncodeError> {
        VoiceNote::encode(&self.packets, &self.waveform(WAVEFORM_BARS))
    }

    pub fn clear(&mut self) {
        self.packets.clear();
        self.levels.clear();
        self.bytes = 0;
        self.last_level = 0.0;
    }
}

/// As barras da onda ao vivo (de 0 a 255), da mais antiga para a mais nova: cada uma é o pico de `frames_per_bar`
/// quadros contados desde o começo da gravação; a última, ainda enchendo, também aparece.
pub fn live_bars(recent: &[f32], total_frames: i32, frames_per_bar: i32, bars: i32) -> Vec<u8> {
    if recent.is_empty() || total_frames <= 0 || frames_per_bar <= 0 || bars <= 0 {
        return Vec::new();
    }
    let first = total_frames - recent.len() as i32;
    let last_bar = (total_frames - 1) / frames_per_bar;
    let first_bar = (last_bar - bars + 1).max((first as f64 / frames_per_bar as f64).ceil() as i32);
    if first_bar > last_bar {
        return Vec::new();
    }
    (first_bar..=last_bar)
        .map(|bar| {
            let from = bar * frames_per_bar;
            let to = total_frames.min(from + frames_per_bar);
            let mut max = 0f32;
            for f in from.max(first)..to {
                max = fmt::max_f32(max, recent[(f - first) as usize]);
            }
            fmt::round((max.clamp(0.0, 1.0) * 255.0) as f64) as u8
        })
        .collect()
}

/// De 0 (silêncio, abaixo de −52 dBFS) a 1 (0 dBFS), pelo RMS do quadro.
pub fn level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum = samples.iter().fold(0f64, |sum, s| sum + (s * s) as f64);
    let rms = (sum / samples.len() as f64).sqrt();
    let db = if rms <= 1e-9 { -120.0 } else { 20.0 * rms.log10() };
    fmt::clamp((db - FLOOR_DB) / -FLOOR_DB, 0.0, 1.0) as f32
}

pub fn bars_of(levels: &[f32], bars: usize) -> Vec<u8> {
    if levels.is_empty() || bars == 0 {
        return Vec::new();
    }
    let bars = bars.min(levels.len());
    let mut peaks = vec![0f32; bars];
    let mut peak = 0f32;
    for (b, slot) in peaks.iter_mut().enumerate() {
        let from = b * levels.len() / bars;
        let to = (from + 1).max((b + 1) * levels.len() / bars);
        let mut max = 0f32;
        for level in &levels[from..to] {
            max = fmt::max_f32(max, level.clamp(0.0, 1.0));
        }
        *slot = max;
        peak = fmt::max_f32(peak, max);
    }
    let scale = if peak > 0.05 && peak < 0.9 { 0.9 / peak as f64 } else { 1.0 };
    peaks.iter().map(|p| fmt::min(255.0, fmt::round(*p as f64 * scale * 255.0)) as u8).collect()
}
