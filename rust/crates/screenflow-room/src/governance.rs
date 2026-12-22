//! Governança dos servidores (1.6.0): permissões, cargos, a certidão do dono (corrente assinada de donos), os registros
//! assinados (cargo, membro, punição, perfil, emoji, decisão) e o conteúdo de cada registro. Porta da parte de formato de
//! `SpaceGovernance.cs` e de `SpaceGovernancePackets.cs`; o estado e as regras de quem pode o quê vêm depois.

use sha2::{Digest, Sha256};
use screenflow_security::signer::{self, SpaceSigner, PUBLIC_KEY_BYTES, SIGNATURE_BYTES};
use uuid::Uuid;

use crate::admin::AdminAction;
use crate::blob::{self, RoomBlobRef};
use crate::packet::{self, RoomPacketType, HEADER_SIZE, MAXIMUM_SIZE};
use crate::text;

// ───────────────────────── Permissões ─────────────────────────

/// As permissões de um cargo (bits, como o enum `SpacePermission` do C#).
pub mod permission {
    pub const NONE: u64 = 0;
    pub const VIEW_STREAMS: u64 = 1 << 0;
    pub const STREAM: u64 = 1 << 1;
    pub const SEND_MESSAGES: u64 = 1 << 2;
    pub const VOICE: u64 = 1 << 3;
    pub const MANAGE_MESSAGES: u64 = 1 << 4;
    pub const KICK: u64 = 1 << 5;
    pub const BAN: u64 = 1 << 6;
    pub const START_KICK_POLL: u64 = 1 << 7;
    pub const VOTE_KICK: u64 = 1 << 8;
    pub const MANAGE_CHANNELS: u64 = 1 << 9;
    pub const MANAGE_ROLES: u64 = 1 << 10;
    pub const MANAGE_SERVER: u64 = 1 << 11;
    pub const CREATE_INVITES: u64 = 1 << 12;
    pub const REQUEST_REMOTE_CONTROL: u64 = 1 << 13;
    pub const MUTE_MEMBERS: u64 = 1 << 14;
    pub const MANAGE_EMOJIS: u64 = 1 << 15;
    pub const ADMINISTRATOR: u64 = 1 << 30;

    pub const ALL: u64 = VIEW_STREAMS
        | STREAM
        | SEND_MESSAGES
        | VOICE
        | MANAGE_MESSAGES
        | KICK
        | BAN
        | START_KICK_POLL
        | VOTE_KICK
        | MANAGE_CHANNELS
        | MANAGE_ROLES
        | MANAGE_SERVER
        | CREATE_INVITES
        | REQUEST_REMOTE_CONTROL
        | MUTE_MEMBERS
        | MANAGE_EMOJIS
        | ADMINISTRATOR;

    pub const EVERYONE_DEFAULT: u64 =
        VIEW_STREAMS | STREAM | SEND_MESSAGES | VOICE | START_KICK_POLL | VOTE_KICK | MANAGE_CHANNELS | CREATE_INVITES | REQUEST_REMOTE_CONTROL;

    pub const GOVERNING: u64 = MANAGE_ROLES | KICK | BAN | MANAGE_SERVER | MANAGE_EMOJIS | ADMINISTRATOR;

    /// Só os bits conhecidos; administrador vale por todas.
    pub fn expand(permissions: u64) -> u64 {
        let permissions = permissions & ALL;
        if permissions & ADMINISTRATOR != 0 { ALL } else { permissions }
    }

    /// As permissões como aparecem na tela do cargo: nome e explicação, na ordem da tela.
    pub const CATALOG: [(u64, &str, &str); 17] = [
        (ADMINISTRATOR, "Administrador", "Pode tudo, menos transferir o servidor (isso é só do dono)."),
        (MANAGE_SERVER, "Gerenciar o servidor", "Muda o nome, a foto e a cor do servidor."),
        (MANAGE_ROLES, "Gerenciar cargos", "Cria e muda cargos abaixo do seu, e dá ou tira esses cargos de quem está abaixo."),
        (MANAGE_EMOJIS, "Gerenciar emojis", "Manda e apaga os emojis do servidor (imagens que todo mundo usa no chat e nas reações)."),
        (MANAGE_CHANNELS, "Gerenciar canais", "Cria, renomeia e apaga canais de texto e de voz."),
        (KICK, "Expulsar", "Tira alguém do servidor por até 24 horas."),
        (BAN, "Banir", "Tira alguém do servidor por mais tempo ou para sempre, e desfaz banimentos."),
        (MANAGE_MESSAGES, "Excluir mensagens dos outros", "Apaga mensagens de quem está abaixo (as suas, todo mundo apaga)."),
        (MUTE_MEMBERS, "Silenciar na voz", "Deixa alguém sem microfone na voz do servidor."),
        (START_KICK_POLL, "Abrir enquetes", "Pergunta ao servidor se algo deve mudar: silenciar, proibir o chat, expulsar ou passar o servidor."),
        (VOTE_KICK, "Votar em enquetes", "Conta como voto nas enquetes (o dono vale 2 pontos, os outros 1)."),
        (STREAM, "Transmitir", "Transmite tela, câmera ou festa de música para o servidor."),
        (VIEW_STREAMS, "Assistir", "Assiste às transmissões do servidor."),
        (REQUEST_REMOTE_CONTROL, "Pedir controle remoto", "Pede para mexer no PC de quem transmite (quem transmite decide)."),
        (SEND_MESSAGES, "Mandar mensagens", "Escreve nos canais de texto."),
        (VOICE, "Entrar na voz", "Entra nos canais de voz."),
        (CREATE_INVITES, "Convidar", "Copia e manda o convite do servidor."),
    ];
}

