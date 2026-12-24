//! O chat guardado numa pasta (1.3.0), por exemplo a do Google Drive para computador. Porta de `Room/ChatArchive.cs`:
//!
//! ```text
//! ScreenFlow Chat/
//!   geral/2026-11-27.txt        ← a conversa do dia, para ler em qualquer lugar
//!   imagens/<id>.jpg            ← as imagens do chat
//!   historico/2026-11.jsonl     ← as mesmas mensagens, para o ScreenFlow mostrar de novo quando abrir
//! ```
//!
//! Os arquivos saem com os mesmos bytes da versão em C# (o JSON como o `System.Text.Json` escreve) e o que a versão em
//! C# gravou é lido do mesmo jeito. As gravações vão numa fila, numa thread própria; uma mensagem só é gravada uma vez.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use chrono::{Datelike, TimeZone, Timelike};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::attachments::{ChatFile, ChatReply, ChatSticker, ChatVoice};
use crate::channels::{self, RoomChannelKind};
use crate::packet::{ChatImage, RoomChatMessage, MAX_TEXT_LENGTH};
use crate::stj::{bool_field, guid_field, int_field, object_field, read_file, read_sticker, read_voice, string_field, u64_field, Bad, Read};
use crate::{blob, json, text};

pub const FOLDER_NAME: &str = "ScreenFlow Chat";
pub const IMAGES_FOLDER: &str = "imagens";
pub const HISTORY_FOLDER: &str = "historico";
pub const VOICES_FOLDER: &str = "mensagens de voz";
pub const VOICE_EXTENSION: &str = ".sfvoz";
pub const STICKERS_FOLDER: &str = "figurinhas";
pub const STICKER_EXTENSION: &str = ".sfst";
const QUEUE_CAPACITY: usize = 4096;

/// A quebra de linha do sistema (`Environment.NewLine`).
#[cfg(windows)]
pub const NEW_LINE: &str = "\r\n";
#[cfg(not(windows))]
pub const NEW_LINE: &str = "\n";

/// Uma hora local já convertida (o que o texto do dia mostra).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    /// 0 = domingo.
    pub weekday: u32,
}

impl LocalTime {
    pub fn from_datetime<T: Datelike + Timelike>(time: &T) -> Self {
        Self { year: time.year(), month: time.month(), day: time.day(), hour: time.hour(), minute: time.minute(), weekday: time.weekday().num_days_from_sunday() }
    }

    /// A hora local deste PC.
    pub fn local(ms: i64) -> Self {
        let time = chrono::Local.timestamp_millis_opt(ms).single().unwrap_or_else(|| chrono::Local.timestamp_millis_opt(0).unwrap());
        Self::from_datetime(&time)
    }

    /// A hora num fuso fixo (`offset_minutes` a partir do UTC).
    pub fn with_offset(ms: i64, offset_minutes: i32) -> Self {
        let zone = chrono::FixedOffset::east_opt(offset_minutes * 60).unwrap();
        Self::from_datetime(&zone.timestamp_millis_opt(ms).unwrap())
    }

    pub fn weekday_name(&self) -> &'static str {
        ["domingo", "segunda-feira", "terça-feira", "quarta-feira", "quinta-feira", "sexta-feira", "sábado"][self.weekday as usize % 7]
    }
}

/// O arquivo do mês no histórico (`yyyy-MM.jsonl`, em UTC).
pub fn history_file_name(time_ms: i64) -> String {
    let time = chrono::Utc.timestamp_millis_opt(time_ms).single().unwrap_or_default();
    format!("{:04}-{:02}.jsonl", time.year(), time.month())
}

