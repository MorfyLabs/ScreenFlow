//! (1.8.0) A central de notificações, como a versão em C# (`ScreenFlow.Core.Notifications`): o histórico de tudo que
//! avisou (mensagens, menções, amizades, pedidos, chamadas, arquivos, versões), o arquivo cifrado onde ele fica, a
//! prévia do texto, a hora relativa e o limite de som e de pop-up. O JSON de cada aviso sai igual ao do
//! `System.Text.Json`, então o histórico gravado por uma versão abre na outra.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chrono::{Datelike, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Timelike};
use screenflow_security::encrypted_log::EncryptedLog;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::json;
use crate::net_time::{NetTime, MAX_TICKS, TICKS_PER_SECOND, UNIX_EPOCH_TICKS};
use crate::stj::{self, Bad, Read};
use crate::text;

const TICKS_PER_MINUTE: i64 = 60 * TICKS_PER_SECOND;
const TICKS_PER_HOUR: i64 = 60 * TICKS_PER_MINUTE;
const TICKS_PER_DAY: i64 = 24 * TICKS_PER_HOUR;

/// O tipo de um aviso. Guarda o número do enum do C#: um valor fora da lista (arquivo mexido) continua valendo e é
/// escrito como número, como o `JsonStringEnumConverter` faz.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NotificationKind(pub i32);

impl NotificationKind {
    pub const DIRECT_MESSAGE: Self = Self(0);
    pub const CHANNEL_MESSAGE: Self = Self(1);
    /// Mensagem de canal que cita você.
    pub const MENTION: Self = Self(2);
    pub const FRIEND_REQUEST: Self = Self(3);
    pub const FRIEND_ACCEPTED: Self = Self(4);
    /// Alguém pediu para controlar este PC (crítico: espera resposta).
    pub const REMOTE_CONTROL_REQUEST: Self = Self(5);
    /// Chamada tocando (crítico: espera resposta).
    pub const INCOMING_CALL: Self = Self(6);
    pub const MISSED_CALL: Self = Self(7);
    pub const PERSON_LIVE: Self = Self(8);
    pub const FILE_RECEIVED: Self = Self(9);
    pub const UPDATE: Self = Self(10);
    pub const SYSTEM: Self = Self(11);

    const NAMES: [&'static str; 12] = [
        "DirectMessage",
        "ChannelMessage",
        "Mention",
        "FriendRequest",
        "FriendAccepted",
        "RemoteControlRequest",
        "IncomingCall",
        "MissedCall",
        "PersonLive",
        "FileReceived",
        "Update",
        "System",
    ];

    pub fn name(self) -> Option<&'static str> {
        usize::try_from(self.0).ok().and_then(|i| Self::NAMES.get(i).copied())
    }

    /// Pedido que espera resposta: controle remoto e chamada.
    pub fn is_critical(self) -> bool {
        self == Self::REMOTE_CONTROL_REQUEST || self == Self::INCOMING_CALL
    }

    /// Avisos que dizem respeito ao estado de agora (versão nova, firewall) não são guardados no disco.
    pub fn is_persistent(self) -> bool {
        self != Self::UPDATE && self != Self::SYSTEM
    }
}

/// Para onde um aviso leva quando se clica nele (o número do enum do C#).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NotificationTargetType(pub i32);

impl NotificationTargetType {
    /// Só informa (ou quem criou o aviso guarda uma ação própria).
    pub const NONE: Self = Self(0);
    /// Conversa privada com `peer_id`.
    pub const DIRECT: Self = Self(1);
    /// Canal de texto (`server_id` nulo: a sala da rede).
    pub const CHANNEL: Self = Self(2);
    /// A aba Pendente dos amigos.
    pub const FRIENDS: Self = Self(3);
    pub const REMOTE_CONTROL: Self = Self(4);
    pub const CALL: Self = Self(5);
    /// A tela de Atualizações.
    pub const UPDATES: Self = Self(6);

    const NAMES: [&'static str; 7] = ["None", "Direct", "Channel", "Friends", "RemoteControl", "Call", "Updates"];

    pub fn name(self) -> Option<&'static str> {
        usize::try_from(self.0).ok().and_then(|i| Self::NAMES.get(i).copied())
    }
}

/// Um destino (conversa, canal...) sem o resto do aviso: serve para marcar como lidas as notificações dele.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NotificationTarget {
    pub kind: NotificationTargetType,
    pub peer_id: Option<Uuid>,
    pub server_id: Option<Uuid>,
    pub channel: Option<String>,
}

impl NotificationTarget {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn direct(peer: Uuid) -> Self {
        Self { kind: NotificationTargetType::DIRECT, peer_id: Some(peer), ..Self::default() }
    }

