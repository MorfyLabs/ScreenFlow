//! Avisos do chat que não são mensagens (1.4.4 em diante): digitando/gravando, apagar mensagem, enquetes de expulsão e
//! de administrador, reações, palco (pedir a vez e liberar a fala) e a medida de ping. Porta de `ChatControl.cs`.

use screenflow_security::signer::{self, PUBLIC_KEY_BYTES, SIGNATURE_BYTES};
use uuid::Uuid;

use crate::admin::AdminActionSpec;
use crate::channels::{self, RoomChannelKind};
use crate::packet::{self, RoomPacketType, MAX_CHANNEL_BYTES};
use crate::text;

const CONTROL_TYPING: u8 = 1;
const CONTROL_DELETE: u8 = 2;
const CONTROL_POLL_START: u8 = 3;
const CONTROL_POLL_VOTE: u8 = 4;
const CONTROL_REACTION: u8 = 5;
const CONTROL_STAGE_HAND: u8 = 6;
const CONTROL_STAGE_GRANT: u8 = 7;
const CONTROL_PING: u8 = 8;
const CONTROL_ADMIN_POLL_START: u8 = 9;
const CONTROL_ADMIN_POLL_VOTE: u8 = 10;
const CONTROL_EDIT: u8 = 11;

/// O texto mais longo de uma decisão de administrador (o motivo que aparece no chat).
pub const MAX_DECREE_TEXT_BYTES: usize = 100;

/// Os emojis de reação de sempre; os do servidor começam em [`SERVER_REACTION_BASE`].
pub const REACTION_EMOJIS: [&str; 8] = ["👍", "❤️", "😂", "😮", "😢", "🔥", "🎉", "👀"];
pub const SERVER_REACTION_BASE: i32 = 64;
pub const MAX_SERVER_EMOJIS: i32 = 50;

