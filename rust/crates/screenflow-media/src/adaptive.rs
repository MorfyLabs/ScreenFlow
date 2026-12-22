//! Controle de qualidade adaptativo. Porta de `Media/AdaptiveBitrateController.cs`.

use crate::fmt;
use crate::quality::{self, FRAME_RATES, Resolution, VideoCodec};

/// Medida de rede reportada pelo viewer em janelas de ~1 s.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NetworkSample {
    pub loss_rate: f64,
    pub round_trip_ms: f64,
    pub received_kbps: f64,
    pub decode_fps: f64,
    /// Frames que o host mandou no mesmo segundo (0 = desconhecido, compara com o FPS do perfil).
    pub sent_fps: f64,
    /// O que o host mandou para cada viewer no mesmo segundo (0 = desconhecido).
    pub sent_kbps: f64,
    /// Jitter de chegada (RFC 3550) no pior viewer. Alto, bloqueia a subida de qualidade.
    pub jitter_ms: f64,
    /// Quanto o RTT do pior viewer passou da linha de base dele (NaN: o controle usa a própria linha de base).
    pub rtt_excess_ms: f64,
}

impl NetworkSample {
    pub fn new(loss_rate: f64, round_trip_ms: f64, received_kbps: f64, decode_fps: f64) -> Self {
        NetworkSample { loss_rate, round_trip_ms, received_kbps, decode_fps, sent_fps: 0.0, sent_kbps: 0.0, jitter_ms: 0.0, rtt_excess_ms: f64::NAN }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamTarget {
    pub bitrate_kbps: i32,
    pub fps: i32,
    pub resolution: Resolution,
}

impl std::fmt::Display for StreamTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {} FPS {} Mbps", self.resolution.label, self.fps, fmt::one_decimal(self.bitrate_kbps as f64 / 1000.0))
    }
}

/// Amostras boas seguidas para subir, em ordem: cada subida que não se sustenta passa para a próxima.
pub const UP_THRESHOLDS: [i32; 4] = [5, 10, 20, 60];
/// Recebeu menos que esta fração do que foi enviado: a rede está segurando pacotes.
pub const STARVED_RATIO: f64 = 0.85;
/// Jitter (RFC 3550) a partir do qual não se sobe de qualidade.
pub const HIGH_JITTER_MS: f64 = 30.0;
/// Cair em até tantos segundos depois de subir conta como subida que não se sustentou.
pub const UNSTABLE_WINDOW_SECONDS: i64 = 30;
/// Sem congestionamento nem subida por tantos segundos, o limiar de subida volta ao mínimo.
pub const CALM_RESET_SECONDS: i64 = 60;
const MIN_SENT_KBPS_TO_JUDGE: f64 = 500.0;

/// Quando a rede não aguenta, reduz primeiro o bitrate (até 50% do perfil), depois o FPS e por último a resolução. Sobe
/// de volta devagar quando a rede fica estável. Uma chamada de [`update`](Self::update) por segundo.
pub struct AdaptiveBitrateController {
    profile: StreamTarget,
    codec: VideoCodec,
    current: StreamTarget,
    last_reason: String,
    good_streak: i32,
    slow_streak: i32,
    starved_streak: i32,
    threshold_index: usize,
    tick: i64,
    last_up_tick: Option<i64>,
    last_change_tick: i64,
    baseline_rtt: f64,
}

impl AdaptiveBitrateController {
    pub fn new(profile: StreamTarget, codec: VideoCodec) -> Self {
        AdaptiveBitrateController {
            current: profile.clone(),
            profile,
            codec,
            last_reason: "perfil inicial".into(),
            good_streak: 0,
            slow_streak: 0,
            starved_streak: 0,
            threshold_index: 0,
            tick: 0,
            last_up_tick: None,
            last_change_tick: 0,
            baseline_rtt: f64::NAN,
        }
    }

    pub fn current(&self) -> &StreamTarget {
        &self.current
    }

    pub fn last_reason(&self) -> &str {
        &self.last_reason
    }

    /// Quantas amostras boas seguidas a próxima subida exige (5 até virar 60, com a histerese).
    pub fn up_threshold(&self) -> i32 {
        UP_THRESHOLDS[self.threshold_index]
    }