    pub fn channel_of(server: Option<Uuid>, channel: Option<&str>) -> Self {
        Self { kind: NotificationTargetType::CHANNEL, server_id: server, channel: channel.map(str::to_owned), ..Self::default() }
    }

    pub fn friends() -> Self {
        Self { kind: NotificationTargetType::FRIENDS, ..Self::default() }
    }

    /// Mesmo lugar (canal: sem diferenciar maiúsculas; sem canal nos dois: o servidor todo).
    pub fn same_destination(&self, other: &NotificationTarget) -> bool {
        self.kind == other.kind
            && self.kind != NotificationTargetType::NONE
            && self.peer_id == other.peer_id
            && self.server_id == other.server_id
            && equals_ordinal_ignore_case(self.channel.as_deref().unwrap_or(""), other.channel.as_deref().unwrap_or(""))
    }
}

/// `string.Equals(a, b, OrdinalIgnoreCase)`: letra a letra, pela maiúscula simples.
fn equals_ordinal_ignore_case(a: &str, b: &str) -> bool {
    a == b || (text::utf16_len(a) == text::utf16_len(b) && text::upper_invariant(a) == text::upper_invariant(b))
}

/// Um aviso guardado na central. Só a prévia do texto vai aqui (nunca a mensagem inteira) e, com a opção de
/// privacidade ligada, nem ela. A central trabalha com cópias: mexer num valor devolvido não muda a central.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationRecord {
    /// Identificador de origem (ex.: "dm:{conversa}:{mensagem}"). Dois avisos com o mesmo Id são o mesmo aviso.
    pub id: String,
    pub kind: NotificationKind,
    pub title: String,
    /// A prévia (ou o texto curto do aviso).
    pub body: String,
    pub sender_name: Option<String>,
    pub sender_id: Option<Uuid>,
    /// Quando o aviso chegou, em ticks UTC (o `DateTime` do C#); no agrupamento, a da mensagem mais recente.
    pub time: i64,
    pub read: bool,
    pub target_type: NotificationTargetType,
    pub peer_id: Option<Uuid>,
    pub server_id: Option<Uuid>,
    pub channel: Option<String>,
    /// Avisos com a mesma chave (e ainda não lidos) viram uma entrada só, com contador.
    pub group_key: Option<String>,
    /// Pedido que espera resposta (controle remoto, chamada): nunca é limitado nem apagado enquanto pendente.
    pub critical: bool,
    /// Quantos avisos esta entrada representa (agrupamento).
    pub count: i32,
    /// Um aviso crítico que deixou de estar pendente (atendido, recusado, cancelado, expirado).
    pub resolved: bool,
}

impl Default for NotificationRecord {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: NotificationKind::DIRECT_MESSAGE,
            title: String::new(),
            body: String::new(),
            sender_name: None,
            sender_id: None,
            time: NetTime::now().utc_ticks,
            read: false,
            target_type: NotificationTargetType::NONE,
            peer_id: None,
            server_id: None,
            channel: None,
            group_key: None,
            critical: false,
            count: 1,
            resolved: false,
        }
    }
}

impl NotificationRecord {
    pub fn target(&self) -> NotificationTarget {
        NotificationTarget { kind: self.target_type, peer_id: self.peer_id, server_id: self.server_id, channel: self.channel.clone() }
    }

    pub fn set_target(&mut self, target: NotificationTarget) {
        self.target_type = target.kind;
        self.peer_id = target.peer_id;
        self.server_id = target.server_id;
        self.channel = target.channel;
    }

    /// Crítico e ainda esperando resposta.
    pub fn is_pending_critical(&self) -> bool {
        self.critical && !self.resolved
    }

    /// O JSON como o `System.Text.Json` escreve a classe do C# (mesma ordem dos campos).
    pub fn to_json(&self) -> String {
        let guid = |g: Option<Uuid>| g.map_or("null".to_owned(), |g| format!("\"{}\"", g.hyphenated()));
        let opt = |s: &Option<String>| s.as_deref().map_or("null".to_owned(), json::string);
        let kind = self.kind.name().map_or(self.kind.0.to_string(), |n| format!("\"{n}\""));
        let target = self.target_type.name().map_or(self.target_type.0.to_string(), |n| format!("\"{n}\""));
        format!(
            "{{\"Id\":{},\"Kind\":{},\"Title\":{},\"Body\":{},\"SenderName\":{},\"SenderId\":{},\"Time\":\"{}\",\"Read\":{},\"TargetType\":{},\"PeerId\":{},\"ServerId\":{},\"Channel\":{},\"GroupKey\":{},\"Critical\":{},\"Count\":{},\"Resolved\":{}}}",
            json::string(&self.id),
            kind,
            json::string(&self.title),
            json::string(&self.body),
            opt(&self.sender_name),
            guid(self.sender_id),
            utc_json(self.time),
            self.read,
            target,
            guid(self.peer_id),
            guid(self.server_id),
            opt(&self.channel),
            opt(&self.group_key),
            self.critical,
            self.count,
            self.resolved
        )
    }

