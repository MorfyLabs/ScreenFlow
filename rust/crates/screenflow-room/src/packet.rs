//! Datagramas da sala da rede (porta 47802): presença, chat e voz. Começam com "SR". Porta de `RoomProtocol.cs`.

use std::net::{IpAddr, Ipv4Addr};

use screenflow_protocol::control::StreamMode;
use screenflow_security::{b64, signer};
use uuid::Uuid;

use crate::attachments::{self, ChatFile, ChatReply, ChatSticker, ChatVoice};
use crate::blob::{self, RoomBlobRef};
use crate::channels::{self, RoomChannel, RoomChannelKind};
use crate::status::{self, UserStatus};
use crate::text;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RoomPacketType {
    Presence = 1,
    Leave = 2,
    Chat = 3,
    ChatAck = 4,
    Voice = 5,
    HistoryRequest = 6,
    BlobRequest = 7,
    BlobChunk = 8,
    Sealed = 9,
    Rekey = 10,
    Roster = 11,
    Relay = 12,
    ServerInfo = 13,
    ChannelOp = 14,
    PeerList = 15,
    ChannelTable = 16,
    Direct = 17,
    DirectAck = 18,
    Governance = 19,
    ChatControl = 20,
    PublicServerAd = 21,
    PublicServerJoin = 22,
    PublicServerInvite = 23,
}

impl RoomPacketType {
    pub fn from_byte(value: u8) -> Option<Self> {
        use RoomPacketType::*;
        const ALL: [RoomPacketType; 23] = [
            Presence, Leave, Chat, ChatAck, Voice, HistoryRequest, BlobRequest, BlobChunk, Sealed, Rekey, Roster, Relay, ServerInfo, ChannelOp,
            PeerList, ChannelTable, Direct, DirectAck, Governance, ChatControl, PublicServerAd, PublicServerJoin, PublicServerInvite,
        ];
        ALL.get((value as usize).checked_sub(1)?).copied()
    }
}

/// As marcas da presença (`PresenceFlags` do C#).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PresenceFlags(pub u16);

impl PresenceFlags {
    pub const NONE: Self = Self(0);
    pub const IN_VOICE: Self = Self(1);
    pub const MUTED: Self = Self(2);
    pub const DEAFENED: Self = Self(4);
    pub const LIVE: Self = Self(8);
    pub const LIVE_AUDIO: Self = Self(16);
    pub const LIVE_CAMERA: Self = Self(32);
    pub const WATCHING: Self = Self(64);
    pub const PIN_REQUIRED: Self = Self(128);
    pub const WANTS_REPLY: Self = Self(256);
    pub const CHANNELS: Self = Self(512);
    pub const IN_VOICE_CHANNEL: Self = Self(1024);
    pub const SERVER: Self = Self(2048);
    pub const VIA_SERVER: Self = Self(4096);
    pub const MEMBERS_ONLY: Self = Self(8192);

    pub fn has(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }
}

impl std::ops::BitOr for PresenceFlags {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl std::ops::BitOrAssign for PresenceFlags {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// "tela, câmera e áudio" (`StreamModes.Summary`).
pub fn stream_summary(mode: StreamMode, audio: bool, camera_with_screen: bool) -> String {
    if mode == StreamMode::AudioOnly {
        return "só o áudio (festa de música)".into();
    }
    let mut parts = Vec::with_capacity(3);
    if mode == StreamMode::Screen {
        parts.push("tela");
    }
    if mode == StreamMode::Camera || camera_with_screen {
        parts.push("câmera");
    }
    if audio {
        parts.push("áudio");
    }
    match parts.len() {
        1 => format!("só a {}", parts[0]),
        2 => format!("{} e {}", parts[0], parts[1]),
        _ => format!("{}, {} e {}", parts[0], parts[1], parts[2]),
    }
}

/// Imagem de uma mensagem do chat: o arquivo e o tamanho em pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatImage {
    pub id: String,
    pub size: i32,
    pub width: i32,
    pub height: i32,
}

impl ChatImage {
    pub fn blob(&self) -> RoomBlobRef {
        RoomBlobRef { id: self.id.clone(), size: self.size }
    }

    fn is_valid(&self) -> bool {
        self.size > 0
            && self.size <= blob::MAX_IMAGE_BYTES
            && self.width > 0
            && self.width <= blob::MAX_IMAGE_SIDE
            && self.height > 0
            && self.height <= blob::MAX_IMAGE_SIDE
    }
}

pub const DEFAULT_CONTROL_PORT: i32 = 47801;

/// Como um PC aparece na sala.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomPresence {
    pub name: String,
    pub version: String,
    pub flags: PresenceFlags,
    pub live_mode: StreamMode,
    pub viewers: i32,
    pub control_port: i32,
    pub live_address: Option<IpAddr>,
    pub sequence: u32,
    pub avatar: Option<RoomBlobRef>,
    pub voice_channel: Option<String>,
    pub channels: Option<Vec<RoomChannel>>,
    pub exchange_key: Option<String>,
    pub identity_key: Option<String>,
    pub live_addresses: Option<Vec<IpAddr>>,
    pub signing_key: Option<String>,
    pub status: UserStatus,
    pub activity: Option<String>,
    pub custom_status: Option<String>,
    /// A imagem pequena da transmissão, para o quadro da chamada.
    pub live_preview: Option<RoomBlobRef>,
}

