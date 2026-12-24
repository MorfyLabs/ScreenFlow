//! Os anexos de uma mensagem (arquivo, mensagem de voz, figurinha e resposta), no formato binário dos campos novos do chat
//! e da mensagem privada. Porta de `RoomFiles.cs`, `RoomVoices.cs`, `RoomStickers.cs`, `ChatReply.cs` e `RoomFields.cs`.

use std::net::Ipv4Addr;

use screenflow_security::b64;
use uuid::Uuid;

use crate::blob::{self, RoomBlobRef};
use crate::files::{self, ChatFileKind};
use crate::text;

/// Os limites do protocolo de arquivos (`FileTransferProtocol`).
pub mod transfer {
    pub const SHARE_BYTES: usize = 16;
    pub const KEY_BYTES: usize = 32;
    pub const HASH_BYTES: usize = 32;
    pub const MAX_FILE_BYTES: i64 = 4 * 1024 * 1024 * 1024;
}

/// `VoiceNote` (só o que a mensagem precisa).
pub mod voice_note {
    pub const FRAME_MS: i32 = 20;
    pub const MAX_DURATION_MS: i32 = 5 * 60 * 1000;
    pub const WAVEFORM_BARS: usize = 48;
    pub const MIN_DURATION_MS: i32 = 500;

    /// "m:ss", com os segundos arredondados (o meio para cima).
    pub fn clock(milliseconds: i32) -> String {
        let seconds = ((milliseconds as f64 / 1000.0).round() as i32).max(0);
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

/// `Sticker` (só o que a mensagem precisa).
pub mod sticker {
    use super::voice_note;

    pub const MAX_SIDE: i32 = 512;
    pub const MIN_SIDE: i32 = 8;
    pub const MAX_AUDIO_MS: i32 = 30_000;

    /// "Animada · com som (0:04)".
    pub fn describe(animated: bool, audio_ms: i32) -> String {
        match (animated, audio_ms > 0) {
            (true, true) => format!("Animada · com som ({})", voice_note::clock(audio_ms)),
            (true, false) => "Animada".into(),
            (false, true) => format!("Com som ({})", voice_note::clock(audio_ms)),
            _ => "Estática".into(),
        }
    }
}

/// O cabeçalho de cada campo novo: [tipo][tamanho (2 bytes)][valor]. Quem lê pula os tipos que não conhece.
pub mod fields {
    pub const HEADER_BYTES: usize = 3;

    pub fn write(out: &mut Vec<u8>, kind: u8, value: &[u8]) {
        assert!(value.len() <= u16::MAX as usize, "O campo passou do tamanho máximo.");
        out.push(kind);
        out.extend_from_slice(&(value.len() as u16).to_be_bytes());
        out.extend_from_slice(value);
    }
}

fn be_i32(data: &[u8], at: usize) -> i32 {
    i32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}

fn be_u16(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(data[at..at + 2].try_into().unwrap())
}

// ---------------------------------------------------------------- arquivo

/// Um arquivo anexado: fica no PC de quem mandou e vai direto de um PC para o outro, cifrado com `key`.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct ChatFile {
    /// O id do arquivo no PC de quem mandou (16 bytes em hexa).
    pub share: String,
    pub name: String,
    pub size: i64,
    /// SHA-256 do arquivo (32 bytes em hexa).
    pub hash: String,
    /// A chave do anexo (32 bytes em base64).
    pub key: String,
    pub port: i32,
    /// O byte do tipo como veio (o C# guarda o enum mesmo com valor desconhecido).
    pub kind: u8,
    pub duration: i32,
    pub addresses: Option<Vec<String>>,
}

impl ChatFile {
    pub const MAX_ADDRESSES: usize = 4;

    pub fn kind(&self) -> Option<ChatFileKind> {
        ChatFileKind::from_byte(self.kind)
    }

    pub fn is_dangerous(&self) -> bool {
        files::is_dangerous(&self.name)
    }

    pub fn size_text(&self) -> String {
        files::size_text(self.size)
    }

    pub fn placeholder(&self) -> String {
        file_placeholder(&self.name, self.size)
    }

