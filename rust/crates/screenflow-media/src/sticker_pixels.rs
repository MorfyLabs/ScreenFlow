//! (1.5.0) As contas de pixels do criador de figurinhas (cortar, mudar o tamanho, tirar o fundo, achar o que mudou entre
//! dois quadros) e a montagem dos quadros inteiros de um GIF ou WebP animado. Tudo puro, sem depender do Windows, para
//! dar o mesmo resultado em qualquer PC. Porta de `Media/StickerPixels.cs`.

use crate::fmt;
use crate::layout::PixelRect;
use std::collections::{HashMap, VecDeque};

/// Uma imagem BGRA (não pré-multiplicada, 4 bytes por pixel, sem sobra no fim da linha) e quanto tempo ela fica.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BgraFrame {
    width: i32,
    height: i32,
    pub pixels: Vec<u8>,
    pub delay_ms: i32,
}

impl BgraFrame {
    /// Uma imagem transparente. Nada se o tamanho não for positivo.
    pub fn new(width: i32, height: i32, delay_ms: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        Some(BgraFrame { width, height, pixels: vec![0; width as usize * height as usize * 4], delay_ms })
    }

    /// Uma imagem com estes pixels. Nada se o tamanho não for positivo ou os pixels não baterem com ele.
    pub fn with_pixels(width: i32, height: i32, pixels: Vec<u8>, delay_ms: i32) -> Option<Self> {
        if width <= 0 || height <= 0 || pixels.len() != width as usize * height as usize * 4 {
            return None;
        }
        Some(BgraFrame { width, height, pixels, delay_ms })
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    /// Uma cópia, com outro tempo se pedido.
    pub fn clone_with(&self, delay_ms: Option<i32>) -> Self {
        let mut copy = self.clone();
        copy.delay_ms = delay_ms.unwrap_or(self.delay_ms);
        copy
    }
}

fn to_byte(value: f64) -> u8 {
    fmt::to_int(fmt::round(value)).clamp(0, 255) as u8
}

fn store(dst: &mut [u8], i: usize, b: f64, g: f64, r: f64, a: f64, area: f64) {
    if a <= 0.0 || area <= 0.0 {
        dst[i..i + 4].fill(0);
        return;
    }
    dst[i] = to_byte(b / a);
    dst[i + 1] = to_byte(g / a);
    dst[i + 2] = to_byte(r / a);
    dst[i + 3] = to_byte(a / area);
}

/// Soma um pixel da origem (fora da imagem: transparente) com o peso dado.
fn accumulate(src: &[u8], sw: i32, sh: i32, x: i32, y: i32, weight: f64, sums: &mut [f64; 4]) {
    if (x as u32) >= (sw as u32) || (y as u32) >= (sh as u32) {
        return;
    }
    let i = (y as usize * sw as usize + x as usize) * 4;
    let alpha = src[i + 3] as f64 * weight;
    sums[0] += src[i] as f64 * alpha;
    sums[1] += src[i + 1] as f64 * alpha;
    sums[2] += src[i + 2] as f64 * alpha;
    sums[3] += alpha;
}

/// Recorta (em pixels da origem, pode ter fração e sair da imagem: fora vira transparente) e redimensiona para
/// `width`×`height`. Diminuindo, faz a média da área (sem serrilhado); aumentando, interpola. A média é feita com a
/// transparência pesando (sem borda escura). Nada se o recorte ou o tamanho não forem positivos.
#[allow(clippy::too_many_arguments)]
pub fn resample(source: &BgraFrame, crop_x: f64, crop_y: f64, crop_width: f64, crop_height: f64, width: i32, height: i32) -> Option<BgraFrame> {
    if crop_width <= 0.0 || crop_height <= 0.0 {
        return None;
    }
    let mut result = BgraFrame::new(width, height, source.delay_ms)?;
    let scale_x = crop_width / width as f64;
    let scale_y = crop_height / height as f64;
    let src = &source.pixels;
    let dst = &mut result.pixels;
    let (sw, sh) = (source.width, source.height);
    if scale_x >= 1.0 && scale_y >= 1.0 {
        // Média da área de cada pixel de destino (com as frações das bordas).
        for y in 0..height {
            let y0 = crop_y + y as f64 * scale_y;
            let y1 = y0 + scale_y;
            for x in 0..width {
                let x0 = crop_x + x as f64 * scale_x;
                let x1 = x0 + scale_x;
                let mut sums = [0f64; 4];
                let mut area = 0f64;
                let mut sy = fmt::to_int(y0.floor());
                while (sy as f64) < y1 {
                    let wy = fmt::min(y1, (sy + 1) as f64) - fmt::max(y0, sy as f64);
                    if wy > 0.0 {
                        let mut sx = fmt::to_int(x0.floor());
                        while (sx as f64) < x1 {
                            let wx = fmt::min(x1, (sx + 1) as f64) - fmt::max(x0, sx as f64);
                            if wx > 0.0 {
                                let weight = wx * wy;
                                area += weight;
                                accumulate(src, sw, sh, sx, sy, weight, &mut sums);
                            }
                            sx += 1;
                        }
                    }
                    sy += 1;
                }
                store(dst, (y as usize * width as usize + x as usize) * 4, sums[0], sums[1], sums[2], sums[3], area);
            }
        }
    } else {
        // Aumentando (ou esticando num eixo só): interpolação bilinear do centro de cada pixel.
        for y in 0..height {
            let fy = crop_y + (y as f64 + 0.5) * scale_y - 0.5;
            let y0 = fmt::to_int(fy.floor());
            let ty = fy - y0 as f64;
            for x in 0..width {
                let fx = crop_x + (x as f64 + 0.5) * scale_x - 0.5;
                let x0 = fmt::to_int(fx.floor());
                let tx = fx - x0 as f64;
                let mut sums = [0f64; 4];
                for (dx, dy, weight) in [(0, 0, (1.0 - tx) * (1.0 - ty)), (1, 0, tx * (1.0 - ty)), (0, 1, (1.0 - tx) * ty), (1, 1, tx * ty)] {
                    if weight > 0.0 {
                        accumulate(src, sw, sh, x0.wrapping_add(dx), y0.wrapping_add(dy), weight, &mut sums);
                    }
                }
                store(dst, (y as usize * width as usize + x as usize) * 4, sums[0], sums[1], sums[2], sums[3], 1.0);
            }
        }
    }
    Some(result)
}

/// O tamanho que cabe em `max_side`×`max_side` mantendo a proporção (nunca menos de 1).
pub fn fit(width: f64, height: f64, max_side: i32) -> (i32, i32) {
    if width <= 0.0 || height <= 0.0 {
        return (1, 1);
    }
    let scale = max_side as f64 / fmt::max(width, height);
    (fmt::to_int(fmt::round(width * scale)).max(1), fmt::to_int(fmt::round(height * scale)).max(1))
}

fn color_key(pixels: &[u8], i: usize) -> i32 {
    (pixels[i] >> 3) as i32 | ((pixels[i + 1] >> 3) as i32) << 5 | ((pixels[i + 2] >> 3) as i32) << 10
}

/// Os pixels da borda na ordem do C# (linhas de cima e de baixo, depois as colunas sem os cantos; numa imagem de uma
/// linha ou coluna só, o mesmo pixel conta duas vezes).
fn border(frame: &BgraFrame) -> Vec<usize> {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let mut list = Vec::with_capacity(2 * (w + h));
    for x in 0..w {
        list.push(x);
        list.push((h - 1) * w + x);
    }
    for y in 1..h.saturating_sub(1) {
        list.push(y * w);
        list.push(y * w + w - 1);
    }
    list
}

/// A cor de fundo mais comum na borda da imagem (para tirar o fundo de cor lisa), em (B, G, R). Nada se a borda já é
/// transparente.
pub fn border_color(frame: &BgraFrame) -> Option<(u8, u8, u8)> {
    let px = &frame.pixels;
    // Agrupa cores parecidas (5 bits por canal) para achar o fundo mesmo com ruído do JPEG. A ordem de chegada desempata
    // (como o Dictionary do C#).
    let mut order: Vec<(i32, i32)> = Vec::new();
    let mut index: HashMap<i32, usize> = HashMap::new();
    let pixels = border(frame);
    for &p in &pixels {
        let i = p * 4;
        if px[i + 3] < 128 {
            continue;
        }
        let key = color_key(px, i);
        let slot = *index.entry(key).or_insert_with(|| {
            order.push((key, 0));
            order.len() - 1
        });
        order[slot].1 += 1;
    }
    let mut best: Option<(i32, i32)> = None;
    for &(key, count) in &order {
        if best.is_none_or(|(_, top)| count > top) {
            best = Some((key, count));
        }
    }
    let best = best?.0;
    // Média real das cores desse grupo.
    let (mut b, mut g, mut r, mut n) = (0i64, 0i64, 0i64, 0i64);
    for &p in &pixels {
        let i = p * 4;
        if px[i + 3] < 128 || color_key(px, i) != best {
            continue;
        }
        b += px[i] as i64;
        g += px[i + 1] as i64;
        r += px[i + 2] as i64;
        n += 1;
    }
    Some(((b / n) as u8, (g / n) as u8, (r / n) as u8))
}

fn distance(px: &[u8], i: usize, color: (u8, u8, u8)) -> i32 {
    let db = (px[i] as i32 - color.0 as i32).abs();
    let dg = (px[i + 1] as i32 - color.1 as i32).abs();
    let dr = (px[i + 2] as i32 - color.2 as i32).abs();
    db.max(dg.max(dr))
}

/// Tira o fundo de cor lisa (B, G, R): a partir das bordas, tudo o que é parecido com a cor (até `tolerance`, de 0 a
/// 255) e está ligado à borda fica transparente; a borda do que sobrou fica suave. Uma cor parecida no meio do desenho,
/// cercada por ele, fica.
pub fn remove_background(frame: &mut BgraFrame, color: (u8, u8, u8), tolerance: i32) {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let px = &mut frame.pixels;
    let limit = tolerance.clamp(0, 255);
    let mut removed = vec![false; w * h];
    let mut queue = VecDeque::new();
    let seed = |px: &[u8], removed: &mut [bool], queue: &mut VecDeque<usize>, index: usize| {
        if removed[index] || !(px[index * 4 + 3] == 0 || distance(px, index * 4, color) <= limit) {
            return;
        }
        removed[index] = true;
        queue.push_back(index);
    };
    for x in 0..w {
        seed(px, &mut removed, &mut queue, x);
        seed(px, &mut removed, &mut queue, (h - 1) * w + x);
    }
    for y in 0..h {
        seed(px, &mut removed, &mut queue, y * w);
        seed(px, &mut removed, &mut queue, y * w + w - 1);
    }
    while let Some(index) = queue.pop_front() {
        let (x, y) = (index % w, index / w);
        if x > 0 {
            seed(px, &mut removed, &mut queue, index - 1);
        }
        if x < w - 1 {
            seed(px, &mut removed, &mut queue, index + 1);
        }
        if y > 0 {
            seed(px, &mut removed, &mut queue, index - w);
        }
        if y < h - 1 {
            seed(px, &mut removed, &mut queue, index + w);
        }
    }
    for (index, gone) in removed.iter().enumerate() {
        if *gone {
            px[index * 4 + 3] = 0;
        }
    }
    // Borda suave: o que encosta no fundo tirado fica meio transparente, conforme a cor se parece com o fundo.
    for y in 0..h {
        for x in 0..w {
            let index = y * w + x;
            if removed[index] {
                continue;
            }
            let touches = (x > 0 && removed[index - 1])
                || (x < w - 1 && removed[index + 1])
                || (y > 0 && removed[index - w])
                || (y < h - 1 && removed[index + w]);
            if !touches {
                continue;
            }
            let i = index * 4;
            let d = distance(px, i, color);
            let keep = fmt::clamp((d - limit) as f64 / (2 * limit.max(16)).max(1) as f64, 0.35, 1.0);
            px[i + 3] = fmt::round(px[i + 3] as f64 * keep) as u8;
        }
    }
}

/// Algum pixel não é totalmente opaco.
pub fn has_transparency(frame: &BgraFrame) -> bool {
    frame.pixels.iter().skip(3).step_by(4).any(|a| *a != 255)
}

/// O menor retângulo onde `current` é diferente de `previous` (vazio se forem iguais). Diferenças de até `tolerance`
/// por canal (ruído de vídeo) contam como iguais.
pub fn changed_rect(previous: &BgraFrame, current: &BgraFrame, tolerance: i32) -> PixelRect {
    if previous.width != current.width || previous.height != current.height {
        return PixelRect::new(0, 0, current.width, current.height);
    }
    let w = current.width as usize;
    let (a, b) = (&previous.pixels, &current.pixels);
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (current.width, current.height, -1, -1);
    for y in 0..current.height as usize {
        let row = y * w * 4;
        for x in 0..w {
            let i = row + x * 4;
            if (0..4).all(|c| (a[i + c] as i32 - b[i + c] as i32).abs() <= tolerance) {
                continue;
            }
            min_x = min_x.min(x as i32);
            max_x = max_x.max(x as i32);
            min_y = min_y.min(y as i32);
            max_y = max_y.max(y as i32);
        }
    }
    if max_x < 0 { PixelRect::default() } else { PixelRect::new(min_x, min_y, max_x - min_x + 1, max_y - min_y + 1) }
}

/// Copia um pedaço da imagem (o pedaço precisa caber nela). Nada se o pedaço for vazio.
pub fn crop(frame: &BgraFrame, rect: PixelRect) -> Option<BgraFrame> {
    let mut result = BgraFrame::new(rect.width, rect.height, frame.delay_ms)?;
    let row = rect.width as usize * 4;
    for y in 0..rect.height as usize {
        let from = ((rect.y as usize + y) * frame.width as usize + rect.x as usize) * 4;
        result.pixels[y * row..(y + 1) * row].copy_from_slice(&frame.pixels[from..from + row]);
    }
    Some(result)
}

/// Cola `patch` em `target` na posição (x, y), trocando os pixels (sem misturar).
pub fn paste(target: &mut BgraFrame, patch: &BgraFrame, x: i32, y: i32) {
    let rows = patch.height.min(target.height - y);
    let columns = patch.width.min(target.width - x);
    if rows <= 0 || columns <= 0 || x < 0 || y < 0 {
        return;
    }
    let length = columns as usize * 4;
    for row in 0..rows as usize {
        let from = row * patch.width as usize * 4;
        let to = ((y as usize + row) * target.width as usize + x as usize) * 4;
        target.pixels[to..to + length].copy_from_slice(&patch.pixels[from..from + length]);
    }
}

/// Escolhe os quadros de uma animação para a figurinha: o trecho de `start_ms` com até `duration_ms`, sem passar de
/// `max_fps` (um quadro que ficaria menos tempo que isso junta com o seguinte). Mantém o tempo original de cada quadro.
/// Devolve (índice do quadro, tempo na tela).
pub fn pick_frames(delays_ms: &[i32], start_ms: i32, duration_ms: i32, max_fps: f64) -> Vec<(usize, i32)> {
    let mut picked: Vec<(usize, i32)> = Vec::new();
    if delays_ms.is_empty() {
        return picked;
    }
    let step = 1000.0 / fmt::clamp(max_fps, 1.0, 60.0);
    let start = start_ms as i64;
    let end = start_ms.wrapping_add(duration_ms.max(1)) as i64;
    let mut time = 0i64;
    let mut next = start_ms as f64;
    for (i, delay) in delays_ms.iter().enumerate() {
        let delay = (*delay).max(1) as i64;
        let frame_start = time;
        let frame_end = time + delay;
        time = frame_end;
        if frame_end <= start {
            continue;
        }
        if frame_start >= end {
            break;
        }
        let visible_from = frame_start.max(start);
        let visible_to = frame_end.min(end);
        if picked.is_empty() || visible_from as f64 >= next - 0.5 {
            picked.push((i, (visible_to - visible_from) as i32));
            next = visible_from as f64 + step;
        } else {
            // Rápido demais: o tempo dele vai para o quadro anterior.
            let last = picked.last_mut().unwrap();
            last.1 = last.1.wrapping_add((visible_to - visible_from) as i32);
        }
    }
    picked
}

/// Como um quadro de GIF ou WebP sai da tela antes do próximo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameDisposal {
    /// Fica como está (o próximo desenha por cima).
    #[default]
    Keep,
    /// A área do quadro volta a ser transparente.
    Clear,
    /// A área volta a ser o que era antes deste quadro (só GIF).
    Restore,
}

