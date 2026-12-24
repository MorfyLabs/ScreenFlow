//! Chat privado (1.5.0): a identidade deste PC (par de chaves P-256 guardado), a chave de cada conversa (ECDH + HKDF),
//! o código de segurança, a cifra das mensagens, das confirmações e dos arquivos, e o conteúdo da mensagem. Porta de
//! `DirectMessages.cs`.

use crate::control::REACTION_EMOJIS;
use std::collections::HashMap;
use std::sync::Mutex;

use aes_gcm::aead::AeadInPlace;
use aes_gcm::{Aes256Gcm, Key, KeyInit, Nonce, Tag};
use hkdf::Hkdf;
use p256::ecdh::diffie_hellman;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::{PublicKey, SecretKey};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::attachments::{self, ChatFile, ChatReply, ChatSticker, ChatVoice};
use crate::blob;
use crate::call::{self, CallSignal};
use crate::packet::{self, RoomPacketType};
use crate::text;
use screenflow_security::{b64, ec_key};

pub const PUBLIC_KEY_BYTES: usize = 65;
const PAIR_SALT: &[u8] = b"ScreenFlow chat privado v1";

/// As chaves de conversa já calculadas (chave pública da outra pessoa, eu, a outra pessoa).
type PairCache = HashMap<(String, Uuid, Uuid), Zeroizing<[u8; 32]>>;

/// A identidade deste PC no chat privado.
pub struct DirectIdentity {
    key: SecretKey,
    public_key: String,
    pairs: Mutex<PairCache>,
}

impl DirectIdentity {
    fn from_key(key: SecretKey) -> Self {
        let point = key.public_key().to_encoded_point(false);
        Self { public_key: b64::encode(point.as_bytes()), key, pairs: Mutex::new(HashMap::new()) }
    }

    pub fn create() -> Self {
        Self::from_key(SecretKey::random(&mut OsRng))
    }

    /// Abre a identidade guardada (o DER do .NET). `None` se não for uma chave P-256 válida.
    pub fn import(private_key: &[u8]) -> Option<Self> {
        ec_key::import_sec1(private_key).map(Self::from_key)
    }

    /// A chave privada, para guardar (cifrada) nas configurações.
    pub fn export(&self) -> Zeroizing<Vec<u8>> {
        let point = self.key.public_key().to_encoded_point(false);
        ec_key::export_sec1(&self.key.to_bytes(), point.as_bytes().try_into().expect("65 bytes"))
    }

    /// A chave pública (65 bytes, formato não comprimido), em base64 para a presença.
    pub fn public_key(&self) -> &str {
        &self.public_key
    }

    /// A chave pública é uma chave P-256 bem formada (65 bytes começando em 0x04).
    pub fn is_valid_public_key(public_key: Option<&str>) -> bool {
        decode_public_key(public_key).is_some()
    }

    /// A chave da conversa com quem anunciou `peer_public_key`: a mesma dos dois lados e diferente para cada par.
    /// `None` quando a chave da outra pessoa não é um ponto válido da curva.
    pub fn pair_key(&self, peer_public_key: &str, me: Uuid, peer: Uuid) -> Option<Zeroizing<[u8; 32]>> {
        let mut pairs = self.pairs.lock().unwrap_or_else(|e| e.into_inner());
        let cache_key = (peer_public_key.to_string(), me, peer);
        if let Some(known) = pairs.get(&cache_key) {
            return Some(known.clone());
        }
        let bytes = decode_public_key(Some(peer_public_key))?;
        let other = PublicKey::from_sec1_bytes(&bytes).ok()?;
        let shared = diffie_hellman(self.key.to_nonzero_scalar(), other.as_affine());
        let mut pair = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(Some(PAIR_SALT), shared.raw_secret_bytes()).expand(&pair_info(me, peer), &mut *pair).expect("32 bytes");
        if pairs.len() >= 256 {
            pairs.clear();
        }
        pairs.insert(cache_key, pair.clone());
        Some(pair)
    }
}

fn decode_public_key(public_key: Option<&str>) -> Option<Vec<u8>> {
    let text = public_key.filter(|k| !k.is_empty() && text::utf16_len(k) <= 100)?;
    b64::decode(text).filter(|b| b.len() == PUBLIC_KEY_BYTES && b[0] == 0x04)
}

