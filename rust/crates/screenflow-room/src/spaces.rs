//! Servidores por rede (1.5.0): as chaves por rede do Radmin, o convite de servidor, os canais como uma tabela
//! versionada, o servidor em si e quem já passou por ele. Porta de `RoomSpaces.cs` (e do `ChatInvites` de
//! `ChatLinks.cs`). A lista guardada em disco (`SpaceStore`, cifrada pelo Windows) fica para o app.

use rand_core::{OsRng, RngCore};
use screenflow_security::b64;
use screenflow_security::signer;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::channels::{self, RoomChannel, RoomChannelKind};
use crate::dict::DotnetDict;
use crate::net_time::{NetTime, TICKS_PER_SECOND};
use crate::governance::SpaceOwnerHint;
use crate::rules::SpaceGovernanceData;
use crate::{culture, private_room, text};

pub const DEFAULT_CHANNEL_ID: &str = "geral";
pub const CHANNEL_ID_LENGTH: usize = 12;

/// Um canal do servidor: o id fixo, o tipo, o nome, a versão (quem mexeu por último ganha), quem mexeu e se foi apagado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceChannel {
    pub id: String,
    pub kind: RoomChannelKind,
    pub name: String,
    pub version: i64,
    pub author: Uuid,
    pub deleted: bool,
}

impl SpaceChannel {
    pub fn is_default(&self) -> bool {
        self.id == DEFAULT_CHANNEL_ID
    }

    pub fn channel(&self) -> RoomChannel {
        RoomChannel::new(self.kind, self.id.clone())
    }
}

/// "geral" ou 12 letras hexadecimais minúsculas.
pub fn is_valid_channel_id(id: Option<&str>) -> bool {
    id.is_some_and(|id| id == DEFAULT_CHANNEL_ID || (id.len() == CHANNEL_ID_LENGTH && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))))
}

// ───────────────────────── Chaves por rede do Radmin ─────────────────────────

/// De onde saiu a chave de um servidor: do nome e da senha da rede do Radmin, ou de um convite.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SpaceKeySource {
    #[default]
    Network = 0,
    Invite = 1,
}

/// As chaves dos servidores por rede do Radmin (`SpaceKeys`): quem digita o mesmo nome e a mesma senha da rede chega na
/// mesma chave (PBKDF2-SHA256), sem ninguém precisar mandar nada.
pub mod keys {
    use crate::{private_room, text};
    use unicode_normalization::UnicodeNormalization;
    use zeroize::Zeroizing;

    pub const ITERATIONS: u32 = 200_000;
    pub const MAX_NETWORK_NAME_LENGTH: usize = 64;
    pub const MAX_PASSWORD_LENGTH: usize = 128;
    const SALT_PREFIX: &str = "ScreenFlow servidor por rede v1|";

    /// O nome da rede como aparece: sem espaços sobrando e sem caracteres invisíveis, até 64 letras.
    pub fn clean_network_name(name: Option<&str>) -> String {
        let Some(name) = name.filter(|n| !text::is_null_or_white_space(Some(n))) else { return String::new() };
        let mut builder = String::with_capacity(name.len());
        for c in name.nfc() {
            if text::is_white_space(c) {
                builder.push(' ');
            } else if !text::is_control(c) && !text::is_format(c) {
                builder.push(c);
            }
        }
        let clean = text::collapse_spaces(&builder);
        if text::utf16_len(&clean) <= MAX_NETWORK_NAME_LENGTH {
            return clean;
        }
        text::trim_end(text::truncate(&clean, MAX_NETWORK_NAME_LENGTH)).to_string()
    }

    /// O nome da rede como entra na chave: limpo e em minúsculas ("Amigos  CS" e "amigos cs" são a mesma rede).
    pub fn normalize_network_name(name: Option<&str>) -> String {
        text::lower_invariant(&clean_network_name(name))
    }