    /// Os IPs que vieram na mensagem (só IPv4 válidos, sem repetir, até 4).
    pub fn address_list(&self) -> Vec<Ipv4Addr> {
        let mut list: Vec<Ipv4Addr> = Vec::new();
        for address in self.addresses.iter().flatten() {
            if let Ok(ip) = address.parse::<Ipv4Addr>()
                && !list.contains(&ip)
            {
                list.push(ip);
            }
        }
        list.truncate(Self::MAX_ADDRESSES);
        list
    }

    pub fn is_valid(&self) -> bool {
        text::is_hex(Some(&self.share), transfer::SHARE_BYTES)
            && text::is_hex(Some(&self.hash), transfer::HASH_BYTES)
            && is_key(Some(&self.key))
            && self.size > 0
            && self.size <= transfer::MAX_FILE_BYTES
            && self.port > 0
            && self.port <= 65535
            && !self.name.is_empty()
            && self.name == files::clean(Some(&self.name))
            && (0..=7 * 24 * 3600).contains(&self.duration)
            && self.kind().is_some()
    }
}

pub const FILE_FIELD: u8 = 2;
const FILE_FIXED_BYTES: usize = transfer::SHARE_BYTES + 8 + transfer::HASH_BYTES + transfer::KEY_BYTES + 2 + 1 + 4 + 1;
const FILE_MAX_NAME_BYTES: usize = 255;
pub const FILE_MAX_ENCODED_BYTES: usize = FILE_FIXED_BYTES + ChatFile::MAX_ADDRESSES * 4 + 1 + FILE_MAX_NAME_BYTES;

pub fn file_placeholder(name: &str, size: i64) -> String {
    format!("📎 {} ({}) · atualize o ScreenFlow para baixar", files::clean(Some(name)), files::size_text(size))
}

/// Chave de 44 letras em base64 que abre em 32 bytes.
pub fn is_key(text: Option<&str>) -> bool {
    text.is_some_and(|t| t.len() == 44 && b64::decode(t).is_some_and(|k| k.len() == transfer::KEY_BYTES))
}

pub fn encode_file(file: &ChatFile) -> Option<Vec<u8>> {
    if !file.is_valid() {
        return None;
    }
    let name = text::trim_to_bytes(&file.name, FILE_MAX_NAME_BYTES).as_bytes();
    let addresses = file.address_list();
    let mut out = Vec::with_capacity(FILE_FIXED_BYTES + addresses.len() * 4 + 1 + name.len());
    out.extend(text::unhex(&file.share)?);
    out.extend_from_slice(&file.size.to_be_bytes());
    out.extend(text::unhex(&file.hash)?);
    out.extend(b64::decode(&file.key)?);
    out.extend_from_slice(&(file.port as u16).to_be_bytes());
    out.push(file.kind);
    out.extend_from_slice(&file.duration.to_be_bytes());
    out.push(addresses.len() as u8);
    for address in &addresses {
        out.extend_from_slice(&address.octets());
    }
    out.push(name.len() as u8);
    out.extend_from_slice(name);
    Some(out)
}

pub fn decode_file(value: &[u8]) -> Option<ChatFile> {
    if value.len() < FILE_FIXED_BYTES + 1 {
        return None;
    }
    let mut offset = 0;
    let share = text::hex(&value[offset..offset + transfer::SHARE_BYTES]);
    offset += transfer::SHARE_BYTES;
    let size = i64::from_be_bytes(value[offset..offset + 8].try_into().unwrap());
    offset += 8;
    let hash = text::hex(&value[offset..offset + transfer::HASH_BYTES]);
    offset += transfer::HASH_BYTES;
    let key = b64::encode(&value[offset..offset + transfer::KEY_BYTES]);
    offset += transfer::KEY_BYTES;
    let port = be_u16(value, offset) as i32;
    offset += 2;
    let mut kind = value[offset];
    offset += 1;
    let duration = be_i32(value, offset);
    offset += 4;
    let count = value[offset] as usize;
    offset += 1;
    if count > ChatFile::MAX_ADDRESSES || offset + count * 4 + 1 > value.len() {
        return None;
    }
    let mut addresses = Vec::with_capacity(count);
    for _ in 0..count {
        let octets: [u8; 4] = value[offset..offset + 4].try_into().unwrap();
        addresses.push(Ipv4Addr::from(octets).to_string());
        offset += 4;
    }
    let name_length = value[offset] as usize;
    offset += 1;
    if offset + name_length > value.len() {
        return None;
    }
    let name = files::clean(Some(&text::decode_lossy(&value[offset..offset + name_length])));
    if ChatFileKind::from_byte(kind).is_none() {
        kind = ChatFileKind::File as u8;
    }
    let file = ChatFile {
        share,
        name,
        size,
        hash,
        key,
        port,
        kind,
        duration: duration.max(0),
        addresses: if addresses.is_empty() { None } else { Some(addresses) },
    };
    file.is_valid().then_some(file)
}

// ---------------------------------------------------------------- mensagem de voz

/// Uma mensagem de voz anexada: o arquivo (vai pela sala como as imagens), a duração e a forma da onda.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct ChatVoice {
    pub id: String,
    pub size: i32,
    pub duration_ms: i32,
    pub waveform: Vec<u8>,
    pub key: Option<Vec<u8>>,
}