    /// Lê um aviso guardado como o `System.Text.Json` lê a classe do C#. `None`: o registro é ignorado (`null`, tipo
    /// errado, hora fora do formato). Sem `Time`, vale `now` (no C#, `DateTime.UtcNow` na hora de ler). Um texto nulo
    /// vira vazio (a central faz o mesmo ao limpar o aviso).
    pub fn parse_json(data: &[u8], now: i64) -> Option<Self> {
        let value: Value = serde_json::from_slice(data).ok()?;
        let Value::Object(object) = value else { return None };
        read_record(&object, now).ok()
    }
}

fn read_record(object: &Map<String, Value>, now: i64) -> Read<NotificationRecord> {
    let enum_field = |key: &str, names: &[&str]| -> Read<i32> {
        match object.get(key) {
            None => Ok(0),
            Some(value) => {
                let named: Vec<(&str, i64)> = names.iter().enumerate().map(|(i, n)| (*n, i as i64)).collect();
                Ok(stj::enum_value(value, &named, i32::MIN as i64, i32::MAX as i64)? as i32)
            }
        }
    };
    let guid = |key: &str| -> Read<Option<Uuid>> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(_) => stj::guid_field(object, key).map(Some),
        }
    };
    let time = match object.get("Time") {
        None => now,
        Some(Value::String(s)) => parse_datetime(s).ok_or(Bad)?,
        Some(_) => return Err(Bad),
    };
    Ok(NotificationRecord {
        id: stj::string_field(object, "Id")?.unwrap_or_default(),
        kind: NotificationKind(enum_field("Kind", &NotificationKind::NAMES)?),
        title: stj::string_field(object, "Title")?.unwrap_or_default(),
        body: stj::string_field(object, "Body")?.unwrap_or_default(),
        sender_name: stj::string_field(object, "SenderName")?,
        sender_id: guid("SenderId")?,
        time,
        read: stj::bool_field(object, "Read")?,
        target_type: NotificationTargetType(enum_field("TargetType", &NotificationTargetType::NAMES)?),
        peer_id: guid("PeerId")?,
        server_id: guid("ServerId")?,
        channel: stj::string_field(object, "Channel")?,
        group_key: stj::string_field(object, "GroupKey")?,
        critical: stj::bool_field(object, "Critical")?,
        count: if object.contains_key("Count") { stj::int_field::<i32>(object, "Count")? } else { 1 },
        resolved: stj::bool_field(object, "Resolved")?,
    })
}

/// Um `DateTime` em UTC como o `System.Text.Json` escreve: `2026-10-26T07:33:20.1234567Z`, sem zeros no fim da fração.
pub fn utc_json(ticks: i64) -> String {
    let text = NetTime { utc_ticks: ticks.clamp(0, MAX_TICKS), offset_minutes: 0 }.to_json();
    format!("{}Z", text.strip_suffix("+00:00").unwrap_or(&text))
}

/// Lê um `DateTime` e devolve os ticks em UTC (o que a central faz com `ToUniversalTime`): com `Z` ou com fuso, o
/// instante; sem fuso, a hora vale como hora deste computador. A versão em C# ordena o arquivo pela hora antes de
/// converter; como ela sempre grava com `Z`, isso só muda algo num arquivo mexido à mão com fusos misturados.
pub fn parse_datetime(text: &str) -> Option<i64> {
    let parsed = NetTime::parse_json(text)?;
    let b = text.as_bytes();
    let zoned = b.last() == Some(&b'Z') || (b.len() > 16 && matches!(b[b.len() - 6], b'+' | b'-') && b[b.len() - 3] == b':');
    if zoned { Some(parsed.utc_ticks) } else { local_to_utc(parsed.utc_ticks) }
}

