//! As conversas privadas guardadas neste PC (1.5.0). Porta de `Room/DirectStore.cs`: a lista de pessoas (`contacts.dat`)
//! e um histórico por pessoa (`{id}.history`), tudo cifrado (AES-256-GCM) com uma chave que fica nas configurações. As
//! mudanças de estado de uma mensagem (enviada, entregue) são acrescentadas no fim; ao abrir, vale a última.
//!
//! O conteúdo é o JSON que o `System.Text.Json` escreve (os mesmos bytes da versão em C#), então as conversas da 1.8.5
//! abrem aqui e as gravadas aqui abrem lá.

use crate::archive::{read_reply, reply_json};
use crate::attachments::ChatReply;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use screenflow_security::encrypted_log::EncryptedLog;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::attachments::{ChatFile, ChatSticker, ChatVoice};
use crate::dict::DotnetDict;
use crate::direct::{DirectIdentity, DirectImage, DirectState, FriendAction};
use crate::net_time::NetTime;
use crate::stj::{bool_field, bytes_field, guid_field, int_field, object_field, read_file, read_sticker, read_voice, string_field, u64_field, Bad, Read};
use crate::{json, text};

/// Quantas conversas ficam guardadas.
pub const MAX_CONTACTS: usize = 500;
/// Quantas mensagens de uma conversa voltam ao abrir.
pub const KEEP: usize = 1000;
const HISTORY_KEEP: usize = KEEP * 2;
const HISTORY_MAX_BYTES: u64 = 4 * 1024 * 1024;
const COMPACT_EVERY: u64 = 50;

/// Onde a pessoa está na sua lista de amigos (1.7.0).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FriendState {
    /// Só uma conversa (ou nada).
    #[default]
    None = 0,
    /// Amigos nos dois lados.
    Friends = 1,
    /// A pessoa pediu para ser sua amiga e você ainda não respondeu.
    Incoming = 2,
    /// Você pediu e a pessoa ainda não respondeu.
    Outgoing = 3,
    /// Você não quer pedidos desta pessoa.
    Blocked = 4,
}

impl FriendState {
    pub fn from_value(value: i64) -> Option<Self> {
        Some(match value {
            0 => Self::None,
            1 => Self::Friends,
            2 => Self::Incoming,
            3 => Self::Outgoing,
            4 => Self::Blocked,
            _ => return None,
        })
    }

    /// Amigo ou pedido em andamento (os dois lados sabem um do outro).
    pub fn is_friend_or_pending(self) -> bool {
        matches!(self, Self::Friends | Self::Incoming | Self::Outgoing)
    }
}

/// Uma pessoa com quem você tem (ou teve) conversa privada.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirectContact {
    pub id: Uuid,
    pub name: String,
    /// A última foto que a pessoa mostrou (id do arquivo).
    pub avatar: Option<String>,
    /// A chave do chat privado da pessoa, a primeira vista (as próximas precisam ser iguais).
    pub identity_key: Option<String>,
    /// Uma chave diferente que apareceu com o mesmo id: só vale depois que você aceitar.
    pub changed_key: Option<String>,
    pub last_activity: NetTime,
    pub unread: i32,
    /// O começo da última mensagem (para a lista de conversas).
    pub last_preview: Option<String>,
    /// Tem mensagem sua que ainda não chegou.
    pub has_pending: bool,
    pub friend: FriendState,
    /// A pessoa só apareceu aqui porque pediu amizade: não é conversa até alguém escrever.
    pub from_request: bool,
}

/// Uma mensagem de uma conversa privada, como fica guardada.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectRecord {
    pub id: u64,
    pub author: Uuid,
    pub time: NetTime,
    pub text: String,
    pub image: Option<DirectImage>,
    pub state: DirectState,
    pub delivered_at: Option<NetTime>,
    pub file: Option<ChatFile>,
    pub voice: Option<ChatVoice>,
    pub sticker: Option<ChatSticker>,
    pub friend: FriendAction,
    pub reply: Option<ChatReply>,
    pub forwarded: bool,
    /// (2.1.2) O texto foi mudado depois de mandado.
    pub edited: bool,
    /// (2.1.2) Numa mensagem sua: a pessoa já viu.
    pub read: bool,
    /// (2.1.2) Quem reagiu e com qual emoji.
    pub reactions: Vec<(Uuid, u8)>,
}

