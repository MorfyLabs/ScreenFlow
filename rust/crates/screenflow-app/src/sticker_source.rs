//! O criador de figurinhas por baixo da tela (`StickerImaging`, `StickerEditor` e `StickerBuilder`): abre a imagem, o GIF,
//! o WebP ou o vídeo, recorta, tira o fundo, junta o som e monta o arquivo dentro do limite. Tudo fora da thread da tela.

use crate::pictures;
use image::codecs::gif::GifDecoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::codecs::webp::WebPDecoder;
use image::metadata::LoopCount;
use image::{AnimationDecoder, ExtendedColorType, ImageDecoder, ImageEncoder, RgbaImage};
use screenflow_ffmpeg::audio::OpusEncoder;
use screenflow_media::sticker::{MAX_AUDIO_DELAY_MS, MAX_AUDIO_MS, MAX_BYTES, MAX_DELAY_MS, MAX_SIDE, MIN_DELAY_MS, MIN_SIDE, Sticker, StickerFrame, StickerFrameFormat, WriteError};
use screenflow_media::sticker_pixels::{self as pixels, BgraFrame};
use screenflow_media::layout::PixelRect;
use screenflow_media::voice_note::{self, VoiceNoteBuilder};
use screenflow_media::webp;
use screenflow_room::log;
use std::io::Cursor;
use std::path::{Path, PathBuf};

/// As extensões que o criador abre.
pub const PATTERNS: &str = "*.png;*.jpg;*.jpeg;*.jfif;*.bmp;*.gif;*.webp;*.tif;*.tiff;*.mp4;*.m4v;*.mov;*.wmv;*.avi;*.mkv;*.webm";
pub const SOUND_PATTERNS: &str = "*.mp3;*.m4a;*.aac;*.wav;*.wma;*.flac;*.ogg;*.opus;*.mp4;*.m4v;*.mov;*.wmv;*.avi;*.mkv;*.webm";
/// O maior lado com que a origem fica aberta (a figurinha tem no máximo 512).
const SOURCE_SIDE: i32 = 1024;
const ANIMATION_SIDE: i32 = 640;
const MAX_SOURCE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_CANVAS_PIXELS: u64 = 2048 * 2048;
const VIDEOS: [&str; 8] = ["mp4", "m4v", "mov", "wmv", "avi", "mkv", "webm", "3gp"];
/// O menor lado que se escolhe para uma origem pequena.
const MIN_OUTPUT_SIDE: i32 = 96;
const SOUND_KBPS: i32 = 40;
const QUALITIES: [i32; 7] = [88, 80, 72, 64, 56, 48, 40];
const SMALLEST: i32 = 96;
const MAX_ATTEMPTS: usize = 12;

/// Se o trabalho pode parar (as escolhas mudaram).
pub type Stop<'a> = &'a dyn Fn() -> bool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoInfo {
    pub duration_ms: i32,
    pub width: i32,
    pub height: i32,
    pub has_audio: bool,
}

/// O trecho de um vídeo que se quer, e o maior lado dos quadros.
#[derive(Clone, Copy, Debug)]
pub struct Cut {
    pub start_ms: i32,
    pub duration_ms: i32,
    pub fps: f64,
    pub max_side: i32,
}

/// Lê um trecho do som (o começo e o tamanho em ms).
type ReadSound = fn(&Path, i32, i32, Stop) -> Result<Vec<f32>, String>;

/// Quem abre vídeo e som (o Media Foundation, no Windows). Roda em qualquer thread.
#[derive(Clone, Copy)]
pub struct MediaReader {
    pub probe: fn(&Path) -> Result<VideoInfo, String>,
    pub frames: fn(&Path, Cut, Stop) -> Result<Vec<BgraFrame>, String>,
    pub sound_ms: fn(&Path) -> Result<i32, String>,
    /// O trecho do som em 48 kHz, num canal só.
    pub sound: ReadSound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Image,
    Gif,
    WebP,
    Video,
}

/// Um arquivo aberto no criador.
#[derive(Clone, Debug)]
pub struct Source {
    pub path: PathBuf,
    pub kind: Kind,
    pub width: i32,
    pub height: i32,
    pub duration_ms: i32,
    pub has_audio: bool,
    pub animated: bool,
    pub loops: i32,
}