fn pair_info(me: Uuid, peer: Uuid) -> Vec<u8> {
    let (a, b) = (me.as_bytes(), peer.as_bytes());
    let (first, second) = if a <= b { (a, b) } else { (b, a) };
    let mut info = b"SFDM pessoas|".to_vec();
    info.extend_from_slice(first);
    info.extend_from_slice(second);
    info
}

/// O código de segurança da conversa (20 números em 4 grupos): os dois veem o mesmo só se cada um tem a chave verdadeira
/// do outro.
pub fn safety_code(public_key_a: &str, public_key_b: &str) -> String {
    let (first, second) = if public_key_a <= public_key_b { (public_key_a, public_key_b) } else { (public_key_b, public_key_a) };
    // O C# monta o texto em ASCII: o "ó" e o "ç" do rótulo viram "?".
    let hash = Sha256::digest(call::ascii_bytes(&format!("ScreenFlow código de segurança v1|{first}|{second}")));
    (0..4)
        .map(|group| format!("{:05}", u32::from_be_bytes(hash[group * 4..group * 4 + 4].try_into().unwrap()) % 100_000))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Como uma mensagem privada chegou ao outro lado.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DirectState {
    #[default]
    Pending = 0,
    Sent = 1,
    Delivered = 2,
    Received = 3,
}

/// O que um pacote de amizade pede (1.7.0).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FriendAction {
    #[default]
    None = 0,
    Request = 1,
    Accept = 2,
    Remove = 3,
}

/// Uma imagem do chat privado: o arquivo vai cifrado com uma chave só dele, que vai dentro da mensagem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectImage {
    pub blob_id: String,
    pub size: i32,
    pub width: i32,
    pub height: i32,
    pub key: Vec<u8>,
}

/// O que vai cifrado dentro de uma mensagem privada.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirectPayload {
    pub text: String,
    pub image: Option<DirectImage>,
    pub file: Option<ChatFile>,
    pub voice: Option<ChatVoice>,
    pub sticker: Option<ChatSticker>,
    pub friend: FriendAction,
    pub call: Option<CallSignal>,
    /// (2.0.4) A mensagem respondida e a marca de encaminhada. Versões antigas pulam os dois.
    pub reply: Option<ChatReply>,
    pub forwarded: bool,
    /// (2.1.2) Uma mudança numa mensagem já mandada. Vai sozinha; versões antigas ignoram o pacote.
    pub update: Option<DirectUpdate>,
}

/// (2.1.2) O que muda numa mensagem privada já mandada.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectUpdate {
    /// Quem escreveu mudou o texto.
    Edit { id: u64, text: String },
    /// Quem escreveu apagou para os dois.
    Delete { id: u64 },
    /// Quem recebeu abriu a conversa: leu até esta.
    Read { id: u64 },
    /// Uma das duas pessoas reagiu (ou tirou a reação) à mensagem de `author`.
    React { author: Uuid, id: u64, emoji: u8, add: bool },
}

impl DirectUpdate {
    fn encode(&self) -> Vec<u8> {
        let (kind, id, text) = match self {
            DirectUpdate::Edit { id, text } => (1, id, text.as_str()),
            DirectUpdate::Delete { id } => (2, id, ""),
            DirectUpdate::Read { id } => (3, id, ""),
            DirectUpdate::React { id, .. } => (4, id, ""),
        };
        let mut out = vec![kind];
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(text.as_bytes());
        if let DirectUpdate::React { author, emoji, add, .. } = self {
            out.extend_from_slice(author.as_bytes());
            out.extend_from_slice(&[*emoji, u8::from(*add)]);
        }
        out
    }

    fn decode(value: &[u8]) -> Option<Self> {
        let (&kind, rest) = value.split_first()?;
        let (id, rest) = rest.split_first_chunk::<8>()?;
        let id = u64::from_be_bytes(*id);
        match kind {
            1 => {
                let text = text::clean_text(Some(&text::decode_lossy(rest)), packet::MAX_TEXT_LENGTH);
                (!text.is_empty()).then_some(DirectUpdate::Edit { id, text })
            }
            2 => Some(DirectUpdate::Delete { id }),
            3 => Some(DirectUpdate::Read { id }),
            4 => {
                let (author, rest) = rest.split_first_chunk::<16>()?;
                let &[emoji, add] = rest else { return None };
                (usize::from(emoji) < REACTION_EMOJIS.len()).then(|| DirectUpdate::React { author: Uuid::from_bytes(*author), id, emoji, add: add != 0 })
            }
            _ => None,
        }
    }
}

impl DirectPayload {
    pub fn text(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }
}

