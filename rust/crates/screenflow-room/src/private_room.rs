//! Sala privada (1.4.0): o convite em código, as chaves que saem do segredo, os pacotes lacrados com AES-256-GCM, o
//! chaveiro com a chave atual e a anterior, e a troca de chave cifrada só para cada pessoa. Porta de `PrivateRoom.cs`.

use std::sync::Mutex;
use std::time::{Duration, Instant};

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

use crate::packet::{self, RoomPacketType};
use screenflow_security::b64;

pub const SECRET_BYTES: usize = 32;
pub const TAG_BYTES: usize = 8;
pub const NONCE_BYTES: usize = 12;
pub const AEAD_TAG_BYTES: usize = 16;
pub const PREFIX_BYTES: usize = packet::HEADER_SIZE + TAG_BYTES + 4;
pub const OVERHEAD: usize = PREFIX_BYTES + NONCE_BYTES + AEAD_TAG_BYTES;
pub const MAXIMUM_SEALED_SIZE: usize = packet::MAXIMUM_SIZE + OVERHEAD;
pub const PUBLIC_KEY_BYTES: usize = 65;

const _: () = assert!(MAXIMUM_SEALED_SIZE == packet::MAXIMUM_SEALED_SIZE);

// ───────────────────────── Convite ─────────────────────────

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ"; // Crockford: sem I, L, O, U

/// O segredo da sala e quem criou (o dono). Vira um código "SF1-XXXXX-XXXXX-...".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomInvite {
    pub secret: Vec<u8>,
    pub owner: Uuid,
    pub epoch: u32,
}

impl RoomInvite {
    pub const PREFIX: &'static str = "SF1-";

    pub fn create(owner: Uuid) -> Self {
        let mut secret = vec![0u8; SECRET_BYTES];
        OsRng.fill_bytes(&mut secret);
        Self { secret, owner, epoch: 0 }
    }

    /// O código do convite (o segredo, o dono, a geração da chave e 2 bytes de verificação).
    pub fn to_code(&self) -> String {
        let mut raw = Vec::with_capacity(SECRET_BYTES + 16 + 4 + 2);
        raw.extend_from_slice(&self.secret);
        raw.extend_from_slice(self.owner.as_bytes());
        raw.extend_from_slice(&self.epoch.to_be_bytes());
        raw.extend_from_slice(&[0, 0]);
        encode_code(Self::PREFIX, raw)
    }

    pub fn parse(code: Option<&str>) -> Option<Self> {
        let raw = decode_code(Self::PREFIX, code)?;
        if raw.len() != SECRET_BYTES + 16 + 4 + 2 {
            return None;
        }
        let owner = Uuid::from_bytes(raw[SECRET_BYTES..SECRET_BYTES + 16].try_into().unwrap());
        if owner.is_nil() {
            return None;
        }
        let epoch = u32::from_be_bytes(raw[SECRET_BYTES + 16..SECRET_BYTES + 20].try_into().unwrap());
        Some(Self { secret: raw[..SECRET_BYTES].to_vec(), owner, epoch })
    }
}

/// Monta um código: o prefixo e os bytes em grupos de 5 letras (Crockford), com os 2 últimos bytes trocados pelo
/// verificador (o começo do SHA-256 do resto). Usado também pelo convite de servidor.
pub fn encode_code(prefix: &str, mut raw: Vec<u8>) -> String {
    let n = raw.len();
    let check = Sha256::digest(&raw[..n - 2]);
    raw[n - 2] = check[0];
    raw[n - 1] = check[1];
    let text = base32(&raw);
    let groups: Vec<&str> = text.as_bytes().chunks(5).map(|g| std::str::from_utf8(g).unwrap()).collect();
    format!("{prefix}{}", groups.join("-"))
}

/// Lê um código colado (minúsculas, espaços e traços em qualquer lugar; O e I/L viram 0 e 1) e confere o verificador.
pub fn decode_code(prefix: &str, code: Option<&str>) -> Option<Vec<u8>> {
    let code = code.filter(|c| !crate::text::is_null_or_white_space(Some(c)))?;
    let text = crate::text::upper_invariant(crate::text::trim(code));
    let rest = text.strip_prefix(prefix)?;
    let mut clean = Vec::with_capacity(rest.len());
    for c in rest.chars() {
        if matches!(c, '-' | ' ' | '\t' | '\r' | '\n') {
            continue;
        }
        let normalized = match c {
            'O' => '0',
            'I' | 'L' => '1',
            _ => c,
        };
        let index = ALPHABET.iter().position(|&a| a as char == normalized)?;
        clean.push(index as u32);
    }
    let raw = from_base32(&clean)?;
    if raw.len() < 3 {
        return None;
    }
    let n = raw.len();
    let check = Sha256::digest(&raw[..n - 2]);
    (raw[n - 2] == check[0] && raw[n - 1] == check[1]).then_some(raw)
}