/// O recorte, de 0 a 1 do tamanho da imagem.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Crop {
    pub const ALL: Crop = Crop { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };

    /// Dentro da imagem, com pelo menos 2% de cada lado.
    pub fn normalized(self) -> Crop {
        let finite = |value: f64, other| if value.is_finite() { value } else { other };
        let (x, y) = (finite(self.x, 0.0).clamp(0.0, 0.98), finite(self.y, 0.0).clamp(0.0, 0.98));
        Crop { x, y, w: finite(self.w, 1.0).clamp(0.02, 1.0 - x), h: finite(self.h, 1.0).clamp(0.02, 1.0 - y) }
    }

    /// O maior quadrado no meio.
    pub fn center_square(width: f64, height: f64) -> Crop {
        if width <= 0.0 || height <= 0.0 {
            return Crop::ALL;
        }
        if width >= height {
            Crop { x: (1.0 - height / width) / 2.0, y: 0.0, w: height / width, h: 1.0 }
        } else {
            Crop { x: 0.0, y: (1.0 - width / height) / 2.0, w: 1.0, h: width / height }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    pub path: PathBuf,
    pub start_ms: i32,
    pub ms: i32,
    pub delay_ms: i32,
}

/// As escolhas do criador.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub crop: Crop,
    pub side: i32,
    /// Tirar o fundo de cor lisa, e com quanta folga.
    pub background: Option<i32>,
    pub start_ms: i32,
    pub duration_ms: i32,
    pub fps: i32,
    pub loops: i32,
    pub sound: Option<Sound>,
}

/// A figurinha pronta: o arquivo e como ficou.
pub struct Built {
    pub data: Vec<u8>,
    pub width: i32,
    pub height: i32,
    pub frames: usize,
    pub quality: i32,
    pub lossless: bool,
    pub fps: f64,
    /// Quantos quadros o trecho tinha antes de comprimir.
    pub source_frames: usize,
    /// O primeiro quadro do trecho, para o recorte.
    pub first: BgraFrame,
}

impl Built {
    /// "412 KB · 36 quadros · 384×384 · qualidade 80".
    pub fn summary(&self) -> String {
        let bytes = self.data.len() as f64;
        let size = if bytes >= 1024.0 * 1024.0 { format!("{:.1} MB", bytes / 1024.0 / 1024.0).replace('.', ",") } else { format!("{} KB", ((bytes / 1024.0).round() as i64).max(1)) };
        let frames = if self.frames == 1 { "estática".to_owned() } else { format!("{} quadros", self.frames) };
        let quality = if self.lossless { "sem perda".to_owned() } else { format!("qualidade {}", self.quality) };
        format!("{size} · {frames} · {}×{} · {quality}", self.width, self.height)
    }
}

type ClipKey = (i32, i32, i32);
type SoundKey = (PathBuf, i32, i32);

/// O arquivo aberto, com o último trecho lido (mexer no recorte não lê o vídeo de novo).
pub struct Editor {
    pub source: Source,
    media: Option<MediaReader>,
    clip: Option<(ClipKey, Vec<BgraFrame>)>,
    sound: Option<(SoundKey, Vec<f32>)>,
}

const CANCELLED: &str = "Cancelado.";

impl Editor {
    pub fn open(path: &Path, media: Option<MediaReader>) -> Result<(Editor, BgraFrame), String> {
        let source = probe(path, media)?;
        let editor = Editor { source, media, clip: None, sound: None };
        let first = editor.read(0, 1, 1, &|| false)?.into_iter().next().ok_or("Esse arquivo não tem nenhum quadro.")?;
        Ok((editor, first))
    }