pub const NONCE_BYTES: usize = 12;
pub const TAG_BYTES: usize = 16;
pub const MAX_TEXT_BYTES: usize = packet::MAX_TEXT_BYTES;
const ENVELOPE_BYTES: usize = 16 + 8 + 8;
const ACK_BYTES: usize = 16 + 8 + NONCE_BYTES + TAG_BYTES;
const PAYLOAD_VERSION: u8 = 1;
const IMAGE_FIELD: u8 = 1;
const FRIEND_FIELD: u8 = 6;
const CALL_FIELD: u8 = 7;
const UPDATE_FIELD: u8 = 10;
const IMAGE_FIELD_BYTES: usize = 3 + blob::ID_BYTES + 8 + 32;
const MAX_PLAIN_BYTES: usize = packet::MAXIMUM_SIZE - packet::HEADER_SIZE - ENVELOPE_BYTES - NONCE_BYTES - TAG_BYTES;
const MESSAGE_LABEL: &[u8] = b"SFDM1";
const ACK_LABEL: &[u8] = b"SFDA1";
const BLOB_LABEL: &[u8] = b"SFDB1";
const MAX_UNIX_MS: i64 = 253_402_300_799_999;

fn aes(key: &[u8; 32]) -> Aes256Gcm {
    Aes256Gcm::new(&Key::<Aes256Gcm>::from(*key))
}

fn random_nonce() -> [u8; NONCE_BYTES] {
    let mut nonce = [0u8; NONCE_BYTES];
    OsRng.fill_bytes(&mut nonce);
    nonce
}

fn associated(label: &[u8], sender: Uuid, envelope: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(label.len() + 16 + envelope.len());
    data.extend_from_slice(label);
    data.extend_from_slice(sender.as_bytes());
    data.extend_from_slice(envelope);
    data
}

/// Para quem é a mensagem (ou a confirmação), sem abrir.
pub fn read_recipient(body: &[u8]) -> Option<Uuid> {
    let recipient = Uuid::from_bytes(body.get(..16)?.try_into().unwrap());
    (!recipient.is_nil()).then_some(recipient)
}

/// Cifra uma mensagem para `recipient`. O resultado é o corpo do pacote Direct.
pub fn seal_message(key: &[u8; 32], sender: Uuid, recipient: Uuid, id: u64, time_ms: i64, payload: &DirectPayload) -> Vec<u8> {
    seal_message_with_nonce(key, sender, recipient, id, time_ms, payload, random_nonce())
}

#[doc(hidden)]
pub fn seal_message_with_nonce(
    key: &[u8; 32],
    sender: Uuid,
    recipient: Uuid,
    id: u64,
    time_ms: i64,
    payload: &DirectPayload,
    nonce: [u8; NONCE_BYTES],
) -> Vec<u8> {
    let mut plain = encode_payload(payload);
    let mut body = Vec::with_capacity(ENVELOPE_BYTES + NONCE_BYTES + plain.len() + TAG_BYTES);
    body.extend_from_slice(recipient.as_bytes());
    body.extend_from_slice(&id.to_be_bytes());
    body.extend_from_slice(&time_ms.to_be_bytes());
    let aad = associated(MESSAGE_LABEL, sender, &body);
    body.extend_from_slice(&nonce);
    let tag = aes(key).encrypt_in_place_detached(&Nonce::from(nonce), &aad, &mut plain).expect("AES-GCM cifra");
    body.extend_from_slice(&plain);
    body.extend_from_slice(&tag);
    body
}

/// Abre uma mensagem: o número, a hora (ms desde 1970) e o conteúdo. `None` se não era para `me`, se foi mexida ou se a
/// chave não é a da conversa.
pub fn open_message(key: &[u8; 32], sender: Uuid, me: Uuid, body: &[u8]) -> Option<(u64, i64, DirectPayload)> {
    if body.len() < ENVELOPE_BYTES + NONCE_BYTES + 4 + TAG_BYTES || body.len() > packet::MAXIMUM_SIZE {
        return None;
    }
    if read_recipient(body)? != me || sender == me {
        return None;
    }
    let id = u64::from_be_bytes(body[16..24].try_into().unwrap());
    let unix = i64::from_be_bytes(body[24..32].try_into().unwrap());
    if !(0..=MAX_UNIX_MS).contains(&unix) {
        return None;
    }
    let nonce: [u8; NONCE_BYTES] = body[ENVELOPE_BYTES..ENVELOPE_BYTES + NONCE_BYTES].try_into().unwrap();
    let tag: [u8; TAG_BYTES] = body[body.len() - TAG_BYTES..].try_into().unwrap();
    let mut plain = body[ENVELOPE_BYTES + NONCE_BYTES..body.len() - TAG_BYTES].to_vec();
    let aad = associated(MESSAGE_LABEL, sender, &body[..ENVELOPE_BYTES]);
    aes(key).decrypt_in_place_detached(&Nonce::from(nonce), &aad, &mut plain, &Tag::from(tag)).ok()?;
    Some((id, unix, decode_payload(&plain)?))
}