    /// A chave (32 bytes) do servidor de uma rede do Radmin. Os espaços nas pontas da senha não contam. O erro é a
    /// mensagem para a pessoa (nome vazio ou senha longa demais).
    pub fn from_network(network_name: Option<&str>, password: Option<&str>) -> Result<Zeroizing<[u8; private_room::SECRET_BYTES]>, String> {
        let name = normalize_network_name(network_name);
        if name.is_empty() {
            return Err("Digite o nome da rede do Radmin.".into());
        }
        let salt = format!("{SALT_PREFIX}{name}");
        let secret = Zeroizing::new(text::trim(password.unwrap_or_default()).to_string());
        if text::utf16_len(&secret) > MAX_PASSWORD_LENGTH {
            return Err(format!("A senha pode ter até {MAX_PASSWORD_LENGTH} caracteres."));
        }
        let mut out = Zeroizing::new([0u8; private_room::SECRET_BYTES]);
        pbkdf2::pbkdf2_hmac::<sha2::Sha256>(secret.as_bytes(), salt.as_bytes(), ITERATIONS, &mut out[..]);
        Ok(out)
    }

    /// A etiqueta pública da chave em hexa: dois servidores com a mesma etiqueta são o mesmo servidor.
    pub fn tag_text(secret: &[u8]) -> String {
        text::hex(&private_room::room_tag(secret))
    }
}

// ───────────────────────── Convite de servidor ─────────────────────────

/// Convite de servidor (`SpaceInvite`): o segredo e o nome sugerido num código "SF2-", ou "SF3-" levando também quem é o
/// dono (id e o começo do hash da chave dele), para quem entra só aceitar a certidão desse dono.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceInvite {
    pub secret: Vec<u8>,
    pub name: String,
    pub owner: Option<SpaceOwnerHint>,
}

pub const INVITE_PREFIX: &str = "SF2-";
pub const OWNED_INVITE_PREFIX: &str = "SF3-";
const MAX_INVITE_NAME_BYTES: usize = 60;
const OWNER_BYTES: usize = 16 + 8;

impl SpaceInvite {
    /// Um convite novo, com um segredo sorteado.
    pub fn create(name: Option<&str>) -> Self {
        let mut secret = vec![0u8; private_room::SECRET_BYTES];
        OsRng.fill_bytes(&mut secret);
        Self { secret, name: clean_space_name(name), owner: None }
    }

    pub fn to_code(&self) -> String {
        let clean = clean_space_name(Some(&self.name));
        let name = text::trim_to_bytes(&clean, MAX_INVITE_NAME_BYTES).as_bytes();
        let owner = self.owner.as_ref().filter(|h| h.key_hash.len() == 8 && !h.owner.is_nil());
        let mut raw = Vec::with_capacity(private_room::SECRET_BYTES + OWNER_BYTES + 1 + name.len() + 2);
        raw.extend_from_slice(&self.secret[..private_room::SECRET_BYTES]);
        if let Some(owner) = owner {
            raw.extend_from_slice(owner.owner.as_bytes());
            raw.extend_from_slice(&owner.key_hash);
        }
        raw.push(name.len() as u8);
        raw.extend_from_slice(name);
        raw.extend_from_slice(&[0, 0]);
        private_room::encode_code(if owner.is_some() { OWNED_INVITE_PREFIX } else { INVITE_PREFIX }, raw)
    }

    /// O texto parece um convite de servidor, sem conferir o resto (para o chat mostrar o botão).
    pub fn looks_like_code(text: Option<&str>) -> bool {
        text.is_some_and(|t| {
            let t = t.trim_start_matches(text::is_white_space);
            starts_with_ignore_case(t, INVITE_PREFIX) || starts_with_ignore_case(t, OWNED_INVITE_PREFIX)
        })
    }

    pub fn parse(code: Option<&str>) -> Option<Self> {
        let owned = code.is_some_and(|c| starts_with_ignore_case(text::trim(c), OWNED_INVITE_PREFIX));
        let raw = private_room::decode_code(if owned { OWNED_INVITE_PREFIX } else { INVITE_PREFIX }, code)?;
        let extra = if owned { OWNER_BYTES } else { 0 };
        let secret_bytes = private_room::SECRET_BYTES;
        if raw.len() < secret_bytes + extra + 3 {
            return None;
        }
        let mut owner = None;
        if owned {
            let id = Uuid::from_slice(&raw[secret_bytes..secret_bytes + 16]).ok()?;
            if id.is_nil() {
                return None;
            }
            owner = Some(SpaceOwnerHint { owner: id, key_hash: raw[secret_bytes + 16..secret_bytes + OWNER_BYTES].to_vec() });
        }
        let at = secret_bytes + extra;
        let length = raw[at] as usize;
        if length > MAX_INVITE_NAME_BYTES || raw.len() != at + 1 + length + 2 {
            return None;
        }
        let name = std::str::from_utf8(&raw[at + 1..at + 1 + length]).ok()?;
        Some(Self { secret: raw[..secret_bytes].to_vec(), name: clean_space_name(Some(name)), owner })
    }
}

