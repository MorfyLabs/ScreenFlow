//! As reações de cada mensagem (quem reagiu com qual emoji). Porta de `ReactionBook` em `ChatReactions.cs`.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use uuid::Uuid;

use crate::control::is_valid_reaction;

pub const MAX_REACTION_MESSAGES: usize = 2000;
pub const MAX_REACTORS_PER_EMOJI: usize = 64;
pub const MAX_EMOJIS_PER_MESSAGE: usize = 24;

type MessageKey = (Uuid, u64);

struct Entry {
    order: u64,
    sets: BTreeMap<i32, HashSet<Uuid>>,
    stamps: HashMap<(Uuid, i32), i64>,
}

#[derive(Default)]
pub struct ReactionBook {
    messages: HashMap<MessageKey, Entry>,
    order: VecDeque<(MessageKey, u64)>,
    next_order: u64,
}

impl ReactionBook {
    pub fn new() -> Self {
        Self::default()
    }

    /// Põe ou tira a reação; `true` se mudou. Com `stamp`, só vale se for mais nova que a última dessa pessoa nesse emoji.
    pub fn set(&mut self, author: Uuid, message_id: u64, emoji: i32, reactor: Uuid, add: bool, stamp: Option<i64>) -> bool {
        if !is_valid_reaction(emoji) || reactor.is_nil() {
            return false;
        }
        let key = (author, message_id);
        if !self.messages.contains_key(&key) {
            if !add {
                return false;
            }
            while self.messages.len() >= MAX_REACTION_MESSAGES {
                let Some((old, order)) = self.order.pop_front() else { break };
                // A fila pode ter chaves já esquecidas (ou recriadas depois): só sai a que ainda é a mesma entrada.
                if self.messages.get(&old).is_some_and(|e| e.order == order) {
                    self.messages.remove(&old);
                }
            }
            let order = self.next_order;
            self.next_order += 1;
            self.messages.insert(key, Entry { order, sets: BTreeMap::new(), stamps: HashMap::new() });
            self.order.push_back((key, order));
        }
        let entry = self.messages.get_mut(&key).unwrap();
        if let Some(time) = stamp {
            if entry.stamps.get(&(reactor, emoji)).is_some_and(|last| time <= *last) {
                return false;
            }
            entry.stamps.insert((reactor, emoji), time);
        }
        if add && !entry.sets.contains_key(&emoji) && entry.sets.values().filter(|s| !s.is_empty()).count() >= MAX_EMOJIS_PER_MESSAGE {
            return false;
        }
        let who = entry.sets.entry(emoji).or_default();
        if add {
            return who.len() < MAX_REACTORS_PER_EMOJI && who.insert(reactor);
        }
        let removed = who.remove(&reactor);
        if who.is_empty() {
            entry.sets.remove(&emoji);
        }
        removed
    }

    pub fn last_stamp(&self, author: Uuid, message_id: u64, emoji: i32, reactor: Uuid) -> i64 {
        self.messages.get(&(author, message_id)).and_then(|e| e.stamps.get(&(reactor, emoji)).copied()).unwrap_or(0)
    }

    /// As reações da mensagem em ordem de emoji: quantas pessoas e se eu estou entre elas.
    pub fn for_message(&self, author: Uuid, message_id: u64, me: Uuid) -> Vec<(i32, usize, bool)> {
        let Some(entry) = self.messages.get(&(author, message_id)) else { return Vec::new() };
        entry.sets.iter().filter(|(_, who)| !who.is_empty()).map(|(emoji, who)| (*emoji, who.len(), who.contains(&me))).collect()
    }

    pub fn has(&self, author: Uuid, message_id: u64, emoji: i32, reactor: Uuid) -> bool {
        is_valid_reaction(emoji)
            && self.messages.get(&(author, message_id)).and_then(|e| e.sets.get(&emoji)).is_some_and(|who| who.contains(&reactor))
    }

    pub fn forget(&mut self, author: Uuid, message_id: u64) {
        self.messages.remove(&(author, message_id));
    }
}