/// A confirmação de que a mensagem `id` de `author` chegou (o corpo do pacote DirectAck).
pub fn seal_ack(key: &[u8; 32], sender: Uuid, author: Uuid, id: u64) -> Vec<u8> {
    seal_ack_with_nonce(key, sender, author, id, random_nonce())
}

#[doc(hidden)]
pub fn seal_ack_with_nonce(key: &[u8; 32], sender: Uuid, author: Uuid, id: u64, nonce: [u8; NONCE_BYTES]) -> Vec<u8> {
    let mut body = Vec::with_capacity(ACK_BYTES);
    body.extend_from_slice(author.as_bytes());
    body.extend_from_slice(&id.to_be_bytes());
    let aad = associated(ACK_LABEL, sender, &body);
    body.extend_from_slice(&nonce);
    let tag = aes(key).encrypt_in_place_detached(&Nonce::from(nonce), &aad, &mut []).expect("AES-GCM cifra");
    body.extend_from_slice(&tag);
    body
}

/// Confere uma confirmação: o número quando é de quem diz ser e para `me`.
pub fn open_ack(key: &[u8; 32], sender: Uuid, me: Uuid, body: &[u8]) -> Option<u64> {
    if body.len() != ACK_BYTES || read_recipient(body)? != me {
        return None;
    }
    let nonce: [u8; NONCE_BYTES] = body[24..24 + NONCE_BYTES].try_into().unwrap();
    let tag: [u8; TAG_BYTES] = body[24 + NONCE_BYTES..].try_into().unwrap();
    let aad = associated(ACK_LABEL, sender, &body[..24]);
    aes(key).decrypt_in_place_detached(&Nonce::from(nonce), &aad, &mut [], &Tag::from(tag)).ok()?;
    Some(u64::from_be_bytes(body[16..24].try_into().unwrap()))
}

/// Cifra um arquivo de uma mensagem privada com uma chave nova só dele. Devolve o arquivo cifrado e a chave.
pub fn seal_blob(plain: &[u8]) -> (Vec<u8>, Zeroizing<[u8; 32]>) {
    let mut key = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *key);
    (seal_blob_with(plain, &key, random_nonce()), key)
}

#[doc(hidden)]
pub fn seal_blob_with(plain: &[u8], key: &[u8; 32], nonce: [u8; NONCE_BYTES]) -> Vec<u8> {
    let mut body = plain.to_vec();
    let tag = aes(key).encrypt_in_place_detached(&Nonce::from(nonce), BLOB_LABEL, &mut body).expect("AES-GCM cifra");
    let mut out = Vec::with_capacity(NONCE_BYTES + body.len() + TAG_BYTES);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&body);
    out.extend_from_slice(&tag);
    out
}

/// Abre um arquivo de mensagem privada. `None` quando a chave não é a dele ou o arquivo foi mexido.
pub fn open_blob(sealed: &[u8], key: &[u8]) -> Option<Vec<u8>> {
    let key: &[u8; 32] = key.try_into().ok()?;
    if sealed.len() < NONCE_BYTES + TAG_BYTES {
        return None;
    }
    let nonce: [u8; NONCE_BYTES] = sealed[..NONCE_BYTES].try_into().unwrap();
    let tag: [u8; TAG_BYTES] = sealed[sealed.len() - TAG_BYTES..].try_into().unwrap();
    let mut plain = sealed[NONCE_BYTES..sealed.len() - TAG_BYTES].to_vec();
    aes(key).decrypt_in_place_detached(&Nonce::from(nonce), BLOB_LABEL, &mut plain, &Tag::from(tag)).ok()?;
    Some(plain)
}

fn voice_with_key(payload: &DirectPayload) -> Option<&ChatVoice> {
    payload.voice.as_ref().filter(|v| v.is_valid() && v.key.as_ref().is_some_and(|k| k.len() == 32))
}

