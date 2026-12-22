//! A lista de servidores deste PC (porta de `SpaceStore`, 1.5.0), em "servers.json" ao lado das configurações. As chaves
//! vão cifradas pelo protetor registrado em `screenflow_security::secret` (no Windows, o DPAPI): o arquivo copiado para
//! outro PC não abre os servidores. Grava o mesmo JSON que a versão em C# (indentado, com os mesmos escapes) e lê o que
//! ela lê, com as mesmas regras de tipo; um arquivo que não abre é copiado para "servers.json.invalido-<hora>" e a lista
//! começa vazia.
//!
//! Diferenças conhecidas, só em arquivos mexidos à mão: uma lista de cargos `null` (ou um item `null` dentro dela) volta
//! gravada como `[]` (ou sem o item).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use screenflow_security::{b64, secret};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::channels::RoomChannelKind;
use crate::json;
use crate::net_time::NetTime;
use crate::rules::SpaceGovernanceData;
use crate::spaces::{RoomSpace, SpaceChannel, SpaceKeySource, SpaceKnownMember};
use crate::stj::{self, Bad, Read};

pub const MAX_SPACES: usize = 20;
const CURRENT_VERSION: i32 = 1;
const KEY_BYTES: usize = 32;

type Clock = Box<dyn Fn() -> NetTime + Send>;

pub struct SpaceStore {
    path: PathBuf,
    spaces: Vec<RoomSpace>,
    clock: Clock,
    /// O último erro ao gravar (o C# lança a exceção para quem chamou).
    pub last_error: Option<String>,
}

impl SpaceStore {
    /// Abre a lista guardada em `path` (sem arquivo, começa vazia).
    pub fn open(path: impl Into<PathBuf>) -> Self {
        Self::open_with_clock(path, NetTime::now)
    }

    /// Como [`Self::open`], com a hora vinda de `clock` (usada para arrumar os canais, como o `UtcNow` do C#).
    pub fn open_with_clock(path: impl Into<PathBuf>, clock: impl Fn() -> NetTime + Send + 'static) -> Self {
        let mut store = Self { path: path.into(), spaces: Vec::new(), clock: Box::new(clock), last_error: None };
        store.load();
        store
    }

    pub fn file_path(&self) -> &Path {
        &self.path
    }

    pub fn spaces(&self) -> &[RoomSpace] {
        &self.spaces
    }

    pub fn find(&self, id: Uuid) -> Option<&RoomSpace> {
        self.spaces.iter().find(|s| s.id == id)
    }

    pub fn find_mut(&mut self, id: Uuid) -> Option<&mut RoomSpace> {
        self.spaces.iter_mut().find(|s| s.id == id)
    }

    /// Um servidor com a mesma chave (o mesmo servidor, mesmo que com outro nome).
    pub fn find_by_tag(&self, tag: &str) -> Option<&RoomSpace> {
        if tag.is_empty() {
            return None;
        }
        self.spaces.iter().find(|s| s.tag() == tag)
    }

    /// Adiciona (e guarda). O motivo quando não deu: servidor repetido, sem chave ou servidores demais.
    pub fn add(&mut self, mut space: RoomSpace) -> Result<(), String> {
        space.normalize(self.now_ms());
        if space.secret.is_none() {
            return Err("O servidor ficou sem chave.".into());
        }
        if self.spaces.len() >= MAX_SPACES {
            return Err(format!("Dá para ter até {MAX_SPACES} servidores. Remova um para adicionar outro."));
        }
        let tag = space.tag();
        if let Some(same) = self.spaces.iter().find(|s| s.tag() == tag) {
            return Err(format!("Você já tem esse servidor (\"{}\").", same.name));
        }
        self.spaces.push(space);
        self.save();
        Ok(())
    }

    pub fn remove(&mut self, id: Uuid) -> bool {
        let before = self.spaces.len();
        self.spaces.retain(|s| s.id != id);
        let removed = self.spaces.len() != before;
        if removed {
            self.save();
        }
        removed
    }