impl DirectRecord {
    pub fn new(id: u64, author: Uuid, time: NetTime, text: impl Into<String>) -> Self {
        Self {
            id,
            author,
            time,
            text: text.into(),
            image: None,
            state: DirectState::Pending,
            delivered_at: None,
            file: None,
            voice: None,
            sticker: None,
            friend: FriendAction::None,
            reply: None,
            forwarded: false,
            edited: false,
            read: false,
            reactions: Vec::new(),
        }
    }
}

// ───────────────────────── JSON (como o System.Text.Json) ─────────────────────────

fn opt_string(value: Option<&str>) -> String {
    value.map_or("null".into(), json::string)
}

fn opt_bytes(value: Option<&[u8]>) -> String {
    value.map_or("null".into(), |b| format!("\"{}\"", screenflow_security::b64::encode(b)))
}

fn opt_time(value: Option<NetTime>) -> String {
    value.map_or("null".into(), |t| format!("\"{}\"", t.to_json()))
}

pub(crate) fn file_json(file: &ChatFile) -> String {
    let addresses = file
        .addresses
        .as_ref()
        .map_or("null".into(), |a| format!("[{}]", a.iter().map(|x| json::string(x)).collect::<Vec<_>>().join(",")));
    format!(
        "{{\"Share\":{},\"Name\":{},\"Size\":{},\"Hash\":{},\"Key\":{},\"Port\":{},\"Kind\":{},\"Duration\":{},\"Addresses\":{addresses}}}",
        json::string(&file.share),
        json::string(&file.name),
        file.size,
        json::string(&file.hash),
        json::string(&file.key),
        file.port,
        file.kind,
        file.duration
    )
}

fn voice_json(voice: &ChatVoice) -> String {
    format!(
        "{{\"Id\":{},\"Size\":{},\"DurationMs\":{},\"Waveform\":{},\"Key\":{}}}",
        json::string(&voice.id),
        voice.size,
        voice.duration_ms,
        opt_bytes(Some(&voice.waveform)),
        opt_bytes(voice.key.as_deref())
    )
}

fn sticker_json(sticker: &ChatSticker) -> String {
    format!(
        "{{\"Id\":{},\"Size\":{},\"Width\":{},\"Height\":{},\"Animated\":{},\"AudioMs\":{},\"Name\":{},\"Key\":{}}}",
        json::string(&sticker.id),
        sticker.size,
        sticker.width,
        sticker.height,
        sticker.animated,
        sticker.audio_ms,
        json::string(&sticker.name),
        opt_bytes(sticker.key.as_deref())
    )
}

fn image_json(image: &DirectImage) -> String {
    format!(
        "{{\"BlobId\":{},\"Size\":{},\"Width\":{},\"Height\":{},\"Key\":{}}}",
        json::string(&image.blob_id),
        image.size,
        image.width,
        image.height,
        opt_bytes(Some(&image.key))
    )
}

fn guid(id: Uuid) -> String {
    format!("\"{}\"", id.hyphenated())
}