// ───────────────────────── Cargos ─────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceRole {
    pub id: String,
    pub name: String,
    pub color: i32,
    pub permissions: u64,
    pub position: i32,
}

pub const EVERYONE_ROLE_ID: &str = "todos";
pub const EVERYONE_ROLE_NAME: &str = "@todos";
pub const ROLE_ID_LENGTH: usize = 12;
pub const MAX_ROLE_NAME_LENGTH: usize = 32;
pub const MAX_ROLE_POSITION: i32 = 9999;

impl SpaceRole {
    pub fn is_everyone(&self) -> bool {
        self.id == EVERYONE_ROLE_ID
    }

    pub fn effective(&self) -> u64 {
        permission::expand(self.permissions)
    }

    pub fn everyone(permissions: u64) -> Self {
        Self { id: EVERYONE_ROLE_ID.into(), name: EVERYONE_ROLE_NAME.into(), color: 0, permissions: permissions & permission::ALL, position: 0 }
    }
}

fn is_lower_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// "todos" ou 12 letras hexadecimais minúsculas.
pub fn is_valid_role_id(id: Option<&str>) -> bool {
    id.is_some_and(|id| id == EVERYONE_ROLE_ID || is_lower_hex(id, ROLE_ID_LENGTH))
}

pub fn new_role_id() -> String {
    let mut bytes = [0u8; ROLE_ID_LENGTH / 2];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut bytes);
    text::hex(&bytes)
}

/// O nome do cargo: limpo como um nome da sala e com até 32 letras (sem partir um emoji).
pub fn clean_role_name(name: Option<&str>) -> String {
    let clean = text::clean_name(name);
    if text::utf16_len(&clean) > MAX_ROLE_NAME_LENGTH { text::trim_end(text::truncate(&clean, MAX_ROLE_NAME_LENGTH)).to_string() } else { clean }
}

/// Nome do servidor: limpo, até 40 letras, "Servidor" se ficou vazio (o `RoomSpace.CleanName` do C#).
pub const MAX_SERVER_NAME_LENGTH: usize = 40;

pub fn clean_server_name(name: Option<&str>) -> String {
    let mut clean = text::clean_name(name);
    if text::utf16_len(&clean) > MAX_SERVER_NAME_LENGTH {
        clean = text::trim_end(&text::cut_utf16(&clean, MAX_SERVER_NAME_LENGTH)).to_string();
    }
    if clean.is_empty() { "Servidor".into() } else { clean }
}

// ───────────────────────── Registros ─────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum GovernanceKind {
    Role = 1,
    Member = 2,
    Sanction = 3,
    Profile = 4,
    Emoji = 5,
    Decree = 6,
}

impl GovernanceKind {
    pub fn from_byte(value: u8) -> Option<Self> {
        use GovernanceKind::*;
        [Role, Member, Sanction, Profile, Emoji, Decree].get((value as usize).checked_sub(1)?).copied()
    }
}

/// Uma decisão de enquete de administrador em vigor (silenciar o chat, fixar mensagem...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceDecree {
    pub action: AdminAction,
    pub until: i64,
    pub proof: Vec<u8>,
    pub text: String,
}

