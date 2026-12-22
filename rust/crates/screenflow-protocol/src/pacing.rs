//! Ritmo de envio (pacing) de quem transmite. Porta de `SendPacing.cs`: os pacotes de um frame saem espalhados num
//! fluxo constante, bem acima do bitrate médio, para não encher a fila do adaptador e perder vários seguidos.

use crate::retransmit::seconds_between;
use std::collections::VecDeque;
use std::time::Duration;

pub const FLOOR_MBPS: f64 = 30.0;
pub const HEADROOM: f64 = 3.0;
/// Nenhum pacote de vídeo espera mais que isso na fila.
pub const MAX_QUEUE_DELAY: Duration = Duration::from_millis(50);
/// Retransmissões têm pressa: saem em até 10 ms.
pub const MAX_URGENT_DELAY: Duration = Duration::from_millis(10);

/// Ritmo em bytes por segundo para `average_mbps` de mídia (somando todos). Com o upload conhecido, até 90% dele, mas
/// nunca abaixo de 1,5 vez a média.
pub fn rate_bytes_per_second(average_mbps: f64, upload_mbps: f64) -> f64 {
    let mut mbps = (average_mbps * HEADROOM).max(FLOOR_MBPS);
    if upload_mbps > 0.0 {
        mbps = mbps.min((upload_mbps * 0.9).max(average_mbps * 1.5));
    }
    mbps.max(1.0) * 1_000_000.0 / 8.0
}

/// Balde de fichas do ritmo: pode mandar enquanto o saldo é positivo.
#[derive(Clone, Debug)]
pub struct PacingBudget {
    tokens: f64,
    last: Duration,
    pub bytes_per_second: f64,
}

impl PacingBudget {
    pub fn new(bytes_per_second: f64, now: Duration) -> Self {
        let mut budget = Self { tokens: 0.0, last: now, bytes_per_second };
        budget.tokens = budget.burst_bytes();
        budget
    }

    /// O que pode sair de uma vez: 2 ms do ritmo, e pelo menos 4 pacotes.
    pub fn burst_bytes(&self) -> f64 {
        (4.0 * 1200.0f64).max(self.bytes_per_second * 0.002)
    }

    pub fn can_send(&self) -> bool {
        self.tokens > 0.0
    }

    pub fn refill(&mut self, now: Duration, rate: f64) {
        let elapsed = seconds_between(now, self.last);
        self.last = now;
        if elapsed <= 0.0 {
            return;
        }
        self.tokens = self.burst_bytes().max(rate * 0.002).min(self.tokens + elapsed * rate);
    }

    pub fn consume(&mut self, bytes: i32) {
        self.tokens -= bytes as f64;
    }

    pub fn wait(&self, rate: f64) -> Duration {
        if self.tokens > 0.0 { Duration::ZERO } else { from_seconds((1.0 - self.tokens) / rate.max(1.0)) }
    }
}

/// `TimeSpan.FromSeconds` do .NET: ticks de 100 ns, cortando a fração.
fn from_seconds(seconds: f64) -> Duration {
    let ticks = (seconds * 10_000_000.0).max(0.0) as u64; // trunca, como o .NET
    Duration::from_nanos(ticks * 100)
}

/// Fila do ritmo: retransmissões na frente e os frames atrás, em ordem. Se algum frame passaria do prazo no ritmo
/// normal, a fila acelera só o necessário.
#[derive(Debug)]
pub struct PacedQueue<T> {
    urgent: VecDeque<(T, i32)>,
    media: VecDeque<(T, i32)>,
    bursts: VecDeque<(i64, Duration)>,
    budget: PacingBudget,
    media_enqueued: i64,
    media_sent: i64,
    urgent_bytes: i64,
    urgent_deadline: Duration,
}

impl<T> PacedQueue<T> {
    /// Quantas vezes o ritmo normal as retransmissões podem usar para cumprir o prazo delas.
    pub const URGENT_BOOST: f64 = 3.0;

    pub fn new(bytes_per_second: f64, now: Duration) -> Self {
        Self {
            urgent: VecDeque::new(), media: VecDeque::new(), bursts: VecDeque::new(), budget: PacingBudget::new(bytes_per_second, now),
            media_enqueued: 0, media_sent: 0, urgent_bytes: 0, urgent_deadline: Duration::ZERO,
        }
    }

    pub fn bytes_per_second(&self) -> f64 {
        self.budget.bytes_per_second
    }

