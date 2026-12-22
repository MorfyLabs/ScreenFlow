//! A conexão de quem assiste: jitter de chegada, o pior caso entre os viewers e o aviso de conexão ruim. Porta de
//! `Media/JitterEstimator.cs`, `Media/LinkAggregator.cs` e `Media/LinkQuality.cs`.

use crate::adaptive::NetworkSample;
use crate::fmt;
use screenflow_protocol::control::Stats;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use uuid::Uuid;

/// Jitter de chegada como na RFC 3550 (6.4.1): D = (chegada − anterior) − (timestamp − anterior); J += (|D| − J) / 16.
#[derive(Default)]
pub struct JitterEstimator {
    jitter_us: AtomicU64,
    last: Option<(i64, i64)>,
}

/// Uma diferença acima disso é reinício do stream ou salto de relógio, não jitter.
const RESET_ABOVE_US: i64 = 1_000_000;

impl JitterEstimator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Jitter atual em milissegundos (pode ser lido de outra thread).
    pub fn jitter_ms(&self) -> f64 {
        f64::from_bits(self.jitter_us.load(Ordering::Relaxed)) / 1000.0
    }

    /// Acrescenta um pacote: chegada no relógio local e o timestamp de captura do host, em microssegundos.
    pub fn add(&mut self, arrival_us: i64, timestamp_us: i64) {
        let Some((last_arrival, last_timestamp)) = self.last.replace((arrival_us, timestamp_us)) else { return };
        let transit_delta = arrival_us.wrapping_sub(last_arrival).wrapping_sub(timestamp_us.wrapping_sub(last_timestamp));
        let magnitude = transit_delta.wrapping_abs();
        if !(0..=RESET_ABOVE_US).contains(&magnitude) {
            return;
        }
        let jitter = f64::from_bits(self.jitter_us.load(Ordering::Relaxed));
        let jitter = jitter + (magnitude as f64 - jitter) / 16.0;
        self.jitter_us.store(jitter.to_bits(), Ordering::Relaxed);
    }
}

/// (1.7.6) Como está a conexão de quem assiste, para o aviso "AO VIVO" de quem transmite.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinkQuality {
    pub loss_percent: f64,
    pub ping_ms: f64,
}

/// Perda a partir da qual aparece (abaixo disso o FEC recupera sem ninguém notar).
pub const LOSS_THRESHOLD_PERCENT: f64 = 0.5;
/// O ping (ida e volta) acima do qual aparece.
pub const PING_THRESHOLD_MS: f64 = 100.0;

impl LinkQuality {
    pub fn loss_high(&self) -> bool {
        self.loss_percent >= LOSS_THRESHOLD_PERCENT
    }

    pub fn ping_high(&self) -> bool {
        self.ping_ms > PING_THRESHOLD_MS
    }

    /// Tem algo a mostrar (perdendo pacotes ou com o ping alto).
    pub fn poor(&self) -> bool {
        self.loss_high() || self.ping_high()
    }

    /// Vermelho quando a perda é grande ou o ping passa de 250 ms; senão amarelo.
    pub fn severe(&self) -> bool {
        self.loss_percent >= 3.0 || self.ping_ms > 250.0
    }

    /// "2,3% perda" e, com o ping alto, "· 134 ms". Vazio quando está tudo bem.
    pub fn describe(&self) -> String {
        if !self.poor() {
            return String::new();
        }
        let loss = format!("{}% perda", fmt::one_decimal(fmt::round_to(self.loss_percent, 1)));
        if self.ping_high() { format!("{loss} · {} ms", fmt::whole(self.ping_ms)) } else { loss }
    }

    /// De uma taxa de perda (0 a 1) e um ping em ms.
    pub fn from(loss_rate: f64, round_trip_ms: f64) -> Self {
        LinkQuality {
            loss_percent: if loss_rate.is_finite() { fmt::clamp(loss_rate, 0.0, 1.0) * 100.0 } else { 0.0 },
            ping_ms: if round_trip_ms.is_finite() { fmt::max(0.0, round_trip_ms) } else { 0.0 },
        }
    }
}

/// Amostra mais velha que isso é ignorada.
pub const MAX_SAMPLE_AGE: Duration = Duration::from_secs(3);

struct Link {
    stats: Stats,
    at: Duration,
    baseline_rtt: f64,
    rtt_excess: f64,
}

/// Junta as estatísticas de todos os viewers no pior caso que o controle adaptativo usa, com a linha de base de RTT de
/// cada um (só o excesso sobre o RTT normal do próprio viewer conta).
#[derive(Default)]
pub struct LinkAggregator {
    links: Mutex<HashMap<Uuid, Link>>,
}

impl LinkAggregator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn count(&self) -> usize {
        self.links.lock().unwrap().len()
    }

    /// Linha de base de RTT do viewer, ou NaN se ainda não mandou nada.
    pub fn baseline_rtt(&self, viewer: Uuid) -> f64 {
        self.links.lock().unwrap().get(&viewer).map_or(f64::NAN, |l| l.baseline_rtt)
    }

    /// Uma estatística nova de um viewer, recebida em `now` (relógio monotônico).
    pub fn report(&self, viewer: Uuid, stats: &Stats, now: Duration) {
        let mut links = self.links.lock().unwrap();
        let link = links.entry(viewer).or_insert_with(|| Link { stats: Stats::default(), at: Duration::ZERO, baseline_rtt: f64::NAN, rtt_excess: 0.0 });
        if link.baseline_rtt.is_nan() || stats.round_trip_ms < link.baseline_rtt {
            link.baseline_rtt = stats.round_trip_ms;
        } else {
            link.baseline_rtt = link.baseline_rtt * 0.98 + stats.round_trip_ms * 0.02;
        }
        link.rtt_excess = stats.round_trip_ms - link.baseline_rtt;
        link.stats = stats.clone();
        link.at = now;
    }

    pub fn remove(&self, viewer: Uuid) {
        self.links.lock().unwrap().remove(&viewer);
    }

    /// O pior caso entre os viewers de `active` com amostra recente, ou nada sem nenhum.
    pub fn worst(&self, now: Duration, active: impl IntoIterator<Item = Uuid>, sent_fps: f64, sent_kbps_per_viewer: f64) -> Option<NetworkSample> {
        let (mut loss, mut rtt, mut excess, mut jitter) = (0.0, 0.0, f64::MIN, 0.0);
        let (mut received, mut decode) = (f64::MAX, f64::MAX);
        let mut any = false;
        let links = self.links.lock().unwrap();
        for id in active {
            let Some(link) = links.get(&id) else { continue };
            if now.saturating_sub(link.at) > MAX_SAMPLE_AGE {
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
