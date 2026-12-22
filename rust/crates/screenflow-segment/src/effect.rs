//! O processamento de cada quadro da câmera (`CameraBackgroundProcessor` da 1.8.5): o quadro reduzido para 256×256
//! vai ao modelo no máximo ~20 vezes por segundo, a máscara é suavizada no tempo, e cada quadro é composto com a pessoa
//! por cima de um fundo desfocado ou de uma imagem. Se o modelo não carregar, o quadro segue sem efeito.
//!
//! As contas são as mesmas da versão em C#, na mesma ordem e em `f32`, para dar os mesmos bytes.

use screenflow_room::log;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

pub const SIDE: usize = 256;
const BLUR_WIDTH: usize = 160;
const SEGMENT_EVERY: Duration = Duration::from_millis(50);

/// O que fazer com o fundo da câmera.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CameraEffectMode {
    #[default]
    None = 0,
    /// Desfoca tudo o que não é a pessoa.
    Blur = 1,
    /// Troca o fundo por uma imagem do PC.
    Image = 2,
}

/// O efeito escolhido, valendo para a câmera ligada agora (muda na hora, sem reiniciar a transmissão). A interface
/// preenche a partir das configurações e da tela de transmissão.
pub struct CameraEffects {
    mode: AtomicI32,
    image_path: Mutex<Option<String>>,
    version: AtomicI32,
}

impl CameraEffects {
    pub const fn new() -> Self {
        CameraEffects { mode: AtomicI32::new(0), image_path: Mutex::new(None), version: AtomicI32::new(0) }
    }

    pub fn mode(&self) -> CameraEffectMode {
        match self.mode.load(Ordering::SeqCst) {
            1 => CameraEffectMode::Blur,
            2 => CameraEffectMode::Image,
            _ => CameraEffectMode::None,
        }
    }

