//! Os arquivos da sala neste PC e os downloads deles pela rede (porta de `RoomBlobStore`, `RoomBlobDownloads` e
//! `PlayedVoiceNotes`).
//!
//! - [`RoomBlobStore`]: um arquivo por id ("<id>.blob") numa pasta, os mais usados também na memória. A pasta é a mesma
//!   da versão em C#, então as fotos e imagens já baixadas continuam valendo.
//! - [`RoomBlobDownloads`]: pede tudo a quem tem o arquivo; quando os pedaços param de chegar, pede só os que faltaram,
//!   algumas vezes; se não vier, tenta a próxima pessoa. No fim confere o hash.
//! - [`PlayedVoiceNotes`]: as mensagens de voz já ouvidas, guardadas cifradas.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use screenflow_security::encrypted_log::EncryptedLog;
use uuid::Uuid;

use crate::blob::{self, CHUNK_BYTES, MAX_IMAGE_BYTES, MAX_MISSING_PER_REQUEST};
use crate::dict::DotnetDict;
use crate::json;
use crate::net_time::{NetTime, TICKS_PER_MS};

// ───────────────────────── Os arquivos guardados ─────────────────────────

/// Quanto fica na memória (o resto é lido do disco quando alguém pede).
pub const MEMORY_BYTES: i64 = 24 * 1024 * 1024;
pub const MAX_DISK_BYTES: u64 = 300 * 1024 * 1024;
/// O que não é usado há 30 dias sai na limpeza.
pub const KEEP_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const TEMP_LIFE: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
struct Memory {
    data: HashMap<String, Arc<Vec<u8>>>,
    /// Do usado mais recentemente para o mais antigo.
    recent: VecDeque<String>,
    bytes: i64,
}

impl Memory {
    fn touch(&mut self, id: &str) {
        if let Some(at) = self.recent.iter().position(|r| r == id)
            && at > 0
        {
            let value = self.recent.remove(at).unwrap();
            self.recent.push_front(value);
        }
    }

    fn forget(&mut self, id: &str) {
        if let Some(data) = self.data.remove(id) {
            self.bytes -= data.len() as i64;
            if let Some(at) = self.recent.iter().position(|r| r == id) {
                self.recent.remove(at);
            }
        }
    }

    fn remember(&mut self, id: &str, data: Arc<Vec<u8>>) {
        if self.data.contains_key(id) {
            self.touch(id);
            return;
        }
        self.bytes += data.len() as i64;
        self.data.insert(id.to_string(), data);
        self.recent.push_front(id.to_string());
        while self.bytes > MEMORY_BYTES {
            match self.recent.back() {
                Some(oldest) if oldest != id => {
                    let oldest = oldest.clone();
                    self.forget(&oldest);
                }
                _ => break,
            }
        }
    }
}

/// Os arquivos da sala guardados neste PC. Pode ser usado de várias threads ao mesmo tempo.
pub struct RoomBlobStore {
    directory: PathBuf,
    memory: Mutex<Memory>,
    max_disk_bytes: u64,
    last_warning: Mutex<Option<String>>,
}

impl RoomBlobStore {
    pub fn new(directory: impl Into<PathBuf>) -> std::io::Result<Self> {
        Self::with_disk_limit(directory, MAX_DISK_BYTES)
    }