    fn read(&self, start_ms: i32, duration_ms: i32, fps: i32, stop: Stop) -> Result<Vec<BgraFrame>, String> {
        let source = &self.source;
        let read = || std::fs::read(&source.path).map_err(|error| format!("O arquivo não abriu: {error}"));
        let fps = fps as f64;
        let frames = match source.kind {
            Kind::Image => vec![shrink(from_image(&pictures::load_file(&source.path)?.to_rgba8(), 0)?, SOURCE_SIDE)],
            Kind::Video => {
                let media = self.media.ok_or(NO_VIDEO)?;
                (media.frames)(&source.path, Cut { start_ms, duration_ms, fps, max_side: ANIMATION_SIDE }, stop)?
            }
            Kind::Gif => read_animation(GifDecoder::new(Cursor::new(read()?)).map_err(|_| BAD_GIF)?, source.animated, (start_ms, duration_ms, fps), stop)?,
            Kind::WebP => read_animation(WebPDecoder::new(Cursor::new(read()?)).map_err(|_| BAD_WEBP)?, source.animated, (start_ms, duration_ms, fps), stop)?,
        };
        if frames.is_empty() { Err("Esse trecho não tem nenhum quadro.".into()) } else { Ok(frames) }
    }

    /// Monta a figurinha com as escolhas.
    pub fn build(&mut self, options: &Options, max_bytes: usize, stop: Stop) -> Result<Built, String> {
        let animated = self.source.animated;
        let key = if animated { (options.start_ms, options.duration_ms, options.fps) } else { (0, 0, 1) };
        if self.clip.as_ref().is_none_or(|(k, _)| *k != key) {
            self.clip = None;
            self.clip = Some((key, self.read(key.0, key.1, key.2, stop)?));
        }
        let mut audio = Vec::new();
        let mut delay = 0;
        if let Some(sound) = options.sound.as_ref().filter(|sound| sound.ms > 0) {
            let key = (sound.path.clone(), sound.start_ms, sound.ms);
            if self.sound.as_ref().is_none_or(|(k, _)| *k != key) {
                self.sound = None;
                let media = self.media.ok_or("O Windows não abriu o som desse arquivo.")?;
                let samples = (media.sound)(&sound.path, sound.start_ms, sound.ms.min(MAX_AUDIO_MS), stop).map_err(|error| {
                    log::debug(&format!("Som da figurinha não abriu: {error}"));
                    "O Windows não abriu o som desse arquivo."
                })?;
                self.sound = Some((key, samples));
            }
            audio = encode_sound(self.sound.as_ref().map_or(&[], |(_, samples)| samples.as_slice()))?;
            delay = sound.delay_ms.clamp(0, MAX_AUDIO_DELAY_MS);
        }
        let Some((_, clip)) = &self.clip else { return Err(CANCELLED.into()) };
        let frames = process(clip, options, stop)?;
        let mut built = build(frames, max_bytes, if animated { options.loops } else { 0 }, (&audio, delay), stop, &clip[0])?;
        built.source_frames = clip.len();
        Ok(built)
    }
}

const NO_VIDEO: &str = "O Windows não abriu esse vídeo (o codec dele pode não estar instalado).";
const BAD_GIF: &str = "Esse GIF está estragado.";
const BAD_WEBP: &str = "Esse WebP está estragado.";

fn probe(path: &Path, media: Option<MediaReader>) -> Result<Source, String> {
    let info = std::fs::metadata(path).map_err(|_| "O arquivo não existe mais.")?;
    if info.len() == 0 {
        return Err("O arquivo está vazio.".into());
    }
    let source = |kind, width, height| Source { path: path.to_owned(), kind, width, height, duration_ms: 0, has_audio: false, animated: false, loops: 0 };
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if VIDEOS.contains(&extension.as_str()) {
        let video = media.ok_or_else(|| NO_VIDEO.to_owned()).and_then(|media| (media.probe)(path)).map_err(|error| {
            log::warn(&format!("Vídeo não abriu no criador de figurinhas: {error}"));
            NO_VIDEO
        })?;
        return Ok(Source { duration_ms: video.duration_ms, has_audio: video.has_audio, animated: true, ..source(Kind::Video, video.width, video.height) });
    }
    if info.len() > MAX_SOURCE_BYTES {
        return Err("O arquivo é grande demais para virar figurinha.".into());
    }
    let data = std::fs::read(path).map_err(|error| format!("O arquivo não abriu: {error}"))?;
    if data.starts_with(b"GIF8") {
        let decoder = GifDecoder::new(Cursor::new(&data)).map_err(|_| BAD_GIF)?;
        let (w, h) = decoder.dimensions();
        if w as u64 * h as u64 > MAX_CANVAS_PIXELS {
            return Err("O GIF é grande demais para virar figurinha.".into());
        }
        let loops = match decoder.loop_count() {
            LoopCount::Finite(n) => n.get() as i32,
            LoopCount::Infinite => 0,
        };
        let delays: Vec<i32> = decoder.into_frames().map_while(Result::ok).map(|frame| delay_of(&frame)).collect();
        let animated = delays.len() > 1;
        return Ok(Source { duration_ms: if animated { delays.iter().sum() } else { 0 }, animated, loops, ..source(Kind::Gif, w as i32, h as i32) });
    }
    if webp::is_webp(&data) {
        let file = webp::WebPFile::try_read(&data).ok_or(BAD_WEBP)?;
        if file.width as u64 * file.height as u64 > MAX_CANVAS_PIXELS {
            return Err("Esse WebP não abriu.".into());
        }
        let duration_ms = if file.is_animated { file.frames.iter().map(|f| real_delay(f.duration_ms)).sum() } else { 0 };
        return Ok(Source { duration_ms, animated: file.is_animated, loops: file.loops, ..source(Kind::WebP, file.width, file.height) });
    }
    let image = pictures::load_file(path)?;
    Ok(source(Kind::Image, image.width() as i32, image.height() as i32))
}