impl RoomPresence {
    pub fn new(name: impl Into<String>, version: impl Into<String>, flags: PresenceFlags) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            flags,
            live_mode: StreamMode::Screen,
            viewers: 0,
            control_port: DEFAULT_CONTROL_PORT,
            live_address: None,
            sequence: 0,
            avatar: None,
            voice_channel: None,
            channels: None,
            exchange_key: None,
            identity_key: None,
            live_addresses: None,
            signing_key: None,
            status: UserStatus::Available,
            activity: None,
            custom_status: None,
            live_preview: None,
        }
    }

    /// Os endereços para assistir: o principal primeiro, depois os outros (sem repetir).
    pub fn watch_addresses(&self) -> Vec<IpAddr> {
        let mut list = Vec::new();
        list.extend(self.live_address);
        for other in self.live_addresses.iter().flatten() {
            if !list.contains(other) {
                list.push(*other);
            }
        }
        list
    }

    pub fn members_only(&self) -> bool {
        self.flags.has(PresenceFlags::MEMBERS_ONLY)
    }

    pub fn in_voice(&self) -> bool {
        self.flags.has(PresenceFlags::IN_VOICE)
    }

    /// O canal de voz em que está (`None` fora da voz). As versões antigas na voz estão sempre na "Geral".
    pub fn current_voice_channel(&self) -> Option<&str> {
        if self.in_voice() {
            return Some(channels::DEFAULT_VOICE_NAME);
        }
        if self.flags.has(PresenceFlags::IN_VOICE_CHANNEL) {
            return self.voice_channel.as_deref().filter(|c| !c.is_empty());
        }
        None
    }

    pub fn in_any_voice(&self) -> bool {
        self.current_voice_channel().is_some()
    }

    pub fn supports_channels(&self) -> bool {
        self.flags.has(PresenceFlags::CHANNELS)
    }

    pub fn created_channels(&self) -> &[RoomChannel] {
        self.channels.as_deref().unwrap_or(&[])
    }

    pub fn in_voice_channel(&self, channel: Option<&str>) -> bool {
        channel.is_some() && self.current_voice_channel().is_some_and(|mine| channels::same_name(Some(mine), channel))
    }

    pub fn muted(&self) -> bool {
        self.flags.has(PresenceFlags::MUTED)
    }

    pub fn deafened(&self) -> bool {
        self.flags.has(PresenceFlags::DEAFENED)
    }

    pub fn live(&self) -> bool {
        self.flags.has(PresenceFlags::LIVE)
    }

    pub fn watching(&self) -> bool {
        self.flags.has(PresenceFlags::WATCHING)
    }

    pub fn is_server(&self) -> bool {
        self.flags.has(PresenceFlags::SERVER)
    }

    pub fn live_via_server(&self) -> bool {
        self.live() && self.flags.has(PresenceFlags::VIA_SERVER)
    }

    /// O que está ao vivo, em palavras. Vazio se não está transmitindo.
    pub fn live_summary(&self) -> String {
        if !self.live() {
            return String::new();
        }
        stream_summary(self.live_mode, self.flags.has(PresenceFlags::LIVE_AUDIO), self.flags.has(PresenceFlags::LIVE_CAMERA))
    }
}

/// Mensagem do chat da rede.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomChatMessage {
    pub author_id: Uuid,
    pub author_name: String,
    pub message_id: u64,
    /// Hora em milissegundos desde 1970 (UTC).
    pub time_ms: i64,
    pub text: String,
    pub history: bool,
    pub image: Option<ChatImage>,
    pub channel: Option<String>,
    pub file: Option<ChatFile>,
    pub voice: Option<ChatVoice>,
    pub sticker: Option<ChatSticker>,
    pub reply: Option<ChatReply>,
    /// (2.0.4) Veio de outra conversa.
    pub forwarded: bool,
    /// (2.1.2) O autor mudou o texto depois de mandar.
    pub edited: bool,
}

impl RoomChatMessage {
    pub fn new(author_id: Uuid, author_name: impl Into<String>, message_id: u64, time_ms: i64, text: impl Into<String>) -> Self {
        Self {
            author_id,
            author_name: author_name.into(),
            message_id,
            time_ms,
            text: text.into(),
            history: false,
            image: None,
            channel: None,
            file: None,
            voice: None,
            sticker: None,
            reply: None,
            forwarded: false,
            edited: false,
        }
    }

    /// A legenda (vazia quando o texto é só o aviso para as versões antigas).
    pub fn caption(&self) -> &str {
        let placeholder = (self.image.is_some() && self.text == IMAGE_PLACEHOLDER)
            || self.file.as_ref().is_some_and(|f| self.text == f.placeholder())
            || self.voice.as_ref().is_some_and(|v| self.text == v.placeholder())
            || self.sticker.as_ref().is_some_and(|s| self.text == s.placeholder());
        if placeholder { "" } else { &self.text }
    }

    pub fn channel_name(&self) -> &str {
        self.channel.as_deref().filter(|c| !c.is_empty()).unwrap_or(channels::DEFAULT_TEXT_NAME)
    }

    pub fn in_default_channel(&self) -> bool {
        channels::is_default_text(self.channel.as_deref())
    }

    /// A citação desta mensagem (`ChatReplies.For`).
    pub fn reply_quote(&self) -> ChatReply {
        let mut text = self.caption().to_string();
        if text.is_empty() {
            text = if self.sticker.is_some() {
                "🖼️ Figurinha".into()
            } else if self.voice.is_some() {
                "🎤 Mensagem de voz".into()
            } else if let Some(file) = &self.file {
                format!("📎 {}", file.name)
            } else if self.image.is_some() {
                "📷 Imagem".into()
            } else {
                String::new()
            };
        }
        ChatReply {
            author_id: self.author_id,
            message_id: self.message_id,
            author_name: text::clean_name(Some(&self.author_name)),
            snippet: attachments::reply_snippet(Some(&text)),
        }
    }
}

