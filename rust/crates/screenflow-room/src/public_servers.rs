//! Servidores públicos (1.7.0): o anúncio assinado pelo dono, o pedido de entrada com uma chave descartável, o convite
//! cifrado só para quem pediu, a lista de anúncios vistos e o limite de abuso. Porta de `Room/PublicServers.cs`.
//!
//! A chave do servidor nunca vai no anúncio: quem quer entrar pede ao dono, que responde com o convite cifrado (ECDH
//! P-256 entre a chave descartável de quem pede e uma nova do dono, HKDF-SHA256 e AES-256-GCM) e assina a resposta.

use std::collections::{HashMap, VecDeque};

use aes_gcm::aead::AeadInPlace;
use aes_gcm::{Aes256Gcm, Key, KeyInit, Nonce, Tag};
use hkdf::Hkdf;
use p256::ecdh::diffie_hellman;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::{PublicKey, SecretKey};
use rand_core::{OsRng, RngCore};
use screenflow_security::signer::{self, SpaceSigner, PUBLIC_KEY_BYTES, SIGNATURE_BYTES};
use sha2::Sha256;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::dict::DotnetDict;
use crate::packet::{self, RoomPacketType, HEADER_SIZE};
use crate::private_room::{self, TAG_BYTES};
use crate::room_state::MAX_PEERS;
use crate::spaces::{self, SpaceInvite};
use crate::{culture, text};

pub const FORMAT: u8 = 1;
pub const MAX_NAME_BYTES: usize = spaces::MAX_SPACE_NAME_LENGTH * 4;
pub const MAX_MEMBERS: usize = MAX_PEERS;
/// Quanto o relógio de quem anuncia ou pede pode estar diferente do nosso (2 min, em ms).
pub const MAX_SKEW_MS: u64 = 2 * 60 * 1000;
pub const MAX_INVITE_CHARS: usize = 400;
const EPHEMERAL_BYTES: usize = 65;
const NONCE_BYTES: usize = 12;
const AEAD_TAG_BYTES: usize = 16;
const KEY_INFO: &[u8] = b"ScreenFlow servidor publico v1";

/// Um servidor público anunciado na rede: o dono (id e chave de assinatura), a etiqueta do servidor, o nome, quantas
/// pessoas estão nele e a hora do anúncio (ms desde 1970).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicServerAd {
    pub owner: Uuid,
    pub owner_key: Vec<u8>,
    pub tag: [u8; TAG_BYTES],
    pub name: String,
    pub members: u16,
    pub time: i64,
}

impl PublicServerAd {
    /// Identifica o anúncio: o servidor (etiqueta, hexa maiúsculo) e o dono.
    pub fn key(&self) -> String {
        format!("{}/{}", text::hex(&self.tag).to_uppercase(), self.owner.simple())
    }

    /// A etiqueta do servidor em hexa (a mesma que [`spaces::RoomSpace::tag`]).
    pub fn tag_text(&self) -> String {
        text::hex(&self.tag)
    }
}

fn within_skew(now: i64, time: i64) -> bool {
    now.wrapping_sub(time).unsigned_abs() <= MAX_SKEW_MS
}

fn be_u16(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([data[at], data[at + 1]])
}

fn be_i64(data: &[u8], at: usize) -> i64 {
    i64::from_be_bytes(data[at..at + 8].try_into().unwrap())
}

// ───────────────────────── Anúncio ─────────────────────────

fn ad_signed(owner: Uuid, body: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(7 + 16 + body.len());
    data.extend_from_slice(b"SFPUB1\0");
    data.extend_from_slice(owner.as_bytes());
    data.extend_from_slice(body);
    data
}

/// O anúncio do servidor, assinado por `signer` (a chave do dono). `None` se a etiqueta não tem 8 bytes.
pub fn ad(owner: Uuid, signer: &SpaceSigner, tag: &[u8], name: &str, members: i32, now: i64) -> Option<Vec<u8>> {
    if tag.len() != TAG_BYTES {
        return None;
    }
    let clean = spaces::clean_space_name(Some(name));
    let name_bytes = text::trim_to_bytes(&clean, MAX_NAME_BYTES).as_bytes();
    let mut body = Vec::with_capacity(1 + TAG_BYTES + 2 + 8 + PUBLIC_KEY_BYTES + 1 + name_bytes.len());
    body.push(FORMAT);
    body.extend_from_slice(tag);
    body.extend_from_slice(&(members.clamp(0, MAX_MEMBERS as i32) as u16).to_be_bytes());
    body.extend_from_slice(&now.to_be_bytes());
    body.extend_from_slice(signer.public_key());
    body.push(name_bytes.len() as u8);
    body.extend_from_slice(name_bytes);
    let signature = signer.sign(&ad_signed(owner, &body));
    let mut out = Vec::with_capacity(HEADER_SIZE + body.len() + SIGNATURE_BYTES);
    packet::write_header(&mut out, RoomPacketType::PublicServerAd, owner);
    out.extend_from_slice(&body);
    out.extend_from_slice(&signature);
    Some(out)
}