/// A pasta escolhida no "Escolher outra pasta" vira a raiz do chat. Quem escolhe a própria "ScreenFlow Chat" guarda
/// nela (e não numa "ScreenFlow Chat" dentro dela). Barras dos dois tipos contam, como no Windows.
pub fn root_for(chosen: &str) -> String {
    let trimmed = chosen.trim_end_matches(['\\', '/']);
    let cut = trimmed.rfind(['\\', '/']);
    let file = cut.map_or(trimmed, |i| &trimmed[i + 1..]);
    if let Some(i) = cut
        && file.eq_ignore_ascii_case(FOLDER_NAME)
    {
        let parent = trimmed[..i].trim_end_matches(['\\', '/']);
        // A raiz do disco ("C:\") continua com a barra.
        let parent = if parent.is_empty() || parent.ends_with(':') { &trimmed[..=i] } else { parent };
        if !parent.is_empty() {
            return parent.to_string();
        }
    }
    chosen.to_string()
}

/// O nome do arquivo da imagem: o id e a extensão pelo conteúdo (o chat manda JPEG; PNG fica PNG).
pub fn image_file_name(id: &str, data: Option<&[u8]>) -> String {
    let png = data.is_some_and(|d| d.starts_with(&[0x89, 0x50, 0x4E, 0x47]));
    format!("{id}{}", if png { ".png" } else { ".jpg" })
}