impl ChatVoice {
    pub fn blob(&self) -> RoomBlobRef {
        RoomBlobRef { id: self.id.clone(), size: self.size }
    }

    pub fn is_valid(&self) -> bool {
        blob::is_valid_id(Some(&self.id))
            && self.size > 0
            && self.size <= blob::MAX_IMAGE_BYTES
            && (voice_note::FRAME_MS..=voice_note::MAX_DURATION_MS).contains(&self.duration_ms)
            && self.waveform.len() <= voice_note::WAVEFORM_BARS
            && self.key.as_ref().is_none_or(|k| k.len() == 32)
    }

    pub fn placeholder(&self) -> String {
        voice_placeholder(self.duration_ms)
    }

    pub fn duration_text(&self) -> String {
        voice_note::clock(self.duration_ms)
    }
}

pub const VOICE_FIELD: u8 = 3;
const VOICE_FIXED_BYTES: usize = blob::ID_BYTES + 4 + 4 + 1;

pub fn voice_placeholder(duration_ms: i32) -> String {
    format!("🎤 Mensagem de voz ({}) · atualize o ScreenFlow para ouvir", voice_note::clock(duration_ms))
}

/// [id (16)][tamanho (4)][duração em ms (4)][barras (1)][barras...] e, com `with_key`, [chave (32)].
pub fn encode_voice(voice: &ChatVoice, with_key: bool) -> Option<Vec<u8>> {
    if !voice.is_valid() {
        return None;
    }
    let hash = blob::parse_id(Some(&voice.id))?;
    if with_key && voice.key.as_ref().is_none_or(|k| k.len() != 32) {
        return None;
    }
    let mut out = Vec::with_capacity(VOICE_FIXED_BYTES + voice.waveform.len() + 32);
    out.extend_from_slice(&hash);
    out.extend_from_slice(&voice.size.to_be_bytes());
    out.extend_from_slice(&voice.duration_ms.to_be_bytes());
    out.push(voice.waveform.len() as u8);
    out.extend_from_slice(&voice.waveform);
    if with_key {
        out.extend_from_slice(voice.key.as_ref()?);
    }
    Some(out)
}

pub fn decode_voice(value: &[u8], with_key: bool) -> Option<ChatVoice> {
    if value.len() < VOICE_FIXED_BYTES {
        return None;
    }
    let bars = value[blob::ID_BYTES + 8] as usize;
    if value.len() != VOICE_FIXED_BYTES + bars + if with_key { 32 } else { 0 } {
        return None;
    }
    let voice = ChatVoice {
        id: blob::id_text(&value[..blob::ID_BYTES]),
        size: be_i32(value, blob::ID_BYTES),
        duration_ms: be_i32(value, blob::ID_BYTES + 4),
        waveform: value[VOICE_FIXED_BYTES..VOICE_FIXED_BYTES + bars].to_vec(),
        key: with_key.then(|| value[VOICE_FIXED_BYTES + bars..VOICE_FIXED_BYTES + bars + 32].to_vec()),
    };
    voice.is_valid().then_some(voice)
}

// ---------------------------------------------------------------- figurinha

/// Uma figurinha mandada no chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatSticker {
    pub id: String,
    pub size: i32,
    pub width: i32,
    pub height: i32,
    pub animated: bool,
    pub audio_ms: i32,
    pub name: String,
    pub key: Option<Vec<u8>>,
}

impl ChatSticker {
    pub const MAX_NAME_LENGTH: usize = 40;

    pub fn blob(&self) -> RoomBlobRef {
        RoomBlobRef { id: self.id.clone(), size: self.size }
    }

