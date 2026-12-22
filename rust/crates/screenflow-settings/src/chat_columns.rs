//! As larguras das colunas do chat (`ChatColumns.cs`, 1.7.3): canais à esquerda, membros à direita, ajustadas arrastando
//! a divisa. Sem escolha guardada, valem as automáticas. A conversa no meio nunca fica estreita demais: se a janela não
//! tiver espaço, as colunas encolhem (até o mínimo), sem mudar o que ficou guardado.

use screenflow_media::fmt;

pub const MIN_CHANNELS: f64 = 180.0;
pub const MAX_CHANNELS: f64 = 420.0;
pub const MIN_MEMBERS: f64 = 200.0;
pub const MAX_MEMBERS: f64 = 440.0;

/// A conversa no meio fica com pelo menos isto.
pub const MIN_CONVERSATION: f64 = 380.0;

/// A largura guardada dentro dos limites (`None` quando não há escolha ou o número não presta).
pub fn clean_channels(width: Option<f64>) -> Option<f64> {
    clean(width, MIN_CHANNELS, MAX_CHANNELS)
}

pub fn clean_members(width: Option<f64>) -> Option<f64> {
    clean(width, MIN_MEMBERS, MAX_MEMBERS)
}

pub(crate) fn clean(width: Option<f64>, min: f64, max: f64) -> Option<f64> {
    width.filter(|w| w.is_finite() && *w > 0.0).map(|w| fmt::round(fmt::clamp(w, min, max)))
}

/// As larguras que cabem: `available` é a largura da área (canais + conversa + membros); `members` 0 quando a coluna de
/// membros está fechada. Encolhe primeiro os membros, depois os canais.
pub fn fit(available: f64, mut channels: f64, mut members: f64) -> (f64, f64) {
    if !available.is_finite() || available <= 0.0 {
        return (channels, members);
    }
    let mut excess = channels + members + MIN_CONVERSATION - available;
    if excess <= 0.0 {
        return (channels, members);
    }
    if members > 0.0 {
        let take = fmt::min(excess, fmt::max(0.0, members - MIN_MEMBERS));
        members -= take;
        excess -= take;
    }
    if excess > 0.0 {
        channels -= fmt::min(excess, fmt::max(0.0, channels - MIN_CHANNELS));
    }
    (channels, members)
}