/// Lê e confere um anúncio: formato, tamanhos, hora e a assinatura com a chave que o próprio anúncio traz. Isso prova
/// que quem anuncia tem a chave de assinatura do dono, não que o servidor existe.
pub fn read_ad(data: &[u8], now: i64) -> Option<PublicServerAd> {
    let (kind, owner) = packet::read_header(data)?;
    if kind != RoomPacketType::PublicServerAd {
        return None;
    }
    let body = &data[HEADER_SIZE..];
    let minimum = 1 + TAG_BYTES + 2 + 8 + PUBLIC_KEY_BYTES + 1 + SIGNATURE_BYTES;
    if body.len() < minimum || body[0] != FORMAT {
        return None;
    }
    let mut offset = 1;
    let tag: [u8; TAG_BYTES] = body[offset..offset + TAG_BYTES].try_into().unwrap();
    offset += TAG_BYTES;
    let members = be_u16(body, offset);
    offset += 2;
    let time = be_i64(body, offset);
    offset += 8;
    let key = body[offset..offset + PUBLIC_KEY_BYTES].to_vec();
    offset += PUBLIC_KEY_BYTES;
    let name_length = body[offset] as usize;
    offset += 1;
    if name_length > MAX_NAME_BYTES || body.len() != offset + name_length + SIGNATURE_BYTES {
        return None;
    }
    if members as usize > MAX_MEMBERS || !signer::is_valid_public_key(&key) || !within_skew(now, time) {
        return None;
    }
    let name = std::str::from_utf8(&body[offset..offset + name_length]).ok()?;
    let clean = spaces::clean_space_name(Some(name));
    if clean.is_empty() || clean != name {
        return None;
    }
    let signed = offset + name_length;
    if !signer::verify(&key, &ad_signed(owner, &body[..signed]), &body[signed..]) {
        return None;
    }
    Some(PublicServerAd { owner, owner_key: key, tag, name: clean, members, time })
}

// ───────────────────────── Pedido de entrada ─────────────────────────

/// O pedido: quem pede (o id no pacote), o servidor (etiqueta) e a chave de troca descartável de quem pede.
pub fn join(requester: Uuid, tag: &[u8], ephemeral_key: &[u8], now: i64) -> Option<Vec<u8>> {
    if tag.len() != TAG_BYTES || ephemeral_key.len() != EPHEMERAL_BYTES || ephemeral_key[0] != 0x04 {
        return None;
    }
    let mut out = Vec::with_capacity(HEADER_SIZE + 1 + TAG_BYTES + 8 + EPHEMERAL_BYTES);
    packet::write_header(&mut out, RoomPacketType::PublicServerJoin, requester);
    out.push(FORMAT);
    out.extend_from_slice(tag);
    out.extend_from_slice(&now.to_be_bytes());
    out.extend_from_slice(ephemeral_key);
    Some(out)
}

/// Um pedido de entrada lido: quem pede, a etiqueta e a chave descartável.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinRequest {
    pub requester: Uuid,
    pub tag: [u8; TAG_BYTES],
    pub ephemeral_key: [u8; EPHEMERAL_BYTES],
}

pub fn read_join(data: &[u8], now: i64) -> Option<JoinRequest> {
    let (kind, requester) = packet::read_header(data)?;
    if kind != RoomPacketType::PublicServerJoin {
        return None;
    }
    let body = &data[HEADER_SIZE..];
    if body.len() != 1 + TAG_BYTES + 8 + EPHEMERAL_BYTES || body[0] != FORMAT {
        return None;
    }
    if !within_skew(now, be_i64(body, 1 + TAG_BYTES)) {
        return None;
    }
    let key = &body[1 + TAG_BYTES + 8..];
    if key[0] != 0x04 || !is_on_curve(key) {
        return None;
    }
    Some(JoinRequest { requester, tag: body[1..1 + TAG_BYTES].try_into().unwrap(), ephemeral_key: key.try_into().unwrap() })
}