/// Como os navegadores: 0 ou 10 ms vira 100 ms (GIFs antigos contam com isso).
fn real_delay(ms: i32) -> i32 {
    if ms <= 10 { 100 } else { ms }
}

fn delay_of(frame: &image::Frame) -> i32 {
    let (numerator, denominator) = frame.delay().numer_denom_ms();
    real_delay((numerator / denominator.max(1)) as i32)
}

fn from_image(image: &RgbaImage, delay_ms: i32) -> Result<BgraFrame, String> {
    let mut data = image.as_raw().clone();
    swap(&mut data);
    BgraFrame::with_pixels(image.width() as i32, image.height() as i32, data, delay_ms).ok_or_else(|| "O arquivo não tem nenhum pixel.".into())
}

/// Troca o vermelho com o azul.
fn swap(data: &mut [u8]) {
    for i in (0..data.len()).step_by(4) {
        data.swap(i, i + 2);
    }
}

/// Um quadro em RGBA, para a tela.
pub fn to_rgba(frame: &BgraFrame) -> egui::ColorImage {
    let mut data = frame.pixels.clone();
    swap(&mut data);
    egui::ColorImage::from_rgba_unmultiplied([frame.width() as usize, frame.height() as usize], &data)
}

fn shrink(frame: BgraFrame, max_side: i32) -> BgraFrame {
    if frame.width().max(frame.height()) <= max_side {
        return frame;
    }
    let (w, h) = pixels::fit(frame.width() as f64, frame.height() as f64, max_side);
    resize(&frame, w, h)
}

fn resize(frame: &BgraFrame, w: i32, h: i32) -> BgraFrame {
    let mut result = pixels::resample(frame, 0.0, 0.0, frame.width() as f64, frame.height() as f64, w, h).unwrap_or_else(|| frame.clone());
    result.delay_ms = frame.delay_ms;
    result
}