/// Monta os quadros inteiros de um GIF ou WebP animado, que guardam só o pedaço que muda de um quadro para o outro e
/// dizem como cada pedaço sai da tela.
pub struct AnimationCanvas {
    canvas: BgraFrame,
    pending: PixelRect,
    disposal: FrameDisposal,
    saved: Option<Vec<u8>>,
}

impl AnimationCanvas {
    /// Nada se o tamanho não for positivo.
    pub fn new(width: i32, height: i32) -> Option<Self> {
        Some(AnimationCanvas { canvas: BgraFrame::new(width, height, 0)?, pending: PixelRect::default(), disposal: FrameDisposal::Keep, saved: None })
    }

    pub fn width(&self) -> i32 {
        self.canvas.width
    }

    pub fn height(&self) -> i32 {
        self.canvas.height
    }

    /// Desenha o próximo pedaço (pixels BGRA de `rect`), misturando pela transparência ou trocando os pixels, e devolve
    /// a imagem inteira como fica na tela. O pedaço sai da tela como `disposal` manda antes do próximo.
    pub fn draw(&mut self, patch: &[u8], rect: PixelRect, blend: bool, disposal: FrameDisposal, delay_ms: i32) -> BgraFrame {
        self.apply();
        let clipped = self.clip(rect);
        if disposal == FrameDisposal::Restore {
            self.saved = Some(self.canvas.pixels.clone());
        }
        if !clipped.is_empty() {
            let cw = self.canvas.width as usize;
            let px = &mut self.canvas.pixels;
            for y in clipped.y..clipped.bottom() {
                for x in clipped.x..clipped.right() {
                    let s = (((y - rect.y) * rect.width + (x - rect.x)) * 4) as usize;
                    let d = (y as usize * cw + x as usize) * 4;
                    let alpha = patch[s + 3];
                    if !blend || alpha == 255 {
                        px[d..d + 4].copy_from_slice(&patch[s..s + 4]);
                    } else if alpha > 0 {
                        // Por cima (src-over), sem pré-multiplicar.
                        let sa = alpha as f64 / 255.0;
                        let da = px[d + 3] as f64 / 255.0;
                        let oa = sa + da * (1.0 - sa);
                        for c in 0..3 {
                            px[d + c] = fmt::round((patch[s + c] as f64 * sa + px[d + c] as f64 * da * (1.0 - sa)) / oa) as u8;
                        }
                        px[d + 3] = fmt::round(oa * 255.0) as u8;
                    }
                }
            }
        }
        self.pending = clipped;
        self.disposal = disposal;
        self.canvas.clone_with(Some(delay_ms))
    }

    fn apply(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        if self.disposal == FrameDisposal::Clear {
            let p = self.pending;
            let cw = self.canvas.width as usize;
            for y in p.y..p.bottom() {
                let from = (y as usize * cw + p.x as usize) * 4;
                self.canvas.pixels[from..from + p.width as usize * 4].fill(0);
            }
        } else if self.disposal == FrameDisposal::Restore
            && let Some(saved) = &self.saved
        {
            self.canvas.pixels.copy_from_slice(saved);
        }
        self.saved = None;
        self.pending = PixelRect::default();
    }

    fn clip(&self, rect: PixelRect) -> PixelRect {
        let x = rect.x.max(0);
        let y = rect.y.max(0);
        let right = self.canvas.width.min(rect.right());
        let bottom = self.canvas.height.min(rect.bottom());
        if right <= x || bottom <= y { PixelRect::default() } else { PixelRect::new(x, y, right - x, bottom - y) }
    }
}