/// `StartsWith(prefix, OrdinalIgnoreCase)` para um prefixo ASCII. O .NET não junta "ſ" com "S" nessa comparação (só
/// o `ToUpperInvariant` do `DecodeCode` junta), então aqui só valem as letras ASCII.
fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    let mut chars = text.chars();
    prefix.chars().all(|p| chars.next().is_some_and(|c| c.to_ascii_uppercase() == p))
}

/// O convite que está numa mensagem do chat (`ChatInvites.TryFind`): o código como foi escrito e o convite aberto.
/// Precisa abrir de verdade: um texto qualquer que começa com "SF3-" não vale.
pub fn find_invite(text: Option<&str>) -> Option<(String, SpaceInvite)> {
    let text = text.filter(|t| !text::is_null_or_white_space(Some(t)))?;
    if text::utf16_len(text) > crate::packet::MAX_TEXT_LENGTH + 64 {
        return None;
    }
    for token in text.split(text::is_white_space).filter(|t| !t.is_empty()) {
        let candidate = token.trim_matches(['.', ',', ';', '!', '?', '(', ')', '"', '\'']);
        if !SpaceInvite::looks_like_code(Some(candidate)) {
            continue;
        }
        if let Some(invite) = SpaceInvite::parse(Some(candidate)) {
            return Some((candidate.to_string(), invite));
        }
    }
    None
}

// ───────────────────────── Tabela de canais ─────────────────────────

pub const MAX_PER_KIND: usize = 50;
pub const MAX_ENTRIES: usize = 160;
/// Quanto tempo um canal apagado fica guardado (30 dias, em ms).
pub const TOMBSTONE_LIFE_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Mudanças com hora no futuro além disto (10 min, em ms) são recusadas.
pub const MAX_CLOCK_SKEW_MS: i64 = 10 * 60 * 1000;

/// Um id de canal novo: 12 letras hexadecimais sorteadas.
pub fn new_channel_id() -> String {
    let mut bytes = [0u8; CHANNEL_ID_LENGTH / 2];
    OsRng.fill_bytes(&mut bytes);
    text::hex(&bytes)
}

/// O nome dos canais padrão quando ninguém mudou: "geral" e "Geral".
pub fn default_channel_name(kind: RoomChannelKind) -> &'static str {
    match kind {
        RoomChannelKind::Text => channels::DEFAULT_TEXT_NAME,
        RoomChannelKind::Voice => channels::DEFAULT_VOICE_NAME,
    }
}

/// O id do canal de um pacote: sem canal (versões antigas) e o "geral" viram [`DEFAULT_CHANNEL_ID`].
pub fn channel_id_of(kind: RoomChannelKind, name: Option<&str>) -> String {
    let Some(name) = name else { return DEFAULT_CHANNEL_ID.into() };
    let default = match kind {
        RoomChannelKind::Text => channels::is_default_text(Some(name)),
        RoomChannelKind::Voice => channels::is_default_voice(Some(name)),
    };
    if default { DEFAULT_CHANNEL_ID.into() } else { name.into() }
}

/// Os canais de um servidor, iguais em todos os PCs (`SpaceChannelTable`): cada PC guarda a lista, manda para quem chega
/// e junta o que recebe (vale a mudança mais nova de cada canal). Horas em ms desde 1970.
#[derive(Clone, Debug, Default)]
pub struct SpaceChannelTable {
    entries: DotnetDict<(RoomChannelKind, String), SpaceChannel>,
}