    /// Como [`Self::new`], com outro limite para a pasta (os testes usam um pequeno).
    pub fn with_disk_limit(directory: impl Into<PathBuf>, max_disk_bytes: u64) -> std::io::Result<Self> {
        let directory = directory.into();
        fs::create_dir_all(&directory)?;
        Ok(Self { directory, memory: Mutex::new(Memory::default()), max_disk_bytes, last_warning: Mutex::new(None) })
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    fn path_of(&self, id: &str) -> PathBuf {
        self.directory.join(format!("{id}.blob"))
    }

    /// O último aviso (arquivo estragado no disco, arquivo que não foi gravado), para o registro do app.
    pub fn take_warning(&self) -> Option<String> {
        self.last_warning.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn warn(&self, text: String) {
        *self.last_warning.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
    }

    fn memory(&self) -> std::sync::MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn has(&self, id: &str) -> bool {
        if !blob::is_valid_id(Some(id)) {
            return false;
        }
        if self.memory().data.contains_key(id) {
            return true;
        }
        self.path_of(id).exists()
    }

    /// O tamanho do arquivo, ou `None` se ele não está aqui.
    pub fn size_of(&self, id: &str) -> Option<i32> {
        if !blob::is_valid_id(Some(id)) {
            return None;
        }
        if let Some(data) = self.memory().data.get(id) {
            return Some(data.len() as i32);
        }
        let meta = fs::metadata(self.path_of(id)).ok()?;
        (meta.is_file() && meta.len() <= MAX_IMAGE_BYTES as u64).then_some(meta.len() as i32)
    }

    /// O conteúdo, ou `None` se não está aqui (ou foi estragado no disco: aí é apagado).
    pub fn get(&self, id: &str) -> Option<Arc<Vec<u8>>> {
        if !blob::is_valid_id(Some(id)) {
            return None;
        }
        {
            let mut memory = self.memory();
            if let Some(data) = memory.data.get(id).cloned() {
                memory.touch(id);
                return Some(data);
            }
        }
        let path = self.path_of(id);
        let meta = fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_IMAGE_BYTES as u64 {
            return None;
        }
        let data = fs::read(&path).ok()?;
        touch_file(&path); // usado agora: não sai na limpeza
        if blob::id_of(&data) != id {
            self.warn(format!("Arquivo da sala {id} estragado no disco: apagando."));
            self.delete(id);
            return None;
        }
        let data = Arc::new(data);
        self.memory().remember(id, data.clone());
        Some(data)
    }

    /// Guarda um arquivo novo deste PC (a sua foto, uma imagem que você mandou) e devolve o id. `None` se está vazio ou
    /// é grande demais.
    pub fn put(&self, data: Vec<u8>) -> Option<String> {
        if data.is_empty() || data.len() > MAX_IMAGE_BYTES as usize {
            return None;
        }
        let id = blob::id_of(&data);
        self.write(&id, Arc::new(data));
        Some(id)
    }

    /// Guarda um arquivo que chegou da rede. `false` se o conteúdo não bate com o id.
    pub fn save(&self, id: &str, data: Vec<u8>) -> bool {
        if !blob::is_valid_id(Some(id)) || data.is_empty() || data.len() > MAX_IMAGE_BYTES as usize || blob::id_of(&data) != id {
            return false;
        }
        self.write(id, Arc::new(data));
        true
    }

    pub fn delete(&self, id: &str) {
        if !blob::is_valid_id(Some(id)) {
            return;
        }
        self.memory().forget(id);
        let _ = fs::remove_file(self.path_of(id));
    }

    /// Apaga o que não é usado há [`KEEP_FOR`] e, se a pasta passar do limite, os mais antigos. Os de `keep` (a sua
    /// foto) ficam sempre. Devolve quantos saíram.
    pub fn trim<'a>(&self, keep: impl IntoIterator<Item = &'a str>, now: SystemTime) -> usize {
        let kept: HashSet<&str> = keep.into_iter().collect();
        let Ok(entries) = fs::read_dir(&self.directory) else { return 0 };
        let mut files: Vec<(String, SystemTime, u64)> = Vec::new();
        let mut temps: Vec<(PathBuf, SystemTime)> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if let Some(id) = name.strip_suffix(".blob") {
                if !kept.contains(id) {
                    files.push((id.to_string(), modified, meta.len()));
                }
            } else if name.ends_with(".tmp") {
                temps.push((entry.path(), modified));
            }
        }
        files.sort_by_key(|f| f.1);
        let mut total: u64 = files.iter().map(|f| f.2).sum();
        let mut removed = 0;
        for (id, modified, length) in &files {
            if age(now, *modified) <= KEEP_FOR && total <= self.max_disk_bytes {
                break;
            }
            total -= length;
            self.delete_any(id);
            removed += 1;
        }
        // Restos de uma gravação interrompida.
        for (path, modified) in temps {
            if age(now, modified) > TEMP_LIFE {
                let _ = fs::remove_file(path);
            }
        }
        removed
    }

    /// Como [`Self::delete`], mas também para nomes que não são ids válidos (a limpeza apaga tudo que é ".blob").
    fn delete_any(&self, id: &str) {
        if blob::is_valid_id(Some(id)) {
            self.delete(id);
        }
    }

    fn write(&self, id: &str, data: Arc<Vec<u8>>) {
        self.memory().remember(id, data.clone());
        let path = self.path_of(id);
        if path.exists() {
            touch_file(&path);
            return;
        }
        let temp = self.directory.join(format!("{id}.{}.tmp", Uuid::new_v4().simple()));
        if let Err(e) = fs::write(&temp, data.as_slice()).and_then(|_| fs::rename(&temp, &path)) {
            // Fica só na memória enquanto o ScreenFlow estiver aberto.
            self.warn(format!("Arquivo da sala {id} não foi gravado: {e}"));
            let _ = fs::remove_file(&temp);
        }
    }
}

/// Quanto tempo passou (negativo vale zero: um arquivo "do futuro" é novo).
fn age(now: SystemTime, then: SystemTime) -> Duration {
    now.duration_since(then).unwrap_or(Duration::ZERO)
}