    /// Muda a posição de um servidor na lista (guarda mesmo quando o servidor não existe, como o C#).
    pub fn move_to(&mut self, id: Uuid, index: i32) {
        if let Some(at) = self.spaces.iter().position(|s| s.id == id) {
            let space = self.spaces.remove(at);
            let index = index.clamp(0, self.spaces.len() as i32) as usize;
            self.spaces.insert(index, space);
        }
        self.save();
    }

    /// Grava a lista (arrumando cada servidor antes). `false` se não deu (o motivo fica em [`Self::last_error`]).
    pub fn save(&mut self) -> bool {
        let now = self.now_ms();
        for space in &mut self.spaces {
            space.normalize(now);
        }
        let text = file_json(&self.spaces);
        let temp = PathBuf::from(format!("{}.tmp", self.path.display()));
        let result = (|| -> io::Result<()> {
            if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
                fs::create_dir_all(parent)?;
            }
            fs::write(&temp, text.as_bytes())?;
            fs::rename(&temp, &self.path)
        })();
        self.last_error = result.err().map(|e| e.to_string());
        self.last_error.is_none()
    }

    fn now_ms(&self) -> i64 {
        (self.clock)().to_unix_ms()
    }

    fn load(&mut self) {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return,
            Err(e) => return self.give_up(&e.to_string()),
        };
        // Como o `File.ReadAllText`: tira o BOM do UTF-8 e troca bytes inválidos por U+FFFD.
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
        let text = String::from_utf8_lossy(bytes);
        let Some(servers) = parse_file(&text) else { return self.give_up("o arquivo não é um JSON válido da lista") };
        let now = self.now_ms();
        let mut list: Vec<RoomSpace> = Vec::new();
        for mut space in servers {
            space.normalize(now);
            let tag = space.tag();
            if list.iter().any(|s| s.id == space.id) || (!tag.is_empty() && list.iter().any(|s| s.tag() == tag)) {
                continue;
            }
            list.push(space);
            if list.len() >= MAX_SPACES {
                break;
            }
        }
        self.spaces = list;
    }

    /// Não perde o arquivo: guarda uma cópia antes de começar com a lista vazia.
    fn give_up(&mut self, reason: &str) {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let _ = fs::copy(&self.path, format!("{}.invalido-{stamp}", self.path.display()));
        self.last_error = Some(format!("A lista de servidores não abriu e começou vazia: {reason}"));
        self.spaces = Vec::new();
    }
}

// ───────────────────────── Gravar ─────────────────────────

fn kind_name(kind: RoomChannelKind) -> &'static str {
    match kind {
        RoomChannelKind::Text => "Text",
        RoomChannelKind::Voice => "Voice",
    }
}

/// A chave cifrada como o C# grava: o texto em base64 da chave, passado pelo protetor. `None` sem protetor.
fn protect(key: Option<&Zeroizing<Vec<u8>>>) -> Option<String> {
    let encoded = Zeroizing::new(b64::encode(key?.as_slice()));
    secret::protect(Some(encoded.as_str()))
}