impl SpaceChannelTable {
    pub fn new<'a>(entries: impl IntoIterator<Item = &'a SpaceChannel>, now: i64) -> Self {
        let mut table = Self::default();
        for entry in entries {
            table.merge(entry, now);
        }
        table
    }

    /// O nome que aparece de um canal (`None` se o canal não existe ou foi apagado).
    pub fn name_of(&self, kind: RoomChannelKind, id: Option<&str>) -> Option<String> {
        let id = channel_id_of(kind, id);
        if kind == RoomChannelKind::Text && id == DEFAULT_CHANNEL_ID {
            return None;
        }
        if let Some(entry) = self.entries.get(&(kind, id.clone())) {
            return (!entry.deleted).then(|| entry.name.clone());
        }
        (id == DEFAULT_CHANNEL_ID).then(|| default_channel_name(kind).to_string())
    }

    pub fn find(&self, kind: RoomChannelKind, id: Option<&str>) -> Option<&SpaceChannel> {
        self.entries.get(&(kind, channel_id_of(kind, id)))
    }

    /// Os canais de um tipo que aparecem: a voz padrão primeiro, depois os outros em ordem alfabética (texto: só os criados).
    pub fn visible(&self, kind: RoomChannelKind) -> Vec<SpaceChannel> {
        let mut list: Vec<SpaceChannel> = self.entries.values().filter(|e| e.kind == kind && !e.deleted && !e.is_default()).cloned().collect();
        list.sort_by(|a, b| culture::compare_ignore_case(&a.name, &b.name).then_with(|| a.id.cmp(&b.id)));
        if kind == RoomChannelKind::Voice {
            let default = self.entries.get(&(kind, DEFAULT_CHANNEL_ID.to_string())).cloned().unwrap_or_else(|| SpaceChannel {
                id: DEFAULT_CHANNEL_ID.into(),
                kind,
                name: default_channel_name(kind).into(),
                version: 0,
                author: Uuid::nil(),
                deleted: false,
            });
            list.insert(0, default);
        }
        list
    }

    /// Tudo, inclusive os apagados (para guardar e mandar para os outros).
    pub fn snapshot(&self) -> Vec<SpaceChannel> {
        let mut list: Vec<SpaceChannel> = self.entries.values().cloned().collect();
        list.sort_by(|a, b| (a.kind as u8).cmp(&(b.kind as u8)).then_with(|| a.id.cmp(&b.id)));
        list
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Cria um canal com um id sorteado. O erro é o motivo (nome vazio, repetido ou canais demais).
    pub fn create(&mut self, kind: RoomChannelKind, name: Option<&str>, author: Uuid, now: i64) -> Result<SpaceChannel, String> {
        self.create_with_id(kind, name, author, now, new_channel_id)
    }

    /// [`Self::create`] com os ids vindo de `new_id` (sorteia de novo enquanto o id já existir).
    pub fn create_with_id(&mut self, kind: RoomChannelKind, name: Option<&str>, author: Uuid, now: i64, mut new_id: impl FnMut() -> String) -> Result<SpaceChannel, String> {
        let clean = channels::clean_name(kind, name);
        if clean.is_empty() || channels::key(Some(&clean)).is_empty() {
            return Err("Escolha um nome com letras ou números.".into());
        }
        if self.visible(kind).iter().any(|c| channels::same_name(Some(&c.name), Some(&clean))) {
            return Err("Já existe um canal com esse nome.".into());
        }
        if self.count_live(kind) >= MAX_PER_KIND {
            return Err(format!("O servidor já tem {MAX_PER_KIND} canais desse tipo. Apague um para criar outro."));
        }
        self.make_room(now);
        if self.entries.len() >= MAX_ENTRIES {
            return Err("O servidor tem canais demais. Apague alguns para criar outro.".into());
        }
        let id = loop {
            let id = new_id();
            if !self.entries.contains_key(&(kind, id.clone())) {
                break id;
            }
        };
        let entry = SpaceChannel { id: id.clone(), kind, name: clean, version: now, author, deleted: false };
        self.entries.insert((kind, id), entry.clone());
        Ok(entry)
    }

    /// Muda o nome que aparece (o id continua o mesmo).
    pub fn rename(&mut self, kind: RoomChannelKind, id: Option<&str>, name: Option<&str>, author: Uuid, now: i64) -> Result<SpaceChannel, String> {
        let clean = channels::clean_name(kind, name);
        if clean.is_empty() || channels::key(Some(&clean)).is_empty() {
            return Err("Escolha um nome com letras ou números.".into());
        }
        let id = channel_id_of(kind, id);
        if kind == RoomChannelKind::Text && id == DEFAULT_CHANNEL_ID {
            return Err("O #geral não existe mais nos servidores.".into());
        }
        let current = self.entries.get(&(kind, id.clone())).cloned();
        if (current.is_none() && id != DEFAULT_CHANNEL_ID) || current.as_ref().is_some_and(|c| c.deleted) {
            return Err("Esse canal não existe mais.".into());
        }
        if self.visible(kind).iter().any(|c| c.id != id && channels::same_name(Some(&c.name), Some(&clean))) {
            return Err("Já existe um canal com esse nome.".into());
        }
        let version = now.max(current.map_or(0, |c| c.version) + 1);
        let entry = SpaceChannel { id: id.clone(), kind, name: clean, version, author, deleted: false };
        self.entries.insert((kind, id), entry.clone());
        Ok(entry)
    }

    /// Apaga um canal (a voz "Geral" não).
    pub fn delete(&mut self, kind: RoomChannelKind, id: Option<&str>, author: Uuid, now: i64) -> Result<SpaceChannel, String> {
        let id = channel_id_of(kind, id);
        if id == DEFAULT_CHANNEL_ID {
            return Err(match kind {
                RoomChannelKind::Text => "O #geral não existe mais nos servidores.",
                RoomChannelKind::Voice => "A voz Geral não pode ser apagada.",
            }
            .into());
        }
        let Some(current) = self.entries.get(&(kind, id.clone())).filter(|c| !c.deleted).cloned() else {
            return Err("Esse canal não existe mais.".into());
        };
        let entry = SpaceChannel { version: now.max(current.version + 1), author, deleted: true, ..current };
        self.entries.insert((kind, id), entry.clone());
        Ok(entry)
    }

    /// Junta a versão de outro PC: fica a mais nova (no empate, a do autor com o maior id). Recusa o que não é válido.
    /// `true` quando algo mudou aqui.
    pub fn merge(&mut self, incoming: &SpaceChannel, now: i64) -> bool {
        if !is_valid_channel_id(Some(&incoming.id)) || incoming.version <= 0 {
            return false;
        }
        if incoming.version > now + MAX_CLOCK_SKEW_MS || (incoming.is_default() && incoming.deleted) {
            return false;
        }
        let name = channels::clean_name(incoming.kind, Some(&incoming.name));
        if name.is_empty() {
            return false;
        }
        let clean = SpaceChannel { name, ..incoming.clone() };
        if clean.deleted && now - clean.version > TOMBSTONE_LIFE_MS {
            return false;
        }
        let key = (clean.kind, clean.id.clone());
        if let Some(current) = self.entries.get(&key) {
            if *current == clean {
                return false;
            }
            let newer = clean.version > current.version || (clean.version == current.version && clean.author > current.author);
            if !newer {
                return false;
            }
        } else {
            if !clean.deleted && self.count_live(clean.kind) >= MAX_PER_KIND {
                return false;
            }
            self.make_room(now);
            if self.entries.len() >= MAX_ENTRIES {
                return false;
            }
        }
        self.entries.insert(key, clean);
        true
    }

    /// Tira os canais apagados há mais de 30 dias. Devolve quantos saíram.
    pub fn expire(&mut self, now: i64) -> usize {
        let old: Vec<_> = self.entries.iter().filter(|(_, e)| e.deleted && now - e.version > TOMBSTONE_LIFE_MS).map(|(k, _)| k.clone()).collect();
        for key in &old {
            self.entries.remove(key);
        }
        old.len()
    }

    fn count_live(&self, kind: RoomChannelKind) -> usize {
        self.entries.values().filter(|e| e.kind == kind && !e.deleted).count()
    }

    /// Com a lista cheia, os apagados mais antigos saem primeiro.
    fn make_room(&mut self, now: i64) {
        self.expire(now);
        while self.entries.len() >= MAX_ENTRIES {
            // `min_by_key` fica com o primeiro dos empatados, como o `OrderBy(...).FirstOrDefault()` do C#.
            let Some(oldest) = self.entries.values().filter(|e| e.deleted).min_by_key(|e| e.version).map(|e| (e.kind, e.id.clone())) else { return };
            self.entries.remove(&oldest);
        }
    }
}