    pub fn set_bytes_per_second(&mut self, value: f64) {
        self.budget.bytes_per_second = value;
    }

    pub fn urgent_bytes(&self) -> i64 {
        self.urgent_bytes
    }

    pub fn queued_bytes(&self) -> i64 {
        self.urgent_bytes + self.media_enqueued - self.media_sent
    }

    pub fn count(&self) -> usize {
        self.urgent.len() + self.media.len()
    }

    /// Um frame (os pacotes dele para todos os viewers), que precisa sair até `now + MAX_QUEUE_DELAY`.
    pub fn enqueue_burst(&mut self, items: impl IntoIterator<Item = (T, i32)>, now: Duration) {
        let before = self.media_enqueued;
        for (item, bytes) in items {
            self.media.push_back((item, bytes));
            self.media_enqueued += bytes as i64;
        }
        if self.media_enqueued > before {
            self.bursts.push_back((self.media_enqueued, now + MAX_QUEUE_DELAY));
        }
    }

    pub fn enqueue_urgent(&mut self, item: T, bytes: i32, now: Duration) {
        if self.urgent.is_empty() {
            self.urgent_deadline = now + MAX_URGENT_DELAY;
        }
        self.urgent.push_back((item, bytes));
        self.urgent_bytes += bytes as i64;
    }

    /// Descarta as retransmissões mais antigas até as urgentes caberem em `max_bytes`.
    pub fn trim_urgent_to(&mut self, max_bytes: i64) -> usize {
        let mut dropped = 0;
        while self.urgent_bytes > max_bytes {
            let Some((_, bytes)) = self.urgent.pop_front() else { break };
            self.urgent_bytes -= bytes as i64;
            dropped += 1;
        }
        dropped
    }

    /// Descarta os frames mais antigos até a fila caber em `max_bytes` (o envio travou).
    pub fn trim_to(&mut self, max_bytes: i64) -> usize {
        let mut dropped = 0;
        while self.queued_bytes() > max_bytes {
            let Some((_, bytes)) = self.media.pop_front() else { break };
            self.media_sent += bytes as i64;
            dropped += 1;
        }
        self.forget_sent_bursts();
        dropped
    }

    /// O ritmo de agora: o normal, ou mais rápido se algum frame (ou a retransmissão) não cumpriria o prazo.
    pub fn required_rate(&self, now: Duration) -> f64 {
        let mut rate = self.budget.bytes_per_second;
        let boost = Self::URGENT_BOOST * self.budget.bytes_per_second;
        if self.urgent_bytes > 0 {
            rate = rate.max((self.urgent_bytes as f64 / remaining(self.urgent_deadline, now)).min(boost));
        }
        for &(end, deadline) in &self.bursts {
            let left = remaining(deadline, now);
            let urgent_ahead = (self.urgent_bytes as f64).min(boost * left);
            rate = rate.max((urgent_ahead + end as f64 - self.media_sent as f64) / left);
        }
        rate
    }

    /// Tira da fila o que pode sair agora.
    pub fn take(&mut self, now: Duration, batch: &mut Vec<T>) {
        if self.count() == 0 {
            let rate = self.budget.bytes_per_second;
            self.budget.refill(now, rate);
            return;
        }
        let rate = self.required_rate(now);
        self.budget.refill(now, rate);
        while self.budget.can_send() {
            if let Some((item, bytes)) = self.urgent.pop_front() {
                self.urgent_bytes -= bytes as i64;
                self.budget.consume(bytes);
                batch.push(item);
            } else if let Some((item, bytes)) = self.media.pop_front() {
                self.media_sent += bytes as i64;
                self.budget.consume(bytes);
                batch.push(item);
            } else {
                break;
            }
        }
        self.forget_sent_bursts();
    }

    /// Quanto esperar até o próximo envio (`None`: fila vazia, espera sem fim).
    pub fn wait(&self, now: Duration) -> Option<Duration> {
        if self.count() == 0 { None } else { Some(self.budget.wait(self.required_rate(now))) }
    }

    fn forget_sent_bursts(&mut self) {
        while let Some(&(end, _)) = self.bursts.front() {
            if end > self.media_sent {
                break;
            }
            self.bursts.pop_front();
        }
    }
}

fn remaining(deadline: Duration, now: Duration) -> f64 {
    seconds_between(deadline, now).max(0.001)
}
