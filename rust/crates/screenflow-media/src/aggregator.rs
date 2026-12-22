//! Junta as estatísticas de todos os espectadores no pior caso que o controle adaptativo usa (`LinkAggregator.cs`).
//! Descarta amostras velhas (um espectador que parou de mandar não pode prender o alvo numa medida de 10 segundos atrás)
//! e guarda a linha de base de RTT de cada um: um espectador longe (150 ms) não parece congestionado ao lado de um perto
//! (10 ms); só o excesso sobre o RTT normal do próprio espectador conta. Quem transmite vendo a própria tela não entra.

use crate::adaptive::NetworkSample;
use crate::fmt;
use screenflow_protocol::control::Stats;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;
use uuid::Uuid;

/// Amostra mais velha que isso é ignorada.
pub const MAX_SAMPLE_AGE: Duration = Duration::from_secs(3);

struct Link {
    stats: Stats,
    at: Duration,
    baseline_rtt: f64,
    rtt_excess: f64,
}

#[derive(Default)]
pub struct LinkAggregator {
    links: Mutex<HashMap<Uuid, Link>>,
}

impl LinkAggregator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Quantos espectadores têm estatística guardada.
    pub fn count(&self) -> usize {
        self.links.lock().unwrap().len()
    }

    /// A linha de base de RTT do espectador, ou NaN se ainda não mandou nada.
    pub fn baseline_rtt(&self, viewer: Uuid) -> f64 {
        self.links.lock().unwrap().get(&viewer).map(|l| l.baseline_rtt).unwrap_or(f64::NAN)
    }

    /// Uma estatística nova de um espectador, recebida em `now`.
    pub fn report(&self, viewer: Uuid, stats: Stats, now: Duration) {
        let mut links = self.links.lock().unwrap();
        let link = links.entry(viewer).or_insert_with(|| Link { stats: Stats::default(), at: Duration::ZERO, baseline_rtt: f64::NAN, rtt_excess: 0.0 });
        // O mínimo vira a base; acima dele a base sobe devagar (a rede de casa muda de RTT ao longo do dia).
        if link.baseline_rtt.is_nan() || stats.round_trip_ms < link.baseline_rtt {
            link.baseline_rtt = stats.round_trip_ms;
        } else {
            link.baseline_rtt = link.baseline_rtt * 0.98 + stats.round_trip_ms * 0.02;
        }
        link.rtt_excess = stats.round_trip_ms - link.baseline_rtt;
        link.stats = stats;
        link.at = now;
    }

    pub fn remove(&self, viewer: Uuid) {
        self.links.lock().unwrap().remove(&viewer);
    }

    /// O pior caso entre os espectadores de `active` com amostra recente, ou `None` sem nenhum. `sent_fps`: quadros por
    /// segundo que o host codificou; `sent_kbps_per_viewer`: o que mandou para cada um no último segundo (0: não sabe).
    pub fn worst(&self, now: Duration, active: impl IntoIterator<Item = Uuid>, sent_fps: f64, sent_kbps_per_viewer: f64) -> Option<NetworkSample> {
        let (mut loss, mut rtt, mut excess, mut jitter) = (0.0, 0.0, f64::MIN, 0.0);
        let (mut received, mut decode) = (f64::MAX, f64::MAX);
        let mut any = false;
        let links = self.links.lock().unwrap();
        for id in active {
            let Some(link) = links.get(&id) else { continue };
            // `now - at > 3 s`, com o tempo podendo voltar (a diferença negativa nunca passa do limite).
            if now.checked_sub(link.at).is_some_and(|age| age > MAX_SAMPLE_AGE) {
                continue;
            }
            any = true;
            let s = &link.stats;
            loss = fmt::max(loss, s.loss_rate);
            rtt = fmt::max(rtt, s.round_trip_ms);
            excess = fmt::max(excess, link.rtt_excess);
            received = fmt::min(received, s.received_kbps);
            decode = fmt::min(decode, s.decode_fps);
            jitter = fmt::max(jitter, s.jitter_ms);
        }
        any.then_some(NetworkSample {
            loss_rate: loss,
            round_trip_ms: rtt,
            received_kbps: received,
            decode_fps: decode,
            sent_fps,
            sent_kbps: sent_kbps_per_viewer,
            jitter_ms: jitter,
            rtt_excess_ms: excess,
        })
    }
}