/// Nome do canal que serve de pasta em qualquer sistema (sem \ / : * ? " < > | nem controles).
pub fn safe_name(channel: &str) -> String {
    let clean: String =
        channel.chars().map(|c| if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0') || text::is_control(c) { '-' } else { c }).collect();
    let clean = clean.trim_matches([' ', '.']);
    if clean.is_empty() { channels::DEFAULT_TEXT_NAME.to_string() } else { clean.to_string() }
}

/// A linha da mensagem no texto do dia (com a quebra de linha no fim).
pub fn day_line(message: &RoomChatMessage, local: &LocalTime, image: Option<&[u8]>) -> String {
    let mut line = format!("[{:02}:{:02}] {}: ", local.hour, local.minute, message.author_name);
    let caption = message.caption();
    if !caption.is_empty() {
        line.push_str(&text::replace_line_endings(caption, "\n    "));
    }
    if let Some(picture) = &message.image {
        if !caption.is_empty() {
            line.push(' ');
        }
        line.push_str(&format!("[imagem: ../{IMAGES_FOLDER}/{}]", image_file_name(&picture.id, image)));
    }
    if let Some(file) = &message.file {
        line.push_str(&format!(" [arquivo: {} · {}]", file.name, file.size_text()));
    }
    if let Some(note) = message.voice.as_ref().filter(|v| v.key.is_none()) {
        if !caption.is_empty() {
            line.push(' ');
        }
        line.push_str(&format!("[mensagem de voz, {}: ../{VOICES_FOLDER}/{}{VOICE_EXTENSION}]", note.duration_text(), note.id));
    }
    if let Some(sticker) = message.sticker.as_ref().filter(|s| s.key.is_none()) {
        if !caption.is_empty() {
            line.push(' ');
        }
        let name = if sticker.name.is_empty() { String::new() } else { format!(" {}", sticker.name) };
        line.push_str(&format!("[figurinha{name}: ../{STICKERS_FOLDER}/{}{STICKER_EXTENSION}]", sticker.id));
    }
    line.push_str(NEW_LINE);
    line
}

/// O começo do texto de um dia: "# geral · quinta-feira, 27/11/2026" e uma linha em branco.
pub fn day_header(channel: &str, local: &LocalTime) -> String {
    format!("# {channel} · {}, {:02}/{:02}/{:04}{NEW_LINE}{NEW_LINE}", local.weekday_name(), local.day, local.month, local.year)
}

/// O texto do dia de um canal (`<canal>/yyyy-MM-dd.txt`).
pub fn day_file_name(local: &LocalTime) -> String {
    format!("{:04}-{:02}-{:02}.txt", local.year, local.month, local.day)
}

// ───────────────────────── O histórico em JSON ─────────────────────────

fn guid_text(id: Uuid) -> String {
    json::string(&id.hyphenated().to_string())
}

fn file_json(file: &ChatFile) -> String {
    let mut out = format!(
        "{{\"Share\":{},\"Name\":{},\"Size\":{},\"Hash\":{},\"Key\":{},\"Port\":{},\"Kind\":{},\"Duration\":{}",
        json::string(&file.share),
        json::string(&file.name),
        file.size,
        json::string(&file.hash),
        json::string(&file.key),
        file.port,
        file.kind,
        file.duration
    );
    if let Some(addresses) = &file.addresses {
        out.push_str(",\"Addresses\":[");
        out.push_str(&addresses.iter().map(|a| json::string(a)).collect::<Vec<_>>().join(","));
        out.push(']');
    }
    out.push('}');
    out
}

fn voice_json(voice: &ChatVoice) -> String {
    format!(
        "{{\"Id\":{},\"Size\":{},\"DurationMs\":{},\"Waveform\":{}}}",
        json::string(&voice.id),
        voice.size,
        voice.duration_ms,
        // System.Text.Json escreve byte[] em base64 sem escapar o '+'.
        format_args!("\"{}\"", screenflow_security::b64::encode(&voice.waveform))
    )
}

fn sticker_json(sticker: &ChatSticker) -> String {
    format!(
        "{{\"Id\":{},\"Size\":{},\"Width\":{},\"Height\":{},\"Animated\":{},\"AudioMs\":{},\"Name\":{}}}",
        json::string(&sticker.id),
        sticker.size,
        sticker.width,
        sticker.height,
        sticker.animated,
        sticker.audio_ms,
        json::string(&sticker.name)
    )
}

pub(crate) fn reply_json(reply: &ChatReply) -> String {
    format!(
        "{{\"AuthorId\":{},\"MessageId\":{},\"AuthorName\":{},\"Snippet\":{},\"IsValid\":{}}}",
        guid_text(reply.author_id),
        reply.message_id,
        json::string(&reply.author_name),
        json::string(&reply.snippet),
        reply.is_valid()
    )
}

/// A linha do histórico de uma mensagem (sem a quebra de linha), como a versão em C# escreve.
pub fn entry_line(message: &RoomChatMessage) -> String {
    let mut out = format!(
        "{{\"a\":{},\"n\":{},\"i\":{},\"t\":{},\"x\":{}",
        guid_text(message.author_id),
        json::string(&message.author_name),
        message.message_id,
        message.time_ms,
        json::string(&message.text)
    );
    if !message.in_default_channel() {
        out.push_str(&format!(",\"c\":{}", json::string(message.channel_name())));
    }
    let image = message.image.as_ref();
    if let Some(image) = image {
        out.push_str(&format!(",\"img\":{}", json::string(&image.id)));
    }
    out.push_str(&format!(",\"s\":{},\"w\":{},\"h\":{}", image.map_or(0, |i| i.size), image.map_or(0, |i| i.width), image.map_or(0, |i| i.height)));
    if let Some(file) = message.file.as_ref().filter(|f| f.is_valid()) {
        out.push_str(&format!(",\"f\":{}", file_json(file)));
    }
    if let Some(voice) = message.voice.as_ref().filter(|v| v.is_valid() && v.key.is_none()) {
        out.push_str(&format!(",\"v\":{}", voice_json(voice)));
    }
    if let Some(sticker) = message.sticker.as_ref().filter(|s| s.is_valid() && s.key.is_none()) {
        out.push_str(&format!(",\"st\":{}", sticker_json(sticker)));
    }
    if let Some(reply) = message.reply.as_ref().filter(|r| r.is_valid()) {
        out.push_str(&format!(",\"rp\":{}", reply_json(reply)));
    }
    if message.forwarded {
        out.push_str(",\"fw\":true");
    }
    if message.edited {
        out.push_str(",\"ed\":true");
    }
    out.push_str(",\"d\":false}");
    out
}

/// A linha que marca uma mensagem excluída.
pub fn tombstone_line(author: Uuid, message_id: u64, time_ms: i64) -> String {
    format!("{{\"a\":{},\"n\":\"-\",\"i\":{message_id},\"t\":{time_ms},\"x\":\"-\",\"s\":0,\"w\":0,\"h\":0,\"d\":true}}", guid_text(author))
}

/// Uma linha do histórico lida: a mensagem (ou a marca de excluída).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArchiveEntry {
    Message(Option<Box<RoomChatMessage>>),
    Deleted(Uuid, u64),
}

