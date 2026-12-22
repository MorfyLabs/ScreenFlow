//! O que a sessão manda para o player: os quadros (só o mais novo interessa) e os avisos. As chamadas vêm das threads da
//! sessão; a tela lê no próximo desenho.

use egui::{ColorImage, Color32, Context, ViewportId};
use screenflow_ffmpeg::video::SharedFrame;
use screenflow_session::viewer::ViewerEvent;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Quantas imagens ficam guardadas para usar de novo (uma na tela, uma esperando e uma sendo escrita).
const POOL: usize = 3;

#[derive(Default)]
struct Slot {
    latest: Option<Arc<ColorImage>>,
    pool: Vec<Arc<ColorImage>>,
    last: Option<Instant>,
}

/// Um caminho de imagem (a tela ou a câmera).
#[derive(Default)]
pub struct Pictures {
    slot: Mutex<Slot>,
}

impl Pictures {
    /// A imagem mais nova que ainda não foi mostrada.
    pub fn take(&self) -> Option<Arc<ColorImage>> {
        lock(&self.slot).latest.take()
    }

    /// Guarda o quadro (BGRA) como o mais novo. Devolve se ele vai para a tela.
    fn put(&self, frame: &SharedFrame, min_gap: Option<Duration>) -> bool {
        let now = Instant::now();
        let mut image = {
            let mut slot = lock(&self.slot);
            if let (Some(gap), Some(last)) = (min_gap, slot.last)
                && now - last < gap
            {
                return false;
            }
            slot.last = Some(now);
            let free = slot.pool.iter().position(|image| Arc::strong_count(image) == 1);
            free.map(|index| slot.pool.swap_remove(index)).unwrap_or_default()
        };
        {
            let frame = lock(frame);
            let (width, height, stride) = (frame.width.max(0) as usize, frame.height.max(0) as usize, frame.stride.max(0) as usize);
            if width == 0 || height == 0 || stride < width * 4 || frame.pixels.len() < stride * (height - 1) + width * 4 {
                return false;
            }
            if image.resolution() != [width, height] || Arc::get_mut(&mut image).is_none() {
                image = Arc::new(ColorImage::new([width, height], vec![Color32::BLACK; width * height]));
            }
            let Some(target) = Arc::get_mut(&mut image) else { return false };
            for (row, line) in target.pixels_mut().chunks_exact_mut(width).zip(frame.pixels.chunks(stride)) {
                for (pixel, bgra) in row.iter_mut().zip(line.as_chunks::<4>().0) {
                    *pixel = Color32::from_rgb(bgra[2], bgra[1], bgra[0]);
                }
            }
        }
        let mut slot = lock(&self.slot);
        if slot.pool.len() < POOL {
            slot.pool.push(image.clone());
        }
        slot.latest = Some(image);
        true
    }
}

pub struct Feed {
    ctx: Context,
    pub screen: Pictures,
    pub camera: Pictures,
    events: Mutex<Vec<ViewerEvent>>,
    /// Quantos quadros por segundo desenhar no máximo (0: todos). Com várias transmissões abertas, desenhar todas
    /// inteiras pesaria no PC.
    limit: AtomicU32,
}

impl Feed {
    pub fn new(ctx: &Context) -> Self {
        Feed { ctx: ctx.clone(), screen: Pictures::default(), camera: Pictures::default(), events: Mutex::default(), limit: AtomicU32::new(0) }
    }

    pub fn set_limit(&self, fps: u32) {
        self.limit.store(fps, Ordering::Relaxed);
    }

    /// Recebe da sessão.
    pub fn push(&self, event: ViewerEvent) {
        let wanted = match &event {
            ViewerEvent::Frame(frame) => {
                let limit = self.limit.load(Ordering::Relaxed);
                // Um pouco menos que o intervalo exato: a rede não entrega em passo certo.
                let gap = (limit > 0).then(|| Duration::from_secs_f64(0.9 / f64::from(limit)));
                self.screen.put(frame, gap)
            }
            ViewerEvent::CameraFrame(frame) => self.camera.put(frame, None),
            _ => {
                lock(&self.events).push(event);
                true
            }
        };
        if wanted {
            self.ctx.request_repaint_of(ViewportId::ROOT);
        }
    }

    pub fn take_events(&self) -> Vec<ViewerEvent> {
        std::mem::take(&mut lock(&self.events))
    }
}
