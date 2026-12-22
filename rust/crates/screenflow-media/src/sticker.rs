//! (1.5.0) Uma figurinha: estática, animada ou com som. Um arquivo só ("SFS1") com tudo o que quem recebe precisa:
//!
//! ```text
//! [SFS1][versão][marcas][largura (2)][altura (2)][repetições][0][atraso do som em ms (2)][quadros (2)][duração em ms (4)][som (4)]
//! quadros × [tempo em ms (2)][x (2)][y (2)][largura (2)][altura (2)][formato][cor (4)][transparência (4)]
//! os bytes de cada quadro (a cor e a transparência) e, no fim, o som (o contêiner da mensagem de voz, em Opus).
//! ```
//!
//! Tudo é conferido antes de abrir (o tamanho que o PNG e o JPEG dizem ter também), então um arquivo malfeito ou grande
//! demais nunca chega no decodificador. Porta de `Media/Sticker.cs`.

use crate::voice_note::{self, VoiceNote};

pub const MAX_SIDE: i32 = 512;
pub const MIN_SIDE: i32 = 8;
pub const MAX_FRAMES: usize = 300;
pub const MIN_DELAY_MS: i32 = 20;
pub const MAX_DELAY_MS: i32 = 10_000;
/// A animação mais longa que um arquivo pode ter (quem cria fica no limite das Configurações, até 10 s).
pub const MAX_ANIMATION_MS: i32 = 20_000;
/// O som mais longo (quem cria fica no limite das Configurações).
pub const MAX_AUDIO_MS: i32 = 30_000;
pub const MAX_AUDIO_DELAY_MS: i32 = 5_000;
/// O maior arquivo: cabe como anexo da sala, mesmo cifrado para o chat privado.
pub const MAX_BYTES: usize = screenflow_room::blob::MAX_IMAGE_BYTES as usize - 64;
pub const MAX_LOOPS: i32 = 255;

const MARK_ANIMATED: u8 = 1;
const MARK_AUDIO: u8 = 2;
const MARK_ALPHA: u8 = 4;
const VERSION: u8 = 1;
const HEADER_BYTES: usize = 24;
const FRAME_ENTRY_BYTES: usize = 2 + 2 + 2 + 2 + 2 + 1 + 4 + 4;
const MAGIC: &[u8; 4] = b"SFS1";
const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

/// Como um quadro da figurinha está guardado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StickerFrameFormat {
    /// PNG (cor e transparência juntas, sem perda).
    Png = 1,
    /// JPEG (sem transparência).
    Jpeg = 2,
    /// JPEG para a cor e um PNG em tons de cinza para a transparência.
    JpegAlpha = 3,
}

impl StickerFrameFormat {
    pub fn from_byte(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Png),
            2 => Some(Self::Jpeg),
            3 => Some(Self::JpegAlpha),
            _ => None,
        }
    }
}

/// Um quadro: fica `delay_ms` na tela e troca só o retângulo (x, y, largura, altura) do quadro anterior (o primeiro
/// cobre a figurinha inteira).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StickerFrame {
    pub delay_ms: i32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub format: StickerFrameFormat,
    pub color: Vec<u8>,
    pub alpha: Vec<u8>,
}

/// Por que uma figurinha não pôde ser montada.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// Tamanho da figurinha fora do limite.
    Size,
    /// Nenhum quadro, ou quadros demais.
    FrameCount,
    Loops,
    AudioDelay,
    /// O quadro (a partir de 0) está fora das regras.
    Frame(usize),
    /// A animação passou do tempo máximo.
    Duration,
    /// O som é inválido ou longo demais.
    Audio,
    /// A figurinha passou do tamanho máximo.
    TooLarge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sticker {
    pub width: i32,
    pub height: i32,
    /// Quantas vezes a animação toca (0: sem parar).
    pub loops: i32,
    /// Quanto o som espera depois que a animação começa.
    pub audio_delay_ms: i32,
    pub frames: Vec<StickerFrame>,
    /// O som (nada sem som). Só existe se o contêiner do som abriu inteiro.
    pub audio: Option<VoiceNote>,
    pub audio_bytes: Vec<u8>,
}