fn naive_of(ticks: i64) -> NaiveDateTime {
    let start = NaiveDate::from_ymd_opt(1, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
    start + chrono::Duration::seconds(ticks.div_euclid(TICKS_PER_SECOND))
}

fn local_to_utc(local_ticks: i64) -> Option<i64> {
    let naive = naive_of(local_ticks);
    let offset = match chrono::Local.offset_from_local_datetime(&naive) {
        LocalResult::Single(o) | LocalResult::Ambiguous(_, o) => o,
        LocalResult::None => chrono::Local.offset_from_utc_datetime(&naive),
    };
    let utc = local_ticks - offset.local_minus_utc() as i64 * TICKS_PER_SECOND;
    Some(utc.clamp(0, MAX_TICKS))
}

/// (Pública para a tela mostrar a hora dos avisos no fuso do computador.)
pub fn utc_to_local(utc_ticks: i64) -> i64 {
    let naive = naive_of(utc_ticks);
    let offset = chrono::Local.offset_from_utc_datetime(&naive);
    (utc_ticks + offset.local_minus_utc() as i64 * TICKS_PER_SECOND).clamp(0, MAX_TICKS)
}

/// O que aconteceu com um aviso postado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationPostOutcome {
    /// Entrada nova.
    Added,
    /// Entrou numa entrada que já existia (mesma conversa): o contador subiu e a prévia é a mais recente.
    Grouped,
    /// Mesmo Id com texto diferente: a entrada foi trocada e voltou a ser não lida.
    Updated,
    /// Já tinha esse Id (aviso repetido): nada mudou.
    Duplicate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationPostResult {
    pub outcome: NotificationPostOutcome,
    pub record: Option<NotificationRecord>,
}

impl NotificationPostResult {
    /// Vale mostrar som ou pop-up para este aviso (não era repetido).
    pub fn is_new(&self) -> bool {
        self.outcome != NotificationPostOutcome::Duplicate
    }

    fn duplicate() -> Self {
        Self { outcome: NotificationPostOutcome::Duplicate, record: None }
    }
}

/// O aviso não tem Id (`ArgumentException` no C#).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MissingId;

impl std::fmt::Display for MissingId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("O aviso precisa de um Id.")
    }
}

impl std::error::Error for MissingId {}

pub const DEFAULT_MAX_ENTRIES: usize = 500;
const MAX_SEEN_IDS: usize = 2000;
const MAX_TITLE: usize = 120;
const MAX_BODY: usize = 240;
const MAX_NAME: usize = 80;

type Listener = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Inner {
    /// Mais novo primeiro.
    items: Vec<NotificationRecord>,
    seen: HashSet<String>,
    seen_order: VecDeque<String>,
}

/// A central de notificações. Pode ser usada de qualquer thread. Limite de som e de pop-up nunca descarta um aviso
/// daqui: o registro sempre entra e conta nas não lidas.
pub struct NotificationCenter {
    max: usize,
    inner: Mutex<Inner>,
    listeners: Mutex<Vec<(u64, Listener)>>,
    next_listener: Mutex<u64>,
}

impl Default for NotificationCenter {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_ENTRIES)
    }
}

impl NotificationCenter {
    pub fn new(max_entries: usize) -> Self {
        Self { max: max_entries.max(1), inner: Mutex::default(), listeners: Mutex::default(), next_listener: Mutex::new(0) }
    }

    pub fn max_entries(&self) -> usize {
        self.max
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Algo mudou (entrou, foi lido, saiu...). Chamado de qualquer thread, fora do bloqueio da central. Devolve o
    /// número para `unsubscribe`.
    pub fn subscribe(&self, listener: impl Fn() + Send + Sync + 'static) -> u64 {
        let mut next = self.next_listener.lock().unwrap_or_else(|e| e.into_inner());
        *next += 1;
        self.listeners.lock().unwrap_or_else(|e| e.into_inner()).push((*next, Arc::new(listener)));
        *next
    }

    pub fn unsubscribe(&self, id: u64) {
        self.listeners.lock().unwrap_or_else(|e| e.into_inner()).retain(|(i, _)| *i != id);
    }

    fn changed(&self) {
        let listeners: Vec<Listener> = self.listeners.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(_, l)| l.clone()).collect();
        for listener in listeners {
            listener();
        }
    }