    pub fn has_audio(&self) -> bool {
        self.audio_ms > 0
    }

    pub fn is_valid(&self) -> bool {
        let side = sticker::MIN_SIDE..=sticker::MAX_SIDE;
        blob::is_valid_id(Some(&self.id))
            && self.size > 0
            && self.size <= blob::MAX_IMAGE_BYTES
            && side.contains(&self.width)
            && side.contains(&self.height)
            && (0..=sticker::MAX_AUDIO_MS).contains(&self.audio_ms)
            && text::utf16_len(&self.name) <= Self::MAX_NAME_LENGTH
            && self.key.as_ref().is_none_or(|k| k.len() == 32)
    }

    pub fn placeholder(&self) -> String {
        sticker_placeholder(Some(&self.name))
    }

    pub fn description(&self) -> String {
        sticker::describe(self.animated, self.audio_ms)
    }
}

pub const STICKER_FIELD: u8 = 4;
const STICKER_FIXED_BYTES: usize = blob::ID_BYTES + 4 + 2 + 2 + 1 + 2 + 1;
const STICKER_MAX_NAME_BYTES: usize = ChatSticker::MAX_NAME_LENGTH * 4;
const ANIMATED_MARK: u8 = 1;
const AUDIO_MARK: u8 = 2;

pub fn sticker_placeholder(name: Option<&str>) -> String {
    let clean = sticker_clean_name(name);
    if clean.is_empty() {
        "🖼️ Figurinha · atualize o ScreenFlow para ver".into()
    } else {
        format!("🖼️ Figurinha: {clean} · atualize o ScreenFlow para ver")
    }
}

/// O nome sem quebras de linha nem caracteres de controle, até 40 letras (o juntador U+200D fica, por causa dos emojis).
pub fn sticker_clean_name(name: Option<&str>) -> String {
    text::clean_short(name, ChatSticker::MAX_NAME_LENGTH, &['\u{200D}'])
}

/// [id (16)][tamanho (4)][largura (2)][altura (2)][marcas (1)][som em ms (2)][nome (1 + UTF-8)] e, com `with_key`, [chave (32)].
pub fn encode_sticker(sticker: &ChatSticker, with_key: bool) -> Option<Vec<u8>> {
    if !sticker.is_valid() {
        return None;
    }
    let hash = blob::parse_id(Some(&sticker.id))?;
    if with_key && sticker.key.as_ref().is_none_or(|k| k.len() != 32) {
        return None;
    }
    let clean = sticker_clean_name(Some(&sticker.name));
    let name = text::trim_to_bytes(&clean, STICKER_MAX_NAME_BYTES).as_bytes();
    let mut out = Vec::with_capacity(STICKER_FIXED_BYTES + name.len() + 32);
    out.extend_from_slice(&hash);
    out.extend_from_slice(&sticker.size.to_be_bytes());
    out.extend_from_slice(&(sticker.width as u16).to_be_bytes());
    out.extend_from_slice(&(sticker.height as u16).to_be_bytes());
    out.push(if sticker.animated { ANIMATED_MARK } else { 0 } | if sticker.has_audio() { AUDIO_MARK } else { 0 });
    out.extend_from_slice(&(sticker.audio_ms as u16).to_be_bytes());
    out.push(name.len() as u8);
    out.extend_from_slice(name);
    if with_key {
        out.extend_from_slice(sticker.key.as_ref()?);
    }
    Some(out)
}

pub fn decode_sticker(value: &[u8], with_key: bool) -> Option<ChatSticker> {
    if value.len() < STICKER_FIXED_BYTES {
        return None;
    }
    let mut offset = blob::ID_BYTES;
    let size = be_i32(value, offset);
    offset += 4;
    let width = be_u16(value, offset) as i32;
    offset += 2;
    let height = be_u16(value, offset) as i32;
    offset += 2;
    let marks = value[offset];
    offset += 1;
    let audio_ms = be_u16(value, offset) as i32;
    offset += 2;
    let name_length = value[offset] as usize;
    offset += 1;
    if marks & !(ANIMATED_MARK | AUDIO_MARK) != 0 || ((marks & AUDIO_MARK) != 0) != (audio_ms > 0) {
        return None;
    }
    if name_length > STICKER_MAX_NAME_BYTES || value.len() != STICKER_FIXED_BYTES + name_length + if with_key { 32 } else { 0 } {
        return None;
    }
    let name = std::str::from_utf8(&value[offset..offset + name_length]).ok()?;
    offset += name_length;
    let sticker = ChatSticker {
        id: blob::id_text(&value[..blob::ID_BYTES]),
        size,
        width,
        height,
        animated: marks & ANIMATED_MARK != 0,
        audio_ms,
        name: sticker_clean_name(Some(name)),
        key: with_key.then(|| value[offset..offset + 32].to_vec()),
    };
    sticker.is_valid().then_some(sticker)
}