fn u16_be(data: &[u8]) -> i32 {
    u16::from_be_bytes([data[0], data[1]]) as i32
}

fn i32_be(data: &[u8]) -> i32 {
    i32::from_be_bytes([data[0], data[1], data[2], data[3]])
}

impl Sticker {
    pub fn is_animated(&self) -> bool {
        self.frames.len() > 1
    }

    /// A duração de uma volta da animação (0 numa estática).
    pub fn duration_ms(&self) -> i32 {
        if self.frames.len() > 1 { self.frames.iter().map(|f| f.delay_ms).sum() } else { 0 }
    }

    pub fn has_audio(&self) -> bool {
        self.audio.is_some()
    }

    pub fn audio_ms(&self) -> i32 {
        self.audio.as_ref().map_or(0, |a| a.duration_ms)
    }

    pub fn has_alpha(&self) -> bool {
        self.frames.iter().any(|f| f.format != StickerFrameFormat::Jpeg)
    }

    /// Monta o arquivo. Erro se algo estiver fora dos limites (o mesmo que [`Sticker::try_read`] confere).
    pub fn write(width: i32, height: i32, frames: &[StickerFrame], loops: i32, audio: &[u8], audio_delay_ms: i32) -> Result<Vec<u8>, WriteError> {
        if !(MIN_SIDE..=MAX_SIDE).contains(&width) || !(MIN_SIDE..=MAX_SIDE).contains(&height) {
            return Err(WriteError::Size);
        }
        if frames.is_empty() || frames.len() > MAX_FRAMES {
            return Err(WriteError::FrameCount);
        }
        if !(0..=MAX_LOOPS).contains(&loops) {
            return Err(WriteError::Loops);
        }
        if !(0..=MAX_AUDIO_DELAY_MS).contains(&audio_delay_ms) {
            return Err(WriteError::AudioDelay);
        }
        let animated = frames.len() > 1;
        let has_alpha = frames.iter().any(|f| f.format != StickerFrameFormat::Jpeg);
        let marks = if animated { MARK_ANIMATED } else { 0 } | if audio.is_empty() { 0 } else { MARK_AUDIO } | if has_alpha { MARK_ALPHA } else { 0 };
        let mut total = HEADER_BYTES as u64 + frames.len() as u64 * FRAME_ENTRY_BYTES as u64 + audio.len() as u64;
        let mut duration = 0i32;
        for (i, frame) in frames.iter().enumerate() {
            if !is_valid_frame(frame, i, width, height, animated) {
                return Err(WriteError::Frame(i));
            }
            total += (frame.color.len() + frame.alpha.len()) as u64;
            duration = duration.wrapping_add(frame.delay_ms);
        }
        if duration > MAX_ANIMATION_MS {
            return Err(WriteError::Duration);
        }
        if !audio.is_empty() && !VoiceNote::try_decode(audio).is_some_and(|note| note.duration_ms <= MAX_AUDIO_MS) {
            return Err(WriteError::Audio);
        }
        if total > MAX_BYTES as u64 {
            return Err(WriteError::TooLarge);
        }

        let mut data = Vec::with_capacity(total as usize);
        data.extend_from_slice(MAGIC);
        data.push(VERSION);
        data.push(marks);
        data.extend_from_slice(&(width as u16).to_be_bytes());
        data.extend_from_slice(&(height as u16).to_be_bytes());
        data.push(loops as u8);
        data.push(0);
        data.extend_from_slice(&(audio_delay_ms as u16).to_be_bytes());
        data.extend_from_slice(&(frames.len() as u16).to_be_bytes());
        data.extend_from_slice(&(if animated { duration } else { 0 }).to_be_bytes());
        data.extend_from_slice(&(audio.len() as i32).to_be_bytes());
        for frame in frames {
            data.extend_from_slice(&(frame.delay_ms as u16).to_be_bytes());
            data.extend_from_slice(&(frame.x as u16).to_be_bytes());
            data.extend_from_slice(&(frame.y as u16).to_be_bytes());
            data.extend_from_slice(&(frame.width as u16).to_be_bytes());
            data.extend_from_slice(&(frame.height as u16).to_be_bytes());
            data.push(frame.format as u8);
            data.extend_from_slice(&(frame.color.len() as i32).to_be_bytes());
            data.extend_from_slice(&(frame.alpha.len() as i32).to_be_bytes());
        }
        for frame in frames {
            data.extend_from_slice(&frame.color);
            data.extend_from_slice(&frame.alpha);
        }
        data.extend_from_slice(audio);
        Ok(data)
    }

