//! Quem está digitando ou gravando áudio em cada canal (o aviso some sozinho em 6 s) e quando mandar o próprio aviso.
//! Porta de `ChatTyping.cs`. Os tempos são em milissegundos.

use std::collections::HashMap;

use uuid::Uuid;

use crate::channels;
use crate::control::ChatActivity;
use crate::{culture, text};

pub const TYPING_LIFE_MS: i64 = 6_000;
pub const MAX_TYPING_ENTRIES: usize = 256;
pub const TYPING_REPEAT_MS: i64 = 3_000;

#[derive(Clone, Debug)]
struct Typing {
    name: String,
    activity: ChatActivity,
    until: i64,
}

#[derive(Default)]
pub struct TypingTracker {
    entries: HashMap<(Uuid, String), Typing>,
}

fn key(channel: Option<&str>) -> String {
    if channels::is_default_text(channel) { String::new() } else { text::lower_invariant(channel.unwrap_or_default()) }
}

impl TypingTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Guarda o aviso; `true` se o que aparece na tela mudou.
    pub fn update(&mut self, id: Uuid, name: &str, activity: ChatActivity, channel: Option<&str>, now: i64) -> bool {
        let key = (id, key(channel));
        if activity == ChatActivity::None {
            return self.entries.remove(&key).is_some();
        }
        let current = self.entries.get(&key).cloned();
        if current.is_none() && self.entries.len() >= MAX_TYPING_ENTRIES {
            return false;
        }
        self.entries.insert(key, Typing { name: name.to_string(), activity, until: now + TYPING_LIFE_MS });
        match current {
            Some(c) => c.name != name || c.activity != activity || c.until <= now,
            // O C# compara com a entrada vazia (nome nulo): sempre muda.
            None => true,
        }
    }

    pub fn clear(&mut self, id: Uuid) -> bool {
        let before = self.entries.len();
        self.entries.retain(|k, _| k.0 != id);
        self.entries.len() != before
    }

    pub fn expire(&mut self, now: i64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|_, v| v.until > now);
        self.entries.len() != before
    }

    /// Quem está digitando no canal agora, em ordem de nome.
    pub fn active(&self, channel: Option<&str>, now: i64, except: Option<Uuid>) -> Vec<(Uuid, String, ChatActivity)> {
        let key = key(channel);
        let mut list: Vec<(Uuid, String, ChatActivity)> = self
            .entries
            .iter()
            .filter(|(k, v)| k.1 == key && v.until > now && Some(k.0) != except)
            .map(|(k, v)| (k.0, v.name.clone(), v.activity))
            .collect();
        list.sort_by(|a, b| culture::compare_ignore_case(&a.1, &b.1).then(a.0.cmp(&b.0)));
        list
    }

    /// "Ana está digitando…", "Ana e Bia estão gravando áudio…"...
    pub fn describe(active: &[(Uuid, String, ChatActivity)]) -> String {
        let names = |activity| active.iter().filter(|a| a.2 == activity).map(|a| a.1.as_str()).collect::<Vec<_>>();
        let (typing, recording) = (names(ChatActivity::Typing), names(ChatActivity::Recording));
        let mut parts = Vec::new();
        if !typing.is_empty() {
            parts.push(sentence(&typing, "digitando"));
        }
        if !recording.is_empty() {
            parts.push(sentence(&recording, "gravando áudio"));
        }
        parts.join(" · ")
    }
}

fn sentence(names: &[&str], what: &str) -> String {
    match names {
        [a] => format!("{a} está {what}…"),
        [a, b] => format!("{a} e {b} estão {what}…"),
        [a, b, c] => format!("{a}, {b} e {c} estão {what}…"),
        _ => format!("Várias pessoas estão {what}…"),
    }
}

/// Quando mandar o próprio aviso: na mudança, e repetido a cada 3 s enquanto continua.
pub struct TypingSender {
    last: ChatActivity,
    channel: Option<String>,
    at: Option<i64>,
}

impl Default for TypingSender {
    fn default() -> Self {
        Self { last: ChatActivity::None, channel: None, at: None }
    }
}

fn same_channel(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => text::upper_invariant(a) == text::upper_invariant(b),
        _ => false,
    }
}

impl TypingSender {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn should_send(&mut self, activity: ChatActivity, channel: Option<&str>, now: i64) -> bool {
        let same = self.last == activity && same_channel(self.channel.as_deref(), channel);
        if activity == ChatActivity::None {
            if self.last == ChatActivity::None {
                return false;
            }
        } else if same && self.at.is_some_and(|at| now - at < TYPING_REPEAT_MS) {
            return false;
        }
        self.last = activity;
        self.channel = channel.map(str::to_string);
        self.at = Some(now);
        true
    }

    pub fn last_channel(&self) -> Option<&str> {
        self.channel.as_deref()
    }

    pub fn last(&self) -> ChatActivity {
        self.last
    }
}