pub(crate) fn read_reply(object: &Map<String, Value>) -> Read<Option<ChatReply>> {
    let author_id = guid_field(object, "AuthorId")?;
    let message_id = u64_field(object, "MessageId")?;
    let author_name = string_field(object, "AuthorName")?;
    let snippet = string_field(object, "Snippet")?;
    // "IsValid" é só leitura no C#: o valor que vem é ignorado (mas precisa ser JSON válido).
    let Some(author_name) = author_name else { return Ok(None) };
    Ok(Some(ChatReply { author_id, message_id, author_name, snippet: snippet.unwrap_or_default() }))
}

fn read_entry(line: &str) -> Read<Option<ArchiveEntry>> {
    let Value::Object(object) = serde_json::from_str::<Value>(line).map_err(|_| Bad)? else {
        return match serde_json::from_str::<Value>(line) {
            Ok(Value::Null) => Ok(None),
            _ => Err(Bad),
        };
    };
    let author = guid_field(&object, "a")?;
    let name = string_field(&object, "n")?;
    let id = u64_field(&object, "i")?;
    let time = int_field::<i64>(&object, "t")?;
    let text_value = string_field(&object, "x")?;
    let channel = string_field(&object, "c")?;
    let image_id = string_field(&object, "img")?;
    let image_size = int_field::<i32>(&object, "s")?;
    let image_width = int_field::<i32>(&object, "w")?;
    let image_height = int_field::<i32>(&object, "h")?;
    let file = match object_field(&object, "f")? {
        Some(o) => read_file(o)?,
        None => None,
    };
    let voice = match object_field(&object, "v")? {
        Some(o) => read_voice(o)?,
        None => None,
    };
    let sticker = match object_field(&object, "st")? {
        Some(o) => read_sticker(o)?,
        None => None,
    };
    let reply = match object_field(&object, "rp")? {
        Some(o) => read_reply(o)?,
        None => None,
    };
    let deleted = bool_field(&object, "d")?;
    if deleted {
        return Ok(Some(ArchiveEntry::Deleted(author, id)));
    }
    let name = text::clean_name(name.as_deref());
    let message_text = text::clean_text(text_value.as_deref(), MAX_TEXT_LENGTH);
    if author.is_nil() || name.is_empty() || message_text.is_empty() {
        return Ok(Some(ArchiveEntry::Message(None)));
    }
    // A faixa do `DateTimeOffset.FromUnixTimeMilliseconds`.
    if !(-62_135_596_800_000..=253_402_300_799_999).contains(&time) {
        return Ok(Some(ArchiveEntry::Message(None)));
    }
    let mut channel = channel.map(|c| channels::clean_name(RoomChannelKind::Text, Some(&c)));
    if channel.as_deref().is_some_and(|c| c.is_empty()) || channels::is_default_text(channel.as_deref()) {
        channel = None;
    }
    let image = (blob::is_valid_id(image_id.as_deref()) && image_size > 0 && image_width > 0 && image_height > 0)
        .then(|| ChatImage { id: image_id.unwrap(), size: image_size, width: image_width, height: image_height });
    let mut message = RoomChatMessage::new(author, name, id, time, message_text);
    message.image = image;
    message.channel = channel;
    message.file = file.filter(|f| f.is_valid());
    message.voice = voice.filter(|v| v.is_valid() && v.key.is_none());
    message.sticker = sticker.filter(|s| s.is_valid() && s.key.is_none());
    message.reply = reply.filter(|r| r.is_valid());
    message.forwarded = object.get("fw").and_then(Value::as_bool).unwrap_or(false);
    message.edited = object.get("ed").and_then(Value::as_bool).unwrap_or(false);
    Ok(Some(ArchiveEntry::Message(Some(Box::new(message)))))
}

/// Lê uma linha do histórico. `None` para linha vazia ou que não é JSON do formato.
pub fn parse_entry(line: &str) -> Option<ArchiveEntry> {
    if text::is_null_or_white_space(Some(line)) {
        return None;
    }
    read_entry(line).ok().flatten()
}

