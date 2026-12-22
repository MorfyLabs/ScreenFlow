//! Relógio de mídia, sincronia de relógio e taxa em janela de 1 s. Porta de `Media/StreamStats.cs` (`MediaClock`,
//! `ClockSync` e `RateMeter`).

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static ORIGIN: OnceLock<Instant> = OnceLock::new();

/// Relógio monotônico em microssegundos (desde a primeira chamada neste processo).
pub fn now_us() -> i64 {
    ORIGIN.get_or_init(Instant::now).elapsed().as_micros() as i64
}

/// Estima o deslocamento entre o relógio do host e o do viewer (estilo NTP), para medir latência ponta a ponta.
#[derive(Clone, Debug)]
pub struct ClockSync {
    offset_us: f64,
    best_rtt_us: f64,
    round_trip_ms: f64,
}

impl Default for ClockSync {
    fn default() -> Self {
        Self { offset_us: f64::NAN, best_rtt_us: f64::MAX, round_trip_ms: 0.0 }
    }
}

impl ClockSync {
    pub fn round_trip_ms(&self) -> f64 {
        self.round_trip_ms
    }

    pub fn has_estimate(&self) -> bool {
        !self.offset_us.is_nan()
    }

    /// offset = hostTime - viewerTime no instante médio do ping.
    pub fn add_sample(&mut self, viewer_sent_us: i64, host_us: i64, viewer_received_us: i64) {
        let rtt = viewer_received_us.wrapping_sub(viewer_sent_us);
        if rtt < 0 {
            return;
        }
        let rtt_ms = rtt as f64 / 1000.0;
        self.round_trip_ms = if self.round_trip_ms == 0.0 { rtt_ms } else { self.round_trip_ms * 0.8 + rtt_ms * 0.2 };
        let offset = host_us as f64 - (viewer_sent_us as f64 + rtt as f64 / 2.0);
        // Amostras com RTT menor são mais confiáveis; o melhor RTT envelhece devagar.
        self.best_rtt_us *= 1.02;
        if rtt as f64 <= self.best_rtt_us || self.offset_us.is_nan() {
            self.best_rtt_us = rtt as f64;
            self.offset_us = if self.offset_us.is_nan() { offset } else { self.offset_us * 0.5 + offset * 0.5 };
        }
    }

    pub fn host_to_viewer_us(&self, host_us: i64) -> i64 {
        if self.has_estimate() { (host_us as f64 - self.offset_us) as i64 } else { host_us }
    }

    /// O instante local no relógio do host (1.4.1): o servidor responde o ping de quem assiste com a hora do host.
    pub fn viewer_to_host_us(&self, viewer_us: i64) -> i64 {
        if self.has_estimate() { (viewer_us as f64 + self.offset_us) as i64 } else { viewer_us }
    }
}

/// Contador de taxa em janela deslizante de 1 s.
#[derive(Default)]
pub struct RateMeter {
    inner: Mutex<(VecDeque<(i64, i64)>, i64)>,
}

impl RateMeter {
    pub fn add(&self, value: i64, now_us: i64) {
        let mut guard = self.inner.lock().unwrap();
        guard.0.push_back((now_us, value));
        guard.1 += value;
        Self::trim(&mut guard, now_us);
    }

    /// Soma dos valores no último segundo.
    pub fn per_second(&self, now_us: i64) -> i64 {
        let mut guard = self.inner.lock().unwrap();
        Self::trim(&mut guard, now_us);
        guard.1
    }

    fn trim(state: &mut (VecDeque<(i64, i64)>, i64), now_us: i64) {
        while let Some(&(t, v)) = state.0.front() {
            if now_us - t <= 1_000_000 {
                break;
            }
            state.0.pop_front();
            state.1 -= v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_sync_follows_the_host_clock() {
        let mut clock = ClockSync::default();
        assert!(!clock.has_estimate());
        assert_eq!(clock.viewer_to_host_us(500), 500);
        clock.add_sample(1_000, 51_000, 3_000); // rtt 2 ms, host 49 ms à frente
        assert_eq!(clock.round_trip_ms(), 2.0);
        assert_eq!(clock.viewer_to_host_us(10_000), 59_000);
        assert_eq!(clock.host_to_viewer_us(59_000), 10_000);
        clock.add_sample(10_000, 0, 9_000); // rtt negativo: ignorado
        assert_eq!(clock.round_trip_ms(), 2.0);
        clock.add_sample(10_000, 70_000, 14_000); // rtt 4 ms (pior): só a média do RTT muda
        assert!((clock.round_trip_ms() - 2.4).abs() < 1e-9);
        assert_eq!(clock.viewer_to_host_us(10_000), 59_000);
    }

    #[test]
    fn rate_meter_keeps_one_second() {
        let meter = RateMeter::default();
        meter.add(100, 0);
        meter.add(50, 500_000);
        assert_eq!(meter.per_second(1_000_000), 150);
        assert_eq!(meter.per_second(1_000_001), 50);
        assert_eq!(meter.per_second(2_000_000), 0);
    }
}