/// Os quadros inteiros do trecho de um GIF ou WebP.
fn read_animation<'a>(decoder: impl AnimationDecoder<'a> + ImageDecoder + 'a, animated: bool, (start_ms, duration_ms, fps): (i32, i32, f64), stop: Stop) -> Result<Vec<BgraFrame>, String> {
    if !animated {
        // O WebP parado não tem quadros de animação.
        let still = image::DynamicImage::from_decoder(decoder).map_err(|_| "A imagem está estragada ou num formato que o ScreenFlow não abre.")?;
        return Ok(vec![shrink(from_image(&still.to_rgba8(), 0)?, SOURCE_SIDE)]);
    }
    // Só guarda, já diminuídos, os quadros que podem entrar no trecho.
    let end = start_ms.saturating_add(duration_ms.max(1));
    let (mut at, mut delays, mut kept) = (0i32, Vec::new(), std::collections::HashMap::new());
    let step = 1000.0 / fps.max(1.0);
    let mut last = f64::NEG_INFINITY;
    for frame in decoder.into_frames().map_while(Result::ok) {
        if stop() {
            return Err(CANCELLED.into());
        }
        if at >= end {
            break;
        }
        let delay = delay_of(&frame);
        // `pick_frames` pula os que vêm antes da hora do próximo; com folga, os muito juntos nem ficam na memória.
        if at + delay > start_ms && (at as f64 - last > step * 0.4 || kept.is_empty()) {
            last = at as f64;
            kept.insert(delays.len(), shrink(from_image(frame.buffer(), delay)?, ANIMATION_SIDE));
        }
        at = at.saturating_add(delay);
        delays.push(delay);
    }
    let picks = pixels::pick_frames(&delays, start_ms, duration_ms, fps);
    let mut frames: Vec<BgraFrame> = Vec::with_capacity(picks.len());
    for (index, delay) in picks {
        match kept.remove(&index) {
            Some(mut frame) => {
                frame.delay_ms = delay.max(MIN_DELAY_MS);
                frames.push(frame);
            }
            None => {
                if let Some(previous) = frames.last_mut() {
                    previous.delay_ms += delay;
                }
            }
        }
    }
    if let [only] = frames.as_mut_slice() {
        only.delay_ms = 0;
    }
    Ok(frames)
}

/// O maior lado da figurinha: o escolhido, sem esticar uma origem pequena.
pub fn output_side(width: f64, height: f64, wanted: i32) -> i32 {
    let natural = width.max(height).ceil() as i32;
    wanted.clamp(MIN_OUTPUT_SIDE, MAX_SIDE).min(natural.max(MIN_OUTPUT_SIDE)).clamp(MIN_OUTPUT_SIDE, MAX_SIDE)
}

/// Recorta, ajusta o tamanho e (se pedido) tira o fundo de cada quadro.
fn process(frames: &[BgraFrame], options: &Options, stop: Stop) -> Result<Vec<BgraFrame>, String> {
    let first = &frames[0];
    let crop = options.crop.normalized();
    let (fw, fh) = (first.width() as f64, first.height() as f64);
    let (width, height) = ((crop.w * fw).max(1.0), (crop.h * fh).max(1.0));
    let (w, h) = pixels::fit(width, height, output_side(width, height, options.side));
    let (w, h) = (w.clamp(MIN_SIDE, MAX_SIDE), h.clamp(MIN_SIDE, MAX_SIDE));
    let mut background = None;
    let mut result = Vec::with_capacity(frames.len());
    for frame in frames {
        if stop() {
            return Err(CANCELLED.into());
        }
        let (sx, sy) = (frame.width() as f64 / fw, frame.height() as f64 / fh);
        let mut shaped = pixels::resample(frame, crop.x * fw * sx, crop.y * fh * sy, width * sx, height * sy, w, h).ok_or("Não deu para recortar a figurinha.")?;
        shaped.delay_ms = frame.delay_ms;
        if let Some(tolerance) = options.background {
            // A cor vem do primeiro quadro e vale para todos (senão o fundo "pisca").
            background = background.or_else(|| pixels::border_color(&shaped));
            if let Some(color) = background {
                pixels::remove_background(&mut shaped, color, tolerance);
            }
        }
        result.push(shaped);
    }
    Ok(result)
}

/// Comprime em Opus, no mesmo contêiner das mensagens de voz.
fn encode_sound(samples: &[f32]) -> Result<Vec<u8>, String> {
    const SHORT: &str = "O trecho do som ficou curto demais.";
    let mut encoder = OpusEncoder::for_voice(SOUND_KBPS, 0, "audio")?;
    let mut builder = VoiceNoteBuilder::new();
    for frame in samples.as_chunks::<{ voice_note::FRAME_SAMPLES as usize }>().0 {
        if builder.is_full() {
            break;
        }
        if let Some(packet) = encoder.encode(frame) {
            builder.add(packet, frame);
        }
    }
    if builder.frames() == 0 { Err(SHORT.into()) } else { builder.build().map_err(|_| SHORT.into()) }
}

// ───────────────────────── Montar o arquivo ─────────────────────────