pub const MAGIC: u16 = 0x5352;
pub const VERSION: u8 = 1;
pub const HEADER_SIZE: usize = 20;
pub const MAXIMUM_SIZE: usize = 1400;
pub const MAX_NAME_LENGTH: usize = 40;
pub const MAX_TEXT_LENGTH: usize = 500;
pub const MAX_TEXT_BYTES: usize = 1100;
pub const MAX_VOICE_FRAME_BYTES: usize = 400;
pub const MAX_LIVE_ADDRESSES: usize = 6;
pub const MAX_ROSTER: usize = 64;
/// `RoomSeal.MaximumSealedSize`: o pacote mais o prefixo (cabeçalho, marca da chave, época), o nonce e a tag.
pub const MAXIMUM_SEALED_SIZE: usize = MAXIMUM_SIZE + HEADER_SIZE + 8 + 4 + 12 + 16;
pub const MAX_RELAY_TARGETS: usize = 32;
pub const MAXIMUM_RELAY_SIZE: usize = HEADER_SIZE + 1 + MAX_RELAY_TARGETS * 16 + MAXIMUM_SEALED_SIZE;
pub const PUBLIC_KEY_BYTES: usize = 65;
/// `RoomSeal.NonceBytes + RoomKeys.SecretBytes + RoomSeal.TagBytes`.
pub const WRAPPED_KEY_BYTES: usize = 12 + 32 + 16;

pub const IMAGE_PLACEHOLDER: &str = "📷 Imagem (atualize o ScreenFlow para ver)";

const HISTORY_FLAG: u8 = 1;
const IMAGE_FLAG: u8 = 2;
const CHANNEL_FLAG: u8 = 4;
const EXTRAS_FLAG: u8 = 8;
const AVATAR_FIELD: u8 = 1;
const VOICE_CHANNEL_FIELD: u8 = 2;
const CREATED_CHANNEL_FIELD: u8 = 3;
const EXCHANGE_KEY_FIELD: u8 = 4;
const IDENTITY_KEY_FIELD: u8 = 5;
const LIVE_ADDRESSES_FIELD: u8 = 6;
const SIGNING_KEY_FIELD: u8 = 7;
const STATUS_FIELD: u8 = 8;
const ACTIVITY_FIELD: u8 = 9;
const CUSTOM_STATUS_FIELD: u8 = 10;
/// Só no app em Rust: quem não conhece o campo pula ele.
const LIVE_PREVIEW_FIELD: u8 = 11;
pub(crate) const MAX_CHANNEL_BYTES: usize = channels::MAX_NAME_LENGTH * 4;
const REKEY_BODY_BYTES: usize = 16 + 4 + PUBLIC_KEY_BYTES + WRAPPED_KEY_BYTES;

fn be_u16(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(data[at..at + 2].try_into().unwrap())
}

fn be_u32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}

fn be_i32(data: &[u8], at: usize) -> i32 {
    i32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}

fn be_u64(data: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(data[at..at + 8].try_into().unwrap())
}

fn guid(data: &[u8], at: usize) -> Uuid {
    Uuid::from_bytes(data[at..at + 16].try_into().unwrap())
}

// ───────────────────────── Cabeçalho ─────────────────────────

/// O tipo e quem mandou, se o pacote é da sala e cabe no limite do tipo.
pub fn read_header(data: &[u8]) -> Option<(RoomPacketType, Uuid)> {
    if data.len() < HEADER_SIZE || be_u16(data, 0) != MAGIC || data[2] != VERSION {
        return None;
    }
    let kind = RoomPacketType::from_byte(data[3])?;
    let limit = match kind {
        RoomPacketType::Sealed => MAXIMUM_SEALED_SIZE,
        RoomPacketType::Relay => MAXIMUM_RELAY_SIZE,
        _ => MAXIMUM_SIZE,
    };
    if data.len() > limit {
        return None;
    }
    let sender = guid(data, 4);
    (!sender.is_nil()).then_some((kind, sender))
}

pub fn write_header(out: &mut Vec<u8>, kind: RoomPacketType, sender: Uuid) {
    out.extend_from_slice(&MAGIC.to_be_bytes());
    out.push(VERSION);
    out.push(kind as u8);
    out.extend_from_slice(sender.as_bytes());
}

fn header(kind: RoomPacketType, sender: Uuid, capacity: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_SIZE + capacity);
    write_header(&mut out, kind, sender);
    out
}

pub fn body(packet: &[u8]) -> &[u8] {
    &packet[HEADER_SIZE..]
}

// ───────────────────────── Sala privada ─────────────────────────

/// A chave nova da sala, cifrada só para `recipient` (vai dentro de um pacote lacrado).
pub fn rekey(sender: Uuid, recipient: Uuid, epoch: u32, sender_public_key: &str, wrapped: &[u8]) -> Option<Vec<u8>> {
    let key = b64::decode(sender_public_key)?;
    if key.len() != PUBLIC_KEY_BYTES || wrapped.len() != WRAPPED_KEY_BYTES {
        return None;
    }
    let mut out = header(RoomPacketType::Rekey, sender, REKEY_BODY_BYTES);
    out.extend_from_slice(recipient.as_bytes());
    out.extend_from_slice(&epoch.to_be_bytes());
    out.extend_from_slice(&key);
    out.extend_from_slice(wrapped);
    Some(out)
}