    pub fn len(&self) -> usize {
        self.lock().items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Total de avisos não lidos (um grupo de 5 mensagens conta 5).
    pub fn unread_count(&self) -> i32 {
        sum_counts(self.lock().items.iter().filter(|n| !n.read))
    }

    /// Entradas não lidas (um grupo conta 1).
    pub fn unread_entries(&self) -> usize {
        self.lock().items.iter().filter(|n| !n.read).count()
    }

    /// Não lidas de um destino (uma conversa, um canal).
    pub fn unread_for(&self, target: &NotificationTarget) -> i32 {
        sum_counts(self.lock().items.iter().filter(|n| !n.read && n.target().same_destination(target)))
    }

    /// Cópias das entradas, da mais nova para a mais antiga.
    pub fn snapshot(&self) -> Vec<NotificationRecord> {
        self.lock().items.clone()
    }

    pub fn get(&self, id: &str) -> Option<NotificationRecord> {
        self.lock().items.iter().find(|n| n.id == id).cloned()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.lock().items.iter().any(|n| n.id == id)
    }

    /// Carrega o que estava guardado (avisa só depois). Entradas repetidas e acima do limite ficam de fora; um pedido
    /// crítico antigo não está mais pendente (o app fechou), então volta resolvido.
    pub fn load(&self, stored: impl IntoIterator<Item = NotificationRecord>) {
        let mut stored: Vec<NotificationRecord> = stored.into_iter().collect();
        // `OrderByDescending` é estável: empates ficam na ordem em que vieram.
        stored.sort_by_key(|n| std::cmp::Reverse(n.time));
        {
            let mut inner = self.lock();
            inner.items.clear();
            inner.seen.clear();
            inner.seen_order.clear();
            for raw in stored {
                let Some(mut item) = clean(raw) else { continue };
                if inner.items.iter().any(|n| n.id == item.id) {
                    continue;
                }
                if item.critical && !item.resolved {
                    item.resolved = true;
                    item.read = true;
                }
                let id = item.id.clone();
                inner.items.push(item);
                remember_seen(&mut inner, id);
            }
            self.trim(&mut inner);
        }
        self.changed();
    }

    /// Publica um aviso. Mesmo Id: repetido (ignora) ou atualizado. Com `group_key` igual ao de uma entrada ainda não
    /// lida, vira parte dela. Sempre entra no histórico, exceto o repetido.
    pub fn post(&self, record: NotificationRecord) -> Result<NotificationPostResult, MissingId> {
        let item = clean(record).ok_or(MissingId)?;
        let result;
        {
            let mut inner = self.lock();
            if let Some(existing) = inner.items.iter().position(|n| n.id == item.id) {
                let old = &inner.items[existing];
                if old.group_key.is_some()
                    || (old.title == item.title && old.body == item.body && old.kind == item.kind && old.resolved == item.resolved)
                {
                    return Ok(NotificationPostResult::duplicate());
                }
                inner.items.remove(existing);
                inner.items.insert(0, item.clone());
                result = NotificationPostResult { outcome: NotificationPostOutcome::Updated, record: Some(item.clone()) };
            } else if inner.seen.contains(&item.id) {
                return Ok(NotificationPostResult::duplicate());
            } else if let Some(group) = find_group(&inner, &item) {
                let mut entry = inner.items.remove(group);
                entry.count = ((entry.count as i64 + item.count as i64).min((i32::MAX / 2) as i64)) as i32;
                entry.title = item.title.clone();
                entry.body = item.body.clone();
                if item.sender_name.is_some() {
                    entry.sender_name = item.sender_name.clone();
                }
                if item.sender_id.is_some() {
                    entry.sender_id = item.sender_id;
                }
                entry.time = entry.time.max(item.time);
                entry.read = false;
                inner.items.insert(0, entry.clone());
                remember_seen(&mut inner, item.id.clone());
                result = NotificationPostResult { outcome: NotificationPostOutcome::Grouped, record: Some(entry) };
            } else {
                inner.items.insert(0, item.clone());
                result = NotificationPostResult { outcome: NotificationPostOutcome::Added, record: Some(item.clone()) };
            }
            remember_seen(&mut inner, item.id);
            self.trim(&mut inner);
        }
        self.changed();
        Ok(result)
    }

    pub fn mark_read(&self, id: &str) -> bool {
        {
            let mut inner = self.lock();
            match inner.items.iter_mut().find(|n| n.id == id) {
                Some(item) if !item.read => item.read = true,
                _ => return false,
            }
        }
        self.changed();
        true
    }

    /// Abrir a conversa (ou o canal) marca como lidas as notificações dela. Devolve quantas entradas mudaram.
    pub fn mark_read_by_target(&self, target: &NotificationTarget) -> usize {
        let mut changed = 0;
        for item in self.lock().items.iter_mut() {
            if item.read || !item.target().same_destination(target) {
                continue;
            }
            item.read = true;
            changed += 1;
        }
        if changed > 0 {
            self.changed();
        }
        changed
    }

    pub fn mark_all_read(&self) -> usize {
        let mut changed = 0;
        for item in self.lock().items.iter_mut().filter(|n| !n.read) {
            item.read = true;
            changed += 1;
        }
        if changed > 0 {
            self.changed();
        }
        changed
    }

    /// Tira um aviso (a pessoa dispensou, ou o aviso perdeu o sentido). Pode publicar o mesmo Id depois.
    pub fn remove(&self, id: &str) -> bool {
        {
            let mut inner = self.lock();
            let Some(index) = inner.items.iter().position(|n| n.id == id) else { return false };
            inner.items.remove(index);
            inner.seen.remove(id);
        }
        self.changed();
        true
    }

    /// Limpa tudo, menos os pedidos críticos ainda pendentes (`keep_pending_critical`).
    pub fn clear(&self, keep_pending_critical: bool) -> usize {
        let removed;
        {
            let mut inner = self.lock();
            let before = inner.items.len();
            inner.items.retain(|n| keep_pending_critical && n.is_pending_critical());
            removed = before - inner.items.len();
            inner.seen.clear();
            inner.seen_order.clear();
            let ids: Vec<String> = inner.items.iter().map(|n| n.id.clone()).collect();
            for id in ids {
                remember_seen(&mut inner, id);
            }
        }
        if removed > 0 {
            self.changed();
        }
        removed
    }

    /// Um pedido crítico deixou de estar pendente (a chamada foi atendida, o controle foi liberado ou negado, o pedido
    /// expirou): fica no histórico como lido e passa a poder ser apagado.
    pub fn resolve(&self, id: &str, body: Option<&str>) -> bool {
        {
            let mut inner = self.lock();
            match inner.items.iter_mut().find(|n| n.id == id) {
                Some(item) if !item.resolved => {
                    item.resolved = true;
                    item.read = true;
                    if let Some(body) = body {
                        item.body = cut(body, MAX_BODY);
                    }
                }
                _ => return false,
            }
        }
        self.changed();
        true
    }

    /// Passou do limite: sai o mais antigo, menos pedido crítico pendente.
    fn trim(&self, inner: &mut Inner) {
        while inner.items.len() > self.max {
            let Some(index) = inner.items.iter().rposition(|n| !n.is_pending_critical()) else { return };
            let removed = inner.items.remove(index);
            inner.seen.remove(&removed.id);
        }
    }
}

/// O `Sum` do C# (estoura com erro; com contadores limitados a `int.MaxValue / 2` por entrada, satura aqui).
fn sum_counts<'a>(items: impl Iterator<Item = &'a NotificationRecord>) -> i32 {
    items.fold(0i32, |total, n| total.saturating_add(n.count))
}