fn touch_file(path: &Path) {
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

// ───────────────────────── Os downloads ─────────────────────────

pub const MAX_ACTIVE: usize = 8;
pub const MAX_ATTEMPTS_PER_SOURCE: i32 = 5;
/// Sem pedaço novo por este tempo: pede de novo o que falta.
pub const QUIET_MS: i64 = 400;
pub const GIVE_UP_AFTER_MS: i64 = 60_000;

/// Um pedido de arquivo para mandar agora: de quem pedir e quais pedaços (vazio = todos).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlobAsk {
    pub id: String,
    pub source: Uuid,
    pub missing: Vec<i32>,
}

struct Download {
    id: String,
    size: i32,
    sources: Vec<Uuid>,
    source: usize,
    data: Vec<u8>,
    received: Vec<bool>,
    received_count: usize,
    attempts: i32,
    started: NetTime,
    next_request: NetTime,
}

impl Download {
    fn exhausted(&self) -> bool {
        self.source >= self.sources.len()
    }

    fn current_source(&self) -> Uuid {
        if self.exhausted() { Uuid::nil() } else { self.sources[self.source] }
    }

    fn next_source(&mut self, now: NetTime) {
        self.source += 1;
        self.attempts = 0;
        self.next_request = now;
    }

    /// Os pedaços que faltam (vazio quando não chegou nenhum: pede tudo).
    fn missing(&self) -> Vec<i32> {
        if self.received_count == 0 {
            return Vec::new();
        }
        self.received.iter().enumerate().filter(|(_, r)| !**r).map(|(i, _)| i as i32).take(MAX_MISSING_PER_REQUEST).collect()
    }
}

/// Os downloads de arquivos da sala pelo UDP da sala.
#[derive(Default)]
pub struct RoomBlobDownloads {
    active: DotnetDict<String, Download>,
}

impl RoomBlobDownloads {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.active.len()
    }

    pub fn is_empty(&self) -> bool {
        self.active.is_empty()
    }

    pub fn is_active(&self, id: &str) -> bool {
        self.active.contains_key(&id.to_string())
    }

    /// Começa a baixar (o primeiro pedido sai no próximo [`Self::due`]). `false` se já está baixando (as fontes novas
    /// entram na lista) ou não cabe.
    pub fn start(&mut self, id: &str, size: i32, sources: &[Uuid], now: NetTime) -> bool {
        let mut list: Vec<Uuid> = Vec::new();
        for source in sources {
            if !source.is_nil() && !list.contains(source) {
                list.push(*source);
            }
        }
        if !blob::is_valid_id(Some(id)) || size <= 0 || size > MAX_IMAGE_BYTES || list.is_empty() {
            return false;
        }
        if let Some(existing) = self.active.get_mut(&id.to_string()) {
            for source in list {
                if !existing.sources.contains(&source) {
                    existing.sources.push(source);
                }
            }
            return false;
        }
        if self.active.len() >= MAX_ACTIVE {
            return false;
        }
        let download = Download {
            id: id.to_string(),
            size,
            sources: list,
            source: 0,
            data: vec![0; size as usize],
            received: vec![false; blob::chunk_count(size) as usize],
            received_count: 0,
            attempts: 0,
            started: now,
            next_request: now,
        };
        self.active.insert(id.to_string(), download);
        true
    }

    /// Um pedaço chegou. Devolve o arquivo quando ele fica completo e o hash confere; `None` enquanto falta algo (ou se o
    /// pedaço não é de um download ativo, de quem foi pedido).
    pub fn accept(&mut self, id: &str, from: Uuid, size: i32, index: i32, data: &[u8], now: NetTime) -> Option<Vec<u8>> {
        let key = id.to_string();
        let download = self.active.get_mut(&key)?;
        if download.size != size || download.current_source() != from {
            return None;
        }
        if index < 0 || index as usize >= download.received.len() || download.received[index as usize] {
            return None;
        }
        if data.len() as i32 != blob::chunk_length(size, index) {
            return None;
        }
        let at = index as usize * CHUNK_BYTES;
        download.data[at..at + data.len()].copy_from_slice(data);
        download.received[index as usize] = true;
        download.received_count += 1;
        download.attempts = 0;
        download.next_request = now.add_ms(QUIET_MS);
        if download.received_count < download.received.len() {
            return None;
        }
        if blob::id_of(&download.data) == id {
            return self.active.remove(&key).map(|d| d.data);
        }
        // Conteúdo errado (alguém mandou lixo): recomeça com a próxima pessoa.
        download.received.fill(false);
        download.received_count = 0;
        download.next_source(now);
        if download.exhausted() {
            self.active.remove(&key);
        }
        None
    }

    /// Pedidos para mandar agora e os downloads que desistiram (ninguém mandou o arquivo).
    pub fn due(&mut self, now: NetTime) -> (Vec<BlobAsk>, Vec<String>) {
        let mut asks = Vec::new();
        let mut failed = Vec::new();
        for (_, download) in self.active.iter_mut() {
            if now.utc_ticks - download.started.utc_ticks > GIVE_UP_AFTER_MS * TICKS_PER_MS {
                failed.push(download.id.clone());
                continue;
            }
            if now < download.next_request {
                continue;
            }
            if download.attempts >= MAX_ATTEMPTS_PER_SOURCE {
                download.next_source(now);
            }
            if download.exhausted() {
                failed.push(download.id.clone());
                continue;
            }
            download.attempts += 1;
            // Espera um pouco mais a cada tentativa sem resposta.
            download.next_request = now.add_ms(QUIET_MS * download.attempts as i64);
            asks.push(BlobAsk { id: download.id.clone(), source: download.current_source(), missing: download.missing() });
        }
        for id in &failed {
            self.active.remove(id);
        }
        (asks, failed)
    }

    /// Quem sumiu da sala não vai mandar: passa para a próxima pessoa na hora.
    pub fn forget(&mut self, source: Uuid, now: NetTime) {
        for (_, download) in self.active.iter_mut() {
            if download.current_source() == source {
                download.next_source(now);
                download.next_request = now;
            }
        }
    }
}