pub struct Rekey {
    pub recipient: Uuid,
    pub epoch: u32,
    pub sender_public_key: String,
    pub wrapped: Vec<u8>,
}

pub fn read_rekey(body: &[u8]) -> Option<Rekey> {
    if body.len() != REKEY_BODY_BYTES {
        return None;
    }
    let recipient = guid(body, 0);
    (!recipient.is_nil()).then(|| Rekey {
        recipient,
        epoch: be_u32(body, 16),
        sender_public_key: b64::encode(&body[20..20 + PUBLIC_KEY_BYTES]),
        wrapped: body[20 + PUBLIC_KEY_BYTES..].to_vec(),
    })
}

/// Quem o dono aprovou e se a sala é só para quem foi aprovado (vai dentro de um pacote lacrado).
pub fn roster(sender: Uuid, approved_only: bool, members: &[Uuid]) -> Vec<u8> {
    let mut distinct: Vec<Uuid> = Vec::new();
    for member in members {
        if !member.is_nil() && !distinct.contains(member) {
            distinct.push(*member);
        }
    }
    distinct.truncate(MAX_ROSTER);
    let mut out = header(RoomPacketType::Roster, sender, 2 + distinct.len() * 16);
    out.push(approved_only as u8);
    out.push(distinct.len() as u8);
    for member in &distinct {
        out.extend_from_slice(member.as_bytes());
    }
    out
}

pub fn read_roster(body: &[u8]) -> Option<(bool, Vec<Uuid>)> {
    if body.len() < 2 {
        return None;
    }
    let count = body[1] as usize;
    if count > MAX_ROSTER || body.len() != 2 + count * 16 {
        return None;
    }
    Some((body[0] == 1, (0..count).map(|i| guid(body, 2 + i * 16)).collect()))
}

// ───────────────────────── Presença ─────────────────────────

pub(crate) fn write_short_string(out: &mut Vec<u8>, value: &str, max_bytes: usize) {
    let bytes = text::trim_to_bytes(value, max_bytes.min(255)).as_bytes();
    out.push(bytes.len() as u8);
    out.extend_from_slice(bytes);
}

pub(crate) fn read_short_string(data: &[u8], offset: &mut usize) -> Option<String> {
    let length = *data.get(*offset)? as usize;
    if *offset + 1 + length > data.len() {
        return None;
    }
    let value = text::decode_lossy(&data[*offset + 1..*offset + 1 + length]);
    *offset += 1 + length;
    Some(value)
}

/// Uma chave pública P-256 em base64 (65 bytes começando em 0x04).
fn decode_key(base64: &str) -> Option<Vec<u8>> {
    b64::decode(base64).filter(|k| k.len() == PUBLIC_KEY_BYTES && k[0] == 0x04)
}

fn ipv4_of(address: &IpAddr) -> Option<Ipv4Addr> {
    match address {
        IpAddr::V4(v4) => Some(*v4),
        IpAddr::V6(_) => None,
    }
}

pub fn presence(sender: Uuid, presence: &RoomPresence) -> Vec<u8> {
    let mut out = header(RoomPacketType::Presence, sender, MAXIMUM_SIZE - HEADER_SIZE);
    out.extend_from_slice(&presence.sequence.to_be_bytes());
    out.extend_from_slice(&presence.flags.0.to_be_bytes());
    out.push(presence.live_mode as u8);
    out.extend_from_slice(&(presence.viewers.clamp(0, u16::MAX as i32) as u16).to_be_bytes());
    out.extend_from_slice(&(presence.control_port.clamp(0, u16::MAX as i32) as u16).to_be_bytes());
    let address = presence.live_address.as_ref().and_then(ipv4_of).unwrap_or(Ipv4Addr::UNSPECIFIED);
    out.extend_from_slice(&address.octets());
    write_short_string(&mut out, &text::clean_name(Some(&presence.name)), MAX_NAME_LENGTH * 4);
    write_short_string(&mut out, text::truncate(&presence.version, 24), 64);
    if let Some(avatar) = &presence.avatar
        && let Some(hash) = blob::parse_id(Some(&avatar.id))
        && avatar.size > 0
        && avatar.size <= blob::MAX_AVATAR_BYTES
    {
        out.push(AVATAR_FIELD);
        out.push((blob::ID_BYTES + 4) as u8);
        out.extend_from_slice(&hash);
        out.extend_from_slice(&avatar.size.to_be_bytes());
    }
    if let Some(voice) = &presence.voice_channel {
        let name = channels::clean_name(RoomChannelKind::Voice, Some(voice));
        if !name.is_empty() {
            out.push(VOICE_CHANNEL_FIELD);
            write_short_string(&mut out, &name, MAX_CHANNEL_BYTES);
        }
    }
    if let Some(bytes) = presence.exchange_key.as_deref().and_then(decode_key) {
        out.push(EXCHANGE_KEY_FIELD);
        out.push(bytes.len() as u8);
        out.extend_from_slice(&bytes);
    }
    if let Some(bytes) = presence.identity_key.as_deref().and_then(decode_key) {
        out.push(IDENTITY_KEY_FIELD);
        out.push(bytes.len() as u8);
        out.extend_from_slice(&bytes);
    }
    if let Some(addresses) = &presence.live_addresses {
        let mut list: Vec<Ipv4Addr> = Vec::new();
        for address in addresses.iter().filter_map(ipv4_of) {
            if !address.is_unspecified() && !list.contains(&address) && list.len() < MAX_LIVE_ADDRESSES {
                list.push(address);
            }
        }
        if !list.is_empty() {
            out.push(LIVE_ADDRESSES_FIELD);
            out.push((list.len() * 4) as u8);
            for address in list {
                out.extend_from_slice(&address.octets());
            }
        }
    }
    if let Some(bytes) = signer::decode_public_key(presence.signing_key.as_deref()) {
        out.push(SIGNING_KEY_FIELD);
        out.push(bytes.len() as u8);
        out.extend_from_slice(&bytes);
    }
    if presence.status != UserStatus::Available {
        out.extend_from_slice(&[STATUS_FIELD, 1, presence.status as u8]);
    }
    let activity = text::clean_name(presence.activity.as_deref());
    if !activity.is_empty() {
        out.push(ACTIVITY_FIELD);
        write_short_string(&mut out, &activity, MAX_NAME_LENGTH * 4);
    }
    let custom = status::clean_custom(presence.custom_status.as_deref());
    if !custom.is_empty() {
        out.push(CUSTOM_STATUS_FIELD);
        write_short_string(&mut out, &custom, status::MAX_CUSTOM_LENGTH * 4);
    }
    if let Some(preview) = &presence.live_preview
        && let Some(hash) = blob::parse_id(Some(&preview.id))
        && preview.size > 0
        && preview.size <= blob::MAX_AVATAR_BYTES
    {
        out.push(LIVE_PREVIEW_FIELD);
        out.push((blob::ID_BYTES + 4) as u8);
        out.extend_from_slice(&hash);
        out.extend_from_slice(&preview.size.to_be_bytes());
    }
    let max_channels = if presence.is_server() { channels::MAX_PER_SERVER } else { channels::MAX_PER_PERSON };
    for channel in channels::normalize(presence.channels.iter().flatten(), max_channels) {
        let bytes = text::trim_to_bytes(&channel.name, MAX_CHANNEL_BYTES).as_bytes();
        if out.len() + 3 + bytes.len() > MAXIMUM_SIZE {
            break;
        }
        out.push(CREATED_CHANNEL_FIELD);
        out.push((bytes.len() + 1) as u8);
        out.push(channel.kind as u8);
        out.extend_from_slice(bytes);
    }
    out
}