// ───────────────────────── Resposta (o convite) ─────────────────────────

/// Uma chave descartável de troca (ECDH P-256).
pub struct EphemeralKey {
    key: SecretKey,
    public_key: [u8; EPHEMERAL_BYTES],
}

impl Default for EphemeralKey {
    fn default() -> Self {
        Self::new()
    }
}

impl EphemeralKey {
    pub fn new() -> Self {
        Self::from_key(SecretKey::random(&mut OsRng))
    }

    /// A partir de uma chave privada fixa (só para conferir com vetores da versão em C#).
    #[doc(hidden)]
    pub fn from_scalar(scalar: &[u8]) -> Option<Self> {
        SecretKey::from_slice(scalar).ok().map(Self::from_key)
    }

    fn from_key(key: SecretKey) -> Self {
        let public_key = key.public_key().to_encoded_point(false).as_bytes().try_into().unwrap();
        Self { key, public_key }
    }

    /// A chave pública em 65 bytes (formato não comprimido).
    pub fn public_key(&self) -> &[u8; EPHEMERAL_BYTES] {
        &self.public_key
    }

    fn agree(&self, other_public: &[u8]) -> Option<Zeroizing<[u8; 32]>> {
        let other = PublicKey::from_sec1_bytes(other_public).ok()?;
        let shared = diffie_hellman(self.key.to_nonzero_scalar(), other.as_affine());
        let mut key = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(None, shared.raw_secret_bytes()).expand(KEY_INFO, &mut key[..]).ok()?;
        Some(key)
    }
}

fn is_on_curve(key: &[u8]) -> bool {
    key.len() == EPHEMERAL_BYTES && PublicKey::from_sec1_bytes(key).is_ok()
}

fn invite_signed(owner: Uuid, body: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(8 + 16 + body.len());
    data.extend_from_slice(b"SFPUBI1\0");
    data.extend_from_slice(owner.as_bytes());
    data.extend_from_slice(body);
    data
}

fn associated(tag: &[u8], requester: Uuid, requester_key: &[u8], owner_key: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(TAG_BYTES + 16 + EPHEMERAL_BYTES * 2);
    data.extend_from_slice(tag);
    data.extend_from_slice(requester.as_bytes());
    data.extend_from_slice(requester_key);
    data.extend_from_slice(owner_key);
    data
}

fn aes(key: &[u8; 32]) -> Aes256Gcm {
    Aes256Gcm::new(&Key::<Aes256Gcm>::from(*key))
}

/// A resposta do dono ao pedido de `requester`: o convite cifrado com uma chave que só nasce da chave descartável de
/// quem pediu e de uma nova do dono, e a resposta toda assinada pelo dono. `None` se o pedido ou o convite são inválidos.
pub fn invite(owner: Uuid, signer: &SpaceSigner, requester: Uuid, tag: &[u8], requester_key: &[u8], invite_code: &str, now: i64) -> Option<Vec<u8>> {
    let mut nonce = [0u8; NONCE_BYTES];
    OsRng.fill_bytes(&mut nonce);
    invite_with(owner, signer, requester, tag, requester_key, invite_code, now, &EphemeralKey::new(), nonce)
}

/// [`invite`] com a chave descartável do dono e o nonce dados (só para testes).
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn invite_with(owner: Uuid, signer: &SpaceSigner, requester: Uuid, tag: &[u8], requester_key: &[u8], invite_code: &str, now: i64, mine: &EphemeralKey, nonce: [u8; NONCE_BYTES]) -> Option<Vec<u8>> {
    let mut cipher = invite_code.as_bytes().to_vec();
    if tag.len() != TAG_BYTES || cipher.is_empty() || text::utf16_len(invite_code) > MAX_INVITE_CHARS || requester_key.len() != EPHEMERAL_BYTES {
        return None;
    }
    let owner_key = mine.public_key();
    let key = mine.agree(requester_key)?;
    let aead_tag = aes(&key).encrypt_in_place_detached(&Nonce::from(nonce), &associated(tag, requester, requester_key, owner_key), &mut cipher).ok()?;
    let mut body = Vec::with_capacity(1 + TAG_BYTES + 16 + EPHEMERAL_BYTES * 2 + 8 + NONCE_BYTES + 2 + cipher.len() + AEAD_TAG_BYTES);
    body.push(FORMAT);
    body.extend_from_slice(tag);
    body.extend_from_slice(requester.as_bytes());
    body.extend_from_slice(requester_key);
    body.extend_from_slice(owner_key);
    body.extend_from_slice(&now.to_be_bytes());
    body.extend_from_slice(&nonce);
    body.extend_from_slice(&(cipher.len() as u16).to_be_bytes());
    body.extend_from_slice(&cipher);
    body.extend_from_slice(&aead_tag);
    let signature = signer.sign(&invite_signed(owner, &body));
    let mut out = Vec::with_capacity(HEADER_SIZE + body.len() + SIGNATURE_BYTES);
    packet::write_header(&mut out, RoomPacketType::PublicServerInvite, owner);
    out.extend_from_slice(&body);
    out.extend_from_slice(&signature);
    Some(out)
}