/// O JSON de uma mensagem guardada.
pub fn record_json(record: &DirectRecord) -> String {
    let mut json = format!(
        "{{\"Id\":{},\"Author\":{},\"Time\":{},\"Text\":{},\"Image\":{},\"State\":{},\"DeliveredAt\":{},\"File\":{},\"Voice\":{},\"Sticker\":{},\"Friend\":{}}}",
        record.id,
        guid(record.author),
        opt_time(Some(record.time)),
        json::string(&record.text),
        record.image.as_ref().map_or("null".into(), image_json),
        record.state as u8,
        opt_time(record.delivered_at),
        record.file.as_ref().map_or("null".into(), file_json),
        record.voice.as_ref().map_or("null".into(), voice_json),
        record.sticker.as_ref().map_or("null".into(), sticker_json),
        record.friend as u8
    );
    // Os campos de 2.0.4 só aparecem quando existem: o resto continua como a versão em C# escreve.
    let mut extra = String::new();
    if let Some(reply) = record.reply.as_ref().filter(|r| r.is_valid()) {
        extra.push_str(&format!(",\"Reply\":{}", reply_json(reply)));
    }
    if record.forwarded {
        extra.push_str(",\"Forwarded\":true");
    }
    if record.edited {
        extra.push_str(",\"Edited\":true");
    }
    if record.read {
        extra.push_str(",\"Read\":true");
    }
    if !record.reactions.is_empty() {
        let list: Vec<String> = record.reactions.iter().map(|(who, emoji)| format!("{}:{emoji}", who.simple())).collect();
        extra.push_str(&format!(",\"Reactions\":\"{}\"", list.join(",")));
    }
    json.insert_str(json.len() - 1, &extra);
    json
}

/// O JSON de uma lista de mensagens.
pub fn records_json<'a>(records: impl IntoIterator<Item = &'a DirectRecord>) -> String {
    format!("[{}]", records.into_iter().map(record_json).collect::<Vec<_>>().join(","))
}

/// O JSON de uma pessoa.
pub fn contact_json(contact: &DirectContact) -> String {
    format!(
        "{{\"Id\":{},\"Name\":{},\"Avatar\":{},\"IdentityKey\":{},\"ChangedKey\":{},\"LastActivity\":{},\"Unread\":{},\"LastPreview\":{},\"HasPending\":{},\"Friend\":{},\"FromRequest\":{}}}",
        guid(contact.id),
        json::string(&contact.name),
        opt_string(contact.avatar.as_deref()),
        opt_string(contact.identity_key.as_deref()),
        opt_string(contact.changed_key.as_deref()),
        opt_time(Some(contact.last_activity)),
        contact.unread,
        opt_string(contact.last_preview.as_deref()),
        contact.has_pending,
        contact.friend as u8,
        contact.from_request
    )
}

/// O JSON de uma lista de pessoas.
pub fn contacts_json<'a>(contacts: impl IntoIterator<Item = &'a DirectContact>) -> String {
    format!("[{}]", contacts.into_iter().map(contact_json).collect::<Vec<_>>().join(","))
}

fn time_field(object: &Map<String, Value>, key: &str) -> Read<Option<NetTime>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => NetTime::parse_json(s).map(Some).ok_or(Bad),
        _ => Err(Bad),
    }
}

fn read_image(object: &Map<String, Value>) -> Read<Option<DirectImage>> {
    let blob_id = string_field(object, "BlobId")?;
    let size = int_field::<i32>(object, "Size")?;
    let width = int_field::<i32>(object, "Width")?;
    let height = int_field::<i32>(object, "Height")?;
    let key = bytes_field(object, "Key")?;
    let (Some(blob_id), Some(key)) = (blob_id, key) else { return Ok(None) };
    Ok(Some(DirectImage { blob_id, size, width, height, key }))
}