pub fn read_presence(body: &[u8]) -> Option<RoomPresence> {
    if body.len() < 15 {
        return None;
    }
    let sequence = be_u32(body, 0);
    let flags = PresenceFlags(be_u16(body, 4));
    let mode = StreamMode::from_i64(body[6] as i64).unwrap_or(StreamMode::Screen);
    let viewers = be_u16(body, 7) as i32;
    let port = be_u16(body, 9) as i32;
    let address = Ipv4Addr::from(<[u8; 4]>::try_from(&body[11..15]).unwrap());
    let mut offset = 15;
    let name = read_short_string(body, &mut offset)?;
    let version = read_short_string(body, &mut offset)?;
    let name = text::clean_name(Some(&name));
    if name.is_empty() {
        return None;
    }
    let mut presence = RoomPresence::new(name, text::truncate(&version, 24), flags);
    presence.live_mode = mode;
    presence.viewers = viewers;
    presence.control_port = port;
    presence.live_address = (!address.is_unspecified()).then_some(IpAddr::V4(address));
    presence.sequence = sequence;
    let max_channels = if flags.has(PresenceFlags::SERVER) { channels::MAX_PER_SERVER } else { channels::MAX_PER_PERSON };
    let mut created: Option<Vec<RoomChannel>> = None;
    let mut live: Option<Vec<IpAddr>> = None;
    while offset + 2 <= body.len() {
        let field = body[offset];
        let length = body[offset + 1] as usize;
        offset += 2;
        if offset + length > body.len() {
            break;
        }
        let value = &body[offset..offset + length];
        offset += length;
        match field {
            AVATAR_FIELD if length == blob::ID_BYTES + 4 => {
                let size = be_i32(value, blob::ID_BYTES);
                if size > 0 && size <= blob::MAX_AVATAR_BYTES {
                    presence.avatar = Some(RoomBlobRef { id: blob::id_text(&value[..blob::ID_BYTES]), size });
                }
            }
            LIVE_PREVIEW_FIELD if length == blob::ID_BYTES + 4 => {
                let size = be_i32(value, blob::ID_BYTES);
                if size > 0 && size <= blob::MAX_AVATAR_BYTES {
                    presence.live_preview = Some(RoomBlobRef { id: blob::id_text(&value[..blob::ID_BYTES]), size });
                }
            }
            VOICE_CHANNEL_FIELD if length > 0 => {
                let clean = channels::clean_name(RoomChannelKind::Voice, Some(&text::decode_lossy(value)));
                if !clean.is_empty() {
                    presence.voice_channel = Some(clean);
                }
            }
            EXCHANGE_KEY_FIELD if length == PUBLIC_KEY_BYTES && value[0] == 0x04 => presence.exchange_key = Some(b64::encode(value)),
            IDENTITY_KEY_FIELD if length == PUBLIC_KEY_BYTES && value[0] == 0x04 => presence.identity_key = Some(b64::encode(value)),
            LIVE_ADDRESSES_FIELD if length > 0 && length.is_multiple_of(4) && length / 4 <= MAX_LIVE_ADDRESSES => {
                for chunk in value.chunks(4) {
                    let item = Ipv4Addr::from(<[u8; 4]>::try_from(chunk).unwrap());
                    if item.is_unspecified() || item.is_broadcast() || item.is_loopback() {
                        continue;
                    }
                    let list = live.get_or_insert_with(Vec::new);
                    if !list.contains(&IpAddr::V4(item)) {
                        list.push(IpAddr::V4(item));
                    }
                }
            }
            SIGNING_KEY_FIELD if length == PUBLIC_KEY_BYTES && value[0] == 0x04 => presence.signing_key = Some(b64::encode(value)),
            STATUS_FIELD if length == 1 => presence.status = UserStatus::from_byte(value[0]),
            ACTIVITY_FIELD if length > 0 => {
                let clean = text::clean_name(Some(&text::decode_lossy(value)));
                if !clean.is_empty() {
                    presence.activity = Some(clean);
                }
            }
            CUSTOM_STATUS_FIELD if length > 0 && length <= status::MAX_CUSTOM_LENGTH * 4 => {
                if let Ok(text) = std::str::from_utf8(value) {
                    let clean = status::clean_custom(Some(text));
                    if !clean.is_empty() {
                        presence.custom_status = Some(clean);
                    }
                }
            }
            CREATED_CHANNEL_FIELD if length > 1 && created.as_ref().map_or(0, Vec::len) < max_channels => {
                let channel = RoomChannelKind::from_byte(value[0])
                    .and_then(|kind| channels::create(kind, Some(&text::decode_lossy(&value[1..]))))
                    .filter(|c| !c.is_default());
                if let Some(channel) = channel {
                    let list = created.get_or_insert_with(Vec::new);
                    if !list.iter().any(|c| c.same(&channel)) {
                        list.push(channel);
                    }
                }
            }
            _ => {}
        }
    }
    presence.channels = created;
    presence.live_addresses = live;
    Some(presence)
}

