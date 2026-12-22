//! Sinais de chamada (1.8.0): convite, tocando, aceitar, recusar, ocupado, cancelar, encerrar, convidar para a sala da
//! chamada, sair, remover e troca de chave. Vão cifrados dentro de uma mensagem privada. Porta de `CallSignal.cs`.

use std::collections::HashMap;

use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::text;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CallAction {
    Invite = 1,
    Ringing = 2,
    Accept = 3,
    Decline = 4,
    Busy = 5,
    Cancel = 6,
    End = 7,
    InviteRoom = 8,
    Leave = 9,
    Remove = 10,
    Rekey = 11,
}

impl CallAction {
    pub fn from_byte(value: u8) -> Option<Self> {
        use CallAction::*;
        const ALL: [CallAction; 11] = [Invite, Ringing, Accept, Decline, Busy, Cancel, End, InviteRoom, Leave, Remove, Rekey];
        ALL.get((value as usize).checked_sub(1)?).copied()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallSignal {
    pub action: CallAction,
    pub call_id: Uuid,
    pub sequence: u32,
    /// Quando o sinal foi feito, em milissegundos desde 1970 (UTC).
    pub issued_ms: i64,
    pub space: Option<Uuid>,
    pub secret: Option<Vec<u8>>,
    pub invite_id: Uuid,
    pub audience: Uuid,
    pub audience_key: Option<Vec<u8>>,
    pub title: Option<String>,
}

pub const VERSION: u8 = 1;
pub const SECRET_BYTES: usize = 32;
pub const AUDIENCE_KEY_BYTES: usize = 16;
pub const MAX_TITLE_BYTES: usize = 32;
/// Um sinal vale por 45 s depois de feito e é recusado se vier mais de 60 s do futuro.
pub const VALIDITY_MS: i64 = 45_000;
pub const MAX_FUTURE_MS: i64 = 60_000;
const HAS_SPACE: u8 = 1;
const HAS_SECRET: u8 = 2;
const HAS_INVITE: u8 = 4;
const HAS_TITLE: u8 = 8;
const MAX_UNIX_MS: i64 = 253_402_300_799_999;

pub(crate) use crate::text::ascii_bytes;

impl CallSignal {
    pub fn new(action: CallAction, call_id: Uuid, sequence: u32, issued_ms: i64) -> Self {
        Self {
            action,
            call_id,
            sequence,
            issued_ms,
            space: None,
            secret: None,
            invite_id: Uuid::nil(),
            audience: Uuid::nil(),
            audience_key: None,
            title: None,
        }
    }

    pub fn channel(&self) -> String {
        channel_for(self.call_id)
    }

    pub fn is_invite(&self) -> bool {
        matches!(self.action, CallAction::Invite | CallAction::InviteRoom)
    }

    pub fn new_call_id() -> Uuid {
        let mut bytes = [0u8; 16];
        OsRng.fill_bytes(&mut bytes);
        Uuid::from_bytes(bytes)
    }

    pub fn new_secret() -> Vec<u8> {
        let mut secret = vec![0u8; SECRET_BYTES];
        OsRng.fill_bytes(&mut secret);
        secret
    }

    /// O resumo da chave de identidade de quem é chamado (os 16 primeiros bytes).
    pub fn key_hash(identity_key: &str) -> [u8; AUDIENCE_KEY_BYTES] {
        let mut data = b"ScreenFlow chamada v1|".to_vec();
        data.extend(ascii_bytes(identity_key));
        Sha256::digest(&data)[..AUDIENCE_KEY_BYTES].try_into().unwrap()
    }

    /// O convite é para esta pessoa com esta chave.
    pub fn is_for(&self, me: Uuid, my_identity_key: &str) -> bool {
        self.audience == me
            && self.audience_key.as_ref().is_some_and(|hash| hash.len() == AUDIENCE_KEY_BYTES && bool::from(hash.ct_eq(&Self::key_hash(my_identity_key))))
    }

    pub fn is_well_formed(&self) -> bool {
        if self.call_id.is_nil() {
            return false;
        }
        let needs_secret = matches!(self.action, CallAction::Invite | CallAction::InviteRoom | CallAction::Rekey);
        if needs_secret != self.secret.is_some() || self.secret.as_ref().is_some_and(|s| s.len() != SECRET_BYTES) {
            return false;
        }
        if self.is_invite() && (self.audience.is_nil() || self.audience_key.as_ref().is_none_or(|k| k.len() != AUDIENCE_KEY_BYTES)) {
            return false;
        }
        if self.action == CallAction::InviteRoom && self.invite_id.is_nil() {
            return false;
        }
        self.title.as_ref().is_none_or(|t| t.len() <= MAX_TITLE_BYTES)
    }

    pub fn encode(&self) -> Option<Vec<u8>> {
        if !self.is_well_formed() {
            return None;
        }
        let title = self.title.as_deref().filter(|t| !t.is_empty());
        let invite = self.is_invite() || !self.invite_id.is_nil();
        let flags = if self.space.is_some() { HAS_SPACE } else { 0 }
            | if self.secret.is_some() { HAS_SECRET } else { 0 }
            | if invite { HAS_INVITE } else { 0 }
            | if title.is_some() { HAS_TITLE } else { 0 };
        let mut out = Vec::with_capacity(128);
        out.push(VERSION);
        out.push(self.action as u8);
        out.extend_from_slice(self.call_id.as_bytes());
        out.extend_from_slice(&self.sequence.to_be_bytes());
        out.extend_from_slice(&self.issued_ms.to_be_bytes());
        out.push(flags);
        if let Some(space) = self.space {
            out.extend_from_slice(space.as_bytes());
        }
        if let Some(secret) = &self.secret {
            out.extend_from_slice(secret);
        }
        if invite {
            out.extend_from_slice(self.invite_id.as_bytes());
            out.extend_from_slice(self.audience.as_bytes());
            match &self.audience_key {
                Some(key) => out.extend_from_slice(key),
                None => out.extend_from_slice(&[0; AUDIENCE_KEY_BYTES]),
            }
        }
        if let Some(title) = title {
            out.push(title.len() as u8);
            out.extend_from_slice(title.as_bytes());
        }
        Some(out)
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() < 1 + 1 + 16 + 4 + 8 + 1 || data[0] != VERSION {
            return None;
        }
        let action = CallAction::from_byte(data[1])?;
        let guid = |at: usize| Uuid::from_bytes(data[at..at + 16].try_into().unwrap());
        let call_id = guid(2);
        let sequence = u32::from_be_bytes(data[18..22].try_into().unwrap());
        let unix = i64::from_be_bytes(data[22..30].try_into().unwrap());
        if !(0..=MAX_UNIX_MS).contains(&unix) {
            return None;
        }
        let flags = data[30];
        if flags & !(HAS_SPACE | HAS_SECRET | HAS_INVITE | HAS_TITLE) != 0 {
            return None;
        }
        let mut signal = Self::new(action, call_id, sequence, unix);
        let mut offset = 31;
        if flags & HAS_SPACE != 0 {
            if offset + 16 > data.len() {
                return None;
            }
            signal.space = Some(guid(offset));
            offset += 16;
        }
        if flags & HAS_SECRET != 0 {
            if offset + SECRET_BYTES > data.len() {
                return None;
            }
            signal.secret = Some(data[offset..offset + SECRET_BYTES].to_vec());
            offset += SECRET_BYTES;
        }
        if flags & HAS_INVITE != 0 {
            if offset + 32 + AUDIENCE_KEY_BYTES > data.len() {
                return None;
            }
            signal.invite_id = guid(offset);
            signal.audience = guid(offset + 16);
            signal.audience_key = Some(data[offset + 32..offset + 32 + AUDIENCE_KEY_BYTES].to_vec());
            offset += 32 + AUDIENCE_KEY_BYTES;
        }
        if flags & HAS_TITLE != 0 {
            let length = *data.get(offset)? as usize;
            offset += 1;
            if length > MAX_TITLE_BYTES || offset + length > data.len() {
                return None;
            }
            signal.title = Some(text::clean_name(Some(&text::decode_lossy(&data[offset..offset + length]))));
            offset += length;
        }
        (offset == data.len() && signal.is_well_formed()).then_some(signal)
    }
}

pub const CHANNEL_PREFIX: &str = "call-";

/// O canal de voz de uma chamada: "call-" e os 4 primeiros bytes do id em hexa.
pub fn channel_for(call_id: Uuid) -> String {
    format!("{CHANNEL_PREFIX}{}", text::hex(&call_id.as_bytes()[..4]))
}

pub fn is_call_channel(channel: Option<&str>) -> bool {
    channel.is_some_and(|c| {
        c.len() == CHANNEL_PREFIX.len() + 8
            && c.is_char_boundary(CHANNEL_PREFIX.len())
            && c[..CHANNEL_PREFIX.len()].eq_ignore_ascii_case(CHANNEL_PREFIX)
            && c[CHANNEL_PREFIX.len()..].bytes().all(|b| b.is_ascii_hexdigit())
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallSignalVerdict {
    Accepted,
    Expired,
    Replay,
}

struct Track {
    highest: u32,
    mask: u32,
    seen: i64,
    order: u64,
}

/// Recusa sinais velhos ou repetidos: por pessoa e chamada, guarda o maior número visto e uma janela dos 32 anteriores.
#[derive(Default)]
pub struct CallReplayGuard {
    tracks: HashMap<(Uuid, Uuid), Track>,
    counter: u64,
}

impl CallReplayGuard {
    pub const WINDOW: u32 = 32;
    const MAX_TRACKED: usize = 256;
    const MAX_PER_PEER: usize = 16;
    const KEEP_MS: i64 = 10 * 60 * 1000;

    pub fn new() -> Self {
        Self::default()
    }

    /// `now_ms`: a hora deste PC, em milissegundos desde 1970.
    pub fn check(&mut self, peer: Uuid, signal: &CallSignal, now_ms: i64) -> CallSignalVerdict {
        if now_ms - signal.issued_ms > VALIDITY_MS || signal.issued_ms - now_ms > MAX_FUTURE_MS {
            return CallSignalVerdict::Expired;
        }
        self.prune(now_ms);
        let key = (peer, signal.call_id);
        let Some(track) = self.tracks.get_mut(&key) else {
            // Quem gera ids de chamada sem parar não enche a memória nem bloqueia os outros: a mais antiga sai.
            let oldest = |tracks: &HashMap<(Uuid, Uuid), Track>, only: Option<Uuid>| {
                tracks.iter().filter(|(k, _)| only.is_none_or(|p| k.0 == p)).min_by_key(|(_, t)| (t.seen, t.order)).map(|(k, _)| *k)
            };
            if self.tracks.keys().filter(|k| k.0 == peer).count() >= Self::MAX_PER_PEER
                && let Some(old) = oldest(&self.tracks, Some(peer))
            {
                self.tracks.remove(&old);
            }
            if self.tracks.len() >= Self::MAX_TRACKED
                && let Some(old) = oldest(&self.tracks, None)
            {
                self.tracks.remove(&old);
            }
            self.counter += 1;
            self.tracks.insert(key, Track { highest: signal.sequence, mask: 1, seen: now_ms, order: self.counter });
            return CallSignalVerdict::Accepted;
        };
        track.seen = now_ms;
        if signal.sequence > track.highest {
            let shift = signal.sequence - track.highest;
            track.mask = if shift >= Self::WINDOW { 1 } else { (track.mask << shift) | 1 };
            track.highest = signal.sequence;
            return CallSignalVerdict::Accepted;
        }
        let back = track.highest - signal.sequence;
        if back >= Self::WINDOW {
            return CallSignalVerdict::Replay;
        }
        let bit = 1u32 << back;
        if track.mask & bit != 0 {
            return CallSignalVerdict::Replay;
        }
        track.mask |= bit;
        CallSignalVerdict::Accepted
    }

    fn prune(&mut self, now_ms: i64) {
        if self.tracks.len() < Self::MAX_TRACKED / 2 {
            return;
        }
        self.tracks.retain(|_, t| now_ms - t.seen <= Self::KEEP_MS);
    }
}

/// Ping até aqui (ms) é sinal bom; até [`SIGNAL_FAIR`] é médio; acima é ruim.
pub const SIGNAL_GOOD: f64 = 80.0;
pub const SIGNAL_FAIR: f64 = 160.0;

/// As barrinhas de sinal da chamada: quantas, a cor (nome do pincel do tema) e o texto. Porta de `SignalLevel`.
pub fn signal_level(ping: Option<f64>) -> (u8, &'static str, &'static str) {
    match ping {
        None => (0, "TextSubtle", "sem medida"),
        Some(p) if p <= SIGNAL_GOOD => (3, "Success", "bom"),
        Some(p) if p <= SIGNAL_FAIR => (2, "Amber", "médio"),
        Some(_) => (1, "Danger", "ruim"),
    }
}