    /// Recebe uma amostra (uma por segundo) e devolve o novo alvo quando ele muda.
    pub fn update(&mut self, sample: &NetworkSample) -> Option<StreamTarget> {
        self.tick += 1;
        let rtt_excess = if !sample.rtt_excess_ms.is_nan() {
            sample.rtt_excess_ms
        } else {
            if self.baseline_rtt.is_nan() || sample.round_trip_ms < self.baseline_rtt {
                self.baseline_rtt = sample.round_trip_ms;
            } else {
                self.baseline_rtt = self.baseline_rtt * 0.98 + sample.round_trip_ms * 0.02;
            }
            sample.round_trip_ms - self.baseline_rtt
        };

        let starved = sample.sent_kbps >= MIN_SENT_KBPS_TO_JUDGE && sample.received_kbps < sample.sent_kbps * STARVED_RATIO;
        self.starved_streak = if starved { self.starved_streak + 1 } else { 0 };
        let receiving_less = self.starved_streak >= 2;

        let congested = sample.loss_rate > 0.02 || rtt_excess > 40.0 || receiving_less;
        let current_fps = self.current.fps as f64;
        let sent = if sample.sent_fps > 0.0 { fmt::min(sample.sent_fps, current_fps) } else { current_fps };
        self.slow_streak = if sample.decode_fps > 0.0 && sent >= 5.0 && sample.decode_fps < sent * 0.8 { self.slow_streak + 1 } else { 0 };
        let viewer_slow = self.slow_streak >= 2;

        if congested || viewer_slow {
            self.good_streak = 0;
            if viewer_slow {
                self.slow_streak = 0;
            }
            if self.last_up_tick.is_some_and(|up| self.tick - up <= UNSTABLE_WINDOW_SECONDS) {
                self.threshold_index = (self.threshold_index + 1).min(UP_THRESHOLDS.len() - 1);
            }
            self.last_up_tick = None;
            self.last_change_tick = self.tick;
            let reason = if !congested {
                format!("viewer decodifica {} FPS", fmt::whole(sample.decode_fps))
            } else if receiving_less && sample.loss_rate <= 0.02 && rtt_excess <= 40.0 {
                format!("viewer recebe {} de {} kbps", fmt::whole(sample.received_kbps), fmt::whole(sample.sent_kbps))
            } else {
                format!("perda {}, RTT {} ms", fmt::percent(sample.loss_rate, 1), fmt::whole(sample.round_trip_ms))
            };
            let next = self.step_down(viewer_slow && !congested);
            return self.apply(next, reason);
        }

        if sample.jitter_ms > HIGH_JITTER_MS {
            self.good_streak = 0;
            self.forget_distrust_when_calm();
            return None;
        }

        if sample.loss_rate < 0.005 {
            self.good_streak += 1;
            if self.good_streak >= self.up_threshold() {
                self.good_streak = 0;
                let next = self.step_up();
                if let Some(next) = self.apply(next, "rede estável".into()) {
                    self.last_up_tick = Some(self.tick);
                    self.last_change_tick = self.tick;
                    return Some(next);
                }
            }
        }
        self.forget_distrust_when_calm();
        None
    }

    fn forget_distrust_when_calm(&mut self) {
        if self.threshold_index > 0 && self.tick - self.last_change_tick >= CALM_RESET_SECONDS {
            self.threshold_index = 0;
        }
    }

    fn apply(&mut self, next: StreamTarget, reason: String) -> Option<StreamTarget> {
        if next == self.current {
            return None;
        }
        self.current = next.clone();
        self.last_reason = reason;
        Some(next)
    }