fn file_json(spaces: &[RoomSpace]) -> String {
    let mut w = json::IndentedWriter::new();
    w.open('{');
    w.raw("Version", &CURRENT_VERSION.to_string());
    w.key("Servers");
    w.open('[');
    for space in spaces {
        w.item();
        w.open('{');
        w.text("Id", Some(&space.id.hyphenated().to_string()));
        w.text("Name", Some(&space.name));
        w.text("NetworkName", space.network_name.as_deref());
        w.text(
            "KeySource",
            Some(match space.key_source {
                SpaceKeySource::Network => "Network",
                SpaceKeySource::Invite => "Invite",
            }),
        );
        w.text("Adapter", space.adapter.as_deref());
        w.strings("ManualPeers", &space.manual_peers);
        w.bool("Connected", space.connected);
        w.raw("Created", &format!("\"{}\"", space.created.to_json()));
        w.text("LastTextChannel", space.last_text_channel.as_deref());
        w.text("LastVoiceChannel", space.last_voice_channel.as_deref());
        w.key("Channels");
        w.open('[');
        for channel in &space.channels {
            w.item();
            w.open('{');
            w.text("Id", Some(&channel.id));
            w.text("Kind", Some(kind_name(channel.kind)));
            w.text("Name", Some(&channel.name));
            w.raw("Version", &channel.version.to_string());
            w.text("Author", Some(&channel.author.hyphenated().to_string()));
            w.bool("Deleted", channel.deleted);
            w.close('}');
        }
        w.close(']');
        w.raw("Color", &space.color.to_string());
        w.bool("PublicListing", space.public_listing);
        w.text("SecretProtected", protect(space.secret.as_ref()).as_deref());
        w.text("HistoryKeyProtected", protect(space.history_key.as_ref()).as_deref());
        match &space.governance {
            None => w.raw("Governance", "null"),
            Some(data) => {
                w.key("Governance");
                w.open('{');
                w.strings("Charters", &data.charters);
                w.strings("Entries", &data.entries);
                w.text("ExpectedOwner", data.expected_owner.as_deref());
                w.bool("AutoClaim", data.auto_claim);
                w.close('}');
            }
        }
        w.key("Members");
        w.open('[');
        for member in &space.members {
            w.item();
            w.open('{');
            w.text("Id", Some(&member.id.hyphenated().to_string()));
            w.text("Name", Some(&member.name));
            w.text("SigningKey", member.signing_key.as_deref());
            w.raw("LastSeen", &format!("\"{}\"", member.last_seen.to_json()));
            w.bool("KeyChanged", member.key_changed);
            w.close('}');
        }
        w.close(']');
        w.close('}');
    }
    w.close(']');
    w.close('}');
    w.finish()
}

// ───────────────────────── Ler ─────────────────────────

/// Os servidores do arquivo, ou `None` se o `System.Text.Json` recusaria o arquivo inteiro.
fn parse_file(text: &str) -> Option<Vec<RoomSpace>> {
    let value: Value = serde_json::from_str(text).ok()?;
    let object = match value {
        Value::Null => return Some(Vec::new()),
        Value::Object(object) => object,
        _ => return None,
    };
    stj::int_field::<i32>(&object, "Version").ok()?;
    let mut spaces = Vec::new();
    match object.get("Servers") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for item in items {
                match item {
                    Value::Null => {}
                    Value::Object(server) => spaces.push(read_space(server).ok()?),
                    _ => return None,
                }
            }
        }
        _ => return None,
    }
    Some(spaces)
}

fn time_field(object: &Map<String, Value>, key: &str) -> Read<Option<NetTime>> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(text)) => NetTime::parse_json(text).map(Some).ok_or(Bad),
        _ => Err(Bad),
    }
}

/// Uma lista que pode faltar ou ser `null` (vale vazia), com os itens lidos por `read` (`None` para um item ignorado).
fn list_field<T>(object: &Map<String, Value>, key: &str, mut read: impl FnMut(&Value) -> Read<Option<T>>) -> Read<Vec<T>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut out = Vec::new();
            for item in items {
                if let Some(value) = read(item)? {
                    out.push(value);
                }
            }
            Ok(out)
        }
        _ => Err(Bad),
    }
}

fn string_item(item: &Value) -> Read<Option<String>> {
    match item {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.clone())),
        _ => Err(Bad),
    }
}