// ───────────────────────── Mensagens de voz ouvidas ─────────────────────────

pub const MAX_PLAYED: usize = 5000;

/// As mensagens de voz que você já ouviu (a bolinha de "não ouvida" some), guardadas cifradas neste PC: um registro com
/// a lista de ids em JSON, das mais antigas para as mais recentes.
pub struct PlayedVoiceNotes {
    log: Option<EncryptedLog>,
    order: VecDeque<String>,
    played: HashSet<String>,
    max: usize,
    /// O último erro ao abrir ou gravar a lista.
    pub last_error: Option<String>,
}

impl PlayedVoiceNotes {
    /// Sem caminho ou sem chave (de 32 bytes), fica só na memória.
    pub fn new(path: Option<&Path>, key: Option<&[u8]>, max_entries: usize) -> Self {
        let mut notes =
            Self { log: None, order: VecDeque::new(), played: HashSet::new(), max: max_entries.clamp(1, MAX_PLAYED), last_error: None };
        let (Some(path), Some(key)) = (path, key) else { return notes };
        let Ok(log) = EncryptedLog::new(path, key) else { return notes };
        match log.read_all(1) {
            Ok(records) => {
                if let Some(record) = records.first() {
                    match parse_ids(record) {
                        Some(ids) => {
                            let valid: Vec<String> = ids.into_iter().filter(|id| blob::is_valid_id(Some(id))).collect();
                            let skip = valid.len().saturating_sub(notes.max);
                            for id in valid.into_iter().skip(skip) {
                                notes.remember(id);
                            }
                        }
                        None => notes.last_error = Some("A lista de mensagens de voz ouvidas não abriu: JSON inválido".into()),
                    }
                }
            }
            Err(e) => notes.last_error = Some(format!("A lista de mensagens de voz ouvidas não abriu: {e}")),
        }
        notes.log = Some(log);
        notes
    }

    pub fn contains(&self, id: &str) -> bool {
        self.played.contains(id)
    }

    /// Os ids, das mais antigas para as mais recentes.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.order.iter().map(String::as_str)
    }

    /// Marca como ouvida. `false` se já estava.
    pub fn add(&mut self, id: &str) -> bool {
        if !blob::is_valid_id(Some(id)) || self.played.contains(id) {
            return false;
        }
        self.remember(id.to_string());
        self.save();
        true
    }

    fn remember(&mut self, id: String) {
        if self.played.contains(&id) {
            return;
        }
        self.played.insert(id.clone());
        self.order.push_back(id);
        while self.order.len() > self.max {
            if let Some(oldest) = self.order.pop_front() {
                self.played.remove(&oldest);
            }
        }
    }

    fn save(&mut self) {
        let Some(log) = &self.log else { return };
        let body = format!("[{}]", self.order.iter().map(|id| json::string(id)).collect::<Vec<_>>().join(","));
        if let Err(e) = log.rewrite([body.as_bytes()]) {
            self.last_error = Some(format!("A lista de mensagens de voz ouvidas não foi gravada: {e}"));
        }
    }
}

/// A lista como o `JsonSerializer.Deserialize<string[]>` lê: `null` vale vazia, itens `null` passam (e são descartados
/// depois por não serem ids), qualquer outro tipo recusa tudo.
fn parse_ids(record: &[u8]) -> Option<Vec<String>> {
    match serde_json::from_slice::<serde_json::Value>(record).ok()? {
        serde_json::Value::Null => Some(Vec::new()),
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|item| match item {
                serde_json::Value::Null => None,
                serde_json::Value::String(s) => Some(Some(s)),
                _ => Some(None),
            })
            .collect(),
        _ => None,
    }
}