pub fn leave(sender: Uuid) -> Vec<u8> {
    header(RoomPacketType::Leave, sender, 0)
}

pub fn history_request(sender: Uuid) -> Vec<u8> {
    header(RoomPacketType::HistoryRequest, sender, 0)
}

// ───────────────────────── Chat ─────────────────────────

/// O menor e o maior instante que o `DateTimeOffset` do C# aceita (anos 1 a 9999).
const MIN_UNIX_MS: i64 = -62_135_596_800_000;
const MAX_UNIX_MS: i64 = 253_402_300_799_999;

pub fn chat(sender: Uuid, message: &RoomChatMessage) -> Vec<u8> {
    let mut out = header(RoomPacketType::Chat, sender, MAXIMUM_SIZE - HEADER_SIZE);
    out.extend_from_slice(&message.message_id.to_be_bytes());
    out.extend_from_slice(message.author_id.as_bytes());
    out.extend_from_slice(&message.time_ms.to_be_bytes());
    let image = message.image.as_ref().filter(|i| i.is_valid()).and_then(|i| Some((i, blob::parse_id(Some(&i.id))?)));
    let channel = if message.in_default_channel() {
        None
    } else {
        Some(channels::clean_name(RoomChannelKind::Text, message.channel.as_deref())).filter(|c| !c.is_empty())
    };
    let extras = encode_extras(message);
    let flags = if message.history { HISTORY_FLAG } else { 0 }
        | if image.is_some() { IMAGE_FLAG } else { 0 }
        | if channel.is_some() { CHANNEL_FLAG } else { 0 }
        | if extras.is_empty() { 0 } else { EXTRAS_FLAG };
    out.push(flags);
    write_short_string(&mut out, &text::clean_name(Some(&message.author_name)), MAX_NAME_LENGTH * 4);
    let mut clean = text::clean_text(Some(&message.text), MAX_TEXT_LENGTH);
    if clean.is_empty()
        && let Some(sticker) = message.sticker.as_ref().filter(|s| s.is_valid() && s.key.is_none())
    {
        clean = sticker.placeholder();
    }
    if clean.is_empty()
        && let Some(voice) = message.voice.as_ref().filter(|v| v.is_valid())
    {
        clean = voice.placeholder();
    }
    if clean.is_empty()
        && let Some(file) = message.file.as_ref().filter(|f| f.is_valid())
    {
        clean = file.placeholder();
    }
    if clean.is_empty() && image.is_some() {
        clean = IMAGE_PLACEHOLDER.into();
    }
    let channel_bytes = channel.as_ref().map_or(0, |c| 1 + c.len().min(MAX_CHANNEL_BYTES).min(255));
    let room = MAXIMUM_SIZE as i64
        - out.len() as i64
        - 2
        - if image.is_some() { (blob::ID_BYTES + 8) as i64 } else { 0 }
        - channel_bytes as i64
        - extras.len() as i64;
    let limit = room.min(MAX_TEXT_BYTES as i64);
    let mut text_bytes = clean.as_bytes();
    if text_bytes.len() as i64 > limit {
        text_bytes = text::trim_to_bytes(&clean, limit.max(0) as usize).as_bytes();
    }
    if text_bytes.is_empty() {
        text_bytes = "📎".as_bytes();
    }
    out.extend_from_slice(&(text_bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(text_bytes);
    if let Some((picture, hash)) = image {
        out.extend_from_slice(&hash);
        out.extend_from_slice(&picture.size.to_be_bytes());
        out.extend_from_slice(&(picture.width as u16).to_be_bytes());
        out.extend_from_slice(&(picture.height as u16).to_be_bytes());
    }
    if let Some(channel) = &channel {
        write_short_string(&mut out, channel, MAX_CHANNEL_BYTES);
    }
    out.extend_from_slice(&extras);
    out
}

/// Os campos novos de uma mensagem do chat: [tipo][tamanho (2 bytes)][valor].
fn encode_extras(message: &RoomChatMessage) -> Vec<u8> {
    let mut fields = Vec::new();
    if let Some(value) = message.file.as_ref().and_then(attachments::encode_file) {
        attachments::fields::write(&mut fields, attachments::FILE_FIELD, &value);
    }
    if let Some(voice) = message.voice.as_ref().filter(|v| v.key.is_none())
        && let Some(value) = attachments::encode_voice(voice, false)
    {
        attachments::fields::write(&mut fields, attachments::VOICE_FIELD, &value);
    }
    if let Some(sticker) = message.sticker.as_ref().filter(|s| s.key.is_none())
        && let Some(value) = attachments::encode_sticker(sticker, false)
    {
        attachments::fields::write(&mut fields, attachments::STICKER_FIELD, &value);
    }
    if let Some(reply) = message.reply.as_ref().filter(|r| r.is_valid()) {
        attachments::fields::write(&mut fields, attachments::REPLY_FIELD, &attachments::encode_reply(reply));
    }
    if message.forwarded {
        attachments::fields::write(&mut fields, attachments::FORWARD_FIELD, &[]);
    }
    if message.edited {
        attachments::fields::write(&mut fields, attachments::EDITED_FIELD, &[]);
    }
    fields
}

#[derive(Default)]
struct Extras {
    file: Option<ChatFile>,
    voice: Option<ChatVoice>,
    sticker: Option<ChatSticker>,
    reply: Option<ChatReply>,
    forwarded: bool,
    edited: bool,
}

/// Lê os campos novos; os que esta versão não conhece são pulados.
fn read_extras(data: &[u8]) -> Option<Extras> {
    let mut extras = Extras::default();
    let mut offset = 0;
    while offset < data.len() {
        if offset + 3 > data.len() {
            return None;
        }
        let kind = data[offset];
        let size = be_u16(data, offset + 1) as usize;
        offset += 3;
        if offset + size > data.len() {
            return None;
        }
        let value = &data[offset..offset + size];
        match kind {
            attachments::FILE_FIELD => {
                if let Some(file) = attachments::decode_file(value) {
                    extras.file = Some(file);
                }
            }
            attachments::VOICE_FIELD => {
                if let Some(voice) = attachments::decode_voice(value, false) {
                    extras.voice = Some(voice);
                }
            }
            attachments::STICKER_FIELD => {
                if let Some(sticker) = attachments::decode_sticker(value, false) {
                    extras.sticker = Some(sticker);
                }
            }
            attachments::REPLY_FIELD => {
                if let Some(reply) = attachments::decode_reply(value) {
                    extras.reply = Some(reply);
                }
            }
            attachments::FORWARD_FIELD => extras.forwarded = true,
            attachments::EDITED_FIELD => extras.edited = true,
            _ => {}
        }
        offset += size;
    }
    Some(extras)
}

pub fn read_chat(body: &[u8]) -> Option<RoomChatMessage> {
    if body.len() < 35 {
        return None;
    }
    let id = be_u64(body, 0);
    let author = guid(body, 8);
    let unix_ms = be_u64(body, 24) as i64;
    let flags = body[32];
    let has_image = flags & IMAGE_FLAG != 0;
    let mut offset = 33;
    if author.is_nil() {
        return None;
    }
    let name = read_short_string(body, &mut offset)?;
    if offset + 2 > body.len() {
        return None;
    }
    let length = be_u16(body, offset) as usize;
    offset += 2;
    if length == 0 || length > MAX_TEXT_BYTES || offset + length > body.len() {
        return None;
    }
    let text_value = text::clean_text(Some(&text::decode_lossy(&body[offset..offset + length])), MAX_TEXT_LENGTH);
    offset += length;
    let name = text::clean_name(Some(&name));
    if text_value.is_empty() || name.is_empty() || !(MIN_UNIX_MS..=MAX_UNIX_MS).contains(&unix_ms) {
        return None;
    }
    let mut message = RoomChatMessage::new(author, name, id, unix_ms, text_value);
    message.history = flags & HISTORY_FLAG != 0;
    let mut image_complete = !has_image;
    if has_image && offset + blob::ID_BYTES + 8 <= body.len() {
        image_complete = true;
        let picture = ChatImage {
            id: blob::id_text(&body[offset..offset + blob::ID_BYTES]),
            size: be_i32(body, offset + blob::ID_BYTES),
            width: be_u16(body, offset + blob::ID_BYTES + 4) as i32,
            height: be_u16(body, offset + blob::ID_BYTES + 6) as i32,
        };
        offset += blob::ID_BYTES + 8;
        if picture.is_valid() {
            message.image = Some(picture);
        }
    }
    if flags & CHANNEL_FLAG != 0 {
        // Um canal que não dá para ler não vira "geral": a mensagem é descartada.
        if !image_complete {
            return None;
        }
        let raw = read_short_string(body, &mut offset)?;
        let channel = channels::clean_name(RoomChannelKind::Text, Some(&raw));
        if channel.is_empty() {
            return None;
        }
        if !channels::is_default_text(Some(&channel)) {
            message.channel = Some(channel);
        }
    }
    if flags & EXTRAS_FLAG != 0 {
        if !image_complete {
            return None;
        }
        let extras = read_extras(&body[offset..])?;
        message.file = extras.file;
        message.voice = extras.voice;
        message.sticker = extras.sticker;
        message.reply = extras.reply;
        message.forwarded = extras.forwarded;
        message.edited = extras.edited;
    }
    Some(message)
}

pub fn chat_ack(sender: Uuid, author: Uuid, message_id: u64) -> Vec<u8> {
    let mut out = header(RoomPacketType::ChatAck, sender, 24);
    out.extend_from_slice(&message_id.to_be_bytes());
    out.extend_from_slice(author.as_bytes());
    out
}

pub fn read_chat_ack(body: &[u8]) -> Option<(Uuid, u64)> {
    (body.len() >= 24).then(|| (guid(body, 8), be_u64(body, 0)))
}

// ───────────────────────── Voz ─────────────────────────

/// Quadro de voz (Opus, 20 ms) com o quadro anterior junto: se um datagrama se perde, o próximo traz o que faltou.
pub fn voice(sender: Uuid, sequence: u32, level: u8, current: &[u8], previous: &[u8]) -> Option<Vec<u8>> {
    if current.is_empty() || current.len() > MAX_VOICE_FRAME_BYTES {
        return None;
    }
    let previous = if previous.len() > MAX_VOICE_FRAME_BYTES { &[][..] } else { previous };
    let mut out = header(RoomPacketType::Voice, sender, 7 + current.len() + previous.len());
    out.extend_from_slice(&sequence.to_be_bytes());
    out.push(level);
    out.extend_from_slice(&(current.len() as u16).to_be_bytes());
    out.extend_from_slice(current);
    out.extend_from_slice(previous);
    Some(out)
}

pub struct VoiceFrame<'a> {
    pub sequence: u32,
    pub level: u8,
    pub current: &'a [u8],
    pub previous: &'a [u8],
}

pub fn read_voice(body: &[u8]) -> Option<VoiceFrame<'_>> {
    if body.len() < 8 {
        return None;
    }
    let length = be_u16(body, 5) as usize;
    if length == 0 || length > MAX_VOICE_FRAME_BYTES || 7 + length > body.len() {
        return None;
    }
    let previous = &body[7 + length..];
    Some(VoiceFrame {
        sequence: be_u32(body, 0),
        level: body[4],
        current: &body[7..7 + length],
        previous: if previous.len() > MAX_VOICE_FRAME_BYTES { &[] } else { previous },
    })
}