fn find_group(inner: &Inner, item: &NotificationRecord) -> Option<usize> {
    let key = item.group_key.as_ref()?;
    if item.critical {
        return None;
    }
    inner.items.iter().position(|n| !n.read && !n.critical && n.group_key.as_ref() == Some(key))
}

fn remember_seen(inner: &mut Inner, id: String) {
    if !inner.seen.insert(id.clone()) {
        return;
    }
    inner.seen_order.push_back(id);
    while inner.seen_order.len() > MAX_SEEN_IDS {
        let Some(old) = inner.seen_order.pop_front() else { break };
        if !inner.items.iter().any(|n| n.id == old) {
            inner.seen.remove(&old);
        }
    }
}

fn clean(source: NotificationRecord) -> Option<NotificationRecord> {
    if text::is_null_or_white_space(Some(&source.id)) {
        return None;
    }
    let mut item = source;
    item.id = cut(text::trim(&item.id), 160);
    item.title = cut(&item.title, MAX_TITLE);
    item.body = cut(&item.body, MAX_BODY);
    item.sender_name = item.sender_name.map(|s| cut(&s, MAX_NAME));
    item.channel = item.channel.map(|s| cut(&s, MAX_NAME));
    item.group_key = if text::is_null_or_white_space(item.group_key.as_deref()) { None } else { item.group_key.map(|s| cut(&s, 200)) };
    item.count = item.count.max(1);
    if item.kind.is_critical() {
        item.critical = true;
    }
    if item.resolved {
        item.read = true;
    }
    Some(item)
}

/// Corta em `max` unidades UTF-16 sem partir um emoji, com "…" no fim.
fn cut(value: &str, max: usize) -> String {
    if text::utf16_len(value) <= max {
        return value.to_owned();
    }
    format!("{}…", text::truncate(value, max))
}

/// O histórico da central num arquivo cifrado (AES-256-GCM, a chave `NotificationHistoryKey` das configurações). Cada
/// gravação troca o arquivo inteiro de uma vez, então um corte no meio não deixa metade. Arquivo corrompido, de outra
/// chave ou cortado nunca derruba: o que não abre é ignorado.
pub struct NotificationStore {
    log: EncryptedLog,
    clock: Box<dyn Fn() -> i64 + Send + Sync>,
    warning: Mutex<Option<String>>,
}

impl NotificationStore {
    pub const FILE_NAME: &'static str = "notificacoes.history";