// ───────────────────────── Servidor ─────────────────────────

pub const MAX_SPACE_NAME_LENGTH: usize = 40;
pub const MAX_MANUAL_PEERS: usize = 32;

/// Nome do servidor: sem caracteres de controle, sem espaços sobrando, até 40 letras. "Servidor" se vazio.
pub fn clean_space_name(name: Option<&str>) -> String {
    let clean = text::clean_name(name);
    let clean = if text::utf16_len(&clean) > MAX_SPACE_NAME_LENGTH { text::trim_end(text::truncate(&clean, MAX_SPACE_NAME_LENGTH)).to_string() } else { clean };
    if clean.is_empty() { "Servidor".into() } else { clean }
}

/// Um IP para chamar direto ("26.1.2.3" ou "26.1.2.3:47802"), limpo. `None` se não for um IPv4 válido.
pub fn clean_peer(text: Option<&str>) -> Option<String> {
    let text = text.filter(|t| !text::is_null_or_white_space(Some(t)))?;
    let value = text::trim(text);
    let colon = value.rfind(':').filter(|&c| c > 0);
    let host = colon.map_or(value, |c| &value[..c]);
    let address = parse_ipv4(host)?;
    let Some(colon) = colon else { return Some(address.to_string()) };
    let port = &value[colon + 1..];
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port: i64 = port.parse().ok().filter(|p: &i64| *p <= i32::MAX as i64)?;
    (1..=65535).contains(&port).then(|| format!("{address}:{port}"))
}