fn read_record(object: &Map<String, Value>) -> Read<DirectRecord> {
    let state = match int_field::<i64>(object, "State")? {
        0 => DirectState::Pending,
        1 => DirectState::Sent,
        2 => DirectState::Delivered,
        3 => DirectState::Received,
        _ => return Err(Bad),
    };
    let friend = match int_field::<u8>(object, "Friend")? {
        0 => FriendAction::None,
        1 => FriendAction::Request,
        2 => FriendAction::Accept,
        3 => FriendAction::Remove,
        _ => return Err(Bad),
    };
    let nested = |key: &str| object_field(object, key);
    Ok(DirectRecord {
        id: u64_field(object, "Id")?,
        author: guid_field(object, "Author")?,
        time: time_field(object, "Time")?.unwrap_or(NetTime::MIN),
        text: string_field(object, "Text")?.unwrap_or_default(),
        image: match nested("Image")? {
            Some(o) => read_image(o)?,
            None => None,
        },
        state,
        delivered_at: time_field(object, "DeliveredAt")?,
        file: match nested("File")? {
            Some(o) => read_file(o)?,
            None => None,
        },
        voice: match nested("Voice")? {
            Some(o) => read_voice(o)?,
            None => None,
        },
        sticker: match nested("Sticker")? {
            Some(o) => read_sticker(o)?,
            None => None,
        },
        friend,
        reply: match nested("Reply")? {
            Some(o) => read_reply(o)?.filter(|r| r.is_valid()),
            None => None,
        },
        forwarded: object.get("Forwarded").and_then(Value::as_bool).unwrap_or(false),
        edited: object.get("Edited").and_then(Value::as_bool).unwrap_or(false),
        read: object.get("Read").and_then(Value::as_bool).unwrap_or(false),
        reactions: object
            .get("Reactions")
            .and_then(Value::as_str)
            .map(|list| list.split(',').filter_map(|one| one.split_once(':')).filter_map(|(who, emoji)| Some((Uuid::parse_str(who).ok()?, emoji.parse().ok()?))).collect())
            .unwrap_or_default(),
    })
}

/// Lê uma mensagem guardada (`None`: não é JSON de mensagem).
pub fn parse_record(data: &[u8]) -> Option<DirectRecord> {
    match serde_json::from_slice::<Value>(data).ok()? {
        Value::Object(object) => read_record(&object).ok(),
        _ => None,
    }
}

fn read_contact(object: &Map<String, Value>) -> Read<DirectContact> {
    let friend = int_field::<i32>(object, "Friend")?;
    Ok(DirectContact {
        id: guid_field(object, "Id")?,
        name: text::clean_name(string_field(object, "Name")?.as_deref()),
        avatar: string_field(object, "Avatar")?,
        identity_key: string_field(object, "IdentityKey")?,
        changed_key: string_field(object, "ChangedKey")?,
        last_activity: time_field(object, "LastActivity")?.unwrap_or(NetTime::MIN),
        unread: int_field::<i32>(object, "Unread")?,
        last_preview: string_field(object, "LastPreview")?,
        has_pending: bool_field(object, "HasPending")?,
        // Um valor que não existe vira "nenhuma" (como o Enum.IsDefined do C#).
        friend: FriendState::from_value(friend as i64).unwrap_or_default(),
        from_request: bool_field(object, "FromRequest")?,
    })
}

/// Lê a lista de pessoas (`None`: o JSON não é uma lista de pessoas; nada abre, como no C#).
pub fn parse_contacts(data: &[u8]) -> Option<Vec<DirectContact>> {
    match serde_json::from_slice::<Value>(data).ok()? {
        Value::Null => Some(Vec::new()),
        Value::Array(items) => {
            let mut list = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Object(object) => list.push(read_contact(&object).ok()?),
                    // Um item nulo quebra a versão em C#; aqui ele só fica de fora.
                    Value::Null => {}
                    _ => return None,
                }
            }
            Some(list)
        }
        _ => None,
    }
}

// ───────────────────────── A pasta ─────────────────────────

struct History {
    log: EncryptedLog,
    appended: u64,
}

/// As conversas privadas guardadas. Use sempre da mesma thread (o `DirectChat` é quem mexe).
pub struct DirectStore {
    folder: PathBuf,
    key: Zeroizing<Vec<u8>>,
    contacts_log: EncryptedLog,
    contacts: DotnetDict<Uuid, DirectContact>,
    histories: HashMap<Uuid, History>,
    /// O último erro de gravação ou leitura (o C# só registra no log).
    pub last_error: Option<String>,
}