/// Cabe no limite: baixa a qualidade, depois os quadros por segundo e por último o tamanho.
fn build(mut frames: Vec<BgraFrame>, max_bytes: usize, loops: i32, (audio, delay): (&[u8], i32), stop: Stop, first: &BgraFrame) -> Result<Built, String> {
    let max_bytes = max_bytes.min(MAX_BYTES);
    let budget = max_bytes as i64 - audio.len() as i64 - 64 - frames.len() as i64 * 20;
    if budget < 8 * 1024 {
        return Err("O som ocupa quase todo o tamanho da figurinha. Encurte o som ou aumente o tamanho máximo nas Configurações.".into());
    }
    let animated = frames.len() > 1;
    let (mut index, mut dropped) = (0usize, 0);
    for _ in 0..MAX_ATTEMPTS {
        if stop() {
            return Err(CANCELLED.into());
        }
        let (width, height) = (frames[0].width(), frames[0].height());
        let quality = QUALITIES[index];
        let (encoded, lossless) = if animated { (animation(&frames, quality, stop)?, false) } else { still(&frames[0], quality, budget)? };
        let size: i64 = encoded.iter().map(|f| (f.color.len() + f.alpha.len()) as i64).sum();
        if size <= budget {
            let data = Sticker::write(width, height, &encoded, if animated { loops } else { 0 }, audio, if audio.is_empty() { 0 } else { delay }).map_err(|error| {
                log::warn(&format!("Figurinha não foi montada: {error:?}"));
                match error {
                    WriteError::Duration => "A animação passou do tempo máximo. Escolha um trecho mais curto.",
                    WriteError::FrameCount => "A animação tem quadros demais. Escolha um trecho mais curto ou menos quadros por segundo.",
                    _ => "Não deu para montar a figurinha.",
                }
            })?;
            let duration = encoded.iter().map(|f| f.delay_ms).sum::<i32>().max(1);
            let fps = if animated { encoded.len() as f64 * 1000.0 / duration as f64 } else { 0.0 };
            return Ok(Built { data, width, height, frames: encoded.len(), quality, lossless, fps, source_frames: 0, first: first.clone() });
        }
        let ratio = size as f64 / budget as f64;
        let smaller = width.min(height) > SMALLEST;
        if ratio > 2.2 && smaller {
            // Muito acima: diminuir o tamanho rende mais que a qualidade.
            frames = scale(&frames, ((1.0 / ratio).sqrt() * 1.08).clamp(0.5, 0.9));
        } else if index < QUALITIES.len() - 1 {
            index = (index + if ratio > 1.5 { 2 } else { 1 }).min(QUALITIES.len() - 1);
        } else if animated && dropped < 2 && frames.len() > 4 {
            frames = drop_half(frames);
            dropped += 1;
            index = index.saturating_sub(2);
        } else if smaller {
            frames = scale(&frames, 0.8);
            index = index.saturating_sub(2);
        } else {
            break;
        }
    }
    Err(format!("Mesmo comprimindo, a figurinha não coube em {} KB. Encurte a animação ou aumente o tamanho máximo nas Configurações.", max_bytes / 1024))
}

fn whole(frame: &BgraFrame, format: StickerFrameFormat, color: Vec<u8>) -> StickerFrame {
    StickerFrame { delay_ms: 0, x: 0, y: 0, width: frame.width(), height: frame.height(), format, color, alpha: Vec::new() }
}

fn still(frame: &BgraFrame, quality: i32, budget: i64) -> Result<(Vec<StickerFrame>, bool), String> {
    if quality == QUALITIES[0] {
        let png = png(frame)?;
        if png.len() as i64 <= budget {
            if pixels::has_transparency(frame) {
                return Ok((vec![whole(frame, StickerFrameFormat::Png, png)], true));
            }
            // Sem transparência: foto fica menor em JPEG; desenho, em PNG.
            let jpeg = jpeg(frame, 92)?;
            let drawing = png.len() as f64 <= jpeg.len() as f64 * 1.3;
            return Ok(if drawing { (vec![whole(frame, StickerFrameFormat::Png, png)], true) } else { (vec![whole(frame, StickerFrameFormat::Jpeg, jpeg)], false) });
        }
    }
    Ok((vec![lossy(frame, PixelRect::new(0, 0, frame.width(), frame.height()), 0, quality)?], false))
}