    /// Lê e confere o arquivo (o que veio de outro PC passa por aqui). Nada se qualquer coisa estiver fora do lugar.
    pub fn try_read(data: &[u8]) -> Option<Sticker> {
        if data.len() < HEADER_BYTES || data.len() > MAX_BYTES || &data[..4] != MAGIC || data[4] != VERSION {
            return None;
        }
        let marks = data[5];
        if marks & !(MARK_ANIMATED | MARK_AUDIO | MARK_ALPHA) != 0 || data[11] != 0 {
            return None;
        }
        let width = u16_be(&data[6..]);
        let height = u16_be(&data[8..]);
        let loops = data[10] as i32;
        let audio_delay = u16_be(&data[12..]);
        let count = u16_be(&data[14..]) as usize;
        let duration = i32_be(&data[16..]);
        let audio_length = i32_be(&data[20..]);
        let animated = marks & MARK_ANIMATED != 0;
        if !(MIN_SIDE..=MAX_SIDE).contains(&width)
            || !(MIN_SIDE..=MAX_SIDE).contains(&height)
            || count == 0
            || count > MAX_FRAMES
            || animated != (count > 1)
            || audio_delay > MAX_AUDIO_DELAY_MS
            || audio_length < 0
            || (marks & MARK_AUDIO != 0) != (audio_length > 0)
            || (!animated && duration != 0)
            || (animated && !(MIN_DELAY_MS..=MAX_ANIMATION_MS).contains(&duration))
        {
            return None;
        }
        if HEADER_BYTES + count * FRAME_ENTRY_BYTES > data.len() {
            return None;
        }

        let mut frames = Vec::with_capacity(count);
        let mut offset = (HEADER_BYTES + count * FRAME_ENTRY_BYTES) as i64;
        let mut sum = 0i32;
        let mut alpha = false;
        for i in 0..count {
            let entry = &data[HEADER_BYTES + i * FRAME_ENTRY_BYTES..][..FRAME_ENTRY_BYTES];
            let color_length = i32_be(&entry[11..]);
            let alpha_length = i32_be(&entry[15..]);
            if color_length <= 0 || alpha_length < 0 || offset + color_length as i64 + alpha_length as i64 > data.len() as i64 - audio_length as i64 {
                return None;
            }
            let format = StickerFrameFormat::from_byte(entry[10])?;
            let color_at = offset as usize;
            let alpha_at = color_at + color_length as usize;
            let frame = StickerFrame {
                delay_ms: u16_be(entry),
                x: u16_be(&entry[2..]),
                y: u16_be(&entry[4..]),
                width: u16_be(&entry[6..]),
                height: u16_be(&entry[8..]),
                format,
                color: data[color_at..alpha_at].to_vec(),
                alpha: data[alpha_at..alpha_at + alpha_length as usize].to_vec(),
            };
            if !is_valid_frame(&frame, i, width, height, animated) {
                return None;
            }
            offset += color_length as i64 + alpha_length as i64;
            sum += frame.delay_ms;
            alpha |= frame.format != StickerFrameFormat::Jpeg;
            frames.push(frame);
        }
        if offset + audio_length as i64 != data.len() as i64 || (animated && sum != duration) || alpha != (marks & MARK_ALPHA != 0) {
            return None;
        }
        let mut audio = None;
        let mut audio_bytes = Vec::new();
        if audio_length > 0 {
            audio_bytes = data[offset as usize..].to_vec();
            let note = VoiceNote::try_decode(&audio_bytes)?;
            if note.duration_ms > MAX_AUDIO_MS {
                return None;
            }
            audio = Some(note);
        }
        Some(Sticker { width, height, loops, audio_delay_ms: audio_delay, frames, audio, audio_bytes })
    }
}