/// Abre a resposta: confere a assinatura com a chave do dono do anúncio, que é para `me` e para o pedido feito com
/// `requester` (a chave descartável), que não é velha, e decifra. Depois confere se o convite é mesmo do servidor e do
/// dono do anúncio. Devolve o convite e o código como veio.
pub fn open_invite(data: &[u8], now: i64, ad: &PublicServerAd, me: Uuid, requester: &EphemeralKey) -> Option<(SpaceInvite, String)> {
    let (kind, owner) = packet::read_header(data)?;
    if kind != RoomPacketType::PublicServerInvite || owner != ad.owner {
        return None;
    }
    let body = &data[HEADER_SIZE..];
    let fixed = 1 + TAG_BYTES + 16 + EPHEMERAL_BYTES * 2 + 8 + NONCE_BYTES + 2;
    if body.len() < fixed + 1 + AEAD_TAG_BYTES + SIGNATURE_BYTES || body[0] != FORMAT {
        return None;
    }
    let cipher_length = be_u16(body, fixed - 2) as usize;
    if cipher_length == 0 || cipher_length > MAX_INVITE_CHARS * 4 || body.len() != fixed + cipher_length + AEAD_TAG_BYTES + SIGNATURE_BYTES {
        return None;
    }
    let signed = body.len() - SIGNATURE_BYTES;
    if !signer::verify(&ad.owner_key, &invite_signed(owner, &body[..signed]), &body[signed..]) {
        return None;
    }
    let mut offset = 1;
    let tag = &body[offset..offset + TAG_BYTES];
    offset += TAG_BYTES;
    let for_whom = Uuid::from_slice(&body[offset..offset + 16]).unwrap();
    offset += 16;
    let mine_key = &body[offset..offset + EPHEMERAL_BYTES];
    offset += EPHEMERAL_BYTES;
    let owner_key = &body[offset..offset + EPHEMERAL_BYTES];
    offset += EPHEMERAL_BYTES;
    let time = be_i64(body, offset);
    offset += 8;
    let nonce: [u8; NONCE_BYTES] = body[offset..offset + NONCE_BYTES].try_into().unwrap();
    offset += NONCE_BYTES + 2;
    let mut plain = body[offset..offset + cipher_length].to_vec();
    offset += cipher_length;
    let aead_tag: [u8; AEAD_TAG_BYTES] = body[offset..offset + AEAD_TAG_BYTES].try_into().unwrap();
    if for_whom != me || tag != ad.tag || mine_key != requester.public_key() || owner_key[0] != 0x04 || !is_on_curve(owner_key) {
        return None;
    }
    if !within_skew(now, time) {
        return None;
    }
    let key = requester.agree(owner_key)?;
    aes(&key).decrypt_in_place_detached(&Nonce::from(nonce), &associated(tag, me, mine_key, owner_key), &mut plain, &Tag::from(aead_tag)).ok()?;
    let code = String::from_utf8(plain).ok()?;
    if text::utf16_len(&code) > MAX_INVITE_CHARS {
        return None;
    }
    let parsed = SpaceInvite::parse(Some(&code))?;
    // Quem responde só vale se o convite for do servidor e do dono que o anúncio disse.
    if private_room::room_tag(&parsed.secret) != ad.tag {
        return None;
    }
    let hint = parsed.owner.as_ref()?;
    if hint.owner != ad.owner || signer::short_hash(&ad.owner_key)[..] != hint.key_hash[..] {
        return None;
    }
    Some((parsed, code))
}