    fn step_down(&self, decoder_bound: bool) -> StreamTarget {
        let current = &self.current;
        let floor_bitrate = quality::target_bitrate_kbps(&current.resolution, current.fps, self.codec) / 2;
        if !decoder_bound && current.bitrate_kbps > floor_bitrate {
            return StreamTarget { bitrate_kbps: floor_bitrate.max(fmt::to_int(current.bitrate_kbps as f64 * 0.8)), ..current.clone() };
        }

        let fps_index = index_of_fps(current.fps);
        if fps_index > 0 && (current.fps > 60 || current.resolution == Resolution::p720()) {
            let fps = FRAME_RATES[fps_index - 1];
            let bitrate_kbps = current.bitrate_kbps.min(quality::target_bitrate_kbps(&current.resolution, fps, self.codec));
            return StreamTarget { fps, bitrate_kbps, ..current.clone() };
        }

        let res_index = index_of_resolution(&current.resolution);
        if res_index > 0 {
            let resolution = Resolution::all()[res_index - 1].clone();
            let bitrate_kbps = current.bitrate_kbps.min(quality::target_bitrate_kbps(&resolution, current.fps, self.codec));
            return StreamTarget { resolution, bitrate_kbps, ..current.clone() };
        }

        if fps_index > 0 {
            return StreamTarget { fps: FRAME_RATES[fps_index - 1], ..current.clone() };
        }
        StreamTarget { bitrate_kbps: 1_500.max(fmt::to_int(current.bitrate_kbps as f64 * 0.8)), ..current.clone() }
    }

    fn step_up(&self) -> StreamTarget {
        let current = &self.current;
        let res_index = index_of_resolution(&current.resolution);
        if res_index < index_of_resolution(&self.profile.resolution) {
            return StreamTarget { resolution: Resolution::all()[res_index + 1].clone(), ..current.clone() };
        }
        let fps_index = index_of_fps(current.fps);
        if current.fps < self.profile.fps {
            let next_fps = self.profile.fps.min(FRAME_RATES[(fps_index + 1).min(FRAME_RATES.len() - 1)]);
            return StreamTarget { fps: next_fps, ..current.clone() };
        }
        if current.bitrate_kbps < self.profile.bitrate_kbps {
            let bitrate_kbps = self.profile.bitrate_kbps.min(fmt::to_int(current.bitrate_kbps as f64 * 1.1) + 500);
            return StreamTarget { bitrate_kbps, ..current.clone() };
        }
        current.clone()
    }
}

fn index_of_fps(fps: i32) -> usize {
    let mut index = 0;
    for (i, rate) in FRAME_RATES.iter().enumerate() {
        if *rate <= fps {
            index = i;
        }
    }
    index
}

fn index_of_resolution(resolution: &Resolution) -> usize {
    let mut index = 0;
    for (i, r) in Resolution::all().iter().enumerate() {
        if r.pixels() <= resolution.pixels() {
            index = i;
        }
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(loss: f64, jitter: f64) -> NetworkSample {
        NetworkSample { rtt_excess_ms: 0.0, jitter_ms: jitter, ..NetworkSample::new(loss, 20.0, 1000.0, 0.0) }
    }

    /// Sobe, espera `hold` segundos sem subir (jitter alto) e cai: a subida conta como instável até 30 s depois.
    fn threshold_after_drop(hold: usize) -> i32 {
        let profile = StreamTarget { bitrate_kbps: 12_500, fps: 60, resolution: Resolution::p1080() };
        let mut abr = AdaptiveBitrateController::new(profile, VideoCodec::Hevc);
        assert!(abr.update(&sample(0.05, 0.0)).is_some());
        for _ in 0..4 {
            assert!(abr.update(&sample(0.0, 0.0)).is_none());
        }
        assert!(abr.update(&sample(0.0, 0.0)).is_some());
        for _ in 0..hold {
            assert!(abr.update(&sample(0.0, 45.0)).is_none());
        }
        abr.update(&sample(0.05, 0.0));
        abr.up_threshold()
    }

    #[test]
    fn a_drop_up_to_30_seconds_after_rising_raises_the_threshold() {
        assert_eq!(threshold_after_drop(29), 10);
        assert_eq!(threshold_after_drop(30), 5);
    }

    #[test]
    fn receiving_less_is_judged_from_500_kbps_sent() {
        let starved = |sent: f64| {
            let mut abr = AdaptiveBitrateController::new(StreamTarget { bitrate_kbps: 12_500, fps: 60, resolution: Resolution::p1080() }, VideoCodec::Hevc);
            let s = NetworkSample { sent_kbps: sent, received_kbps: 100.0, ..sample(0.0, 0.0) };
            abr.update(&s);
            abr.update(&s).is_some()
        };
        assert!(starved(500.0));
        assert!(!starved(499.99));
    }
}