/// `IPAddress.TryParse` para IPv4, com as formas antigas que o .NET aceita ("10.1", "0x1A.0.0.1", "012.0.0.1").
/// Texto com ':' seria IPv6, que aqui não serve.
pub fn parse_ipv4(text: &str) -> Option<std::net::Ipv4Addr> {
    if text.contains(':') {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut parts = [0i64; 4];
    let mut dots = 0;
    let mut current = 0;
    let mut value: i64 = 0;
    let mut at_least_one = false;
    while current < chars.len() {
        value = 0;
        let mut base = 10;
        if chars[current] == '0' {
            base = 8;
            current += 1;
            at_least_one = true;
            if current < chars.len() && matches!(chars[current], 'x' | 'X') {
                base = 16;
                current += 1;
                at_least_one = false;
            }
        }
        while current < chars.len() {
            let Some(digit) = chars[current].to_digit(base) else { break };
            if !chars[current].is_ascii() {
                break;
            }
            value = value * base as i64 + digit as i64;
            if value > u32::MAX as i64 {
                return None;
            }
            at_least_one = true;
            current += 1;
        }
        if current < chars.len() && chars[current] == '.' {
            if dots >= 3 || !at_least_one || value > 0xFF {
                return None;
            }
            parts[dots] = value;
            dots += 1;
            at_least_one = false;
            current += 1;
            continue;
        }
        break;
    }
    if !at_least_one || current < chars.len() {
        return None;
    }
    parts[dots] = value;
    let address = match dots {
        0 => parts[0],
        1 if parts[1] <= 0xFF_FFFF => (parts[0] << 24) | parts[1],
        2 if parts[2] <= 0xFFFF => (parts[0] << 24) | (parts[1] << 16) | parts[2],
        3 if parts[3] <= 0xFF => (parts[0] << 24) | (parts[1] << 16) | (parts[2] << 8) | parts[3],
        _ => return None,
    };
    Some(std::net::Ipv4Addr::from(address as u32))
}

/// Um servidor ligado a uma rede do Radmin (`RoomSpace`), sem a parte de guardar em disco (que fica no app).
#[derive(Clone, Debug)]
pub struct RoomSpace {
    pub id: Uuid,
    pub name: String,
    pub network_name: Option<String>,
    pub key_source: SpaceKeySource,
    pub secret: Option<Zeroizing<Vec<u8>>>,
    pub history_key: Option<Zeroizing<Vec<u8>>>,
    /// Por qual adaptador falar: `None` = os do Radmin VPN; "*" = Radmin e rede local; senão o nome do adaptador.
    pub adapter: Option<String>,
    pub manual_peers: Vec<String>,
    pub connected: bool,
    /// Quando foi criado.
    pub created: NetTime,
    pub last_text_channel: Option<String>,
    pub last_voice_channel: Option<String>,
    pub channels: Vec<SpaceChannel>,
    /// A cor do ícone na lista de servidores (0 a 5).
    pub color: i32,
    pub public_listing: bool,
    pub governance: Option<SpaceGovernanceData>,
    pub members: Vec<SpaceKnownMember>,
}

impl RoomSpace {
    pub fn new(now: NetTime) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: "Servidor".into(),
            network_name: None,
            key_source: SpaceKeySource::Network,
            secret: None,
            history_key: None,
            adapter: None,
            manual_peers: Vec::new(),
            connected: true,
            created: now,
            last_text_channel: None,
            last_voice_channel: None,
            channels: Vec::new(),
            color: 0,
            public_listing: false,
            governance: None,
            members: Vec::new(),
        }
    }

    /// A etiqueta da chave (igual para todo mundo do mesmo servidor). Vazia sem chave.
    pub fn tag(&self) -> String {
        self.secret.as_ref().map(|s| keys::tag_text(s)).unwrap_or_default()
    }

    /// O resumo da chave ("7F3A-91C2"), para as pessoas conferirem que estão no mesmo servidor.
    pub fn fingerprint(&self) -> Option<String> {
        self.secret.as_ref().map(|s| private_room::fingerprint(s, 0))
    }

    /// O convite deste servidor; com o dono, sai como "SF3-".
    pub fn invite_code(&self, owner: Option<SpaceOwnerHint>) -> Option<String> {
        let secret = self.secret.as_ref()?;
        Some(SpaceInvite { secret: secret.to_vec(), name: self.name.clone(), owner }.to_code())
    }

    /// Arruma o que veio do arquivo. `now` é a hora usada para juntar os canais (a tabela recusa o que é velho demais).
    pub fn normalize(&mut self, now: i64) {
        if self.id.is_nil() {
            self.id = Uuid::new_v4();
        }
        self.name = clean_space_name(Some(&self.name));
        self.network_name = Some(keys::clean_network_name(self.network_name.as_deref())).filter(|n| !n.is_empty());
        self.adapter = self.adapter.as_deref().filter(|a| !text::is_null_or_white_space(Some(a))).map(|a| text::trim(a).to_string());
        let mut peers: Vec<String> = Vec::new();
        for peer in self.manual_peers.iter().filter_map(|p| clean_peer(Some(p))) {
            if !peers.iter().any(|p| p.eq_ignore_ascii_case(&peer)) {
                peers.push(peer);
            }
        }
        peers.truncate(MAX_MANUAL_PEERS);
        self.manual_peers = peers;
        // `Math.Abs(int.MinValue)` lança no C#; aqui dá 2, que é uma cor válida.
        self.color = (self.color.unsigned_abs() % 6) as i32;
        if self.last_text_channel.as_deref().is_some_and(|c| !is_valid_channel_id(Some(c))) {
            self.last_text_channel = None;
        }
        if self.last_voice_channel.as_deref().is_some_and(|c| !is_valid_channel_id(Some(c))) {
            self.last_voice_channel = None;
        }
        self.channels = SpaceChannelTable::new(&self.channels, now).snapshot();
        self.members = clean_members(&self.members);
    }
}

