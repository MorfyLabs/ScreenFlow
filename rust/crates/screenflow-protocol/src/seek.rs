//! Minutagem do vídeo transmitido: o trecho em que dá para buscar, o que o host aceita, como conferir se a busca
//! aconteceu e os textos da interface. Porta de `MediaSeek.cs`.

use crate::control::{MediaCommand, MediaCommandResult, MediaState};
use std::collections::{HashSet, VecDeque};

/// O trecho do vídeo em que dá para buscar, em segundos. Vazio: não dá para buscar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SeekRange {
    pub start: f64,
    pub end: f64,
}

impl SeekRange {
    pub const EMPTY: Self = Self { start: 0.0, end: 0.0 };

    pub fn new(start: f64, end: f64) -> Self {
        Self { start, end }
    }

    pub fn is_empty(&self) -> bool {
        self.end.partial_cmp(&self.start) != Some(std::cmp::Ordering::Greater) || !self.start.is_finite() || !self.end.is_finite()
    }

    pub fn length(&self) -> f64 {
        if self.is_empty() { 0.0 } else { self.end - self.start }
    }

    pub fn clamp(&self, seconds: f64) -> f64 {
        if self.is_empty() || !seconds.is_finite() {
            return self.start;
        }
        seconds.clamp(self.start, self.end)
    }

    /// Está dentro do trecho, com uma folga (padrão 1 s) para o relógio de quem assiste estar adiantado.
    pub fn contains(&self, seconds: f64) -> bool {
        self.contains_with(seconds, 1.0)
    }

    pub fn contains_with(&self, seconds: f64, slack: f64) -> bool {
        !self.is_empty() && seconds.is_finite() && seconds >= self.start - slack && seconds <= self.end + slack
    }
}

pub const SKIP_SECONDS: f64 = 10.0;
pub const MAX_SKIP_SECONDS: f64 = 120.0;
pub const CONFIRM_TOLERANCE: f64 = 2.5;
pub const TIMEOUT_MS: i64 = 6000;

pub const OUTCOME_DONE: &str = "done";
pub const OUTCOME_REJECTED: &str = "rejected";
pub const OUTCOME_UNCONFIRMED: &str = "unconfirmed";
pub const OUTCOME_UNAVAILABLE: &str = "unavailable";
pub const OUTCOME_STALE: &str = "stale";

pub const NO_SEEK_UNSUPPORTED: &str = "unsupported";
pub const NO_SEEK_NO_TIMELINE: &str = "no-timeline";
pub const NO_SEEK_UNBOUND: &str = "unbound";

/// O trecho em que dá para buscar: o que o app informou ou, sem isso, do começo até a duração.
pub fn range(media: &MediaState) -> SeekRange {
    if !media.available() || !media.can_seek {
        return SeekRange::EMPTY;
    }
    if media.seek_end_seconds > media.seek_start_seconds && media.seek_start_seconds.is_finite() && media.seek_end_seconds.is_finite() {
        return SeekRange::new(media.seek_start_seconds.max(0.0), media.seek_end_seconds);
    }
    if media.duration_seconds > 0.0 && media.duration_seconds.is_finite() { SeekRange::new(0.0, media.duration_seconds) } else { SeekRange::EMPTY }
}

/// O trecho de busca a partir do que o Windows informa do app (MinSeekTime e MaxSeekTime).
pub fn from_timeline(duration_seconds: f64, min_seek_seconds: f64, max_seek_seconds: f64) -> SeekRange {
    if min_seek_seconds.is_finite() && max_seek_seconds.is_finite() && max_seek_seconds > min_seek_seconds && max_seek_seconds > 0.0 {
        let start = min_seek_seconds.max(0.0);
        let end = if duration_seconds > 0.0 { max_seek_seconds.min(duration_seconds) } else { max_seek_seconds };
        if end > start {
            return SeekRange::new(start, end);
        }
    }
    if duration_seconds > 0.0 && duration_seconds.is_finite() { SeekRange::new(0.0, duration_seconds) } else { SeekRange::EMPTY }
}

/// O trecho cobre só parte da mídia (ao vivo, ou um app que limita a busca).
pub fn is_partial(media: &MediaState) -> bool {
    let r = range(media);
    !r.is_empty() && (r.start > 0.5 || (media.duration_seconds > 0.0 && r.end < media.duration_seconds - 0.5) || media.live)
}

/// Para onde o comando leva, a partir da posição de agora no host. `None` se não é de busca.
pub fn target(media: &MediaState, command: &MediaCommand, position_now: f64) -> Option<f64> {
    let r = range(media);
    if r.is_empty() {
        return None;
    }
    match command.command.as_str() {
        MediaCommand::SEEK => Some(r.clamp(command.position_seconds)),
        MediaCommand::SKIP_BY => Some(r.clamp(position_now + command.delta_seconds)),
        _ => None,
    }
}

pub fn confirms(target: f64, observed: f64) -> bool {
    confirms_with(target, observed, CONFIRM_TOLERANCE)
}

pub fn confirms_with(target: f64, observed: f64, tolerance: f64) -> bool {
    observed.is_finite() && (observed - target).abs() <= tolerance
}