// ───────────────────────── Arquivos (foto do perfil e imagens do chat) ─────────────────────────

/// Pede um arquivo: todos os pedaços (`missing` vazio) ou só os que faltaram.
pub fn blob_request(sender: Uuid, id: &str, missing: &[i32]) -> Option<Vec<u8>> {
    let hash = blob::parse_id(Some(id))?;
    let count = missing.len().min(blob::MAX_MISSING_PER_REQUEST);
    let mut out = header(RoomPacketType::BlobRequest, sender, blob::ID_BYTES + 2 + count * 2);
    out.extend_from_slice(&hash);
    out.extend_from_slice(&(count as u16).to_be_bytes());
    for index in &missing[..count] {
        out.extend_from_slice(&(*index as u16).to_be_bytes());
    }
    Some(out)
}

pub fn read_blob_request(body: &[u8]) -> Option<(String, Vec<i32>)> {
    if body.len() < blob::ID_BYTES + 2 {
        return None;
    }
    let count = be_u16(body, blob::ID_BYTES) as usize;
    if count > blob::MAX_MISSING_PER_REQUEST || blob::ID_BYTES + 2 + count * 2 > body.len() {
        return None;
    }
    let missing = (0..count).map(|i| be_u16(body, blob::ID_BYTES + 2 + i * 2) as i32).collect();
    Some((blob::id_text(&body[..blob::ID_BYTES]), missing))
}