// ───────────────────────── Quem já passou pelo servidor ─────────────────────────

/// Alguém que já passou pelo servidor: o nome da última vez, a chave de assinatura (fixada na primeira vez) e quando
/// quando.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceKnownMember {
    pub id: Uuid,
    pub name: String,
    pub signing_key: Option<String>,
    pub last_seen: NetTime,
    pub key_changed: bool,
}

pub const MAX_MEMBERS: usize = 512;
const HOUR_TICKS: i64 = 60 * 60 * TICKS_PER_SECOND;

/// Quem já passou por um servidor (`SpaceMemberDirectory`), com a chave de assinatura de cada um fixada na primeira vez.
/// Uma chave diferente depois fica marcada (`key_changed`) e não troca a fixada.
#[derive(Clone, Debug, Default)]
pub struct SpaceMemberDirectory {
    members: DotnetDict<Uuid, SpaceKnownMember>,
}

impl SpaceMemberDirectory {
    pub fn new(members: &[SpaceKnownMember]) -> Self {
        let mut directory = Self::default();
        for member in clean_members(members) {
            directory.members.insert(member.id, member);
        }
        directory
    }

    /// Todos, de quem passou por último para quem passou há mais tempo.
    pub fn all(&self) -> Vec<SpaceKnownMember> {
        let mut list: Vec<SpaceKnownMember> = self.members.values().cloned().collect();
        list.sort_by_key(|m| std::cmp::Reverse(m.last_seen));
        list
    }