/// Cada quadro guarda só o retângulo que mudou desde o que já está na tela (quadros iguais juntam o tempo).
fn animation(frames: &[BgraFrame], quality: i32, stop: Stop) -> Result<Vec<StickerFrame>, String> {
    let mut result: Vec<StickerFrame> = Vec::with_capacity(frames.len());
    let mut shown = frames[0].clone();
    for (i, frame) in frames.iter().enumerate() {
        if stop() {
            return Err(CANCELLED.into());
        }
        let delay = frame.delay_ms.clamp(MIN_DELAY_MS, MAX_DELAY_MS);
        // Pequenas diferenças (ruído de vídeo) ficam; elas se acumulam até passar do limite e aí vão.
        let rect = if i == 0 { PixelRect::new(0, 0, frame.width(), frame.height()) } else { pixels::changed_rect(&shown, frame, 6) };
        if rect.is_empty() {
            if let Some(previous) = result.last_mut() {
                previous.delay_ms = (previous.delay_ms + delay).min(MAX_DELAY_MS);
            }
            continue;
        }
        let patch = pixels::crop(frame, rect).ok_or("Não deu para montar a figurinha.")?;
        result.push(lossy(&patch, rect, delay, quality)?);
        pixels::paste(&mut shown, &patch, rect.x, rect.y);
    }
    if let [only] = result.as_mut_slice() {
        // Todos os quadros iguais: vira estática.
        only.delay_ms = 0;
    }
    Ok(result)
}

fn lossy(patch: &BgraFrame, rect: PixelRect, delay_ms: i32, quality: i32) -> Result<StickerFrame, String> {
    let transparent = pixels::has_transparency(patch);
    let alpha = if transparent {
        let gray: Vec<u8> = patch.pixels.iter().skip(3).step_by(4).copied().collect();
        encode_png(&gray, patch, ExtendedColorType::L8)?
    } else {
        Vec::new()
    };
    let format = if transparent { StickerFrameFormat::JpegAlpha } else { StickerFrameFormat::Jpeg };
    Ok(StickerFrame { delay_ms, x: rect.x, y: rect.y, width: rect.width, height: rect.height, format, color: jpeg(patch, quality)?, alpha })
}

fn png(frame: &BgraFrame) -> Result<Vec<u8>, String> {
    let mut data = frame.pixels.clone();
    swap(&mut data);
    encode_png(&data, frame, ExtendedColorType::Rgba8)
}

fn encode_png(data: &[u8], frame: &BgraFrame, color: ExtendedColorType) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    let encoder = PngEncoder::new_with_quality(&mut output, CompressionType::Default, FilterType::Adaptive);
    encoder.write_image(data, frame.width() as u32, frame.height() as u32, color).map_err(|error| error.to_string())?;
    Ok(output)
}

fn jpeg(frame: &BgraFrame, quality: i32) -> Result<Vec<u8>, String> {
    let mut rgb = Vec::with_capacity(frame.pixels.len() / 4 * 3);
    for i in (0..frame.pixels.len()).step_by(4) {
        rgb.extend_from_slice(&[frame.pixels[i + 2], frame.pixels[i + 1], frame.pixels[i]]);
    }
    let mut output = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut output, quality.clamp(20, 100) as u8);
    encoder.write_image(&rgb, frame.width() as u32, frame.height() as u32, ExtendedColorType::Rgb8).map_err(|error| error.to_string())?;
    Ok(output)
}

fn scale(frames: &[BgraFrame], factor: f64) -> Vec<BgraFrame> {
    let side = |value: i32| ((value as f64 * factor).round() as i32).max(MIN_SIDE);
    let (w, h) = (side(frames[0].width()), side(frames[0].height()));
    frames.iter().map(|frame| resize(frame, w, h)).collect()
}

/// Metade dos quadros (o tempo do que sai vai para o que fica).
fn drop_half(frames: Vec<BgraFrame>) -> Vec<BgraFrame> {
    let mut result: Vec<BgraFrame> = Vec::with_capacity(frames.len() / 2 + 1);
    for (i, frame) in frames.into_iter().enumerate() {
        match result.last_mut().filter(|_| i % 2 == 1) {
            Some(kept) => kept.delay_ms += frame.delay_ms,
            None => result.push(frame),
        }
    }
    result
}