    pub fn new(path: impl Into<PathBuf>, key: &[u8]) -> Result<Self, &'static str> {
        Ok(Self { log: EncryptedLog::new(path, key)?, clock: Box::new(|| NetTime::now().utc_ticks), warning: Mutex::new(None) })
    }

    /// A hora usada para um aviso guardado sem `Time` (testes).
    pub fn with_clock(mut self, clock: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    pub fn path(&self) -> &Path {
        self.log.path()
    }

    fn warn(&self, message: String) {
        *self.warning.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
    }

    /// O último aviso de falha (o que a versão em C# escreve no log).
    pub fn take_warning(&self) -> Option<String> {
        self.warning.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// O que estava guardado (sem os avisos que só valem para o momento: versão nova, firewall).
    pub fn load(&self) -> Vec<NotificationRecord> {
        match self.log.read_all(DEFAULT_MAX_ENTRIES) {
            Ok(records) => records
                .iter()
                .filter_map(|data| NotificationRecord::parse_json(data, (self.clock)()))
                .filter(|n| n.kind.is_persistent())
                .collect(),
            Err(e) => {
                let name = self.log.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.warn(format!("O histórico {name} não abriu: {e}"));
                Vec::new()
            }
        }
    }

    /// Grava o estado atual (`snapshot` vem do mais novo para o mais antigo; o arquivo fica do mais antigo para o mais
    /// novo). Falha de disco vira aviso.
    pub fn save(&self, snapshot: &[NotificationRecord]) {
        let records: Vec<String> = snapshot.iter().rev().filter(|n| n.kind.is_persistent()).map(NotificationRecord::to_json).collect();
        if let Err(e) = self.log.rewrite(records.iter().map(|r| r.as_bytes())) {
            self.warn(format!("As notificações não foram guardadas: {e}"));
        }
    }

    pub fn delete(&self) -> std::io::Result<()> {
        self.log.delete()
    }
}

/// Liga a central ao arquivo: carrega ao abrir e grava (no máximo uma vez por intervalo, depois da última mudança)
/// quando algo muda. `close` (ou soltar o valor) grava o que faltou.
pub struct NotificationPersistence {
    center: Arc<NotificationCenter>,
    shared: Arc<PersistShared>,
    listener: u64,
    worker: Option<JoinHandle<()>>,
}

struct PersistShared {
    store: NotificationStore,
    center: Arc<NotificationCenter>,
    state: Mutex<PersistState>,
    wake: Condvar,
    delay: Duration,
}

#[derive(Default)]
struct PersistState {
    dirty: bool,
    due: Option<Instant>,
    closed: bool,
}

impl PersistShared {
    fn flush(&self) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !state.dirty {
                return;
            }
            state.dirty = false;
        }
        self.store.save(&self.center.snapshot());
    }
}

impl NotificationPersistence {
    pub fn new(center: Arc<NotificationCenter>, store: NotificationStore) -> Self {
        Self::with_delay(center, store, Duration::from_millis(1500))
    }

    pub fn with_delay(center: Arc<NotificationCenter>, store: NotificationStore, delay: Duration) -> Self {
        let shared = Arc::new(PersistShared { store, center: center.clone(), state: Mutex::default(), wake: Condvar::new(), delay });
        center.load(shared.store.load());
        let weak = Arc::downgrade(&shared);
        let listener = center.subscribe(move || {
            let Some(shared) = weak.upgrade() else { return };
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.closed {
                return;
            }
            state.dirty = true;
            state.due = Some(Instant::now() + shared.delay);
            shared.wake.notify_all();
        });
        let worker_shared = shared.clone();
        let worker = std::thread::Builder::new()
            .name("notificacoes".into())
            .spawn(move || {
                let shared = worker_shared;
                loop {
                    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                    if state.closed {
                        return;
                    }
                    match state.due {
                        None => drop(shared.wake.wait(state).unwrap_or_else(|e| e.into_inner())),
                        Some(due) => {
                            let now = Instant::now();
                            if now < due {
                                drop(shared.wake.wait_timeout(state, due - now).unwrap_or_else(|e| e.into_inner()));
                            } else {
                                state.due = None;
                                drop(state);
                                shared.flush();
                            }
                        }
                    }
                }
            })
            .ok();
        Self { center, shared, listener, worker }
    }

    pub fn store(&self) -> &NotificationStore {
        &self.shared.store
    }

    /// Grava agora, se algo mudou desde a última gravação.
    pub fn flush(&self) {
        self.shared.flush();
    }