    pub fn set_mode(&self, mode: CameraEffectMode) {
        if self.mode.swap(mode as i32, Ordering::SeqCst) != mode as i32 {
            self.version.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// A imagem do fundo (usada no modo [`CameraEffectMode::Image`]).
    pub fn image_path(&self) -> Option<String> {
        self.image_path.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn set_image_path(&self, path: Option<String>) {
        let mut current = self.image_path.lock().unwrap_or_else(PoisonError::into_inner);
        if *current != path {
            *current = path;
            self.version.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Sobe a cada mudança (para quem guarda uma cópia, como a imagem já ajustada ao tamanho da câmera).
    pub fn version(&self) -> i32 {
        self.version.load(Ordering::SeqCst)
    }
}

impl Default for CameraEffects {
    fn default() -> Self {
        Self::new()
    }
}

/// O efeito do app (um só, como as propriedades estáticas do C#).
pub static CAMERA_EFFECTS: CameraEffects = CameraEffects::new();

/// O modelo de recorte: recebe a imagem 1×3×256×256 (RGB de 0 a 1, um plano por cor) e devolve a primeira saída.
pub trait Segmenter: Send {
    fn segment(&mut self, input: &[f32]) -> Result<Vec<f32>, String>;
}

/// Um quadro BGRA: as linhas têm `stride` bytes (pode sobrar algo depois dos `width * 4`).
#[derive(Clone, Copy)]
pub struct Frame<'a> {
    pub data: &'a [u8],
    pub stride: usize,
    pub width: usize,
    pub height: usize,
}

type Loader = Box<dyn FnMut() -> Result<Box<dyn Segmenter>, String> + Send>;
type ImageProvider = Box<dyn FnMut(usize, usize) -> Option<Vec<u8>> + Send>;

pub struct CameraBackgroundProcessor {
    loader: Loader,
    image_provider: Option<ImageProvider>,
    session: Option<Box<dyn Segmenter>>,
    input: Vec<f32>,
    mask: Vec<f32>,
    fresh: Vec<f32>,
    failed: bool,
    have_mask: bool,
    last_segment: Option<Instant>,
    w: usize,
    h: usize,
    x0: Vec<usize>,
    xf: Vec<f32>,
    y0: Vec<usize>,
    yf: Vec<f32>,
    small: Vec<u8>,
    small_temp: Vec<u8>,
    image: Option<Vec<u8>>,
    image_version: i32,
    average_ms: f64,
    model_ms: f64,
    frames: i64,
    last_log: Option<Instant>,
}

impl CameraBackgroundProcessor {
    /// `loader` abre o modelo na primeira vez que o efeito é usado. `image_provider` devolve a imagem de fundo já no
    /// tamanho (largura, altura) do quadro, em BGRA.
    pub fn new(loader: impl FnMut() -> Result<Box<dyn Segmenter>, String> + Send + 'static, image_provider: Option<ImageProvider>) -> Self {
        CameraBackgroundProcessor {
            loader: Box::new(loader),
            image_provider,
            session: None,
            input: vec![0.0; 3 * SIDE * SIDE],
            mask: vec![0.0; SIDE * SIDE],
            fresh: vec![0.0; SIDE * SIDE],
            failed: false,
            have_mask: false,
            last_segment: None,
            w: 0,
            h: 0,
            x0: Vec::new(),
            xf: Vec::new(),
            y0: Vec::new(),
            yf: Vec::new(),
            small: Vec::new(),
            small_temp: Vec::new(),
            image: None,
            image_version: -1,
            average_ms: 0.0,
            model_ms: 0.0,
            frames: 0,
            last_log: None,
        }
    }

    /// Média (ms) do tratamento de um quadro com efeito, modelo incluído.
    pub fn average_ms(&self) -> f64 {
        self.average_ms
    }

    /// Média (ms) só da inferência do modelo.
    pub fn model_ms(&self) -> f64 {
        self.model_ms
    }

    /// O modelo carregou (ou ainda não foi preciso).
    pub fn available(&self) -> bool {
        !self.failed
    }

    /// Copia o quadro BGRA de `source` para `destination` (sem sobra no fim das linhas) e, se há efeito, troca o
    /// fundo. Devolve se o efeito foi aplicado.
    pub fn process(&mut self, source: Frame, destination: &mut [u8], mode: CameraEffectMode, image_version: i32) -> bool {
        self.process_at(Instant::now(), source, destination, mode, image_version)
    }

    /// [`Self::process`] com a hora dada (nos testes).
    pub fn process_at(&mut self, now: Instant, source: Frame, destination: &mut [u8], mut mode: CameraEffectMode, image_version: i32) -> bool {
        let Frame { data: source, stride: source_stride, width, height } = source;
        let row_bytes = width * 4;
        if source_stride == row_bytes {
            destination[..row_bytes * height].copy_from_slice(&source[..row_bytes * height]);
        } else {
            for y in 0..height {
                destination[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(&source[y * source_stride..y * source_stride + row_bytes]);
            }
        }
        if mode == CameraEffectMode::None || self.failed || width < 32 || height < 32 {
            return false;
        }

        let started = Instant::now();
        if !self.ensure_session() {
            return false;
        }
        if width != self.w || height != self.h {
            self.prepare(width, height);
        }

        if !self.have_mask || self.last_segment.is_none_or(|last| now.saturating_duration_since(last) >= SEGMENT_EVERY) {
            let segment_started = Instant::now();
            self.segment(destination, width, height);
            self.last_segment = Some(now);
            let elapsed = segment_started.elapsed().as_secs_f64() * 1000.0;
            self.model_ms = if self.model_ms == 0.0 { elapsed } else { self.model_ms * 0.9 + elapsed * 0.1 };
        }
        if !self.have_mask {
            return false;
        }

        if mode == CameraEffectMode::Image {
            if self.image_version != image_version || self.image.as_ref().is_none_or(|i| i.len() != row_bytes * height) {
                self.image = self.image_provider.as_mut().and_then(|provide| provide(width, height));
                self.image_version = image_version;
            }
            if self.image.as_ref().is_none_or(|i| i.len() != row_bytes * height) {
                mode = CameraEffectMode::Blur; // sem imagem, desfoca
            }
        }

        if mode == CameraEffectMode::Blur {
            self.build_blur(destination, width, height);
        }
        self.composite(destination, width, height, mode);

        let total = started.elapsed().as_secs_f64() * 1000.0;
        self.average_ms = if self.average_ms == 0.0 { total } else { self.average_ms * 0.95 + total * 0.05 };
        self.frames += 1;
        if self.frames == 150 || (self.frames % 3000 == 0 && self.last_log.is_none_or(|at| at.elapsed() > Duration::from_secs(60))) {
            self.last_log = Some(Instant::now());
            let name = if mode == CameraEffectMode::Image { "Image" } else { "Blur" };
            log::info(&format!("Fundo da câmera ({name}): {:.1} ms por quadro em {width}×{height}, modelo {:.1} ms.", self.average_ms, self.model_ms));
        }
        true
    }

    fn ensure_session(&mut self) -> bool {
        if self.session.is_some() {
            return true;
        }
        match (self.loader)() {
            Ok(session) => {
                self.session = Some(session);
                log::info("Fundo da câmera: modelo de recorte de pessoa carregado (CPU).");
                true
            }
            Err(e) => {
                self.failed = true;
                log::warn(&format!("Fundo da câmera indisponível (o modelo não abriu): {e}"));
                false
            }
        }
    }

    fn prepare(&mut self, width: usize, height: usize) {
        self.w = width;
        self.h = height;
        // Cada pixel do quadro cai entre quatro da máscara (interpolação bilinear).
        let (x0, xf) = (0..width).map(|x| split(position(x, SIDE, width, SIDE))).unzip();
        let (y0, yf) = (0..height).map(|y| split(position(y, SIDE, height, SIDE))).unzip();
        (self.x0, self.xf, self.y0, self.yf) = (x0, xf, y0, yf);
        let small_height = 2.max(height * BLUR_WIDTH / width);
        self.small = vec![0; BLUR_WIDTH * small_height * 4];
        self.small_temp = vec![0; self.small.len()];
    }

    /// Reduz o quadro para 256×256 (RGB, 0–1), roda o modelo e mistura a máscara nova com a anterior.
    fn segment(&mut self, frame: &[u8], width: usize, height: usize) {
        const PLANE: usize = SIDE * SIDE;
        const SCALE: f32 = 1.0 / 255.0;
        for y in 0..SIDE {
            let row = (height - 1).min((y * 2 + 1) * height / (SIDE * 2)) * width * 4;
            for x in 0..SIDE {
                let p = row + (width - 1).min((x * 2 + 1) * width / (SIDE * 2)) * 4;
                let i = y * SIDE + x;
                self.input[i] = frame[p + 2] as f32 * SCALE;
                self.input[PLANE + i] = frame[p + 1] as f32 * SCALE;
                self.input[2 * PLANE + i] = frame[p] as f32 * SCALE;
            }
        }
        let output = match self.session.as_mut().map(|s| s.segment(&self.input)) {
            Some(Ok(output)) => output,
            Some(Err(e)) => {
                self.failed = true;
                log::warn(&format!("Fundo da câmera parou (o modelo falhou): {e}"));
                return;
            }
            None => return,
        };
        if output.len() < PLANE {
            return;
        }
        for i in 0..PLANE {
            self.fresh[i] = output[i].clamp(0.0, 1.0);
        }
        if !self.have_mask {
            self.mask.copy_from_slice(&self.fresh);
        } else {
            for i in 0..PLANE {
                self.mask[i] = self.mask[i] * 0.4 + self.fresh[i] * 0.6; // suaviza no tempo: sem piscar na borda
            }
        }
        self.have_mask = true;
    }

    /// O fundo desfocado: o quadro reduzido para 160 de largura e borrado, que é ampliado de novo na composição.
    fn build_blur(&mut self, frame: &[u8], width: usize, height: usize) {
        let small_height = self.small.len() / (BLUR_WIDTH * 4);
        let small = &mut self.small;
        for y in 0..small_height {
            let sy0 = y * height / small_height;
            let sy1 = (sy0 + 1).max((y + 1) * height / small_height);
            for x in 0..BLUR_WIDTH {
                let sx0 = x * width / BLUR_WIDTH;
                let sx1 = (sx0 + 1).max((x + 1) * width / BLUR_WIDTH);
                let (mut b, mut g, mut r) = (0u32, 0u32, 0u32);
                // Quatro amostras por bloco bastam para o fundo desfocado.
                for k in 0..4usize {
                    let px = ((sy0 + (sy1 - sy0) * (k >> 1) / 2) * width + sx0 + (sx1 - sx0) * (k & 1) / 2) * 4;
                    b += frame[px] as u32;
                    g += frame[px + 1] as u32;
                    r += frame[px + 2] as u32;
                }
                let o = (y * BLUR_WIDTH + x) * 4;
                small[o..o + 4].copy_from_slice(&[(b / 4) as u8, (g / 4) as u8, (r / 4) as u8, 255]);
            }
        }
        // Três borrões de caixa (raio 2) em cada direção ≈ borrão gaussiano forte.
        for _ in 0..3 {
            box_blur(&self.small, &mut self.small_temp, BLUR_WIDTH, small_height, true);
            box_blur(&self.small_temp, &mut self.small, BLUR_WIDTH, small_height, false);
        }
    }

    /// Compõe: onde a máscara diz "pessoa" o quadro fica como está; no resto entra o fundo (borrado ou imagem).
    fn composite(&self, frame: &mut [u8], width: usize, height: usize, mode: CameraEffectMode) {
        let small_height = self.small.len() / (BLUR_WIDTH * 4);
        let image = if mode == CameraEffectMode::Image { self.image.as_deref() } else { None };
        let grid = Grid { mask: &self.mask, x0: &self.x0, xf: &self.xf, y0: &self.y0, yf: &self.yf, small: &self.small };
        let rows: Vec<(usize, &mut [u8])> = frame[..width * height * 4].chunks_mut(width * 4).enumerate().collect();
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(4);
        let per = rows.len().div_ceil(workers);
        let mut rows = rows;
        std::thread::scope(|scope| {
            while !rows.is_empty() {
                let part: Vec<_> = rows.drain(..per.min(rows.len())).collect();
                let grid = &grid;
                scope.spawn(move || {
                    for (y, row) in part {
                        grid.composite_row(row, y, width, height, small_height, image);
                    }
                });
            }
        });
    }

}

/// O que a composição lê (partilhado entre as threads).
struct Grid<'a> {
    mask: &'a [f32],
    x0: &'a [usize],
    xf: &'a [f32],
    y0: &'a [usize],
    yf: &'a [f32],
    small: &'a [u8],
}

impl Grid<'_> {
    fn composite_row(&self, row: &mut [u8], y: usize, width: usize, height: usize, small_height: usize, image: Option<&[u8]>) {
        let m = self.mask;
        let top = self.y0[y] * SIDE;
        let bottom = top + SIDE;
        let fy = self.yf[y];
        let (sy0, syf) = split(position(y, small_height, height, small_height));
        let s = self.small;
        for x in 0..width {
            let i = self.x0[x];
            let fx = self.xf[x];
            let mut a = (m[top + i] * (1.0 - fx) + m[top + i + 1] * fx) * (1.0 - fy) + (m[bottom + i] * (1.0 - fx) + m[bottom + i + 1] * fx) * fy;
            // Curva que firma o miolo e suaviza só a borda (a máscara do modelo é macia demais).
            a = if a <= 0.25 {
                0.0
            } else if a >= 0.75 {
                1.0
            } else {
                (a - 0.25) * 2.0
            };
            a = a * a * (3.0 - 2.0 * a);
            if a >= 0.995 {
                continue;
            }
            let (b0, g0, r0) = match image {
                Some(image) => {
                    let q = (y * width + x) * 4;
                    (image[q], image[q + 1], image[q + 2])
                }
                None => {
                    let (ix, fxs) = split(position(x, BLUR_WIDTH, width, BLUR_WIDTH));
                    let p00 = (sy0 * BLUR_WIDTH + ix) * 4;
                    let p01 = p00 + 4;
                    let p10 = p00 + BLUR_WIDTH * 4;
                    let p11 = p10 + 4;
                    let mix = |c: usize| {
                        ((s[p00 + c] as f32 * (1.0 - fxs) + s[p01 + c] as f32 * fxs) * (1.0 - syf) + (s[p10 + c] as f32 * (1.0 - fxs) + s[p11 + c] as f32 * fxs) * syf) as u8
                    };
                    (mix(0), mix(1), mix(2))
                }
            };
            let p = x * 4;
            row[p] = (b0 as f32 + (row[p] as i32 - b0 as i32) as f32 * a) as u8;
            row[p + 1] = (g0 as f32 + (row[p + 1] as i32 - g0 as i32) as f32 * a) as u8;
            row[p + 2] = (r0 as f32 + (row[p + 2] as i32 - r0 as i32) as f32 * a) as u8;
        }
    }
}

/// `Math.Clamp((v + 0.5f) * scale / size - 0.5f, 0, limit - 1.001f)` do C#.
fn position(v: usize, scale: usize, size: usize, limit: usize) -> f32 {
    ((v as f32 + 0.5) * scale as f32 / size as f32 - 0.5).clamp(0.0, limit as f32 - 1.001)
}

fn split(p: f32) -> (usize, f32) {
    let i = p as usize;
    (i, p - i as f32)
}

fn box_blur(source: &[u8], target: &mut [u8], width: usize, height: usize, horizontal: bool) {
    const RADIUS: i32 = 2;
    for y in 0..height {
        for x in 0..width {
            let (mut b, mut g, mut r) = (0u32, 0u32, 0u32);
            for d in -RADIUS..=RADIUS {
                let (sx, sy) = if horizontal {
                    ((x as i32 + d).clamp(0, width as i32 - 1) as usize, y)
                } else {
                    (x, (y as i32 + d).clamp(0, height as i32 - 1) as usize)
                };
                let p = (sy * width + sx) * 4;
                b += source[p] as u32;
                g += source[p + 1] as u32;
                r += source[p + 2] as u32;
            }
            let o = (y * width + x) * 4;
            target[o..o + 4].copy_from_slice(&[(b / 5) as u8, (g / 5) as u8, (r / 5) as u8, 255]);
        }
    }
}