impl SpaceDecree {
    pub fn active_at(&self, now_ms: i64) -> bool {
        self.until > now_ms
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceEmoji {
    pub slot: i32,
    pub name: String,
    pub icon: RoomBlobRef,
}

impl SpaceEmoji {
    pub fn code(&self) -> String {
        format!(":{}:", self.name)
    }

    pub fn reaction_index(&self) -> i32 {
        EMOJI_REACTION_BASE + self.slot - 1
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmojiDefinition {
    pub name: String,
    pub icon: Option<RoomBlobRef>,
    pub deleted: bool,
}

pub const MAX_EMOJIS_PER_SERVER: i32 = 50;
pub const MIN_EMOJI_NAME_LENGTH: usize = 2;
pub const MAX_EMOJI_NAME_LENGTH: usize = 24;
pub const MAX_EMOJI_BYTES: i32 = blob::MAX_AVATAR_BYTES;
pub const EMOJI_REACTION_BASE: i32 = 64;
const EMOJI_KEY_PREFIX: &str = "emoji";

pub fn emoji_key(slot: i32) -> String {
    format!("{EMOJI_KEY_PREFIX}{slot}")
}

/// "emoji1" a "emoji50" (sem zero à esquerda).
pub fn emoji_slot(key: Option<&str>) -> Option<i32> {
    let digits = key?.strip_prefix(EMOJI_KEY_PREFIX)?;
    if digits.is_empty() || digits.len() > 2 || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let slot: i32 = digits.parse().ok()?;
    (1..=MAX_EMOJIS_PER_SERVER).contains(&slot).then_some(slot)
}

pub fn emoji_slot_of_reaction(reaction: i32) -> Option<i32> {
    let slot = reaction - EMOJI_REACTION_BASE + 1;
    (reaction >= EMOJI_REACTION_BASE && slot <= MAX_EMOJIS_PER_SERVER).then_some(slot)
}

fn is_emoji_name_byte(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'
}

/// O nome do emoji como vale: minúsculas, números e "_", até 24.
pub fn clean_emoji_name(name: Option<&str>) -> String {
    if text::is_null_or_white_space(name) {
        return String::new();
    }
    let lower = text::lower_invariant(text::trim(name.unwrap_or_default()));
    let clean: String = lower.chars().filter(|c| c.is_ascii() && is_emoji_name_byte(*c as u8)).collect();
    clean.chars().take(MAX_EMOJI_NAME_LENGTH).collect()
}

/// Separa um texto nos pedaços comuns e nos ":nome:" de emojis do servidor (até 30 emojis), como a regex do C#.
pub fn split_emojis(text: Option<&str>, emojis: impl Fn(&str) -> Option<SpaceEmoji>) -> Vec<(String, Option<SpaceEmoji>)> {
    let Some(text) = text.filter(|t| !t.is_empty()) else { return Vec::new() };
    let bytes = text.as_bytes();
    let mut parts = Vec::new();
    let (mut last, mut used, mut i) = (0, 0, 0);
    while i < bytes.len() {
        if bytes[i] == b':' {
            let mut j = i + 1;
            while j < bytes.len() && is_emoji_name_byte(bytes[j]) {
                j += 1;
            }
            let length = j - i - 1;
            if (MIN_EMOJI_NAME_LENGTH..=MAX_EMOJI_NAME_LENGTH).contains(&length) && bytes.get(j) == Some(&b':') {
                if used < 30
                    && let Some(emoji) = emojis(&text[i + 1..j])
                {
                    if i > last {
                        parts.push((text[last..i].to_string(), None));
                    }
                    parts.push((text[i..=j].to_string(), Some(emoji)));
                    last = j + 1;
                    used += 1;
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    if last < text.len() {
        parts.push((text[last..].to_string(), None));
    }
    parts
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleDefinition {
    pub name: String,
    pub color: i32,
    pub permissions: u64,
    pub position: i32,
    pub deleted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberGrant {
    pub key: Vec<u8>,
    pub roles: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceSanction {
    pub until: i64,
    pub reason: String,
    pub proof: Vec<u8>,
}

impl SpaceSanction {
    pub const PERMANENT: i64 = i64::MAX;
    pub const MAX_REASON_LENGTH: usize = 120;
    pub const MAX_PROOF_BYTES: usize = 900;

    pub fn lifted(&self) -> bool {
        self.until == 0
    }

    pub fn is_permanent(&self) -> bool {
        self.until == Self::PERMANENT
    }

    pub fn active_at(&self, now_ms: i64) -> bool {
        !self.lifted() && (self.is_permanent() || self.until > now_ms)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceProfile {
    pub name: String,
    pub icon: Option<RoomBlobRef>,
    pub color: i32,
}

pub const MAX_ICON_BYTES: i32 = blob::MAX_AVATAR_BYTES;

/// Quem é o dono que um convite espera: o id e o começo do resumo da chave dele ("id:hexa").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceOwnerHint {
    pub owner: Uuid,
    pub key_hash: Vec<u8>,
}

impl SpaceOwnerHint {
    pub fn matches(&self, charter: &SpaceCharter) -> bool {
        charter.owner == self.owner && self.key_hash.len() == 8 && signer::short_hash(&charter.owner_key)[..] == self.key_hash[..]
    }

    pub fn parse(text: Option<&str>) -> Option<Self> {
        let parts: Vec<&str> = text?.split(':').collect();
        if parts.len() != 2 {
            return None;
        }
        let owner = text::parse_guid_n(parts[0]).filter(|o| !o.is_nil())?;
        if parts[1].chars().count() != 16 || !parts[1].bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let key_hash = (0..16).step_by(2).map(|i| u8::from_str_radix(&parts[1][i..i + 2], 16).unwrap()).collect();
        Some(Self { owner, key_hash })
    }
}

impl std::fmt::Display for SpaceOwnerHint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.owner.simple(), text::hex(&self.key_hash))
    }
}

// ───────────────────────── Certidão do dono ─────────────────────────

/// Um elo da corrente de donos: o dono (id e chave), quando, o número do elo e a assinatura do dono anterior (ou do
/// próprio, no primeiro). Com `proof`, a troca foi decidida por enquete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceCharter {
    pub owner: Uuid,
    pub owner_key: Vec<u8>,
    pub created: i64,
    pub epoch: i32,
    pub signature: Vec<u8>,
    pub proof: Vec<u8>,
}

pub const MAX_CHARTER_CHAIN: usize = 8;

impl SpaceCharter {
    pub const WIRE_BYTES: usize = 16 + PUBLIC_KEY_BYTES + 8 + 4 + SIGNATURE_BYTES;

    pub fn wire_length(&self) -> usize {
        Self::WIRE_BYTES + if self.proof.is_empty() { 0 } else { 2 + self.proof.len() }
    }

    pub fn owner_fingerprint(&self) -> String {
        signer::fingerprint(&self.owner_key)
    }

    /// O que se assina: "SFCHARTER1", a etiqueta do servidor, o dono, a chave, quando e o elo (e o resumo da prova).
    pub fn signed_data(tag: &[u8], owner: Uuid, owner_key: &[u8], created: i64, epoch: i32, proof: &[u8]) -> Vec<u8> {
        let mut data = Vec::with_capacity(10 + tag.len() + 16 + owner_key.len() + 12 + 32);
        data.extend_from_slice(b"SFCHARTER1");
        data.extend_from_slice(tag);
        data.extend_from_slice(owner.as_bytes());
        data.extend_from_slice(owner_key);
        data.extend_from_slice(&created.to_be_bytes());
        data.extend_from_slice(&epoch.to_be_bytes());
        if !proof.is_empty() {
            data.extend_from_slice(&Sha256::digest(proof));
        }
        data
    }

    pub fn create(tag: &[u8], signer: &SpaceSigner, owner: Uuid, now_ms: i64) -> Self {
        let key = signer.public_key().to_vec();
        let signature = signer.sign(&Self::signed_data(tag, owner, &key, now_ms, 0, &[])).to_vec();
        Self { owner, owner_key: key, created: now_ms, epoch: 0, signature, proof: Vec::new() }
    }

    pub fn transfer(tag: &[u8], previous: &Self, current_owner: &SpaceSigner, new_owner: Uuid, new_owner_key: Vec<u8>, now_ms: i64) -> Self {
        let created = now_ms.max(previous.created + 1);
        let epoch = previous.epoch + 1;
        let signature = current_owner.sign(&Self::signed_data(tag, new_owner, &new_owner_key, created, epoch, &[])).to_vec();
        Self { owner: new_owner, owner_key: new_owner_key, created, epoch, signature, proof: Vec::new() }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn transfer_by_proof(
        tag: &[u8],
        previous: &Self,
        initiator: &SpaceSigner,
        new_owner: Uuid,
        new_owner_key: Vec<u8>,
        proof: Vec<u8>,
        now_ms: i64,
        not_before: i64,
    ) -> Self {
        let created = now_ms.max(not_before).max(previous.created + 1);
        let epoch = previous.epoch + 1;
        let signature = initiator.sign(&Self::signed_data(tag, new_owner, &new_owner_key, created, epoch, &proof)).to_vec();
        Self { owner: new_owner, owner_key: new_owner_key, created, epoch, signature, proof }
    }

    /// A corrente de donos sem enquetes: cada elo assinado pelo dono anterior, em ordem e no tempo.
    pub fn is_valid_chain(tag: &[u8], chain: &[Self]) -> bool {
        if chain.is_empty() || chain.len() > MAX_CHARTER_CHAIN {
            return false;
        }
        for (i, charter) in chain.iter().enumerate() {
            if !charter.proof.is_empty()
                || charter.epoch != i as i32
                || charter.owner.is_nil()
                || !signer::is_valid_public_key(&charter.owner_key)
                || charter.created <= 0
            {
                return false;
            }
            let key = if i == 0 { &charter.owner_key } else { &chain[i - 1].owner_key };
            if i > 0 && charter.created <= chain[i - 1].created {
                return false;
            }
            let data = Self::signed_data(tag, charter.owner, &charter.owner_key, charter.created, charter.epoch, &[]);
            if !signer::verify(key, &data, &charter.signature) {
                return false;
            }
        }
        true
    }

    /// Os bytes fixos (sem a prova).
    pub fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self.owner.as_bytes());
        out.extend_from_slice(&self.owner_key);
        out.extend_from_slice(&self.created.to_be_bytes());
        out.extend_from_slice(&self.epoch.to_be_bytes());
        out.extend_from_slice(&self.signature);
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.wire_length());
        self.write(&mut out);
        if !self.proof.is_empty() {
            out.extend_from_slice(&(self.proof.len() as u16).to_be_bytes());
            out.extend_from_slice(&self.proof);
        }
        out
    }

    pub fn read(data: &[u8]) -> Option<Self> {
        if data.len() < Self::WIRE_BYTES {
            return None;
        }
        let mut proof = Vec::new();
        if data.len() > Self::WIRE_BYTES {
            if data.len() < Self::WIRE_BYTES + 3 {
                return None;
            }
            let length = u16::from_be_bytes([data[Self::WIRE_BYTES], data[Self::WIRE_BYTES + 1]]) as usize;
            if length == 0 || length > GovernanceEntry::MAX_PAYLOAD_BYTES || data.len() != Self::WIRE_BYTES + 2 + length {
                return None;
            }
            proof = data[Self::WIRE_BYTES + 2..].to_vec();
        }
        let owner = Uuid::from_bytes(data[..16].try_into().unwrap());
        let owner_key = data[16..16 + PUBLIC_KEY_BYTES].to_vec();
        let at = 16 + PUBLIC_KEY_BYTES;
        let created = i64::from_be_bytes(data[at..at + 8].try_into().unwrap());
        let epoch = i32::from_be_bytes(data[at + 8..at + 12].try_into().unwrap());
        let signature = data[at + 12..Self::WIRE_BYTES].to_vec();
        (!owner.is_nil() && signer::is_valid_public_key(&owner_key) && epoch >= 0).then_some(Self { owner, owner_key, created, epoch, signature, proof })
    }
}

// ───────────────────────── Registro assinado ─────────────────────────

/// Um registro da governança: tipo, chave (qual cargo, membro, emoji...), versão, quem escreveu, o conteúdo e a
/// assinatura de quem escreveu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceEntry {
    pub kind: GovernanceKind,
    pub key: String,
    pub version: i64,
    pub author: Uuid,
    pub payload: Vec<u8>,
    pub signature: Vec<u8>,
}

pub const PROFILE_KEY: &str = "perfil";

impl GovernanceEntry {
    pub const MAX_KEY_BYTES: usize = 40;
    pub const MAX_PAYLOAD_BYTES: usize = 1000;

    /// O resumo do registro inteiro (em hexa), que o identifica.
    pub fn id(&self) -> String {
        text::hex(&Sha256::digest(self.to_bytes()))
    }

    /// De quem é o registro de membro, de punição ou de decisão.
    pub fn target(&self) -> Option<Uuid> {
        match self.kind {
            GovernanceKind::Member | GovernanceKind::Sanction => text::parse_guid_n(&self.key).filter(|id| !id.is_nil()),
            GovernanceKind::Decree => parse_decree_key(&self.key).map(|(who, _)| who),
            _ => None,
        }
    }

    pub fn has_valid_key(&self) -> bool {
        match self.kind {
            GovernanceKind::Role => is_valid_role_id(Some(&self.key)),
            GovernanceKind::Member | GovernanceKind::Sanction | GovernanceKind::Decree => self.target().is_some(),
            GovernanceKind::Profile => self.key == PROFILE_KEY,
            GovernanceKind::Emoji => emoji_slot(Some(&self.key)).is_some(),
        }
    }

    pub fn signed_data(tag: &[u8], kind: GovernanceKind, key: &str, version: i64, author: Uuid, payload: &[u8]) -> Vec<u8> {
        let key = text::ascii_bytes(key);
        let mut data = Vec::with_capacity(6 + tag.len() + 2 + key.len() + 8 + 16 + 2 + payload.len());
        data.extend_from_slice(b"SFGOV1");
        data.extend_from_slice(tag);
        data.push(kind as u8);
        data.push(key.len() as u8);
        data.extend_from_slice(&key);
        data.extend_from_slice(&version.to_be_bytes());
        data.extend_from_slice(author.as_bytes());
        data.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        data.extend_from_slice(payload);
        data
    }

    pub fn create(tag: &[u8], signer: &SpaceSigner, kind: GovernanceKind, key: &str, version: i64, author: Uuid, payload: Vec<u8>) -> Self {
        let signature = signer.sign(&Self::signed_data(tag, kind, key, version, author, &payload)).to_vec();
        Self { kind, key: key.to_string(), version, author, payload, signature }
    }

    pub fn verify_with(&self, tag: &[u8], public_key: &[u8]) -> bool {
        signer::verify(public_key, &Self::signed_data(tag, self.kind, &self.key, self.version, self.author, &self.payload), &self.signature)
    }

    pub fn wire_length(&self) -> usize {
        2 + text::ascii_bytes(&self.key).len() + 8 + 16 + 2 + self.payload.len() + SIGNATURE_BYTES
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        let key = text::ascii_bytes(&self.key);
        out.push(self.kind as u8);
        out.push(key.len() as u8);
        out.extend_from_slice(&key);
        out.extend_from_slice(&self.version.to_be_bytes());
        out.extend_from_slice(self.author.as_bytes());
        out.extend_from_slice(&(self.payload.len() as u16).to_be_bytes());
        out.extend_from_slice(&self.payload);
        out.extend_from_slice(&self.signature);
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.wire_length());
        self.write(&mut out);
        out
    }

    /// Lê um registro a partir de `offset` e anda com ele; `None` se o registro está cortado ou não vale. Como na versão
    /// em C#, um registro bem formado mas inválido (tipo, autor, versão ou chave) ainda anda o `offset`.
    pub fn read(data: &[u8], offset: &mut usize) -> Option<Self> {
        if *offset + 2 > data.len() {
            return None;
        }
        let kind = data[*offset];
        let key_length = data[*offset + 1] as usize;
        if key_length == 0 || key_length > Self::MAX_KEY_BYTES || *offset + 2 + key_length + 26 > data.len() {
            return None;
        }
        let start = *offset + 2;
        let key_bytes = &data[start..start + key_length];
        if key_bytes.iter().any(|b| !(0x21..=0x7E).contains(b)) {
            return None;
        }
        let key = String::from_utf8(key_bytes.to_vec()).unwrap();
        let mut at = start + key_length;
        let version = i64::from_be_bytes(data[at..at + 8].try_into().unwrap());
        at += 8;
        let author = Uuid::from_bytes(data[at..at + 16].try_into().unwrap());
        at += 16;
        let payload_length = u16::from_be_bytes([data[at], data[at + 1]]) as usize;
        at += 2;
        if payload_length > Self::MAX_PAYLOAD_BYTES || at + payload_length + SIGNATURE_BYTES > data.len() {
            return None;
        }
        let payload = data[at..at + payload_length].to_vec();
        at += payload_length;
        let signature = data[at..at + SIGNATURE_BYTES].to_vec();
        at += SIGNATURE_BYTES;
        *offset = at;
        let kind = GovernanceKind::from_byte(kind)?;
        let entry = Self { kind, key, version, author, payload, signature };
        (!author.is_nil() && version > 0 && entry.has_valid_key()).then_some(entry)
    }

    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        let mut offset = 0;
        Self::read(data, &mut offset).filter(|_| offset == data.len())
    }
}

/// A chave de uma decisão: "id do alvo:número da ação".
pub fn decree_key(target: Uuid, action: AdminAction) -> String {
    format!("{}:{}", target.simple(), action as u8)
}

pub fn parse_decree_key(key: &str) -> Option<(Uuid, AdminAction)> {
    let bytes = key.as_bytes();
    if text::utf16_len(key) < 34 || bytes.get(32) != Some(&b':') || !key.is_char_boundary(32) {
        return None;
    }
    let target = text::parse_guid_n(&key[..32]).filter(|t| !t.is_nil())?;
    let digits = &key[33..];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number = digits.trim_start_matches('0');
    let number: u8 = if number.is_empty() { 0 } else { number.parse().ok()? };
    Some((target, AdminAction::from_byte(number)?))
}

// ───────────────────────── Conteúdo dos registros ─────────────────────────

const DELETED_FLAG: u8 = 1;
pub const MAX_DECREE_TEXT_BYTES: usize = 100;
pub const MAX_ROLES_PER_MEMBER: usize = 16;

fn strict_utf8(bytes: &[u8]) -> Option<String> {
    String::from_utf8(bytes.to_vec()).ok()
}

fn i32_at(data: &[u8], at: usize) -> i32 {
    i32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}

pub fn role_payload(role: &RoleDefinition) -> Vec<u8> {
    let name = clean_role_name(Some(&role.name));
    let name = text::trim_to_bytes(&name, MAX_ROLE_NAME_LENGTH * 4).as_bytes();
    let mut data = Vec::with_capacity(1 + name.len() + 17);
    data.push(name.len() as u8);
    data.extend_from_slice(name);
    data.extend_from_slice(&(role.color & 0xFFFFFF).to_be_bytes());
    data.extend_from_slice(&(role.permissions & permission::ALL).to_be_bytes());
    data.extend_from_slice(&role.position.to_be_bytes());
    data.push(if role.deleted { DELETED_FLAG } else { 0 });
    data
}

pub fn read_role(data: &[u8]) -> Option<RoleDefinition> {
    let name_length = *data.first()? as usize;
    if data.len() != 1 + name_length + 17 {
        return None;
    }
    let name = strict_utf8(&data[1..1 + name_length])?;
    let at = 1 + name_length;
    let color = i32_at(data, at) & 0xFFFFFF;
    let permissions = u64::from_be_bytes(data[at + 4..at + 12].try_into().unwrap()) & permission::ALL;
    let position = i32_at(data, at + 12);
    let deleted = data[at + 16] & DELETED_FLAG != 0;
    let clean = clean_role_name(Some(&name));
    if !(0..=MAX_ROLE_POSITION).contains(&position) || (!deleted && clean.is_empty()) {
        return None;
    }
    Some(RoleDefinition { name: clean, color, permissions, position, deleted })
}

pub fn member_payload(grant: &MemberGrant) -> Vec<u8> {
    let mut roles: Vec<&str> =
        grant.roles.iter().map(String::as_str).filter(|r| is_valid_role_id(Some(r)) && *r != EVERYONE_ROLE_ID).collect();
    roles.sort_unstable();
    roles.dedup();
    roles.truncate(MAX_ROLES_PER_MEMBER);
    let key: &[u8] = if signer::is_valid_public_key(&grant.key) { &grant.key } else { &[] };
    let mut data = Vec::with_capacity(2 + key.len() + roles.len() * (1 + ROLE_ID_LENGTH));
    data.push(key.len() as u8);
    data.extend_from_slice(key);
    data.push(roles.len() as u8);
    for role in roles {
        data.push(role.len() as u8);
        data.extend_from_slice(role.as_bytes());
    }
    data
}

pub fn read_member(data: &[u8]) -> Option<MemberGrant> {
    if data.len() < 2 {
        return None;
    }
    let key_length = data[0] as usize;
    if (key_length != 0 && key_length != PUBLIC_KEY_BYTES) || data.len() < 2 + key_length {
        return None;
    }
    let key = data[1..1 + key_length].to_vec();
    if key_length > 0 && !signer::is_valid_public_key(&key) {
        return None;
    }
    let mut offset = 1 + key_length;
    let count = data[offset] as usize;
    offset += 1;
    if count > MAX_ROLES_PER_MEMBER {
        return None;
    }
    let mut roles: Vec<String> = Vec::with_capacity(count);
    for _ in 0..count {
        let length = *data.get(offset)? as usize;
        offset += 1;
        if offset + length > data.len() {
            return None;
        }
        // Bytes fora do ASCII viram "?" no C#, e o id deixa de valer de qualquer jeito.
        let id = std::str::from_utf8(&data[offset..offset + length]).ok().filter(|id| id.is_ascii())?;
        offset += length;
        if !is_valid_role_id(Some(id)) || id == EVERYONE_ROLE_ID {
            return None;
        }
        if !roles.iter().any(|r| r == id) {
            roles.push(id.to_string());
        }
    }
    (offset == data.len()).then_some(MemberGrant { key, roles })
}

/// O motivo da punição: texto limpo numa linha só, até 120 letras.
pub fn clean_reason(reason: Option<&str>) -> String {
    let clean = text::replace_line_endings(&text::clean_text(reason, packet::MAX_TEXT_LENGTH), " ");
    if text::utf16_len(&clean) <= SpaceSanction::MAX_REASON_LENGTH {
        clean
    } else {
        text::trim_end(&text::cut_utf16(&clean, SpaceSanction::MAX_REASON_LENGTH)).to_string()
    }
}

pub fn sanction_payload(sanction: &SpaceSanction) -> Vec<u8> {
    let reason = clean_reason(Some(&sanction.reason));
    let reason = text::trim_to_bytes(&reason, 255).as_bytes();
    let proof: &[u8] = if sanction.proof.len() <= SpaceSanction::MAX_PROOF_BYTES { &sanction.proof } else { &[] };
    let mut data = Vec::with_capacity(11 + reason.len() + proof.len());
    data.extend_from_slice(&sanction.until.to_be_bytes());
    data.push(reason.len() as u8);
    data.extend_from_slice(reason);
    data.extend_from_slice(&(proof.len() as u16).to_be_bytes());
    data.extend_from_slice(proof);
    data
}

pub fn read_sanction(data: &[u8]) -> Option<SpaceSanction> {
    if data.len() < 11 {
        return None;
    }
    let until = i64::from_be_bytes(data[..8].try_into().unwrap());
    let reason_length = data[8] as usize;
    if data.len() < 11 + reason_length {
        return None;
    }
    let reason = strict_utf8(&data[9..9 + reason_length])?;
    let proof_length = u16::from_be_bytes([data[9 + reason_length], data[10 + reason_length]]) as usize;
    if proof_length > SpaceSanction::MAX_PROOF_BYTES || data.len() != 11 + reason_length + proof_length || until < 0 {
        return None;
    }
    Some(SpaceSanction { until, reason: clean_reason(Some(&reason)), proof: data[11 + reason_length..].to_vec() })
}

pub fn decree_payload(decree: &SpaceDecree) -> Vec<u8> {
    let text = text::trim_to_bytes(&decree.text, MAX_DECREE_TEXT_BYTES).as_bytes();
    let mut data = Vec::with_capacity(12 + decree.proof.len() + text.len());
    data.push(decree.action as u8);
    data.extend_from_slice(&decree.until.to_be_bytes());
    data.extend_from_slice(&(decree.proof.len() as u16).to_be_bytes());
    data.extend_from_slice(&decree.proof);
    data.push(text.len() as u8);
    data.extend_from_slice(text);
    data
}

pub fn read_decree(data: &[u8]) -> Option<SpaceDecree> {
    if data.len() < 12 {
        return None;
    }
    let action = AdminAction::from_byte(data[0])?;
    let proof_length = u16::from_be_bytes([data[9], data[10]]) as usize;
    if data.len() < 12 + proof_length {
        return None;
    }
    let text_length = data[11 + proof_length] as usize;
    if data.len() != 12 + proof_length + text_length || text_length > MAX_DECREE_TEXT_BYTES {
        return None;
    }
    Some(SpaceDecree {
        action,
        until: i64::from_be_bytes(data[1..9].try_into().unwrap()),
        proof: data[11..11 + proof_length].to_vec(),
        text: text::decode_lossy(&data[12 + proof_length..]),
    })
}

fn valid_icon(icon: Option<&RoomBlobRef>, max: i32) -> Option<([u8; blob::ID_BYTES], i32)> {
    let icon = icon?;
    let hash = blob::parse_id(Some(&icon.id))?;
    (icon.size > 0 && icon.size <= max).then_some((hash, icon.size))
}

pub fn profile_payload(profile: &SpaceProfile) -> Vec<u8> {
    let name = clean_server_name(Some(&profile.name));
    let name = text::trim_to_bytes(&name, MAX_SERVER_NAME_LENGTH * 4).as_bytes();
    let icon = valid_icon(profile.icon.as_ref(), MAX_ICON_BYTES);
    let mut data = Vec::with_capacity(1 + name.len() + 1 + blob::ID_BYTES + 8);
    data.push(name.len() as u8);
    data.extend_from_slice(name);
    match icon {
        Some((hash, size)) => {
            data.push((blob::ID_BYTES + 4) as u8);
            data.extend_from_slice(&hash);
            data.extend_from_slice(&size.to_be_bytes());
        }
        None => data.push(0),
    }
    data.extend_from_slice(&(profile.color & 0xFFFFFF).to_be_bytes());
    data
}

pub fn read_profile(data: &[u8]) -> Option<SpaceProfile> {
    if data.len() < 6 {
        return None;
    }
    let name_length = data[0] as usize;
    if data.len() < 1 + name_length + 1 + 4 {
        return None;
    }
    let name = strict_utf8(&data[1..1 + name_length])?;
    let mut offset = 1 + name_length;
    let icon_length = data[offset] as usize;
    offset += 1;
    if (icon_length != 0 && icon_length != blob::ID_BYTES + 4) || data.len() != offset + icon_length + 4 {
        return None;
    }
    let mut icon = None;
    if icon_length > 0 {
        let size = i32_at(data, offset + blob::ID_BYTES);
        if size <= 0 || size > MAX_ICON_BYTES {
            return None;
        }
        icon = Some(RoomBlobRef { id: blob::id_text(&data[offset..offset + blob::ID_BYTES]), size });
        offset += icon_length;
    }
    Some(SpaceProfile { name: clean_server_name(Some(&name)), icon, color: i32_at(data, offset) & 0xFFFFFF })
}

/// O conteúdo do registro do emoji. `None` para um emoji inválido (sem nome ou sem imagem que vale): a versão em C#
/// lança exceção.
pub fn emoji_payload(emoji: &EmojiDefinition) -> Option<Vec<u8>> {
    if emoji.deleted {
        return Some(vec![DELETED_FLAG, 0]);
    }
    let name = clean_emoji_name(Some(&emoji.name));
    let (hash, size) = valid_icon(emoji.icon.as_ref(), MAX_EMOJI_BYTES)?;
    if name.is_empty() {
        return None;
    }
    let mut data = Vec::with_capacity(2 + name.len() + blob::ID_BYTES + 4);
    data.push(name.len() as u8);
    data.extend_from_slice(name.as_bytes());
    data.push(0);
    data.extend_from_slice(&hash);
    data.extend_from_slice(&size.to_be_bytes());
    Some(data)
}

pub fn read_emoji(data: &[u8]) -> Option<EmojiDefinition> {
    if data.len() == 2 {
        return (data[0] == DELETED_FLAG && data[1] == 0).then(|| EmojiDefinition { name: String::new(), icon: None, deleted: true });
    }
    let name_length = *data.first()? as usize;
    if !(MIN_EMOJI_NAME_LENGTH..=MAX_EMOJI_NAME_LENGTH).contains(&name_length) || data.len() != 1 + name_length + 1 + blob::ID_BYTES + 4 {
        return None;
    }
    let name = &data[1..1 + name_length];
    if !name.iter().all(|b| is_emoji_name_byte(*b)) || data[1 + name_length] != 0 {
        return None;
    }
    let offset = 2 + name_length;
    let size = i32_at(data, offset + blob::ID_BYTES);
    if size <= 0 || size > MAX_EMOJI_BYTES {
        return None;
    }
    Some(EmojiDefinition {
        name: String::from_utf8(name.to_vec()).unwrap(),
        icon: Some(RoomBlobRef { id: blob::id_text(&data[offset..offset + blob::ID_BYTES]), size }),
        deleted: false,
    })
}

// ───────────────────────── Pacotes ─────────────────────────

const GOVERNANCE_CHARTERS: u8 = 1;
const GOVERNANCE_ENTRIES: u8 = 2;
const GOVERNANCE_CHARTER_STEP: u8 = 3;

/// Quantas certidões cabem num pacote.
pub const MAX_CHARTERS_PER_PACKET: usize = (MAXIMUM_SIZE - HEADER_SIZE - 2) / SpaceCharter::WIRE_BYTES;

fn plain_prefix(chain: &[SpaceCharter]) -> usize {
    chain.iter().take_while(|c| c.proof.is_empty()).count()
}

/// O começo da corrente de donos (só as certidões sem enquete; as trocas por enquete vão uma por pacote).
pub fn charter_chain(sender: Uuid, chain: &[SpaceCharter]) -> Vec<u8> {
    let count = plain_prefix(chain).min(MAX_CHARTERS_PER_PACKET);
    let mut out = Vec::with_capacity(HEADER_SIZE + 2 + count * SpaceCharter::WIRE_BYTES);
    packet::write_header(&mut out, RoomPacketType::Governance, sender);
    out.push(GOVERNANCE_CHARTERS);
    out.push(count as u8);
    for charter in &chain[..count] {
        charter.write(&mut out);
    }
    out
}

/// As trocas de dono por enquete, uma por pacote.
pub fn charter_steps(sender: Uuid, chain: &[SpaceCharter]) -> Vec<Vec<u8>> {
    chain[plain_prefix(chain)..]
        .iter()
        .map(|charter| {
            let bytes = charter.to_bytes();
            let mut out = Vec::with_capacity(HEADER_SIZE + 2 + bytes.len());
            packet::write_header(&mut out, RoomPacketType::Governance, sender);
            out.push(GOVERNANCE_CHARTER_STEP);
            out.push(1);
            out.extend_from_slice(&bytes);
            out
        })
        .collect()
}

/// Os registros em quantos pacotes precisar (até 255 por pacote).
pub fn entry_batch(sender: Uuid, entries: &[GovernanceEntry]) -> Vec<Vec<u8>> {
    let start = || {
        let mut out = Vec::with_capacity(MAXIMUM_SIZE);
        packet::write_header(&mut out, RoomPacketType::Governance, sender);
        out.push(GOVERNANCE_ENTRIES);
        out.push(0);
        out
    };
    let mut packets = Vec::new();
    let mut out = start();
    let mut count = 0usize;
    for entry in entries {
        let size = entry.wire_length();
        if HEADER_SIZE + 2 + size > MAXIMUM_SIZE {
            continue;
        }
        if out.len() + size > MAXIMUM_SIZE || count == u8::MAX as usize {
            if count > 0 {
                out[HEADER_SIZE + 1] = count as u8;
                packets.push(std::mem::replace(&mut out, start()));
            } else {
                out = start();
            }
            count = 0;
        }
        entry.write(&mut out);
        count += 1;
    }
    if count > 0 {
        out[HEADER_SIZE + 1] = count as u8;
        packets.push(out);
    }
    packets
}

/// O que veio num pacote de governança: certidões (do começo da corrente ou uma troca por enquete) ou registros.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GovernancePacket {
    Charters(Vec<SpaceCharter>),
    Entries(Vec<GovernanceEntry>),
}

pub fn read_governance(body: &[u8]) -> Option<GovernancePacket> {
    if body.len() < 2 {
        return None;
    }
    let count = body[1] as usize;
    match body[0] {
        GOVERNANCE_CHARTERS => {
            if count == 0 || count > MAX_CHARTERS_PER_PACKET || body.len() != 2 + count * SpaceCharter::WIRE_BYTES {
                return None;
            }
            body[2..].chunks(SpaceCharter::WIRE_BYTES).map(SpaceCharter::read).collect::<Option<Vec<_>>>().map(GovernancePacket::Charters)
        }
        GOVERNANCE_CHARTER_STEP => {
            let step = SpaceCharter::read(&body[2..]).filter(|s| count == 1 && s.epoch >= 1)?;
            Some(GovernancePacket::Charters(vec![step]))
        }
        GOVERNANCE_ENTRIES => {
            let mut offset = 2;
            let mut list = Vec::with_capacity(count);
            for _ in 0..count {
                list.push(GovernanceEntry::read(body, &mut offset)?);
            }
            (offset == body.len()).then_some(GovernancePacket::Entries(list))
        }
        _ => None,
    }
}
