//! Canais de texto (# geral) e de voz (🔊 Geral) da sala. Porta de `Room/RoomChannels.cs`: dois canais são o mesmo
//! quando têm o mesmo tipo e o mesmo nome sem acentos nem maiúsculas ("Música" e "musica").

use crate::text::{self, is_letter_or_digit, is_non_spacing_mark, is_other_symbol, is_supplementary};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RoomChannelKind {
    Text = 1,
    Voice = 2,
}

impl RoomChannelKind {
    pub fn from_byte(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Text),
            2 => Some(Self::Voice),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RoomChannel {
    pub kind: RoomChannelKind,
    pub name: String,
}

impl RoomChannel {
    pub fn new(kind: RoomChannelKind, name: impl Into<String>) -> Self {
        Self { kind, name: name.into() }
    }

    pub fn key(&self) -> String {
        key(Some(&self.name))
    }

    pub fn is_default(&self) -> bool {
        is_default(self.kind, Some(&self.name))
    }

    pub fn same(&self, other: &RoomChannel) -> bool {
        other.kind == self.kind && other.key() == self.key()
    }
}

pub const MAX_NAME_LENGTH: usize = 24;
pub const MAX_PER_PERSON: usize = 12;
pub const MAX_PER_SERVER: usize = 40;
pub const MAX_LISTED: usize = 60;
pub const DEFAULT_TEXT_NAME: &str = "geral";
pub const DEFAULT_VOICE_NAME: &str = "Geral";

pub fn default_text() -> RoomChannel {
    RoomChannel::new(RoomChannelKind::Text, DEFAULT_TEXT_NAME)
}

pub fn default_voice() -> RoomChannel {
    RoomChannel::new(RoomChannelKind::Voice, DEFAULT_VOICE_NAME)
}

pub fn defaults() -> [RoomChannel; 2] {
    [default_text(), default_voice()]
}

fn push_dash(builder: &mut String) {
    if !builder.is_empty() && !builder.ends_with('-') {
        builder.push('-');
    }
}

/// Nome limpo. Canais de texto ficam em minúsculas e com hífen no lugar dos espaços ("Pedidos de música" vira
/// "pedidos-de-música"). Vazio quando não sobra nada.
pub fn clean_name(kind: RoomChannelKind, name: Option<&str>) -> String {
    let mut clean = text::clean_name(name);
    if kind == RoomChannelKind::Text {
        let mut builder = String::with_capacity(clean.len());
        for c in text::lower_brazil(&clean).chars() {
            if is_letter_or_digit(c) || is_supplementary(c) || c == '_' || is_other_symbol(c) {
                builder.push(c);
            } else {
                push_dash(&mut builder);
            }
        }
        clean = builder.trim_matches('-').to_string();
    }
    if text::utf16_len(&clean) > MAX_NAME_LENGTH {
        clean = text::truncate(&clean, MAX_NAME_LENGTH).trim_end_matches([' ', '-']).to_string();
    }
    clean
}

/// Como o canal é comparado: minúsculas, sem acentos, só letras e números ("Música!" e "musica" dão "musica").
pub fn key(name: Option<&str>) -> String {
    let Some(name) = name.filter(|n| !text::is_null_or_white_space(Some(n))) else { return String::new() };
    let mut builder = String::with_capacity(name.len());
    for c in name.nfd() {
        if is_non_spacing_mark(c) {
            continue;
        }
        if is_letter_or_digit(c) {
            // `char.ToLowerInvariant`: uma letra vira uma letra (o "İ" vira "i").
            builder.push_str(&text::lower_invariant(c.encode_utf8(&mut [0; 4])));
        } else if is_supplementary(c) || is_other_symbol(c) {
            builder.push(c);
        } else {
            push_dash(&mut builder);
        }
    }
    builder.trim_matches('-').to_string()
}

pub fn is_default(kind: RoomChannelKind, name: Option<&str>) -> bool {
    let k = key(name);
    defaults().iter().any(|d| d.kind == kind && d.key() == k)
}

/// O chat sem canal (versões antigas) é o "geral".
pub fn is_default_text(channel: Option<&str>) -> bool {
    channel.is_none_or(|c| key(Some(c)) == default_text().key())
}

pub fn is_default_voice(channel: Option<&str>) -> bool {
    channel.is_none_or(|c| key(Some(c)) == default_voice().key())
}

pub fn same_name(a: Option<&str>, b: Option<&str>) -> bool {
    key(a) == key(b)
}

/// Um canal criado pela pessoa: o nome limpo, se for válido.
pub fn create(kind: RoomChannelKind, name: Option<&str>) -> Option<RoomChannel> {
    let clean = clean_name(kind, name);
    if clean.is_empty() || key(Some(&clean)).is_empty() {
        return None;
    }
    Some(RoomChannel::new(kind, clean))
}

/// Lista limpa: só canais válidos, sem repetidos e sem os padrão, até `max`.
pub fn normalize<'a>(channels: impl IntoIterator<Item = &'a RoomChannel>, max: usize) -> Vec<RoomChannel> {
    let mut list: Vec<RoomChannel> = Vec::new();
    for channel in channels {
        let Some(clean) = create(channel.kind, Some(&channel.name)) else { continue };
        if clean.is_default() || list.iter().any(|c| c.same(&clean)) {
            continue;
        }
        list.push(clean);
        if list.len() >= max {
            break;
        }
    }
    list
}

/// Os canais de um tipo que aparecem na lista: os padrão primeiro, depois os criados em ordem alfabética.
/// (O C# ordena pela comparação do português do Brasil; aqui a ordem é pelo nome sem acentos e depois em minúsculas,
/// que dá o mesmo resultado nos nomes comuns.)
pub fn merge<'a>(kind: RoomChannelKind, extra: impl IntoIterator<Item = &'a RoomChannel>) -> Vec<RoomChannel> {
    let mut list: Vec<RoomChannel> = defaults().into_iter().filter(|c| c.kind == kind).collect();
    let mut added: Vec<RoomChannel> = Vec::new();
    for channel in extra {
        if channel.kind != kind || list.iter().any(|c| c.same(channel)) || added.iter().any(|c| c.same(channel)) {
            continue;
        }
        added.push(channel.clone());
    }
    added.sort_by_cached_key(|c| (c.key(), c.name.to_lowercase()));
    let room = MAX_LISTED.saturating_sub(list.len());
    list.extend(added.into_iter().take(room));
    list
}