// ---------------------------------------------------------------- resposta

/// A mensagem a que uma mensagem responde: quem escreveu, o id e um trecho curto.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatReply {
    pub author_id: Uuid,
    pub message_id: u64,
    pub author_name: String,
    pub snippet: String,
}

impl ChatReply {
    pub const MAX_SNIPPET_LENGTH: usize = 80;

    pub fn is_valid(&self) -> bool {
        !self.author_id.is_nil() && self.message_id != 0 && !self.author_name.is_empty()
    }
}

pub const REPLY_FIELD: u8 = 5;
/// (2.0.4) Marca de mensagem encaminhada (sem valor). Quem não conhece o campo pula.
pub const FORWARD_FIELD: u8 = 8;
/// (2.1.2) A mensagem foi editada (sem valor).
pub const EDITED_FIELD: u8 = 9;
const REPLY_MAX_NAME_BYTES: usize = 80;
const REPLY_MAX_SNIPPET_BYTES: usize = 255;

/// O texto numa linha só, com no máximo 80 letras (corta em 79 e põe "…").
pub fn reply_snippet(text: Option<&str>) -> String {
    let Some(text) = text.filter(|t| !text::is_null_or_white_space(Some(t))) else { return String::new() };
    let mut builder = String::with_capacity(text.len());
    for c in text.chars() {
        if text::is_white_space(c) {
            builder.push(' ');
        } else if !text::is_control(c) && !text::is_format(c) {
            builder.push(c);
        }
    }
    let line = text::collapse_spaces(&builder);
    if text::utf16_len(&line) <= ChatReply::MAX_SNIPPET_LENGTH {
        return line;
    }
    format!("{}…", text::truncate(&line, ChatReply::MAX_SNIPPET_LENGTH - 1).trim_end_matches(text::is_white_space))
}

/// [autor (16)][id (8)][nome (1 + UTF-8)][trecho (1 + UTF-8)].
pub fn encode_reply(reply: &ChatReply) -> Vec<u8> {
    let name = text::clean_name(Some(&reply.author_name));
    let name = text::trim_to_bytes(&name, REPLY_MAX_NAME_BYTES).as_bytes();
    let snippet = reply_snippet(Some(&reply.snippet));
    let snippet = text::trim_to_bytes(&snippet, REPLY_MAX_SNIPPET_BYTES).as_bytes();
    let mut out = Vec::with_capacity(26 + name.len() + snippet.len());
    out.extend_from_slice(reply.author_id.as_bytes());
    out.extend_from_slice(&reply.message_id.to_be_bytes());
    out.push(name.len() as u8);
    out.extend_from_slice(name);
    out.push(snippet.len() as u8);
    out.extend_from_slice(snippet);
    out
}

pub fn decode_reply(value: &[u8]) -> Option<ChatReply> {
    if value.len() < 26 {
        return None;
    }
    let author = Uuid::from_bytes(value[..16].try_into().unwrap());
    let id = u64::from_be_bytes(value[16..24].try_into().unwrap());
    let mut offset = 24;
    let name_length = value[offset] as usize;
    offset += 1;
    if name_length > REPLY_MAX_NAME_BYTES || offset + name_length + 1 > value.len() {
        return None;
    }
    let name = text::decode_lossy(&value[offset..offset + name_length]);
    offset += name_length;
    let snippet_length = value[offset] as usize;
    offset += 1;
    if offset + snippet_length != value.len() {
        return None;
    }
    let snippet = text::decode_lossy(&value[offset..]);
    let reply = ChatReply { author_id: author, message_id: id, author_name: text::clean_name(Some(&name)), snippet: reply_snippet(Some(&snippet)) };
    reply.is_valid().then_some(reply)
}
