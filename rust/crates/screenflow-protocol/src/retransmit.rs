//! Retransmissão seletiva do lado de quem transmite. Porta de `RetransmitBudget.cs` e `RetransmitCache.cs`.
//! Sem trava interna: quem usa de várias threads põe num `Mutex`.

use crate::media::{MediaChunk, MediaPacketType};
use std::collections::{HashMap, VecDeque};
use std::time::Duration;

/// Diferença em segundos, que pode ser negativa, contada como o `TimeSpan.TotalSeconds` do .NET (ticks de 100 ns
/// divididos por 10⁷), para dar o mesmo double que a versão em C#.
pub(crate) fn seconds_between(now: Duration, before: Duration) -> f64 {
    let ticks = (now.as_nanos() / 100) as i128 - (before.as_nanos() / 100) as i128;
    ticks as f64 / 10_000_000.0
}

/// Orçamento de retransmissão de um viewer (balde de fichas). Cada NACK custa o tamanho dos pacotes que pede de volta;
/// o balde enche a uma fração do bitrate do stream (25% por padrão) e guarda meio segundo de saldo.
#[derive(Clone, Debug)]
pub struct RetransmitBudget {
    share: f64,
    tokens: f64,
    last: Duration,
    pub allowed_bytes: i64,
    pub dropped_bytes: i64,
    pub dropped_packets: i64,
}

impl Default for RetransmitBudget {
    fn default() -> Self {
        Self::new(Self::DEFAULT_SHARE)
    }
}

impl RetransmitBudget {
    pub const DEFAULT_SHARE: f64 = 0.25;
    pub const MIN_BYTES_PER_SECOND: f64 = 125_000.0;
    pub const BURST_SECONDS: f64 = 0.5;
    pub const MIN_BURST_BYTES: f64 = 64.0 * 1024.0;

    pub fn new(share: f64) -> Self {
        Self { share: share.clamp(0.01, 1.0), tokens: -1.0, last: Duration::ZERO, allowed_bytes: 0, dropped_bytes: 0, dropped_packets: 0 }
    }

    pub fn rate_for(&self, stream_kbps: i32) -> f64 {
        Self::MIN_BYTES_PER_SECOND.max(stream_kbps as f64 * 1000.0 / 8.0 * self.share)
    }

    /// Tenta gastar `bytes`. Falso: estourou, descarte o pedido.
    pub fn try_take(&mut self, bytes: i32, now: Duration, stream_kbps: i32) -> bool {
        let rate = self.rate_for(stream_kbps);
        let capacity = Self::MIN_BURST_BYTES.max(rate * Self::BURST_SECONDS);
        if self.tokens < 0.0 {
            self.tokens = capacity; // primeiro uso: balde cheio
        } else {
            let elapsed = seconds_between(now, self.last);
            if elapsed > 0.0 {
                self.tokens = capacity.min(self.tokens + elapsed * rate);
            }
        }
        self.last = now;
        if self.tokens >= bytes as f64 {
            self.tokens -= bytes as f64;
            self.allowed_bytes += bytes as i64;
            return true;
        }
        self.dropped_bytes += bytes as i64;
        self.dropped_packets += 1;
        false
    }
}

/// Guarda os pacotes de dados dos últimos frames para atender NACKs.
#[derive(Debug)]
pub struct RetransmitCache {
    capacity_frames: usize,
    data_type: MediaPacketType,
    frames: HashMap<u32, Vec<MediaChunk>>,
    order: VecDeque<u32>,
}

impl RetransmitCache {
    pub fn new(capacity_frames: usize, data_type: MediaPacketType) -> Self {
        Self { capacity_frames, data_type, frames: HashMap::new(), order: VecDeque::new() }
    }

    /// Guarda os pacotes de dados de um frame (a paridade não: o NACK pede dados). O primeiro que chega fica.
    pub fn store<'a>(&mut self, frame_id: u32, chunks: impl IntoIterator<Item = &'a MediaChunk>) {
        let mut data: Vec<MediaChunk> = chunks.into_iter().filter(|c| c.header.kind == self.data_type).cloned().collect();
        if data.windows(2).any(|w| w[1].header.index < w[0].header.index) {
            data.sort_by_key(|c| c.header.index);
        }
        if let std::collections::hash_map::Entry::Vacant(entry) = self.frames.entry(frame_id) {
            entry.insert(data);
            self.order.push_back(frame_id);
        }
        while self.order.len() > self.capacity_frames {
            if let Some(old) = self.order.pop_front() {
                self.frames.remove(&old);
            }
        }
    }

    /// Os pacotes pedidos. Sem índices, o frame inteiro (o viewer não recebeu nada dele).
    pub fn lookup(&self, frame_id: u32, indices: &[u16]) -> Vec<MediaChunk> {
        let Some(chunks) = self.frames.get(&frame_id) else { return Vec::new() };
        if indices.is_empty() {
            return chunks.clone();
        }
        indices
            .iter()
            .filter_map(|&index| chunks.get(index as usize).filter(|c| c.header.index == index).cloned())
            .collect()
    }
}

impl Default for RetransmitCache {
    fn default() -> Self {
        Self::new(64, MediaPacketType::Video)
    }
}