/// Um pedaço de um arquivo (até 1200 bytes).
pub fn blob_chunk(sender: Uuid, hash: &[u8], data: &[u8], index: i32) -> Option<Vec<u8>> {
    let size = i32::try_from(data.len()).ok()?;
    let count = blob::chunk_count(size);
    if hash.len() != blob::ID_BYTES || index < 0 || index >= count {
        return None;
    }
    let start = index as usize * blob::CHUNK_BYTES;
    let chunk = &data[start..start + blob::chunk_length(size, index) as usize];
    let mut out = header(RoomPacketType::BlobChunk, sender, blob::ID_BYTES + 8 + chunk.len());
    out.extend_from_slice(hash);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(&(index as u16).to_be_bytes());
    out.extend_from_slice(&(count as u16).to_be_bytes());
    out.extend_from_slice(chunk);
    Some(out)
}

pub struct BlobChunk<'a> {
    pub id: String,
    pub size: i32,
    pub index: i32,
    pub data: &'a [u8],
}

pub fn read_blob_chunk(body: &[u8]) -> Option<BlobChunk<'_>> {
    const FIXED: usize = blob::ID_BYTES + 8;
    if body.len() <= FIXED {
        return None;
    }
    let size = be_i32(body, blob::ID_BYTES);
    let index = be_u16(body, blob::ID_BYTES + 4) as i32;
    let count = be_u16(body, blob::ID_BYTES + 6) as i32;
    if size <= 0 || size > blob::MAX_IMAGE_BYTES || count != blob::chunk_count(size) || index >= count {
        return None;
    }
    let data = &body[FIXED..];
    if data.len() as i32 != blob::chunk_length(size, index) {
        return None;
    }
    Some(BlobChunk { id: blob::id_text(&body[..blob::ID_BYTES]), size, index, data })
}