impl DirectStore {
    pub fn new(folder: impl Into<PathBuf>, key: &[u8]) -> Result<Self, String> {
        if key.len() != 32 {
            return Err("A chave das conversas precisa ter 32 bytes.".into());
        }
        let folder = folder.into();
        let contacts_log = EncryptedLog::new(folder.join("contacts.dat"), key).map_err(str::to_string)?;
        let mut store = Self {
            folder,
            key: Zeroizing::new(key.to_vec()),
            contacts_log,
            contacts: DotnetDict::new(),
            histories: HashMap::new(),
            last_error: None,
        };
        store.load_contacts();
        Ok(store)
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// As pessoas, da conversa mais recente para a mais antiga.
    pub fn contacts(&self) -> Vec<&DirectContact> {
        let mut list: Vec<&DirectContact> = self.contacts.values().collect();
        list.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
        list
    }

    /// As pessoas na ordem em que estão guardadas.
    pub fn all(&self) -> impl Iterator<Item = &DirectContact> {
        self.contacts.values()
    }

    pub fn len(&self) -> usize {
        self.contacts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.contacts.is_empty()
    }

    pub fn find(&self, id: Uuid) -> Option<&DirectContact> {
        self.contacts.get(&id)
    }

    pub fn find_mut(&mut self, id: Uuid) -> Option<&mut DirectContact> {
        self.contacts.get_mut(&id)
    }

    /// Mensagens não lidas, somando todas as conversas.
    pub fn unread(&self) -> i64 {
        self.contacts.values().map(|c| c.unread as i64).sum()
    }

    /// A pessoa (cria se ainda não tem conversa com ela, com a última atividade em `now`). Com [`MAX_CONTACTS`]
    /// conversas, só abre uma nova com `evict` (sai a mais antiga, primeiro as que não são amigos); uma mensagem de
    /// alguém novo não apaga nenhuma conversa sua (`None`).
    pub fn upsert(&mut self, id: Uuid, name: &str, evict: bool, now: NetTime) -> Option<&mut DirectContact> {
        if !self.contacts.contains_key(&id) {
            if self.contacts.len() >= MAX_CONTACTS {
                if !evict {
                    return None;
                }
                let oldest = self
                    .contacts
                    .values()
                    .min_by(|a, b| {
                        let rank = |c: &DirectContact| u8::from(c.friend.is_friend_or_pending());
                        rank(a).cmp(&rank(b)).then(a.last_activity.cmp(&b.last_activity))
                    })
                    .map(|c| c.id)?;
                self.remove_locked(oldest);
            }
            self.contacts.insert(id, DirectContact { id, name: name.to_string(), last_activity: now, ..DirectContact::default() });
        }
        let contact = self.contacts.get_mut(&id)?;
        if !name.is_empty() {
            contact.name = name.to_string();
        }
        Some(contact)
    }

    /// As últimas `max` mensagens da conversa, cada uma no estado mais novo.
    pub fn load(&mut self, peer: Uuid, max: usize) -> Vec<DirectRecord> {
        // Só o fim do histórico: o começo de uma conversa longa não aparece, e ler ele atrasava a tela.
        let records = self.history(peer).ok().and_then(|h| h.log.read_all(HISTORY_KEEP).ok()).unwrap_or_default();
        let mut latest: DotnetDict<(Uuid, u64), DirectRecord> = DotnetDict::new();
        for record in records.iter().filter_map(|r| parse_record(r)) {
            latest.insert((record.author, record.id), record);
        }
        let mut list: Vec<DirectRecord> = latest.values().cloned().collect();
        list.sort_by_key(|r| r.time);
        let skip = list.len().saturating_sub(max);
        list.split_off(skip)
    }

    /// Guarda uma mensagem (ou o estado novo dela).
    pub fn append(&mut self, peer: Uuid, record: &DirectRecord) {
        let data = record_json(record);
        let result = (|| -> io::Result<()> {
            let history = self.history(peer).map_err(io::Error::other)?;
            history.log.append(data.as_bytes())?;
            history.appended += 1;
            if history.appended.is_multiple_of(COMPACT_EVERY) && history.log.len() > HISTORY_MAX_BYTES {
                let kept = history.log.read_all(HISTORY_KEEP)?;
                history.log.rewrite(kept.iter().map(Vec::as_slice))?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.last_error = Some(format!("Mensagem não guardada no histórico: {error}"));
        }
    }

    /// Apaga a conversa deste PC (a pessoa continua com a dela).
    pub fn remove(&mut self, peer: Uuid) {
        self.remove_locked(peer);
        self.save_contacts();
    }

    /// (2.1.2) Tira uma mensagem do histórico (todas as linhas dela).
    pub fn erase(&mut self, peer: Uuid, author: Uuid, id: u64) {
        let result = (|| -> io::Result<()> {
            let history = self.history(peer).map_err(io::Error::other)?;
            let mut kept = history.log.read_all(usize::MAX)?;
            kept.retain(|record| !parse_record(record).is_some_and(|r| r.author == author && r.id == id));
            history.log.rewrite(kept.iter().map(Vec::as_slice))
        })();
        if let Err(error) = result {
            crate::log::warn(&format!("A mensagem apagada não saiu do histórico: {error}"));
        }
    }

    /// Apaga só as mensagens da conversa, mantendo a pessoa (para quem é amigo).
    pub fn clear_history(&mut self, peer: Uuid) {
        self.delete_history(peer);
    }

    pub fn save_contacts(&mut self) {
        let data = contacts_json(self.contacts.values());
        if let Err(error) = self.contacts_log.rewrite([data.as_bytes()]) {
            self.last_error = Some(format!("A lista de conversas não foi gravada: {error}"));
        }
    }

    fn remove_locked(&mut self, peer: Uuid) {
        self.contacts.remove(&peer);
        self.delete_history(peer);
    }

    fn delete_history(&mut self, peer: Uuid) {
        match self.histories.remove(&peer) {
            Some(history) => {
                let _ = history.log.delete();
            }
            None => {
                let _ = std::fs::remove_file(self.history_path(peer));
            }
        }
    }

    fn history(&mut self, peer: Uuid) -> Result<&mut History, String> {
        if !self.histories.contains_key(&peer) {
            let log = EncryptedLog::new(self.history_path(peer), &self.key).map_err(str::to_string)?;
            self.histories.insert(peer, History { log, appended: 0 });
        }
        Ok(self.histories.get_mut(&peer).unwrap())
    }

    fn history_path(&self, peer: Uuid) -> PathBuf {
        self.folder.join(format!("{}.history", peer.simple()))
    }

    fn load_contacts(&mut self) {
        let records = match self.contacts_log.read_all(1) {
            Ok(records) => records,
            Err(error) => {
                self.last_error = Some(format!("A lista de conversas não abriu: {error}"));
                return;
            }
        };
        let Some(data) = records.first() else { return };
        let Some(list) = parse_contacts(data) else {
            self.last_error = Some("A lista de conversas não abriu: JSON inválido.".into());
            return;
        };
        for mut contact in list {
            if contact.id.is_nil() || self.contacts.contains_key(&contact.id) {
                continue;
            }
            if contact.identity_key.is_some() && !DirectIdentity::is_valid_public_key(contact.identity_key.as_deref()) {
                contact.identity_key = None;
            }
            if contact.changed_key.is_some() && !DirectIdentity::is_valid_public_key(contact.changed_key.as_deref()) {
                contact.changed_key = None;
            }
            contact.unread = contact.unread.max(0);
            // Pedido recusado ou cancelado que nunca virou conversa: não precisa ficar guardado.
            if contact.from_request && contact.friend == FriendState::None && contact.last_preview.is_none() && !contact.has_pending {
                self.remove_locked(contact.id);
                continue;
            }
            self.contacts.insert(contact.id, contact);
            if self.contacts.len() >= MAX_CONTACTS {
                break;
            }
        }
    }
}