fn sticker_with_key(payload: &DirectPayload) -> Option<&ChatSticker> {
    payload.sticker.as_ref().filter(|s| s.is_valid() && s.key.as_ref().is_some_and(|k| k.len() == 32))
}

/// Quantos bytes de texto cabem junto com os anexos.
pub fn text_budget(payload: &DirectPayload) -> usize {
    let mut room = MAX_PLAIN_BYTES as i64 - 3;
    if payload.image.is_some() {
        room -= IMAGE_FIELD_BYTES as i64;
    }
    if let Some(file) = payload.file.as_ref().and_then(attachments::encode_file) {
        room -= 3 + file.len() as i64;
    }
    if let Some(voice) = voice_with_key(payload).and_then(|v| attachments::encode_voice(v, true)) {
        room -= 3 + voice.len() as i64;
    }
    if let Some(sticker) = sticker_with_key(payload).and_then(|s| attachments::encode_sticker(s, true)) {
        room -= 3 + sticker.len() as i64;
    }
    if payload.friend != FriendAction::None {
        room -= 4;
    }
    if payload.call.is_some() {
        room -= 3 + 160;
    }
    if let Some(reply) = payload.reply.as_ref().filter(|r| r.is_valid()) {
        room -= 3 + attachments::encode_reply(reply).len() as i64;
    }
    if payload.forwarded {
        room -= 3;
    }
    room.clamp(0, MAX_TEXT_BYTES as i64) as usize
}