/// Um número de reação que vale: um dos emojis de sempre ou um emoji do servidor.
pub fn is_valid_reaction(index: i32) -> bool {
    (0..REACTION_EMOJIS.len() as i32).contains(&index) || (index >= SERVER_REACTION_BASE && index - SERVER_REACTION_BASE < MAX_SERVER_EMOJIS)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ChatActivity {
    None = 0,
    Typing = 1,
    Recording = 2,
}

impl ChatActivity {
    pub fn from_byte(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::None),
            1 => Some(Self::Typing),
            2 => Some(Self::Recording),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatControlMessage {
    /// Digitando ou gravando num canal de texto (`None`: o canal padrão).
    Typing { activity: ChatActivity, channel: Option<String> },
    Delete { author: Uuid, message_id: u64, signature: Vec<u8> },
    /// (2.1.2) Quem escreveu mudou o texto.
    Edit { message_id: u64, time: i64, text: String, signature: Vec<u8> },
    PollStart { poll_id: Uuid, target: Uuid, started: i64, eligible: i32, signature: Vec<u8> },
    PollVote { poll_id: Uuid, target: Uuid, started: i64, yes: bool, key: Vec<u8>, signature: Vec<u8> },
    AdminPollStart { poll_id: Uuid, spec: AdminActionSpec, started: i64, eligible: i32, start_signature: Vec<u8>, vote_signature: Vec<u8>, text: String },
    AdminPollVote { poll_id: Uuid, started: i64, yes: bool, signature: Vec<u8> },
    Reaction { author: Uuid, message_id: u64, emoji: u8, add: bool, time: i64, signature: Vec<u8> },
    StageHand { channel: String, raised: bool, time: i64, signature: Vec<u8> },
    StageGrant { speaker: Uuid, channel: String, allowed: bool, time: i64, signature: Vec<u8> },
    Ping { reply: bool, stamp: i64 },
}

/// O pacote do aviso. `None` quando o aviso é inválido (assinatura ou chave do tamanho errado, emoji que não existe,
/// canal vazio): a versão em C# lança exceção nesses casos.
pub fn chat_control(sender: Uuid, message: &ChatControlMessage) -> Option<Vec<u8>> {
    use ChatControlMessage::*;
    let signed = |s: &[u8]| s.len() == SIGNATURE_BYTES;
    let mut out = Vec::with_capacity(packet::MAXIMUM_SIZE);
    packet::write_header(&mut out, RoomPacketType::ChatControl, sender);
    match message {
        Typing { activity, channel } => {
            out.push(CONTROL_TYPING);
            out.push(*activity as u8);
            let channel = if channels::is_default_text(channel.as_deref()) {
                String::new()
            } else {
                channels::clean_name(RoomChannelKind::Text, channel.as_deref())
            };
            packet::write_short_string(&mut out, &channel, MAX_CHANNEL_BYTES);
        }
        Edit { message_id, time, text: new, signature } if signed(signature) => {
            out.push(CONTROL_EDIT);
            out.extend_from_slice(&message_id.to_be_bytes());
            out.extend_from_slice(&time.to_be_bytes());
            out.extend_from_slice(&u16::try_from(new.len()).ok()?.to_be_bytes());
            out.extend_from_slice(new.as_bytes());
            out.extend_from_slice(signature);
            if out.len() > packet::MAXIMUM_SIZE {
                return None;
            }
        }
        Delete { author, message_id, signature } if signed(signature) => {
            out.push(CONTROL_DELETE);
            out.extend_from_slice(author.as_bytes());
            out.extend_from_slice(&message_id.to_be_bytes());
            out.extend_from_slice(signature);
        }
        PollStart { poll_id, target, started, eligible, signature } if signed(signature) => {
            out.push(CONTROL_POLL_START);
            out.extend_from_slice(poll_id.as_bytes());
            out.extend_from_slice(target.as_bytes());
            out.extend_from_slice(&started.to_be_bytes());
            out.push((*eligible).clamp(0, 255) as u8);
            out.extend_from_slice(signature);
        }
        PollVote { poll_id, target, started, yes, key, signature } if signer::is_valid_public_key(key) && signed(signature) => {
            out.push(CONTROL_POLL_VOTE);
            out.extend_from_slice(poll_id.as_bytes());
            out.extend_from_slice(target.as_bytes());
            out.extend_from_slice(&started.to_be_bytes());
            out.push(u8::from(*yes));
            out.extend_from_slice(key);
            out.extend_from_slice(signature);
        }
        AdminPollStart { poll_id, spec, started, eligible, start_signature, vote_signature, text: reason }
            if signed(start_signature) && signed(vote_signature) =>
        {
            out.push(CONTROL_ADMIN_POLL_START);
            out.extend_from_slice(poll_id.as_bytes());
            spec.write(&mut out);
            out.extend_from_slice(&started.to_be_bytes());
            out.push((*eligible).clamp(0, 255) as u8);
            out.extend_from_slice(start_signature);
            out.extend_from_slice(vote_signature);
            let reason = text::trim_to_bytes(reason, MAX_DECREE_TEXT_BYTES).as_bytes();
            out.push(reason.len() as u8);
            out.extend_from_slice(reason);
        }
        AdminPollVote { poll_id, started, yes, signature } if signed(signature) => {
            out.push(CONTROL_ADMIN_POLL_VOTE);
            out.extend_from_slice(poll_id.as_bytes());
            out.extend_from_slice(&started.to_be_bytes());
            out.push(u8::from(*yes));
            out.extend_from_slice(signature);
        }
        Reaction { author, message_id, emoji, add, time, signature } if is_valid_reaction(i32::from(*emoji)) && signed(signature) => {
            out.push(CONTROL_REACTION);
            out.extend_from_slice(author.as_bytes());
            out.extend_from_slice(&message_id.to_be_bytes());
            out.push(*emoji);
            out.push(u8::from(*add));
            out.extend_from_slice(&time.to_be_bytes());
            out.extend_from_slice(signature);
        }
        StageHand { channel, raised, time, signature } if !channel.is_empty() && signed(signature) => {
            out.push(CONTROL_STAGE_HAND);
            out.push(u8::from(*raised));
            out.extend_from_slice(&time.to_be_bytes());
            out.extend_from_slice(signature);
            packet::write_short_string(&mut out, channel, MAX_CHANNEL_BYTES);
        }
        StageGrant { speaker, channel, allowed, time, signature } if !channel.is_empty() && !speaker.is_nil() && signed(signature) => {
            out.push(CONTROL_STAGE_GRANT);
            out.extend_from_slice(speaker.as_bytes());
            out.push(u8::from(*allowed));
            out.extend_from_slice(&time.to_be_bytes());
            out.extend_from_slice(signature);
            packet::write_short_string(&mut out, channel, MAX_CHANNEL_BYTES);
        }
        Ping { reply, stamp } => {
            out.push(CONTROL_PING);
            out.push(u8::from(*reply));
            out.extend_from_slice(&stamp.to_be_bytes());
        }
        _ => return None,
    }
    Some(out)
}

fn guid(data: &[u8]) -> Uuid {
    Uuid::from_bytes(data[..16].try_into().unwrap())
}

fn i64_at(data: &[u8]) -> i64 {
    i64::from_be_bytes(data[..8].try_into().unwrap())
}

fn u64_at(data: &[u8]) -> u64 {
    u64::from_be_bytes(data[..8].try_into().unwrap())
}

pub fn read_chat_control(body: &[u8]) -> Option<ChatControlMessage> {
    use ChatControlMessage::*;
    let (&kind, rest) = body.split_first()?;
    match kind {
        CONTROL_TYPING => {
            if rest.len() < 2 {
                return None;
            }
            let activity = ChatActivity::from_byte(rest[0])?;
            let mut offset = 1;
            let raw = packet::read_short_string(rest, &mut offset)?;
            let mut channel = None;
            if !raw.is_empty() {
                let clean = channels::clean_name(RoomChannelKind::Text, Some(&raw));
                if clean.is_empty() {
                    return None;
                }
                if !channels::is_default_text(Some(&clean)) {
                    channel = Some(clean);
                }
            }
            Some(Typing { activity, channel })
        }
        CONTROL_EDIT => {
            if rest.len() < 18 + SIGNATURE_BYTES {
                return None;
            }
            let length = usize::from(u16::from_be_bytes([rest[16], rest[17]]));
            if rest.len() != 18 + length + SIGNATURE_BYTES {
                return None;
            }
            let new = std::str::from_utf8(&rest[18..18 + length]).ok()?.to_string();
            Some(Edit { message_id: u64_at(rest), time: u64_at(&rest[8..]) as i64, text: new, signature: rest[18 + length..].to_vec() })
        }
        CONTROL_DELETE => {
            if rest.len() != 24 + SIGNATURE_BYTES {
                return None;
            }
            let author = guid(rest);
            (!author.is_nil()).then(|| Delete { author, message_id: u64_at(&rest[16..]), signature: rest[24..].to_vec() })
        }
        CONTROL_POLL_START => {
            if rest.len() != 16 + 16 + 8 + 1 + SIGNATURE_BYTES {
                return None;
            }
            let (poll_id, target) = (guid(rest), guid(&rest[16..]));
            if poll_id.is_nil() || target.is_nil() {
                return None;
            }
            Some(PollStart { poll_id, target, started: i64_at(&rest[32..]), eligible: i32::from(rest[40]), signature: rest[41..].to_vec() })
        }
        CONTROL_POLL_VOTE => {
            if rest.len() != 16 + 16 + 8 + 1 + PUBLIC_KEY_BYTES + SIGNATURE_BYTES {
                return None;
            }
            let (poll_id, target) = (guid(rest), guid(&rest[16..]));
            let key = rest[41..41 + PUBLIC_KEY_BYTES].to_vec();
            if poll_id.is_nil() || target.is_nil() || rest[40] > 1 || !signer::is_valid_public_key(&key) {
                return None;
            }
            Some(PollVote {
                poll_id,
                target,
                started: i64_at(&rest[32..]),
                yes: rest[40] == 1,
                key,
                signature: rest[41 + PUBLIC_KEY_BYTES..].to_vec(),
            })
        }
        CONTROL_ADMIN_POLL_START => {
            let fixed = 16 + AdminActionSpec::WIRE_BYTES + 8 + 1 + 2 * SIGNATURE_BYTES;
            if rest.len() < fixed + 1 || rest.len() != fixed + 1 + rest[fixed] as usize || rest[fixed] as usize > MAX_DECREE_TEXT_BYTES {
                return None;
            }
            let poll_id = guid(rest);
            if poll_id.is_nil() {
                return None;
            }
            let spec = AdminActionSpec::read(&rest[16..16 + AdminActionSpec::WIRE_BYTES])?;
            let at = 16 + AdminActionSpec::WIRE_BYTES;
            Some(AdminPollStart {
                poll_id,
                spec,
                started: i64_at(&rest[at..]),
                eligible: i32::from(rest[at + 8]),
                start_signature: rest[at + 9..at + 9 + SIGNATURE_BYTES].to_vec(),
                vote_signature: rest[at + 9 + SIGNATURE_BYTES..at + 9 + 2 * SIGNATURE_BYTES].to_vec(),
                text: text::decode_lossy(&rest[fixed + 1..]),
            })
        }
        CONTROL_ADMIN_POLL_VOTE => {
            if rest.len() != 16 + 8 + 1 + SIGNATURE_BYTES || rest[24] > 1 {
                return None;
            }
            let poll_id = guid(rest);
            (!poll_id.is_nil()).then(|| AdminPollVote { poll_id, started: i64_at(&rest[16..]), yes: rest[24] == 1, signature: rest[25..].to_vec() })
        }
        CONTROL_REACTION => {
            if rest.len() != 34 + SIGNATURE_BYTES {
                return None;
            }
            let author = guid(rest);
            if author.is_nil() || !is_valid_reaction(i32::from(rest[24])) || rest[25] > 1 {
                return None;
            }
            Some(Reaction {
                author,
                message_id: u64_at(&rest[16..]),
                emoji: rest[24],
                add: rest[25] == 1,
                time: i64_at(&rest[26..]),
                signature: rest[34..].to_vec(),
            })
        }
        CONTROL_STAGE_HAND => {
            const FIXED: usize = 1 + 8 + SIGNATURE_BYTES;
            if rest.len() < FIXED + 2 || rest[0] > 1 {
                return None;
            }
            let mut offset = FIXED;
            let channel = packet::read_short_string(rest, &mut offset)?;
            if channel.is_empty() || offset != rest.len() {
                return None;
            }
            Some(StageHand { channel, raised: rest[0] == 1, time: i64_at(&rest[1..]), signature: rest[9..9 + SIGNATURE_BYTES].to_vec() })
        }
        CONTROL_STAGE_GRANT => {
            const FIXED: usize = 16 + 1 + 8 + SIGNATURE_BYTES;
            if rest.len() < FIXED + 2 || rest[16] > 1 {
                return None;
            }
            let speaker = guid(rest);
            if speaker.is_nil() {
                return None;
            }
            let mut offset = FIXED;
            let channel = packet::read_short_string(rest, &mut offset)?;
            if channel.is_empty() || offset != rest.len() {
                return None;
            }
            Some(StageGrant {
                speaker,
                channel,
                allowed: rest[16] == 1,
                time: i64_at(&rest[17..]),
                signature: rest[25..25 + SIGNATURE_BYTES].to_vec(),
            })
        }
        CONTROL_PING => {
            if rest.len() != 9 || rest[0] > 1 {
                return None;
            }
            Some(Ping { reply: rest[0] == 1, stamp: i64_at(&rest[1..]) })
        }
        _ => None,
    }
}

// ───────────────────────── O que se assina ─────────────────────────

/// O que quem apaga uma mensagem assina: "SFDELETE1", quem apaga, o autor e o número da mensagem.
pub fn edit_statement(author: Uuid, message_id: u64, time: i64, text: &str) -> Vec<u8> {
    let mut data = Vec::with_capacity(7 + 16 + 16 + text.len());
    data.extend_from_slice(b"SFEDIT1");
    data.extend_from_slice(author.as_bytes());
    data.extend_from_slice(&message_id.to_be_bytes());
    data.extend_from_slice(&time.to_be_bytes());
    data.extend_from_slice(text.as_bytes());
    data
}

pub fn delete_statement(actor: Uuid, author: Uuid, message_id: u64) -> Vec<u8> {
    let mut data = Vec::with_capacity(9 + 16 + 16 + 8);
    data.extend_from_slice(b"SFDELETE1");
    data.extend_from_slice(actor.as_bytes());
    data.extend_from_slice(author.as_bytes());
    data.extend_from_slice(&message_id.to_be_bytes());
    data
}

fn statement(tag: &[u8], actor: Uuid, other: Uuid, channel: &str, flag: bool, time: i64) -> Vec<u8> {
    let mut data = Vec::with_capacity(tag.len() + 16 + 16 + 1 + 8 + channel.len());
    data.extend_from_slice(tag);
    data.extend_from_slice(actor.as_bytes());
    data.extend_from_slice(other.as_bytes());
    data.push(u8::from(flag));
    data.extend_from_slice(&time.to_be_bytes());
    data.extend_from_slice(channel.as_bytes());
    data
}

pub fn stage_hand_statement(actor: Uuid, channel: &str, raised: bool, time: i64) -> Vec<u8> {
    statement(b"SFSTAGEHAND1", actor, Uuid::nil(), channel, raised, time)
}

pub fn stage_grant_statement(actor: Uuid, speaker: Uuid, channel: &str, allowed: bool, time: i64) -> Vec<u8> {
    statement(b"SFSTAGEGRANT1", actor, speaker, channel, allowed, time)
}

pub fn reaction_statement(actor: Uuid, author: Uuid, message_id: u64, emoji: u8, add: bool, time: i64) -> Vec<u8> {
    let mut data = Vec::with_capacity(8 + 16 + 16 + 8 + 1 + 1 + 8);
    data.extend_from_slice(b"SFREACT1");
    data.extend_from_slice(actor.as_bytes());
    data.extend_from_slice(author.as_bytes());
    data.extend_from_slice(&message_id.to_be_bytes());
    data.push(emoji);
    data.push(u8::from(add));
    data.extend_from_slice(&time.to_be_bytes());
    data
}
