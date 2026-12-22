//! O que as conversas dos canais têm além do texto: as mensagens fixadas, a busca, as respostas, as reações, os emojis do
//! servidor e os castigos por enquete.

use super::rows::{self, Clock};
use super::server::Server;
use crate::model::{EmojiChoice, InfoItem, InfoPanel, Message, Reaction, Restriction, TextPart};
use screenflow_room::admin::AdminAction;
use screenflow_room::control::REACTION_EMOJIS;
use screenflow_room::governance::{self, SpaceEmoji, permission};
use screenflow_room::packet::RoomChatMessage;
use screenflow_room::rules::SpaceGovernanceState;
use screenflow_room::{log, polls};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use uuid::Uuid;

const MAX_PINS: usize = 200;
const MAX_LIST: usize = 60;

/// As mensagens que você fixou, só neste PC (`pins.json`).
pub struct Pins {
    path: PathBuf,
    pins: Vec<String>,
}

impl Pins {
    pub fn open(path: PathBuf) -> Self {
        let mut pins: Vec<String> = match std::fs::read(&path) {
            Ok(data) => serde_json::from_slice(&data).unwrap_or_else(|error| {
                log::warn(&format!("Não deu para ler as mensagens fixadas: {error}"));
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        pins.truncate(MAX_PINS);
        Self { path, pins }
    }

    pub fn contains(&self, author: Uuid, id: u64) -> bool {
        let key = rows::message_id(author, id);
        self.pins.contains(&key)
    }

    /// Fixa ou solta. Devolve se ficou fixada.
    pub fn toggle(&mut self, author: Uuid, id: u64) -> bool {
        let key = rows::message_id(author, id);
        let pinned = match self.pins.iter().position(|pin| *pin == key) {
            Some(at) => {
                self.pins.remove(at);
                false
            }
            None if self.pins.len() >= MAX_PINS => return false,
            None => {
                self.pins.push(key);
                true
            }
        };
        let saved = serde_json::to_vec(&self.pins).map_err(std::io::Error::from).and_then(|data| std::fs::write(&self.path, data));
        if let Err(error) = saved {
            log::warn(&format!("Não deu para guardar as mensagens fixadas: {error}"));
        }
        pinned
    }
}

/// O texto e a imagem de uma reação.
pub fn reaction_face(rules: Option<&SpaceGovernanceState>, index: i32) -> (String, Option<String>) {
    if let Some(emoji) = usize::try_from(index).ok().and_then(|i| REACTION_EMOJIS.get(i)) {
        return ((*emoji).to_owned(), None);
    }
    let known = governance::emoji_slot_of_reaction(index).and_then(|slot| rules?.emojis.get(&slot));
    known.map_or_else(|| ("❔".to_owned(), None), |emoji| (emoji.code(), Some(emoji.icon.id.clone())))
}

/// Os emojis do servidor, na ordem deles.
pub fn emojis(server: &Server) -> Vec<EmojiChoice> {
    server.rules().map(|rules| rules.emojis.values().map(choice).collect()).unwrap_or_default()
}

fn choice(emoji: &SpaceEmoji) -> EmojiChoice {
    EmojiChoice { code: emoji.code(), blob: emoji.icon.id.clone() }
}

/// Põe nas linhas o que só as conversas dos canais têm.
pub fn decorate(server: &Server, pins: &Pins, now: i64, rows: &mut [Message], messages: &[RoomChatMessage]) {
    let rules = server.rules();
    let shared: HashSet<(Uuid, u64)> = rules.map(|rules| rules.pinned_messages(now).into_iter().map(|(author, id, _)| (author, id)).collect()).unwrap_or_default();
    for (row, message) in rows.iter_mut().zip(messages) {
        let (author, id) = (message.author_id, message.message_id);
        row.can_react = true;
        row.pinned = pins.contains(author, id) || shared.contains(&(author, id));
        if let Some(room) = server.room() {
            row.reactions = room
                .reactions_for(author, id)
                .into_iter()
                .map(|(index, count, mine)| {
                    let (text, blob) = reaction_face(rules, index);
                    Reaction { index, text, blob, count, mine }
                })
                .collect();
        }
        if let Some(rules) = rules.filter(|rules| !rules.emojis.is_empty() && row.body.contains(':')) {
            row.parts = with_emojis(rules, std::mem::take(&mut row.parts), &row.body);
        }
    }
}

fn with_emojis(rules: &SpaceGovernanceState, parts: Vec<TextPart>, body: &str) -> Vec<TextPart> {
    let plain = parts.is_empty();
    let parts = if plain { vec![TextPart::Text(body.to_owned())] } else { parts };
    let mut found = false;
    let mut result = Vec::with_capacity(parts.len() + 4);
    for part in parts {
        let TextPart::Text(text) = part else {
            result.push(part);
            continue;
        };
        for (text, emoji) in governance::split_emojis(Some(&text), |name| rules.emoji_named(Some(name)).cloned()) {
            found |= emoji.is_some();
            result.push(emoji.map_or(TextPart::Text(text), |emoji| TextPart::Emoji(choice(&emoji))));
        }
    }
    if plain && !found { Vec::new() } else { result }
}

fn item(server: &Server, clock: &Clock, message: &RoomChatMessage) -> InfoItem {
    let channel = server.text_of(message);
    InfoItem {
        id: rows::message_id(message.author_id, message.message_id),
        author: message.author_name.clone(),
        channel: channel.map(|row| format!("#{}", server.display_name(&row.channel))).unwrap_or_default(),
        time_text: rows::time_text(clock, message.time_ms),
        snippet: rows::snippet(message),
    }
}

fn panel(server: &Server, clock: &Clock, (title, hint): (String, String), messages: &[&RoomChatMessage]) -> InfoPanel {
    let hint = if messages.is_empty() { format!("{hint} Nenhuma por aqui ainda.") } else { hint };
    InfoPanel { title, hint, items: messages.iter().map(|message| item(server, clock, message)).collect(), search: false }
}

/// O que bate com o que foi escrito na busca, em todos os canais (nada: menos de duas letras).
pub fn search(server: &Server, clock: &Clock, query: &str) -> Option<InfoPanel> {
    let query = query.trim().to_lowercase();
    if query.chars().count() < 2 {
        return None;
    }
    let mut found: Vec<&RoomChatMessage> = server.messages().filter(|m| m.caption().to_lowercase().contains(&query) || m.author_name.to_lowercase().contains(&query)).collect();
    found.sort_by_key(|m| std::cmp::Reverse(m.time_ms));
    found.truncate(MAX_LIST);
    let hint = match found.len() {
        0 => "Nada encontrado nas mensagens que estão na tela deste servidor.".to_owned(),
        n => format!("{n} mensagem(ns). Clique para abrir o canal."),
    };
    Some(InfoPanel { title: "Resultados da busca".into(), hint, items: found.iter().map(|m| item(server, clock, m)).collect(), search: true })
}

pub fn pinned(server: &Server, pins: &Pins, clock: &Clock) -> InfoPanel {
    let shared: HashSet<(Uuid, u64)> = server.rules().map(|rules| rules.pinned_messages(clock.now_ms).into_iter().map(|(author, id, _)| (author, id)).collect()).unwrap_or_default();
    let mut found: Vec<&RoomChatMessage> = server.messages().filter(|m| pins.contains(m.author_id, m.message_id) || shared.contains(&(m.author_id, m.message_id))).collect();
    found.sort_by_key(|m| m.time_ms);
    let hint = "As que você fixou (só você vê) e as que o servidor fixou por enquete (todos veem). Aparecem aqui as que ainda estão na tela.";
    panel(server, clock, ("Mensagens fixadas".into(), hint.into()), &found)
}

fn answers<'a>(server: &'a Server, author: Uuid, id: u64) -> Vec<&'a RoomChatMessage> {
    let mut found: Vec<&'a RoomChatMessage> = server.messages().filter(|m| m.reply.as_ref().is_some_and(|r| r.author_id == author && r.message_id == id)).collect();
    found.sort_by_key(|m| m.time_ms);
    found
}

pub fn has_replies(server: &Server, author: Uuid, id: u64) -> bool {
    !answers(server, author, id).is_empty()
}

pub fn replies(server: &Server, clock: &Clock, author: Uuid, id: u64) -> Option<InfoPanel> {
    let message = server.find_message(author, id)?;
    let title = (format!("Respostas a {}", message.author_name), format!("\"{}\"", rows::snippet(message)));
    Some(panel(server, clock, title, &answers(server, author, id)))
}

pub fn threads(server: &Server, clock: &Clock) -> InfoPanel {
    let mut asked: HashMap<(Uuid, u64), ()> = HashMap::new();
    for reply in server.messages().filter_map(|m| m.reply.as_ref()) {
        asked.insert((reply.author_id, reply.message_id), ());
    }
    let mut found: Vec<&RoomChatMessage> = server.messages().filter(|m| asked.contains_key(&(m.author_id, m.message_id))).collect();
    found.sort_by_key(|m| std::cmp::Reverse(m.time_ms));
    found.truncate(MAX_LIST);
    let hint = "Mensagens com respostas neste servidor (responda uma mensagem para abrir um tópico).";
    panel(server, clock, ("Tópicos".into(), hint.into()), &found)
}

/// O castigo por enquete que vale para você no canal aberto.
pub fn restriction(server: &Server, me: Uuid, now: i64) -> Option<Restriction> {
    let rules = server.rules().filter(|rules| !rules.decrees.is_empty())?;
    let row = server.current();
    let channel = (!row.channel.is_default()).then_some(row.channel.name.as_str());
    let (banned, muted) = (rules.is_chat_banned(me, now), rules.is_chat_muted(me, now));
    let locked = !banned && !muted && rules.is_channel_locked(channel, now) && !rules.is_owner(me) && !rules.can(me, permission::MANAGE_SERVER);
    if !banned && !muted && !locked {
        let seconds = polls::SLOW_CHAT_SECONDS;
        let text = match (rules.is_chat_slowed(me, now), rules.is_deafened(me, now)) {
            (true, true) => format!("Uma enquete do servidor deixou você em modo lento ({seconds} s entre mensagens) e sem ouvir a chamada, por um tempo."),
            (true, false) => format!("Uma enquete do servidor deixou você em modo lento: uma mensagem a cada {seconds} segundos, por um tempo."),
            (false, true) => "Uma enquete do servidor deixou você sem ouvir a chamada por um tempo.".into(),
            (false, false) => return None,
        };
        return Some(Restriction { text, closed: false, hidden: false });
    }
    let key = if locked {
        (polls::arg_of(AdminAction::LockChannel, Some(channel.unwrap_or(screenflow_room::channels::DEFAULT_TEXT_NAME))), AdminAction::LockChannel)
    } else {
        (me, if banned { AdminAction::BanChat } else { AdminAction::MuteChat })
    };
    let left = rules.decrees.get(&key).map_or(0, |(decree, _)| decree.until - now);
    let time = if left >= 60_000 { format!("{} min", (left + 59_999) / 60_000) } else { format!("{} s", (left / 1000).max(1)) };
    let text = if locked {
        format!("Uma enquete do servidor travou este canal por mais {time}: só o dono e quem gerencia o servidor escrevem nele. Você ainda lê.")
    } else if banned {
        format!("Uma enquete do servidor tirou o chat de você por mais {time}: você não vê nem escreve mensagens.")
    } else {
        format!("Uma enquete do servidor proibiu você de escrever por mais {time}. Você ainda lê o chat.")
    };
    Some(Restriction { text, closed: true, hidden: banned })
}
