//! O palco: canal de voz "Palco", onde só fala quem pode ou quem foi liberado. Quem pediu a vez e quem foi liberado
//! (os avisos valem 90 s e são repetidos a cada 25 s). Porta de `StageRules.cs` e `StageHands.cs`; a regra de quem pode
//! falar vem com o estado da governança. Os tempos são em milissegundos.

use std::collections::HashMap;

use uuid::Uuid;

use crate::governance::permission;
use crate::text;

pub const STAGE_CHANNEL_NAME: &str = "Palco";
pub const STAGE_SPEAK_PERMISSION: u64 = permission::KICK;
pub const STAGE_LIFE_MS: i64 = 90_000;
pub const STAGE_REPEAT_MS: i64 = 25_000;
pub const MAX_STAGE_ENTRIES: usize = 256;

/// O canal é o palco ("Palco", sem diferença de maiúsculas nem espaços nas pontas)?
pub fn is_stage(channel_name: Option<&str>) -> bool {
    channel_name.is_some_and(|n| text::upper_invariant(text::trim(n)) == text::upper_invariant(STAGE_CHANNEL_NAME))
}

#[derive(Clone, Debug)]
struct StageEntry {
    channel: String,
    seen: i64,
}

#[derive(Default)]
pub struct StageBook {
    hands: HashMap<Uuid, StageEntry>,
    grants: HashMap<Uuid, StageEntry>,
    hand_stamps: HashMap<Uuid, i64>,
    grant_stamps: HashMap<Uuid, i64>,
}

impl StageBook {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_hand(&mut self, member: Uuid, channel: &str, raised: bool, time: i64, now: i64) -> bool {
        if member.is_nil() || channel.is_empty() {
            return false;
        }
        match self.hand_stamps.get(&member) {
            Some(last) if time <= *last => return false,
            None if self.hand_stamps.len() >= MAX_STAGE_ENTRIES => return false,
            _ => {}
        }
        self.hand_stamps.insert(member, time);
        if !raised {
            return self.hands.remove(&member).is_some();
        }
        let changed = self.hands.get(&member).is_none_or(|old| old.channel != channel);
        self.hands.insert(member, StageEntry { channel: channel.to_string(), seen: now });
        changed
    }

    pub fn set_grant(&mut self, speaker: Uuid, channel: &str, allowed: bool, time: i64, now: i64) -> bool {
        if speaker.is_nil() || channel.is_empty() {
            return false;
        }
        match self.grant_stamps.get(&speaker) {
            Some(last) if time <= *last => return false,
            None if self.grant_stamps.len() >= MAX_STAGE_ENTRIES => return false,
            _ => {}
        }
        self.grant_stamps.insert(speaker, time);
        if !allowed {
            return self.grants.remove(&speaker).is_some();
        }
        let mut changed = self.grants.get(&speaker).is_none_or(|old| old.channel != channel || now - old.seen >= STAGE_LIFE_MS);
        self.grants.insert(speaker, StageEntry { channel: channel.to_string(), seen: now });
        changed |= self.hands.remove(&speaker).is_some();
        changed
    }

    pub fn last_grant_stamp(&self, speaker: Uuid) -> i64 {
        self.grant_stamps.get(&speaker).copied().unwrap_or(0)
    }

    pub fn has_hand(&self, member: Uuid, channel: Option<&str>, now: i64) -> bool {
        self.hands.get(&member).is_some_and(|e| Some(e.channel.as_str()) == channel && now - e.seen < STAGE_LIFE_MS)
    }

    pub fn is_granted(&self, member: Uuid, channel: Option<&str>, now: i64) -> bool {
        self.grants.get(&member).is_some_and(|e| Some(e.channel.as_str()) == channel && now - e.seen < STAGE_LIFE_MS)
    }

    /// Quem pediu a vez no canal (a ordem não importa).
    pub fn hands(&self, channel: Option<&str>, now: i64) -> Vec<Uuid> {
        self.hands.iter().filter(|(_, e)| Some(e.channel.as_str()) == channel && now - e.seen < STAGE_LIFE_MS).map(|(id, _)| *id).collect()
    }

    pub fn expire(&mut self, now: i64) -> bool {
        let before = self.hands.len() + self.grants.len();
        self.hands.retain(|_, e| now - e.seen < STAGE_LIFE_MS);
        self.grants.retain(|_, e| now - e.seen < STAGE_LIFE_MS);
        self.hands.len() + self.grants.len() != before
    }

    pub fn forget_stamps_before(&mut self, cutoff_ms: i64) {
        let (hands, grants) = (&self.hands, &self.grants);
        self.hand_stamps.retain(|id, stamp| *stamp >= cutoff_ms || hands.contains_key(id));
        self.grant_stamps.retain(|id, stamp| *stamp >= cutoff_ms || grants.contains_key(id));
    }

    pub fn clear(&mut self) {
        self.hands.clear();
        self.grants.clear();
    }
}