// ───────────────────────── A pasta ─────────────────────────

type Job = Box<dyn FnOnce() -> io::Result<()> + Send>;

enum Command {
    Write(Job),
    Flush(SyncSender<()>),
}

type FailureHandler = Box<dyn Fn(&str) + Send>;

#[derive(Default)]
struct WriterState {
    error: Option<String>,
    failures: u32,
    on_failure: Option<FailureHandler>,
}

/// O chat guardado numa pasta. As gravações vão numa fila e são feitas numa thread própria.
pub struct ChatArchive {
    root: PathBuf,
    folder: PathBuf,
    saved: Mutex<HashSet<(Uuid, u64)>>,
    sender: Option<SyncSender<Command>>,
    writer: Option<JoinHandle<()>>,
    state: Arc<Mutex<WriterState>>,
    local_time: Box<dyn Fn(i64) -> LocalTime + Send + Sync>,
}

impl ChatArchive {
    /// `root` é a pasta escolhida (a do Google Drive, por exemplo): o chat fica em "ScreenFlow Chat" dentro dela.
    pub fn new(root: impl Into<PathBuf>) -> io::Result<Self> {
        Self::with_local_time(root, LocalTime::local)
    }

    /// Com a conversão para a hora local dada (os testes passam um fuso fixo).
    pub fn with_local_time(root: impl Into<PathBuf>, local_time: impl Fn(i64) -> LocalTime + Send + Sync + 'static) -> io::Result<Self> {
        let root = root.into();
        if text::is_null_or_white_space(root.to_str()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Pasta vazia."));
        }
        let folder = root.join(FOLDER_NAME);
        let (sender, receiver) = mpsc::sync_channel(QUEUE_CAPACITY);
        let state = Arc::new(Mutex::new(WriterState::default()));
        let thread_state = Arc::clone(&state);
        let writer = std::thread::Builder::new().name("ScreenFlow chat guardado".into()).spawn(move || write_loop(receiver, thread_state))?;
        Ok(Self { root, folder, saved: Mutex::new(HashSet::new()), sender: Some(sender), writer: Some(writer), state, local_time: Box::new(local_time) })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A pasta "ScreenFlow Chat" onde tudo fica.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Por que a última gravação falhou (`None` quando está tudo certo).
    pub fn error(&self) -> Option<String> {
        self.state.lock().unwrap().error.clone()
    }

    /// Chamado (fora da thread da interface) quando uma gravação falha: uma vez, e de novo a cada 50 falhas.
    pub fn on_failure(&self, handler: impl Fn(&str) + Send + 'static) {
        self.state.lock().unwrap().on_failure = Some(Box::new(handler));
    }

    /// Lê as últimas mensagens guardadas (para mostrar o chat de novo quando o ScreenFlow abre) e lembra quais já
    /// estão lá. Só os dois últimos meses.
    pub fn load_recent(&self, max: usize) -> Vec<RoomChatMessage> {
        let folder = self.folder.join(HISTORY_FOLDER);
        let Ok(dir) = fs::read_dir(&folder) else { return Vec::new() };
        let mut files: Vec<(String, PathBuf)> = dir
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| {
                let name = e.file_name().to_str()?.to_string();
                name.to_ascii_lowercase().ends_with(".jsonl").then(|| (name, e.path()))
            })
            .collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let mut deleted = HashSet::new();
        let mut read = Vec::new();
        for (_, path) in files.iter().skip(files.len().saturating_sub(2)) {
            let Ok(bytes) = fs::read(path) else { return Vec::new() };
            let content = String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).into_owned();
            for line in split_lines(&content) {
                match parse_entry(line) {
                    Some(ArchiveEntry::Deleted(author, id)) => {
                        deleted.insert((author, id));
                    }
                    Some(ArchiveEntry::Message(Some(message))) => read.push(*message),
                    _ => {}
                }
            }
        }
        let mut messages = Vec::new();
        {
            let mut saved = self.saved.lock().unwrap();
            // De trás para a frente: de uma mensagem editada vale a última linha.
            for message in read.into_iter().rev() {
                let key = (message.author_id, message.message_id);
                if deleted.contains(&key) || !saved.insert(key) {
                    continue;
                }
                messages.push(message);
            }
            messages.reverse();
        }
        messages.sort_by_key(|m| m.time_ms);
        let skip = messages.len().saturating_sub(max);
        messages.into_iter().skip(skip).map(|m| RoomChatMessage { history: true, ..m }).collect()
    }

    /// (2.1.2) Grava o texto novo de uma mensagem já guardada.
    pub fn edit(&self, message: &RoomChatMessage) {
        self.saved.lock().unwrap().remove(&(message.author_id, message.message_id));
        self.add(message, None);
    }

    /// Grava a mensagem (se ainda não estiver guardada). A imagem, se já estiver neste PC, vai junto.
    pub fn add(&self, message: &RoomChatMessage, image: Option<Vec<u8>>) {
        if !self.saved.lock().unwrap().insert((message.author_id, message.message_id)) {
            return;
        }
        let local = (self.local_time)(message.time_ms);
        let folder = self.folder.clone();
        let message = message.clone();
        self.enqueue(Box::new(move || {
            let channel = message.channel_name().to_string();
            let day = folder.join(safe_name(&channel)).join(day_file_name(&local));
            fs::create_dir_all(day.parent().unwrap())?;
            if !day.exists() {
                append(&day, &day_header(&channel, &local))?;
            }
            append(&day, &day_line(&message, &local, image.as_deref()))?;
            let history = folder.join(HISTORY_FOLDER).join(history_file_name(message.time_ms));
            fs::create_dir_all(history.parent().unwrap())?;
            append(&history, &format!("{}\n", entry_line(&message)))?;
            if let (Some(data), Some(picture)) = (image, &message.image) {
                write_file(&folder.join(IMAGES_FOLDER).join(image_file_name(&picture.id, Some(&data))), &data)?;
            }
            Ok(())
        }));
    }

    /// A mensagem foi excluída: o chat guardado não mostra mais quando o ScreenFlow abre (o texto do dia fica como
    /// estava; a próxima mensagem igual não volta porque o id fica marcado).
    pub fn delete(&self, author: Uuid, message_id: u64, time_ms: i64) {
        self.saved.lock().unwrap().insert((author, message_id));
        let folder = self.folder.clone();
        self.enqueue(Box::new(move || {
            let history = folder.join(HISTORY_FOLDER).join(history_file_name(time_ms));
            fs::create_dir_all(history.parent().unwrap())?;
            append(&history, &format!("{}\n", tombstone_line(author, message_id, time_ms)))
        }));
    }

    /// O arquivo de uma mensagem de voz chegou: grava na pasta das mensagens de voz.
    pub fn add_voice(&self, id: &str, data: Vec<u8>) {
        self.add_media(VOICES_FOLDER, VOICE_EXTENSION, id, data);
    }

    /// Uma mensagem de voz guardada na pasta. Pode demorar (o Drive baixa na hora): fora da thread da interface.
    pub fn read_voice(&self, id: &str) -> Option<Vec<u8>> {
        self.read_media(VOICES_FOLDER, &format!("{id}{VOICE_EXTENSION}"), id)
    }

    /// O arquivo de uma figurinha chegou: grava na pasta das figurinhas.
    pub fn add_sticker(&self, id: &str, data: Vec<u8>) {
        self.add_media(STICKERS_FOLDER, STICKER_EXTENSION, id, data);
    }

    pub fn read_sticker(&self, id: &str) -> Option<Vec<u8>> {
        self.read_media(STICKERS_FOLDER, &format!("{id}{STICKER_EXTENSION}"), id)
    }

    /// A imagem de uma mensagem chegou depois dela: grava na pasta das imagens.
    pub fn add_image(&self, id: &str, data: Vec<u8>) {
        if !blob::is_valid_id(Some(id)) {
            return;
        }
        let path = self.folder.join(IMAGES_FOLDER).join(image_file_name(id, Some(&data)));
        self.enqueue(Box::new(move || write_file(&path, &data)));
    }

    /// Uma imagem guardada na pasta (para as mensagens antigas cuja imagem já saiu deste PC).
    pub fn read_image(&self, id: &str) -> Option<Vec<u8>> {
        [format!("{id}.jpg"), format!("{id}.png")].iter().find_map(|name| self.read_media(IMAGES_FOLDER, name, id))
    }

    fn add_media(&self, folder: &str, extension: &str, id: &str, data: Vec<u8>) {
        if !blob::is_valid_id(Some(id)) || blob::id_of(&data) != id {
            return;
        }
        let path = self.folder.join(folder).join(format!("{id}{extension}"));
        self.enqueue(Box::new(move || write_file(&path, &data)));
    }

    fn read_media(&self, folder: &str, file: &str, id: &str) -> Option<Vec<u8>> {
        if !blob::is_valid_id(Some(id)) {
            return None;
        }
        let path = self.folder.join(folder).join(file);
        let length = fs::metadata(&path).ok().filter(|m| m.is_file())?.len();
        if length == 0 || length > blob::MAX_IMAGE_BYTES as u64 {
            return None;
        }
        let data = fs::read(&path).ok()?;
        (blob::id_of(&data) == id).then_some(data)
    }

    /// Espera a fila de gravação esvaziar (ao fechar o app, e nos testes).
    pub fn flush(&self, timeout: Duration) -> bool {
        let Some(sender) = &self.sender else { return false };
        let (done, wait) = mpsc::sync_channel(1);
        if sender.try_send(Command::Flush(done)).is_err() {
            return false;
        }
        wait.recv_timeout(timeout).is_ok()
    }

    fn enqueue(&self, job: Job) {
        if let Some(sender) = &self.sender
            && let Err(TrySendError::Full(_)) = sender.try_send(Command::Write(job))
        {
            // Fila cheia: a mensagem não é gravada (como no C#).
        }
    }
}