// ───────────────────────── Anúncios vistos ─────────────────────────

pub const MAX_SERVERS: usize = 64;
pub const MAX_PER_SOURCE: usize = 4;
/// Um anúncio some depois de 20 s sem ser repetido.
pub const EXPIRE_MS: i64 = 20_000;

#[derive(Clone, Debug)]
struct Entry {
    ad: PublicServerAd,
    source: String,
    seen: i64,
}

/// Os servidores públicos que este PC está vendo na rede. Guarda poucos (e poucos por origem), esquece o que parou de
/// anunciar e ignora anúncio mais velho que o que já tem do mesmo servidor.
#[derive(Clone, Debug, Default)]
pub struct PublicServerBook {
    entries: DotnetDict<String, Entry>,
}

impl PublicServerBook {
    /// Guarda (ou atualiza) um anúncio já conferido. `true` se a lista mudou (servidor novo ou dados diferentes).
    pub fn accept(&mut self, ad: &PublicServerAd, source: &str, now: i64) -> bool {
        self.prune(now);
        let key = ad.key();
        if let Some(known) = self.entries.get(&key) {
            // Repetição de um anúncio igual ou mais velho (por outra origem, inclusive) não muda nada.
            if ad.time <= known.ad.time {
                return false;
            }
            let changed = known.ad.name != ad.name || known.ad.members != ad.members || known.source != source;
            self.entries.insert(key, Entry { ad: ad.clone(), source: source.into(), seen: now });
            return changed;
        }
        if self.entries.len() >= MAX_SERVERS || self.entries.values().filter(|e| e.source == source).count() >= MAX_PER_SOURCE {
            return false;
        }
        self.entries.insert(key, Entry { ad: ad.clone(), source: source.into(), seen: now });
        true
    }

    /// Os anúncios vivos (do que tem mais gente para o que tem menos) e de onde vieram.
    pub fn current(&mut self, now: i64) -> Vec<(PublicServerAd, String)> {
        self.prune(now);
        let mut list: Vec<&Entry> = self.entries.values().collect();
        list.sort_by(|a, b| b.ad.members.cmp(&a.ad.members).then_with(|| culture::compare_ignore_case(&a.ad.name, &b.ad.name)));
        list.into_iter().map(|e| (e.ad.clone(), e.source.clone())).collect()
    }

    pub fn find(&mut self, key: &str, now: i64) -> Option<(PublicServerAd, String)> {
        self.prune(now);
        self.entries.get(&key.to_string()).map(|e| (e.ad.clone(), e.source.clone()))
    }

    fn prune(&mut self, now: i64) {
        let old: Vec<String> = self.entries.iter().filter(|(_, e)| now - e.seen > EXPIRE_MS).map(|(k, _)| k.clone()).collect();
        for key in &old {
            self.entries.remove(key);
        }
    }
}

/// Limite de abuso: no máximo `per_source` eventos por origem e `total` no geral, dentro de uma janela (ms).
#[derive(Clone, Debug)]
pub struct PublicServerLimiter {
    per_source: usize,
    total: usize,
    window_ms: i64,
    by_source: HashMap<String, VecDeque<i64>>,
    all: VecDeque<i64>,
}

impl PublicServerLimiter {
    pub fn new(per_source: usize, total: usize, window_ms: i64) -> Self {
        Self { per_source, total, window_ms, by_source: HashMap::new(), all: VecDeque::new() }
    }

    /// Pode deixar passar mais um evento desta origem? Se sim, já conta.
    pub fn allow(&mut self, source: &str, now: i64) -> bool {
        let window = self.window_ms;
        trim(&mut self.all, now, window);
        if self.all.len() >= self.total {
            return false;
        }
        if self.by_source.len() > 512 {
            self.by_source.retain(|_, q| !q.front().is_none_or(|&first| now - first > window));
        }
        if !self.by_source.contains_key(source) {
            if self.by_source.len() >= 1024 {
                return false;
            }
            self.by_source.insert(source.to_string(), VecDeque::new());
        }
        let queue = self.by_source.get_mut(source).unwrap();
        trim(queue, now, window);
        if queue.len() >= self.per_source {
            return false;
        }
        queue.push_back(now);
        self.all.push_back(now);
        true
    }
}

fn trim(queue: &mut VecDeque<i64>, now: i64, window: i64) {
    while queue.front().is_some_and(|&first| now - first > window) {
        queue.pop_front();
    }
}