/// [versão][texto (2 bytes de tamanho + UTF-8)] e depois campos [tipo][tamanho (2 bytes)][valor].
pub fn encode_payload(payload: &DirectPayload) -> Vec<u8> {
    let clean = text::clean_text(Some(&payload.text), packet::MAX_TEXT_LENGTH);
    let text_bytes = text::trim_to_bytes(&clean, text_budget(payload)).as_bytes();
    let mut out = Vec::with_capacity(3 + text_bytes.len() + 80);
    out.push(PAYLOAD_VERSION);
    out.extend_from_slice(&(text_bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(text_bytes);
    if let Some(image) = &payload.image
        && let Some(hash) = blob::parse_id(Some(&image.blob_id))
        && image.key.len() == 32
    {
        let mut value = Vec::with_capacity(blob::ID_BYTES + 8 + 32);
        value.extend_from_slice(&hash);
        value.extend_from_slice(&image.size.to_be_bytes());
        value.extend_from_slice(&(image.width.clamp(0, u16::MAX as i32) as u16).to_be_bytes());
        value.extend_from_slice(&(image.height.clamp(0, u16::MAX as i32) as u16).to_be_bytes());
        value.extend_from_slice(&image.key);
        attachments::fields::write(&mut out, IMAGE_FIELD, &value);
    }
    if let Some(file) = payload.file.as_ref().and_then(attachments::encode_file) {
        attachments::fields::write(&mut out, attachments::FILE_FIELD, &file);
    }
    if let Some(voice) = voice_with_key(payload).and_then(|v| attachments::encode_voice(v, true)) {
        attachments::fields::write(&mut out, attachments::VOICE_FIELD, &voice);
    }
    if let Some(sticker) = sticker_with_key(payload).and_then(|s| attachments::encode_sticker(s, true)) {
        attachments::fields::write(&mut out, attachments::STICKER_FIELD, &sticker);
    }
    if payload.friend != FriendAction::None {
        attachments::fields::write(&mut out, FRIEND_FIELD, &[payload.friend as u8]);
    }
    if let Some(signal) = payload.call.as_ref().and_then(CallSignal::encode) {
        attachments::fields::write(&mut out, CALL_FIELD, &signal);
    }
    if let Some(reply) = payload.reply.as_ref().filter(|r| r.is_valid()) {
        attachments::fields::write(&mut out, attachments::REPLY_FIELD, &attachments::encode_reply(reply));
    }
    if payload.forwarded {
        attachments::fields::write(&mut out, attachments::FORWARD_FIELD, &[]);
    }
    if let Some(update) = &payload.update {
        attachments::fields::write(&mut out, UPDATE_FIELD, &update.encode());
    }
    out
}

pub fn decode_payload(plain: &[u8]) -> Option<DirectPayload> {
    if plain.len() < 3 || plain[0] != PAYLOAD_VERSION {
        return None;
    }
    let length = u16::from_be_bytes([plain[1], plain[2]]) as usize;
    if length > MAX_TEXT_BYTES || 3 + length > plain.len() {
        return None;
    }
    let mut payload = DirectPayload::text(text::clean_text(Some(&text::decode_lossy(&plain[3..3 + length])), packet::MAX_TEXT_LENGTH));
    let mut offset = 3 + length;
    while offset + 3 <= plain.len() {
        let field = plain[offset];
        let size = u16::from_be_bytes([plain[offset + 1], plain[offset + 2]]) as usize;
        offset += 3;
        if offset + size > plain.len() {
            return None;
        }
        let value = &plain[offset..offset + size];
        offset += size;
        match field {
            IMAGE_FIELD if size == blob::ID_BYTES + 8 + 32 => {
                let bytes = i32::from_be_bytes(value[blob::ID_BYTES..blob::ID_BYTES + 4].try_into().unwrap());
                if bytes <= (NONCE_BYTES + TAG_BYTES) as i32 || bytes > blob::MAX_IMAGE_BYTES {
                    continue;
                }
                payload.image = Some(DirectImage {
                    blob_id: blob::id_text(&value[..blob::ID_BYTES]),
                    size: bytes,
                    width: u16::from_be_bytes(value[blob::ID_BYTES + 4..blob::ID_BYTES + 6].try_into().unwrap()) as i32,
                    height: u16::from_be_bytes(value[blob::ID_BYTES + 6..blob::ID_BYTES + 8].try_into().unwrap()) as i32,
                    key: value[blob::ID_BYTES + 8..].to_vec(),
                });
            }
            attachments::FILE_FIELD => {
                if let Some(file) = attachments::decode_file(value) {
                    payload.file = Some(file);
                }
            }
            attachments::VOICE_FIELD => {
                if let Some(voice) = attachments::decode_voice(value, true) {
                    payload.voice = Some(voice);
                }
            }
            attachments::STICKER_FIELD => {
                if let Some(sticker) = attachments::decode_sticker(value, true) {
                    payload.sticker = Some(sticker);
                }
            }
            attachments::REPLY_FIELD => payload.reply = attachments::decode_reply(value),
            attachments::FORWARD_FIELD => payload.forwarded = true,
            FRIEND_FIELD if size == 1 && (1..=3).contains(&value[0]) => {
                payload.friend = [FriendAction::Request, FriendAction::Accept, FriendAction::Remove][value[0] as usize - 1];
            }
            UPDATE_FIELD => payload.update = DirectUpdate::decode(value),
            CALL_FIELD => {
                if let Some(signal) = CallSignal::decode(value) {
                    payload.call = Some(signal);
                }
            }
            _ => {}
        }
    }
    // Como a chamada: uma mudança é só isso.
    if let Some(update) = payload.update {
        return Some(DirectPayload { update: Some(update), ..DirectPayload::default() });
    }
    let empty = payload.text.is_empty()
        && payload.image.is_none()
        && payload.file.is_none()
        && payload.voice.is_none()
        && payload.sticker.is_none()
        && payload.friend == FriendAction::None
        && payload.call.is_none();
    if empty {
        return None;
    }
    // Um sinal de chamada é só isso; um pacote de amizade também (sem texto nem anexo).
    if let Some(signal) = payload.call {
        return Some(DirectPayload { call: Some(signal), ..DirectPayload::default() });
    }
    if payload.friend != FriendAction::None {
        return Some(DirectPayload { friend: payload.friend, ..DirectPayload::default() });
    }
    Some(DirectPayload { friend: FriendAction::None, call: None, ..payload })
}

fn with_header(kind: RoomPacketType, sender: Uuid, body: &[u8]) -> Option<Vec<u8>> {
    if body.is_empty() || packet::HEADER_SIZE + body.len() > packet::MAXIMUM_SIZE {
        return None;
    }
    let mut out = Vec::with_capacity(packet::HEADER_SIZE + body.len());
    packet::write_header(&mut out, kind, sender);
    out.extend_from_slice(body);
    Some(out)
}

/// Uma mensagem privada (corpo de [`seal_message`]).
pub fn direct_packet(sender: Uuid, body: &[u8]) -> Option<Vec<u8>> {
    with_header(RoomPacketType::Direct, sender, body)
}

/// A confirmação de uma mensagem privada (corpo de [`seal_ack`]).
pub fn direct_ack_packet(sender: Uuid, body: &[u8]) -> Option<Vec<u8>> {
    with_header(RoomPacketType::DirectAck, sender, body)
}