    /// Para de acompanhar a central e grava o que faltou.
    pub fn close(&mut self) {
        if self.worker.is_none() && self.shared.state.lock().unwrap_or_else(|e| e.into_inner()).closed {
            return;
        }
        self.center.unsubscribe(self.listener);
        self.shared.flush();
        {
            let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            state.closed = true;
            self.shared.wake.notify_all();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for NotificationPersistence {
    fn drop(&mut self) {
        self.close();
    }
}

/// O que aparece no lugar da prévia quando a pessoa desliga "mostrar prévia do texto".
pub const HIDDEN_PREVIEW: &str = "Toque para abrir.";

/// Uma linha só, sem quebras nem caracteres de controle, cortada sem partir um emoji.
pub fn preview(value: Option<&str>, max: usize) -> String {
    let Some(value) = value.filter(|v| !text::is_null_or_white_space(Some(v))) else { return String::new() };
    let mut clean = String::with_capacity(value.len().min(max * 4 + 2));
    let mut space = false;
    for c in value.chars() {
        if text::is_white_space(c) || matches!(c, '\u{202E}' | '\u{202D}' | '\u{200B}') {
            space = !clean.is_empty();
            continue;
        }
        if text::is_control(c) {
            continue;
        }
        if space {
            clean.push(' ');
            space = false;
        }
        clean.push(c);
    }
    if text::utf16_len(&clean) <= max {
        return clean;
    }
    format!("{}…", text::truncate(&clean, max).trim_end_matches(text::is_white_space))
}

/// A prévia que vai para o aviso (e para o disco): sem a opção ligada, nunca leva o texto da mensagem.
pub fn body(value: Option<&str>, show_preview: bool, max: usize) -> String {
    if show_preview { preview(value, max) } else { HIDDEN_PREVIEW.to_owned() }
}

/// "agora", "há 5 min", "há 3 h", "ontem 14:05" ou a data ("dd/MM HH:mm") no fuso do computador. Recebe ticks UTC.
pub fn relative(utc: i64, now_utc: i64) -> String {
    relative_with(utc, now_utc, utc_to_local)
}

/// `relative` com a conversão para a hora local dada (testes).
pub fn relative_with(utc: i64, now_utc: i64, to_local: impl Fn(i64) -> i64) -> String {
    let age = now_utc - utc;
    if age < TICKS_PER_MINUTE {
        return "agora".into();
    }
    if age < TICKS_PER_HOUR {
        return format!("há {} min", age / TICKS_PER_MINUTE);
    }
    if age < TICKS_PER_DAY {
        return format!("há {} h", age / TICKS_PER_HOUR);
    }
    let local = naive_of(to_local(utc));
    let today = to_local(now_utc).div_euclid(TICKS_PER_DAY);
    if to_local(utc).div_euclid(TICKS_PER_DAY) == today - 1 {
        format!("ontem {:02}:{:02}", local.hour(), local.minute())
    } else {
        format!("{:02}/{:02} {:02}:{:02}", local.day(), local.month(), local.hour(), local.minute())
    }
}

/// Os três tipos de resposta do limite: som, aviso na janela e notificação do Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PopupChannel {
    Sound,
    InApp,
    Native,
}

/// Limite de som e de pop-up, para uma sequência de mensagens não virar uma chuva de avisos. Só decide se o som toca
/// ou o pop-up aparece agora: o aviso sempre entra na central. Pedidos críticos nunca são limitados.
pub struct PopupLimiter {
    gaps: [i64; 3],
    last: Mutex<[Option<i64>; 3]>,
}

impl Default for PopupLimiter {
    fn default() -> Self {
        Self::new(None, None, None)
    }
}

impl PopupLimiter {
    /// Os intervalos em ticks (padrão: som 2 s, janela 3 s, Windows 10 s).
    pub fn new(sound: Option<i64>, in_app: Option<i64>, native: Option<i64>) -> Self {
        Self {
            gaps: [sound.unwrap_or(2 * TICKS_PER_SECOND), in_app.unwrap_or(3 * TICKS_PER_SECOND), native.unwrap_or(10 * TICKS_PER_SECOND)],
            last: Mutex::new([None; 3]),
        }
    }

    /// Pode aparecer agora (`now` em ticks UTC)? Se sim, conta como aparecido (o próximo espera o intervalo). Um
    /// relógio que voltou não trava os avisos.
    pub fn allow(&self, channel: PopupChannel, critical: bool, now: i64) -> bool {
        if critical {
            return true;
        }
        let index = channel as usize;
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(previous) = last[index]
            && now - previous < self.gaps[index]
            && now >= previous
        {
            return false;
        }
        last[index] = Some(now);
        true
    }
}

/// Os ticks UTC de agora.
pub fn now_ticks() -> i64 {
    NetTime::now().utc_ticks
}

/// Os ticks de uma hora Unix em milissegundos (para testes e para quem só tem a hora Unix).
pub fn ticks_from_unix_ms(ms: i64) -> i64 {
    (UNIX_EPOCH_TICKS + ms.saturating_mul(10_000)).clamp(0, MAX_TICKS)
}
