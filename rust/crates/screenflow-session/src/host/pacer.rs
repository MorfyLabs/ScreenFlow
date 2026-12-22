//! O ritmo de envio (`HostSession.Pacing.cs`): os pacotes de vídeo e da câmera saem por uma fila com ritmo
//! ([`PacedQueue`]); a retransmissão (NACK) passa na frente de tudo. O áudio vai direto: são pacotes pequenos, a cada 10
//! ou 20 ms, que não formam rajada.

use super::viewer::RemoteViewer;
use super::{lock, ViewerState};
use crate::{tick_ms, Signal};
use screenflow_net::sender::MediaSender;
use screenflow_protocol::clock::now_us;
use screenflow_protocol::media::{MediaChunk, MediaHeader};
use screenflow_protocol::pacing::PacedQueue;
use screenflow_room::log;
use screenflow_security::cipher::TAG_SIZE;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const PACKET_OVERHEAD: i32 = (MediaHeader::SIZE + TAG_SIZE + 28) as i32; // + IP/UDP
const MAX_QUEUED_BYTES: i64 = 48 * 1024 * 1024;
/// Teto da fila urgente (retransmissões): 4 MB, uns 3 frames 4K inteiros. Passou, apaga as mais antigas.
const MAX_URGENT_BYTES: i64 = 4 * 1024 * 1024;

struct Item {
    viewer: Arc<RemoteViewer>,
    chunks: Arc<Vec<MediaChunk>>,
    index: usize,
    retransmit: bool,
}

pub(crate) struct Pacer {
    sender: Arc<MediaSender>,
    queue: Mutex<PacedQueue<Item>>,
    work: Signal,
    stopped: AtomicBool,
    last_urgent_log_ms: AtomicI64,
    thread: Mutex<Option<JoinHandle<()>>>,
}

fn now() -> Duration {
    Duration::from_micros(now_us().max(0) as u64)
}

impl Pacer {
    pub fn start(sender: Arc<MediaSender>, bytes_per_second: f64) -> Arc<Self> {
        let pacer = Arc::new(Self {
            sender,
            queue: Mutex::new(PacedQueue::new(bytes_per_second, now())),
            work: Signal::new(),
            stopped: AtomicBool::new(false),
            last_urgent_log_ms: AtomicI64::new(0),
            thread: Mutex::new(None),
        });
        let running = pacer.clone();
        let thread = std::thread::Builder::new().name("ScreenFlow ritmo de envio".into()).spawn(move || running.run()).expect("thread do ritmo de envio");
        *lock(&pacer.thread) = Some(thread);
        pacer
    }

    pub fn set_bytes_per_second(&self, value: f64) {
        lock(&self.queue).set_bytes_per_second(value);
    }

    /// O pacote i vai para cada pessoa antes do pacote i + 1: ninguém espera o frame inteiro dos outros.
    pub fn enqueue_frame(&self, sends: &[(Arc<RemoteViewer>, Arc<Vec<MediaChunk>>)]) {
        let Some(longest) = sends.iter().map(|s| s.1.len()).max() else { return };
        let mut items = Vec::with_capacity(longest * sends.len());
        for index in 0..longest {
            for (viewer, chunks) in sends {
                if let Some(chunk) = chunks.get(index) {
                    let bytes = chunk.payload.len() as i32 + PACKET_OVERHEAD;
                    items.push((Item { viewer: viewer.clone(), chunks: chunks.clone(), index, retransmit: false }, bytes));
                }
            }
        }
        let dropped = {
            let mut queue = lock(&self.queue);
            queue.enqueue_burst(items, now());
            queue.trim_to(MAX_QUEUED_BYTES)
        };
        if dropped > 0 {
            log::warn(&format!("Ritmo de envio: {dropped} pacotes antigos descartados (o envio travou)."));
        }
        self.work.set();
    }

    pub fn enqueue_retransmission(&self, viewer: &Arc<RemoteViewer>, chunks: Vec<MediaChunk>) {
        let chunks = Arc::new(chunks);
        let dropped = {
            let mut queue = lock(&self.queue);
            let now = now();
            for (index, chunk) in chunks.iter().enumerate() {
                let item = Item { viewer: viewer.clone(), chunks: chunks.clone(), index, retransmit: true };
                queue.enqueue_urgent(item, chunk.payload.len() as i32 + PACKET_OVERHEAD, now);
            }
            queue.trim_urgent_to(MAX_URGENT_BYTES)
        };
        if dropped > 0 && tick_ms() - self.last_urgent_log_ms.load(Ordering::Relaxed) > 5000 {
            self.last_urgent_log_ms.store(tick_ms(), Ordering::Relaxed);
            log::warn(&format!(
                "Ritmo de envio: {dropped} retransmissões antigas descartadas (fila urgente acima de {} MB).",
                MAX_URGENT_BYTES / 1024 / 1024
            ));
        }
        self.work.set();
    }

    fn run(&self) {
        let mut batch: Vec<Item> = Vec::with_capacity(64);
        while !self.stopped.load(Ordering::SeqCst) {
            let wait = {
                let mut queue = lock(&self.queue);
                let now = now();
                queue.take(now, &mut batch);
                queue.wait(now)
            };
            for item in batch.drain(..) {
                let viewer = &item.viewer;
                if viewer.state() != ViewerState::Streaming || viewer.is_kicked() {
                    continue;
                }
                // O servidor (1.4.1) tem um socket próprio, que sai pela rede que chega nele.
                viewer.send_chunk(&self.sender, &item.chunks[item.index], item.retransmit);
            }
            match wait {
                None => {
                    self.work.wait(Duration::from_millis(250));
                }
                Some(wait) if wait >= Duration::from_millis(1) => {
                    self.work.wait(wait);
                }
                Some(wait) if wait > Duration::ZERO => std::thread::yield_now(),
                Some(_) => {}
            }
        }
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.work.set();
        if let Some(thread) = lock(&self.thread).take() {
            let _ = thread.join();
        }
    }
}