impl Drop for ChatArchive {
    fn drop(&mut self) {
        self.sender = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

fn write_loop(receiver: Receiver<Command>, state: Arc<Mutex<WriterState>>) {
    for command in receiver {
        match command {
            Command::Flush(done) => {
                let _ = done.send(());
            }
            Command::Write(job) => match job() {
                Ok(()) => {
                    let mut state = state.lock().unwrap();
                    state.error = None;
                    state.failures = 0;
                }
                Err(error) => {
                    let mut state = state.lock().unwrap();
                    let first = state.error.is_none();
                    let message = error.to_string();
                    state.error = Some(message.clone());
                    // Avisa uma vez (e de novo a cada 50 falhas), sem uma enxurrada de avisos com o Drive fechado.
                    let notify = if first {
                        true
                    } else {
                        state.failures += 1;
                        state.failures.is_multiple_of(50)
                    };
                    if notify && let Some(handler) = &state.on_failure {
                        handler(&message);
                    }
                }
            },
        }
    }
}

/// `File.AppendAllText(path, text, Encoding.UTF8)`: arquivo novo (ou vazio) começa com a marca de UTF-8 (BOM).
fn append(path: &Path, content: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    if file.metadata()?.len() == 0 {
        file.write_all(b"\xEF\xBB\xBF")?;
    }
    file.write_all(content.as_bytes())
}

/// As linhas como o `File.ReadLines` separa (\n, \r\n ou \r sozinho).
fn split_lines(content: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let bytes = content.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                lines.push(&content[start..i]);
                start = i + 1;
            }
            b'\r' => {
                lines.push(&content[start..i]);
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < bytes.len() {
        lines.push(&content[start..]);
    }
    lines
}

fn write_file(path: &Path, data: &[u8]) -> io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    fs::create_dir_all(path.parent().unwrap())?;
    let temp = PathBuf::from(format!("{}.tmp", path.display()));
    fs::write(&temp, data)?;
    fs::rename(&temp, path)
}