fn base32(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 8).div_ceil(5));
    let (mut buffer, mut bits) = (0u32, 0u32);
    for &b in data {
        buffer = (buffer << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            out.push(ALPHABET[((buffer >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
        buffer &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn from_base32(values: &[u32]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(values.len() * 5 / 8);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for &value in values {
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            out.push((buffer >> (bits - 8)) as u8);
            bits -= 8;
        }
        buffer &= (1 << bits) - 1;
    }
    // O que sobra no fim é só enchimento: num código de verdade é zero e menor que uma letra.
    (bits < 5 && buffer == 0).then_some(out)
}

// ───────────────────────── Chaves ─────────────────────────

const SALT: &[u8] = b"ScreenFlow sala privada v1";

fn hkdf(secret: &[u8], salt: Option<&[u8]>, info: &[u8], length: usize) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(vec![0u8; length]);
    Hkdf::<Sha256>::new(salt, secret).expand(info, &mut out).expect("tamanho válido do HKDF");
    out
}

/// Etiqueta que vai aberta nos pacotes: só diz de qual sala é.
pub fn room_tag(secret: &[u8]) -> [u8; TAG_BYTES] {
    hkdf(secret, Some(SALT), b"etiqueta", TAG_BYTES)[..].try_into().unwrap()
}

/// A chave AES-256-GCM de uma geração do segredo.
pub fn room_key(secret: &[u8], epoch: u32) -> Zeroizing<[u8; 32]> {
    Zeroizing::new(hkdf(secret, Some(SALT), format!("chave {epoch}").as_bytes(), 32)[..].try_into().unwrap())
}

/// "7F3A-91C2": um resumo curto do segredo, para as pessoas conferirem que estão na mesma sala.
pub fn fingerprint(secret: &[u8], epoch: u32) -> String {
    let mut hasher = Sha256::new();
    hasher.update(secret);
    hasher.update(format!("resumo {epoch}").as_bytes());
    let hash = hasher.finalize();
    format!("{:02X}{:02X}-{:02X}{:02X}", hash[0], hash[1], hash[2], hash[3])
}

// ───────────────────────── Pacotes lacrados ─────────────────────────

fn aes(key: &[u8; 32]) -> Aes256Gcm {
    Aes256Gcm::new(&Key::<Aes256Gcm>::from(*key))
}

/// Lacra um pacote inteiro da sala.
pub fn seal(packet: &[u8], sender: Uuid, room_tag: &[u8; TAG_BYTES], epoch: u32, key: &[u8; 32]) -> Vec<u8> {
    let mut nonce = [0u8; NONCE_BYTES];
    OsRng.fill_bytes(&mut nonce);
    seal_with_nonce(packet, sender, room_tag, epoch, key, nonce)
}

/// Como [`seal`], com o nonce dado (para os testes).
#[doc(hidden)]
pub fn seal_with_nonce(packet: &[u8], sender: Uuid, room_tag: &[u8; TAG_BYTES], epoch: u32, key: &[u8; 32], nonce: [u8; NONCE_BYTES]) -> Vec<u8> {
    let mut out = Vec::with_capacity(OVERHEAD + packet.len());
    packet::write_header(&mut out, RoomPacketType::Sealed, sender);
    out.extend_from_slice(room_tag);
    out.extend_from_slice(&epoch.to_be_bytes());
    out.extend_from_slice(&nonce);
    let mut body = packet.to_vec();
    let tag = aes(key).encrypt_in_place_detached(&Nonce::from(nonce), &out[..PREFIX_BYTES], &mut body).expect("AES-GCM cifra");
    out.extend_from_slice(&body);
    out.extend_from_slice(&tag);
    out
}

/// A etiqueta da sala e a geração da chave de um pacote lacrado (sem abrir).
pub fn read_prefix(data: &[u8]) -> Option<([u8; TAG_BYTES], u32)> {
    if data.len() < OVERHEAD + packet::HEADER_SIZE || data.len() > MAXIMUM_SEALED_SIZE {
        return None;
    }
    let tag = data[packet::HEADER_SIZE..packet::HEADER_SIZE + TAG_BYTES].try_into().unwrap();
    let epoch = u32::from_be_bytes(data[packet::HEADER_SIZE + TAG_BYTES..PREFIX_BYTES].try_into().unwrap());
    Some((tag, epoch))
}

/// Abre o pacote. Falha se a chave não é a da sala, se algo foi mexido ou se o pacote de dentro diz que veio de outra
/// pessoa (quem lacrou é quem mandou).
pub fn open(data: &[u8], sender: Uuid, key: &[u8; 32]) -> Option<Vec<u8>> {
    if data.len() < OVERHEAD + packet::HEADER_SIZE || data.len() > MAXIMUM_SEALED_SIZE {
        return None;
    }
    let length = data.len() - OVERHEAD;
    let nonce: [u8; NONCE_BYTES] = data[PREFIX_BYTES..PREFIX_BYTES + NONCE_BYTES].try_into().unwrap();
    let tag: [u8; AEAD_TAG_BYTES] = data[data.len() - AEAD_TAG_BYTES..].try_into().unwrap();
    let mut plain = data[PREFIX_BYTES + NONCE_BYTES..PREFIX_BYTES + NONCE_BYTES + length].to_vec();
    aes(key).decrypt_in_place_detached(&Nonce::from(nonce), &data[..PREFIX_BYTES], &mut plain, &Tag::from(tag)).ok()?;
    let (kind, inner) = packet::read_header(&plain)?;
    (inner == sender && kind != RoomPacketType::Sealed).then_some(plain)
}

// ───────────────────────── Chaveiro ─────────────────────────

struct Generation {
    secret: Zeroizing<Vec<u8>>,
    epoch: u32,
    tag: [u8; TAG_BYTES],
    key: Zeroizing<[u8; 32]>,
}

#[derive(Default)]
struct KeyringState {
    current: Option<std::sync::Arc<Generation>>,
    previous: Option<std::sync::Arc<Generation>>,
    previous_until: Option<Instant>,
}

/// As chaves da sala privada em uso: a atual e, por 2 minutos depois de uma troca, a anterior.
#[derive(Default)]
pub struct RoomKeyring {
    state: Mutex<KeyringState>,
}

impl RoomKeyring {
    pub const GRACE: Duration = Duration::from_secs(120);

    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, KeyringState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn active(&self) -> bool {
        self.lock().current.is_some()
    }

    pub fn epoch(&self) -> u32 {
        self.lock().current.as_ref().map_or(0, |c| c.epoch)
    }

    pub fn fingerprint(&self) -> Option<String> {
        self.lock().current.as_ref().map(|c| fingerprint(&c.secret, c.epoch))
    }

    pub fn secret(&self) -> Option<Vec<u8>> {
        self.lock().current.as_ref().map(|c| c.secret.to_vec())
    }

    /// Passa a usar este segredo. Com `keep_previous`, a chave anterior ainda abre pacotes por [`Self::GRACE`].
    pub fn use_secret(&self, secret: Option<&[u8]>, epoch: u32, now: Instant, keep_previous: bool) {
        let mut state = self.lock();
        state.previous = if keep_previous { state.current.take() } else { None };
        state.previous_until = Some(now + Self::GRACE);
        state.current = secret.map(|secret| {
            std::sync::Arc::new(Generation {
                secret: Zeroizing::new(secret.to_vec()),
                epoch,
                tag: room_tag(secret),
                key: room_key(secret, epoch),
            })
        });
    }

    fn previous_alive(state: &KeyringState, now: Instant) -> Option<std::sync::Arc<Generation>> {
        state.previous.clone().filter(|_| state.previous_until.is_some_and(|until| now <= until))
    }

    /// O pacote lacrado é desta sala (etiqueta da chave atual, ou da anterior ainda no prazo)? Não abre nada.
    pub fn matches(&self, room_tag: &[u8], now: Instant) -> bool {
        let state = self.lock();
        state.current.as_ref().is_some_and(|c| c.tag == room_tag) || Self::previous_alive(&state, now).is_some_and(|p| p.tag == room_tag)
    }

    /// Lacra com a chave atual. `None` se não há sala privada (o pacote vai aberto).
    pub fn seal(&self, packet: &[u8], sender: Uuid) -> Option<Vec<u8>> {
        let current = self.lock().current.clone()?;
        Some(seal(packet, sender, &current.tag, current.epoch, &current.key))
    }

    /// Abre com a chave atual ou a anterior (ainda no prazo). O `bool` diz se abriu com a chave atual.
    pub fn open(&self, data: &[u8], sender: Uuid, now: Instant) -> Option<(Vec<u8>, bool)> {
        let (tag, epoch) = read_prefix(data)?;
        let (current, previous) = {
            let state = self.lock();
            (state.current.clone(), Self::previous_alive(&state, now))
        };
        for (generation, is_current) in [(current, true), (previous, false)] {
            let Some(generation) = generation else { continue };
            if generation.epoch != epoch || generation.tag != tag {
                continue;
            }
            if let Some(plain) = open(data, sender, &generation.key) {
                return Some((plain, is_current));
            }
        }
        None
    }
}

// ───────────────────────── Troca de chave ─────────────────────────

const EXCHANGE_INFO: &[u8] = b"ScreenFlow troca de chave v1";

/// O dono gera um segredo novo e manda para cada pessoa que continua na sala, cifrado só para ela (ECDH P-256 com a
/// chave de troca que ela anuncia na presença, e AES-GCM).
pub struct RoomKeyExchange {
    key: SecretKey,
    public_key: String,
}

impl Default for RoomKeyExchange {
    fn default() -> Self {
        Self::new()
    }
}

impl RoomKeyExchange {
    pub fn new() -> Self {
        Self::from_key(SecretKey::random(&mut OsRng))
    }

    /// A partir de uma chave privada fixa (só para conferir com vetores da versão em C#).
    #[doc(hidden)]
    pub fn from_scalar(scalar: &[u8]) -> Option<Self> {
        SecretKey::from_slice(scalar).ok().map(Self::from_key)
    }

    fn from_key(key: SecretKey) -> Self {
        let point = key.public_key().to_encoded_point(false);
        Self { public_key: b64::encode(point.as_bytes()), key }
    }

    /// A chave pública deste PC (65 bytes, formato não comprimido), em base64 para a presença.
    pub fn public_key(&self) -> &str {
        &self.public_key
    }

    /// Cifra o segredo novo para quem anunciou `recipient_public_key`. `None` se a chave dela é inválida.
    pub fn wrap(&self, recipient_public_key: &str, secret: &[u8], epoch: u32, recipient: Uuid) -> Option<Vec<u8>> {
        let mut nonce = [0u8; NONCE_BYTES];
        OsRng.fill_bytes(&mut nonce);
        self.wrap_with_nonce(recipient_public_key, secret, epoch, recipient, nonce)
    }

    #[doc(hidden)]
    pub fn wrap_with_nonce(&self, recipient_public_key: &str, secret: &[u8], epoch: u32, recipient: Uuid, nonce: [u8; NONCE_BYTES]) -> Option<Vec<u8>> {
        let key = self.shared_key(recipient_public_key)?;
        let mut body = secret.to_vec();
        let tag = aes(&key).encrypt_in_place_detached(&Nonce::from(nonce), &associated(recipient, epoch), &mut body).ok()?;
        let mut out = Vec::with_capacity(NONCE_BYTES + body.len() + AEAD_TAG_BYTES);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&body);
        out.extend_from_slice(&tag);
        Some(out)
    }

    /// Abre o segredo que o dono cifrou para este PC. `None` se não era para este PC ou foi mexido.
    pub fn unwrap(&self, sender_public_key: &str, wrapped: &[u8], epoch: u32, me: Uuid) -> Option<Zeroizing<Vec<u8>>> {
        if wrapped.len() != NONCE_BYTES + SECRET_BYTES + AEAD_TAG_BYTES {
            return None;
        }
        let key = self.shared_key(sender_public_key)?;
        let nonce: [u8; NONCE_BYTES] = wrapped[..NONCE_BYTES].try_into().unwrap();
        let tag: [u8; AEAD_TAG_BYTES] = wrapped[NONCE_BYTES + SECRET_BYTES..].try_into().unwrap();
        let mut secret = Zeroizing::new(wrapped[NONCE_BYTES..NONCE_BYTES + SECRET_BYTES].to_vec());
        aes(&key).decrypt_in_place_detached(&Nonce::from(nonce), &associated(me, epoch), &mut secret, &Tag::from(tag)).ok()?;
        Some(secret)
    }

    fn shared_key(&self, other_public_key: &str) -> Option<Zeroizing<[u8; 32]>> {
        let bytes = b64::decode(other_public_key)?;
        if bytes.len() != PUBLIC_KEY_BYTES || bytes[0] != 0x04 {
            return None;
        }
        let other = PublicKey::from_sec1_bytes(&bytes).ok()?;
        let shared = diffie_hellman(self.key.to_nonzero_scalar(), other.as_affine());
        Some(Zeroizing::new(hkdf(shared.raw_secret_bytes(), None, EXCHANGE_INFO, 32)[..].try_into().unwrap()))
    }
}

fn associated(recipient: Uuid, epoch: u32) -> [u8; 20] {
    let mut data = [0u8; 20];
    data[..16].copy_from_slice(recipient.as_bytes());
    data[16..].copy_from_slice(&epoch.to_be_bytes());
    data
}

/// Aceita o que `sender` mandou: não está bloqueado por você e, numa sala só com convidados aprovados, está na lista
/// que o dono publicou (o dono sempre está).
pub fn allows(sender: Uuid, owner: Uuid, approved_only: bool, roster: Option<&[Uuid]>, blocked: &[Uuid]) -> bool {
    if blocked.contains(&sender) {
        return false;
    }
    if !approved_only || sender == owner {
        return true;
    }
    roster.is_some_and(|r| r.contains(&sender))
}