/// O segredo guardado aberto como o C# abre: o protetor devolve o texto em base64 da chave de 32 bytes.
fn unprotect(stored: Option<&str>) -> Option<Zeroizing<Vec<u8>>> {
    let text = Zeroizing::new(secret::unprotect(stored)?);
    let compact: Zeroizing<String> = Zeroizing::new(text.chars().filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n')).collect());
    if !compact.len().is_multiple_of(4) {
        return None;
    }
    let bytes = Zeroizing::new(b64::decode(&compact)?);
    (bytes.len() == KEY_BYTES).then_some(bytes)
}

fn read_space(object: &Map<String, Value>) -> Read<RoomSpace> {
    // Sem "Created" no arquivo, o C# fica com a hora em que leu; aqui também.
    let mut space = RoomSpace::new(NetTime::now());
    if object.contains_key("Id") {
        space.id = stj::guid_field(object, "Id")?;
    }
    if object.contains_key("Name") {
        space.name = stj::string_field(object, "Name")?.unwrap_or_default();
    }
    space.network_name = stj::string_field(object, "NetworkName")?;
    if let Some(value) = object.get("KeySource") {
        let raw = stj::enum_value(value, &[("Network", 0), ("Invite", 1)], i32::MIN as i64, i32::MAX as i64)?;
        // Um número fora do enum vira "convite" no `Normalize` do C#.
        space.key_source = if raw == 0 { SpaceKeySource::Network } else { SpaceKeySource::Invite };
    }
    space.adapter = stj::string_field(object, "Adapter")?;
    space.manual_peers = list_field(object, "ManualPeers", string_item)?;
    if object.contains_key("Connected") {
        space.connected = stj::bool_field(object, "Connected")?;
    }
    if let Some(created) = time_field(object, "Created")? {
        space.created = created;
    }
    space.last_text_channel = stj::string_field(object, "LastTextChannel")?;
    space.last_voice_channel = stj::string_field(object, "LastVoiceChannel")?;
    space.channels = list_field(object, "Channels", read_channel)?;
    space.color = stj::int_field::<i32>(object, "Color")?;
    space.public_listing = stj::bool_field(object, "PublicListing")?;
    // O setter do C# só troca a chave quando a guardada abre.
    space.secret = unprotect(stj::string_field(object, "SecretProtected")?.as_deref());
    space.history_key = unprotect(stj::string_field(object, "HistoryKeyProtected")?.as_deref());
    space.governance = match stj::object_field(object, "Governance")? {
        None => None,
        Some(data) => Some(SpaceGovernanceData {
            charters: list_field(data, "Charters", string_item)?,
            entries: list_field(data, "Entries", string_item)?,
            expected_owner: stj::string_field(data, "ExpectedOwner")?,
            auto_claim: stj::bool_field(data, "AutoClaim")?,
        }),
    };
    space.members = list_field(object, "Members", read_member)?;
    Ok(space)
}

fn read_channel(item: &Value) -> Read<Option<SpaceChannel>> {
    let object = match item {
        Value::Null => return Ok(None),
        Value::Object(object) => object,
        _ => return Err(Bad),
    };
    let kind = match object.get("Kind") {
        None => 0,
        Some(value) => stj::enum_value(value, &[("Text", 1), ("Voice", 2)], 0, 255)?,
    };
    let id = stj::string_field(object, "Id")?;
    let name = stj::string_field(object, "Name")?;
    let version = stj::int_field::<i64>(object, "Version")?;
    let author = stj::guid_field(object, "Author")?;
    let deleted = stj::bool_field(object, "Deleted")?;
    // Sem id, nome ou com um tipo fora do enum, a tabela de canais descarta o canal.
    let (Some(id), Some(name), Some(kind)) = (id, name, RoomChannelKind::from_byte(kind as u8)) else { return Ok(None) };
    Ok(Some(SpaceChannel { id, kind, name, version, author, deleted }))
}

fn read_member(item: &Value) -> Read<Option<SpaceKnownMember>> {
    let object = match item {
        Value::Null => return Ok(None),
        Value::Object(object) => object,
        _ => return Err(Bad),
    };
    Ok(Some(SpaceKnownMember {
        id: stj::guid_field(object, "Id")?,
        name: stj::string_field(object, "Name")?.unwrap_or_default(),
        signing_key: stj::string_field(object, "SigningKey")?,
        last_seen: time_field(object, "LastSeen")?.unwrap_or(NetTime::MIN),
        key_changed: stj::bool_field(object, "KeyChanged")?,
    }))
}