/// O pedido é para a sessão de mídia que o host mostra agora (versões antigas não mandam chave).
pub fn same_session(media: &MediaState, command: &MediaCommand) -> bool {
    match (&command.session_key, &media.session_key) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// Por que a barra está desligada. `None` quando dá para buscar.
pub fn explain(media: &MediaState) -> Option<&'static str> {
    if !media.available() || !range(media).is_empty() {
        return None;
    }
    const NO_TIMELINE: &str = "Esse app não informa a posição e a duração, então não dá para mudar o ponto.";
    Some(match media.no_seek.as_deref() {
        Some(NO_SEEK_UNBOUND) => "Quem transmite ainda não escolheu qual app controlar.",
        Some(NO_SEEK_NO_TIMELINE) => NO_TIMELINE,
        _ if media.duration_seconds <= 0.0 && !media.can_seek => NO_TIMELINE,
        _ => "Esse app não deixa mudar o ponto pelos controles de mídia do Windows.",
    })
}

pub fn describe(outcome: &str) -> &'static str {
    match outcome {
        OUTCOME_DONE => "Pronto: todo mundo está no ponto novo.",
        OUTCOME_REJECTED => "O app recusou a mudança de ponto.",
        OUTCOME_UNCONFIRMED => "O app não confirmou a mudança de ponto.",
        OUTCOME_STALE => "O vídeo mudou antes do pedido chegar. Tente de novo.",
        _ => "Não deu para mudar o ponto agora.",
    }
}

pub fn succeeded(outcome: &str) -> bool {
    outcome == OUTCOME_DONE
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeekPhase {
    #[default]
    Idle,
    Pending,
    Done,
    Failed,
}

/// O estado da busca de quem assiste: um pedido por vez, resolvido pela resposta do host ou pela posição que chega.
/// Sem resposta em [`TIMEOUT_MS`], falha: nunca finge que a busca funcionou.
#[derive(Clone, Debug, Default)]
pub struct SeekTracker {
    next_id: i64,
    started_ms: i64,
    phase_at_ms: i64,
    pub phase: SeekPhase,
    pub target: f64,
    pub request_id: i64,
    pub outcome: Option<String>,
}

impl SeekTracker {
    /// Começa uma busca. `None` se é o mesmo ponto de uma busca ainda em andamento.
    pub fn begin(&mut self, target: f64, now_ms: i64) -> Option<i64> {
        if self.phase == SeekPhase::Pending && (target - self.target).abs() < 0.5 && now_ms - self.started_ms < TIMEOUT_MS {
            return None;
        }
        self.phase = SeekPhase::Pending;
        self.target = target;
        self.outcome = None;
        self.next_id += 1;
        self.request_id = self.next_id;
        self.started_ms = now_ms;
        self.phase_at_ms = now_ms;
        Some(self.request_id)
    }

    pub fn resolve(&mut self, result: &MediaCommandResult, now_ms: i64) -> bool {
        if self.phase != SeekPhase::Pending || result.request_id != self.request_id {
            return false;
        }
        self.finish(&result.outcome, now_ms);
        true
    }

    pub fn observe(&mut self, position: f64, now_ms: i64) -> bool {
        if self.phase != SeekPhase::Pending || !confirms(self.target, position) {
            return false;
        }
        self.finish(OUTCOME_DONE, now_ms);
        true
    }

    pub fn fail(&mut self, outcome: &str, now_ms: i64) {
        if self.phase == SeekPhase::Pending {
            self.finish(outcome, now_ms);
        }
    }

    pub fn tick(&mut self, now_ms: i64) -> bool {
        if self.phase == SeekPhase::Pending && now_ms - self.started_ms >= TIMEOUT_MS {
            self.finish(OUTCOME_UNCONFIRMED, now_ms);
            return true;
        }
        if matches!(self.phase, SeekPhase::Done | SeekPhase::Failed) && now_ms - self.phase_at_ms >= 4000 {
            self.phase = SeekPhase::Idle;
            return true;
        }
        false
    }

    pub fn reset(&mut self) {
        self.phase = SeekPhase::Idle;
        self.outcome = None;
    }

    fn finish(&mut self, outcome: &str, now_ms: i64) {
        self.outcome = Some(outcome.to_string());
        self.phase = if succeeded(outcome) { SeekPhase::Done } else { SeekPhase::Failed };
        self.phase_at_ms = now_ms;
    }
}

/// Lembra os últimos pedidos de cada pessoa: o mesmo número duas vezes é executado uma só.
#[derive(Clone, Debug)]
pub struct RequestDeduper {
    capacity: usize,
    order: VecDeque<i64>,
    seen: HashSet<i64>,
}

impl Default for RequestDeduper {
    fn default() -> Self {
        Self::new(32)
    }
}

impl RequestDeduper {
    pub fn new(capacity: usize) -> Self {
        Self { capacity, order: VecDeque::new(), seen: HashSet::new() }
    }

    /// `true` na primeira vez que o número aparece. 0 (versões antigas, sem número) é sempre novo.
    pub fn is_new(&mut self, request_id: i64) -> bool {
        if request_id == 0 {
            return true;
        }
        if !self.seen.insert(request_id) {
            return false;
        }
        self.order.push_back(request_id);
        while self.order.len() > self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.seen.remove(&old);
            }
        }
        true
    }
}