fn is_valid_frame(frame: &StickerFrame, index: usize, width: i32, height: i32, animated: bool) -> bool {
    let delay_ok = if animated { (MIN_DELAY_MS..=MAX_DELAY_MS).contains(&frame.delay_ms) } else { frame.delay_ms == 0 };
    if !delay_ok {
        return false;
    }
    if frame.width < 1
        || frame.height < 1
        || frame.x < 0
        || frame.y < 0
        || frame.x.wrapping_add(frame.width) > width
        || frame.y.wrapping_add(frame.height) > height
    {
        return false;
    }
    // O primeiro quadro cobre tudo: a animação sempre começa de uma imagem inteira.
    if index == 0 && (frame.x != 0 || frame.y != 0 || frame.width != width || frame.height != height) {
        return false;
    }
    let size = Some((frame.width, frame.height));
    match frame.format {
        StickerFrameFormat::Png => frame.alpha.is_empty() && png_size(&frame.color) == size,
        StickerFrameFormat::Jpeg => frame.alpha.is_empty() && jpeg_size(&frame.color) == size,
        StickerFrameFormat::JpegAlpha => jpeg_size(&frame.color) == size && png_size(&frame.alpha) == size,
    }
}

/// A largura e a altura que um PNG diz ter (do cabeçalho IHDR), sem abrir a imagem. Nada se não for PNG.
pub fn png_size(png: &[u8]) -> Option<(i32, i32)> {
    if png.len() < 33 || png[..8] != PNG_SIGNATURE {
        return None;
    }
    if i32_be(&png[8..]) != 13 || &png[12..16] != b"IHDR" {
        return None;
    }
    let width = i32_be(&png[16..]);
    let height = i32_be(&png[20..]);
    (width > 0 && height > 0).then_some((width, height))
}

/// A largura e a altura que um JPEG diz ter (do marcador SOF), sem abrir a imagem. Nada se não for JPEG.
pub fn jpeg_size(jpeg: &[u8]) -> Option<(i32, i32)> {
    if jpeg.len() < 4 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return None;
    }
    let mut offset = 2;
    while offset + 4 <= jpeg.len() {
        if jpeg[offset] != 0xFF {
            return None;
        }
        let marker = jpeg[offset + 1];
        if marker == 0xFF {
            offset += 1;
            continue;
        }
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            offset += 2;
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            return None; // fim ou começo dos dados sem ter dito o tamanho
        }
        let length = u16_be(&jpeg[offset + 2..]) as usize;
        if length < 2 || offset + 2 + length > jpeg.len() {
            return None;
        }
        // SOF0..SOF15, menos DHT (C4), JPG (C8) e DAC (CC).
        if (0xC0..=0xCF).contains(&marker) && marker != 0xC4 && marker != 0xC8 && marker != 0xCC {
            if length < 7 {
                return None;
            }
            let height = u16_be(&jpeg[offset + 5..]);
            let width = u16_be(&jpeg[offset + 7..]);
            return (width > 0 && height > 0).then_some((width, height));
        }
        offset += 2 + length;
    }
    None
}

/// Qual quadro mostrar `elapsed_ms` depois de começar (respeitando as repetições).
pub fn frame_at(delays_ms: &[i32], loops: i32, elapsed_ms: i64) -> usize {
    if delays_ms.len() <= 1 || elapsed_ms <= 0 {
        return 0;
    }
    let total: i64 = delays_ms.iter().map(|d| (*d).max(1) as i64).sum();
    if loops > 0 && elapsed_ms >= total * loops as i64 {
        return delays_ms.len() - 1;
    }
    let mut position = elapsed_ms % total;
    for (i, delay) in delays_ms.iter().enumerate() {
        position -= (*delay).max(1) as i64;
        if position < 0 {
            return i;
        }
    }
    delays_ms.len() - 1
}

/// "Animada · com som (0:04)" para a dica de uma figurinha.
pub fn describe(animated: bool, audio_ms: i32) -> String {
    match (animated, audio_ms > 0) {
        (true, true) => format!("Animada · com som ({})", voice_note::clock(audio_ms)),
        (true, false) => "Animada".into(),
        (false, true) => format!("Com som ({})", voice_note::clock(audio_ms)),
        _ => "Estática".into(),
    }
}