    pub fn export(&self) -> Vec<SpaceKnownMember> {
        self.all()
    }

    pub fn find(&self, id: Uuid) -> Option<&SpaceKnownMember> {
        self.members.get(&id)
    }

    /// A chave fixada da pessoa (`None` se ela nunca apareceu com uma).
    pub fn key_of(&self, id: Uuid) -> Option<Vec<u8>> {
        signer::decode_public_key(self.find(id)?.signing_key.as_deref())
    }

    /// Anota que a pessoa está no servidor agora. `true` quando algo que vale guardar mudou (pessoa nova, nome, chave
    /// nova ou mais de uma hora desde a última vez).
    pub fn observe(&mut self, id: Uuid, name: Option<&str>, signing_key: Option<&str>, now: NetTime) -> bool {
        if id.is_nil() {
            return false;
        }
        let clean = text::clean_name(name);
        let key = signer::decode_public_key(signing_key).map(b64::encode);
        if let Some(known) = self.members.get(&id).cloned() {
            let key_changed = known.key_changed || matches!((&known.signing_key, &key), (Some(a), Some(b)) if a != b);
            let next = SpaceKnownMember {
                id,
                name: if clean.is_empty() { known.name.clone() } else { clean },
                signing_key: known.signing_key.clone().or(key),
                last_seen: now,
                key_changed,
            };
            let changed = next.name != known.name || next.signing_key != known.signing_key || next.key_changed != known.key_changed || now.utc_ticks - known.last_seen.utc_ticks > HOUR_TICKS;
            self.members.insert(id, if changed { next } else { SpaceKnownMember { last_seen: now, ..known } });
            return changed;
        }
        if self.members.len() >= MAX_MEMBERS {
            let oldest = self.members.values().min_by_key(|m| m.last_seen).map(|m| m.id);
            if let Some(oldest) = oldest {
                self.members.remove(&oldest);
            }
        }
        let name = if clean.is_empty() { "Alguém".to_string() } else { clean };
        self.members.insert(id, SpaceKnownMember { id, name, signing_key: key, last_seen: now, key_changed: false });
        true
    }

    /// A pessoa conferiu e aceitou a chave nova (passa a ser a fixada).
    pub fn accept_key(&mut self, id: Uuid, signing_key: &str) -> bool {
        if signer::decode_public_key(Some(signing_key)).is_none() {
            return false;
        }
        let Some(known) = self.members.get(&id).cloned() else { return false };
        self.members.insert(id, SpaceKnownMember { signing_key: Some(signing_key.to_string()), key_changed: false, ..known });
        true
    }
}

/// A lista guardada arrumada: sem id vazio, nome limpo, chave só se for válida, uma entrada por pessoa (a mais recente)
/// e no máximo [`MAX_MEMBERS`].
pub fn clean_members(members: &[SpaceKnownMember]) -> Vec<SpaceKnownMember> {
    let mut groups: Vec<SpaceKnownMember> = Vec::new();
    for member in members.iter().filter(|m| !m.id.is_nil()) {
        let name = text::clean_name(Some(&member.name));
        let clean = SpaceKnownMember {
            name: if name.is_empty() { "Alguém".into() } else { name },
            signing_key: member.signing_key.clone().filter(|k| signer::decode_public_key(Some(k)).is_some()),
            ..member.clone()
        };
        match groups.iter_mut().find(|g| g.id == clean.id) {
            // Fica o mais recente; no empate, o primeiro (o `OrderByDescending` do C# é estável).
            Some(group) if clean.last_seen > group.last_seen => *group = clean,
            Some(_) => {}
            None => groups.push(clean),
        }
    }
    groups.sort_by_key(|m| std::cmp::Reverse(m.last_seen));
    groups.truncate(MAX_MEMBERS);
    groups
}
