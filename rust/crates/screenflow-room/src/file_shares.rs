//! Os arquivos que este PC mandou no chat (o que o servidor de arquivos pode entregar) e os que ele já baixou. Porta de
//! `Files/FileShares.cs` (`FileShareRegistry`, `FileHasher`, `FileReceipts`), com o mesmo arquivo cifrado e o mesmo
//! JSON da versão em C#: quem atualiza continua compartilhando o que já tinha mandado.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use screenflow_security::b64;
use screenflow_security::encrypted_log::EncryptedLog;

use crate::attachments::{self, ChatFile};
use crate::dict::DotnetDict;
use crate::file_transfer::{HASH_BYTES, KEY_BYTES, MAX_FILE_BYTES, SHARE_BYTES};
use crate::files::{self, ChatFileKind};
use crate::json;
use crate::net_time::{NetTime, TICKS_PER_SECOND, UNIX_EPOCH_TICKS};
use crate::stj::{self, Bad, Read as StjRead};
use crate::text;

/// Quanto vale um arquivo mandado (30 dias), em ticks.
pub const LIFETIME_TICKS: i64 = 30 * 24 * 3600 * TICKS_PER_SECOND;
pub const MAX_SHARES: usize = 2000;
pub const MAX_RECEIPTS: usize = 2000;

type Random = Box<dyn FnMut(usize) -> Vec<u8> + Send>;
type Clock = Box<dyn Fn() -> NetTime + Send + Sync>;

fn os_random(length: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; length];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut bytes);
    bytes
}

/// Os ticks (UTC) de uma hora do sistema, como o `DateTime.Ticks` da data de gravação do arquivo.
pub fn ticks_of(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => UNIX_EPOCH_TICKS + (after.as_nanos() / 100) as i64,
        Err(before) => UNIX_EPOCH_TICKS - (before.duration().as_nanos() / 100) as i64,
    }
}

/// O caminho completo, como o `Path.GetFullPath` (no Windows é a própria função do sistema que o .NET usa).
pub fn full_path(path: &str) -> String {
    #[cfg(windows)]
    {
        std::path::absolute(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string())
    }
    #[cfg(not(windows))]
    {
        // No Linux o .NET junta com a pasta atual e tira ".", ".." e barras repetidas.
        let joined = if path.starts_with('/') {
            path.to_string()
        } else {
            let current = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_else(|_| "/".into());
            format!("{current}/{path}")
        };
        let mut parts: Vec<&str> = Vec::new();
        for part in joined.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                other => parts.push(other),
            }
        }
        let mut out = format!("/{}", parts.join("/"));
        if joined.ends_with('/') && out.len() > 1 {
            out.push('/');
        }
        out
    }
}

/// `Path.GetFileName`: o que vem depois da última barra.
fn file_name_of(path: &str) -> &str {
    let cut = if cfg!(windows) { path.rfind(['/', '\\', ':']) } else { path.rfind('/') };
    match cut {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

/// Um arquivo que este PC mandou no chat: onde ele está, como ele estava quando foi mandado (tamanho, data e SHA-256)
/// e a chave do anexo. Quem pede recebe o arquivo de onde ele está (nada é copiado).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileShareEntry {
    pub share: String,
    pub path: String,
    pub name: String,
    pub size: i64,
    /// A data de gravação do arquivo (ticks UTC).
    pub write_ticks: i64,
    pub hash: String,
    /// A chave do anexo, em base64.
    pub key: String,
    pub created: NetTime,
    pub peer: Option<Uuid>,
}

impl FileShareEntry {
    pub fn key_bytes(&self) -> Option<Vec<u8>> {
        b64::decode(&self.key)
    }

    /// O anexo da mensagem, com a porta e os IPs deste PC.
    pub fn to_chat_file(&self, port: i32, kind: ChatFileKind, duration: i32, addresses: &[String]) -> ChatFile {
        let list: Vec<String> = addresses.iter().take(ChatFile::MAX_ADDRESSES).cloned().collect();
        ChatFile {
            share: self.share.clone(),
            name: self.name.clone(),
            size: self.size,
            hash: self.hash.clone(),
            key: self.key.clone(),
            port,
            kind: kind as u8,
            duration,
            addresses: (!list.is_empty()).then_some(list),
        }
    }

    fn to_json(&self) -> String {
        format!(
            "{{\"Share\":{},\"Path\":{},\"Name\":{},\"Size\":{},\"WriteTicks\":{},\"Hash\":{},\"Key\":{},\"Created\":\"{}\",\"Peer\":{}}}",
            json::string(&self.share),
            json::string(&self.path),
            json::string(&self.name),
            self.size,
            self.write_ticks,
            json::string(&self.hash),
            json::string(&self.key),
            self.created.to_json(),
            self.peer.map_or("null".into(), |p| format!("\"{}\"", p.hyphenated()))
        )
    }
}

/// Uma hora guardada: faltando vale `DateTimeOffset.MinValue`; nula ou fora do formato invalida a lista.
fn time_field(object: &serde_json::Map<String, Value>, key: &str) -> StjRead<NetTime> {
    match object.get(key) {
        None => Ok(NetTime::MIN),
        Some(Value::String(s)) => NetTime::parse_json(s).ok_or(Bad),
        _ => Err(Bad),
    }
}

/// Uma lista guardada: `null` vale vazia; qualquer outra coisa que não seja uma lista de objetos invalida tudo. Um item
/// nulo é pulado (no C# ele derruba o ScreenFlow ao abrir; só acontece com o arquivo mexido à mão).
fn read_list<T>(data: &[u8], item: impl Fn(&serde_json::Map<String, Value>) -> StjRead<T>) -> Option<Vec<T>> {
    let value: Value = serde_json::from_slice(data).ok()?;
    let items = match value {
        Value::Null => return Some(Vec::new()),
        Value::Array(items) => items,
        _ => return None,
    };
    let mut list = Vec::with_capacity(items.len());
    for value in &items {
        match value {
            Value::Null => {}
            Value::Object(object) => list.push(item(object).ok()?),
            _ => return None,
        }
    }
    Some(list)
}

/// Um registro como veio do disco (ainda sem conferir).
struct RawEntry {
    share: Option<String>,
    path: Option<String>,
    name: Option<String>,
    size: i64,
    write_ticks: i64,
    hash: Option<String>,
    key: Option<String>,
    created: NetTime,
    peer: Option<Uuid>,
}

fn read_entry(object: &serde_json::Map<String, Value>) -> StjRead<RawEntry> {
    let share = stj::string_field(object, "Share")?;
    let path = stj::string_field(object, "Path")?;
    let name = stj::string_field(object, "Name")?;
    let size = stj::int_field::<i64>(object, "Size")?;
    let write_ticks = stj::int_field::<i64>(object, "WriteTicks")?;
    let hash = stj::string_field(object, "Hash")?;
    let key = stj::string_field(object, "Key")?;
    let created = time_field(object, "Created")?;
    let peer = match object.get("Peer") {
        None | Some(Value::Null) => None,
        Some(_) => Some(stj::guid_field(object, "Peer")?),
    };
    Ok(RawEntry { share, path, name, size, write_ticks, hash, key, created, peer })
}

struct Shares {
    map: DotnetDict<String, FileShareEntry>,
    random: Random,
}

/// Os arquivos que este PC mandou no chat, guardados cifrados (as chaves dos anexos vão aqui). Cada um vale por 30 dias;
/// depois disso, ou se você parar de compartilhar, quem pedir ouve que não tem mais. Pode ser usado de várias threads.
pub struct FileShareRegistry {
    log: Option<EncryptedLog>,
    state: Mutex<Shares>,
    now: Clock,
    last_warning: Mutex<Option<String>>,
}

impl FileShareRegistry {
    /// Sem caminho (ou sem chave de 32 bytes), fica só na memória.
    pub fn new(path: Option<&Path>, key: Option<&[u8]>) -> Self {
        Self::with_clock(path, key, NetTime::now)
    }

    pub fn with_clock(path: Option<&Path>, key: Option<&[u8]>, now: impl Fn() -> NetTime + Send + Sync + 'static) -> Self {
        let log = match (path, key) {
            (Some(path), Some(key)) if key.len() == 32 => EncryptedLog::new(path, key).ok(),
            _ => None,
        };
        let registry = Self {
            log,
            state: Mutex::new(Shares { map: DotnetDict::new(), random: Box::new(os_random) }),
            now: Box::new(now),
            last_warning: Mutex::new(None),
        };
        registry.load();
        registry
    }

    /// Troca o sorteio dos ids e das chaves (nos testes).
    pub fn with_random(self, random: impl FnMut(usize) -> Vec<u8> + Send + 'static) -> Self {
        self.lock().random = Box::new(random);
        self
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Shares> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn warn(&self, text: String) {
        *self.last_warning.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
    }

    /// O último aviso (lista que não abriu ou não foi gravada), uma vez só.
    pub fn take_warning(&self) -> Option<String> {
        self.last_warning.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    pub fn len(&self) -> usize {
        self.lock().map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Todos, na ordem em que são gravados.
    pub fn entries(&self) -> Vec<FileShareEntry> {
        self.lock().map.values().cloned().collect()
    }

    /// Passa a compartilhar um arquivo (já com o SHA-256). Devolve o registro com o id e a chave novos; `None` se o hash
    /// não tem 32 bytes ou o tamanho está fora de 1 byte a 4 GB.
    pub fn add(&self, path: &str, hash: &[u8], size: i64, write_ticks: i64, peer: Option<Uuid>, name: Option<&str>) -> Option<FileShareEntry> {
        if hash.len() != HASH_BYTES || size <= 0 || size > MAX_FILE_BYTES {
            return None;
        }
        let entry = {
            let mut state = self.lock();
            let share = text::hex(&(state.random)(SHARE_BYTES));
            let key = b64::encode((state.random)(KEY_BYTES));
            let entry = FileShareEntry {
                share,
                path: full_path(path),
                name: files::clean(Some(name.unwrap_or_else(|| file_name_of(path)))),
                size,
                write_ticks,
                hash: text::hex(hash),
                key,
                created: (self.now)(),
                peer,
            };
            state.map.insert(entry.share.clone(), entry.clone());
            self.prune(&mut state);
            entry
        };
        self.save();
        Some(entry)
    }

    /// O arquivo, se ainda vale (um que passou dos 30 dias sai da lista aqui).
    pub fn find(&self, share: &str) -> Option<FileShareEntry> {
        {
            let state = self.lock();
            let entry = state.map.get(&share.to_string())?;
            if (self.now)().utc_ticks - entry.created.utc_ticks <= LIFETIME_TICKS {
                return Some(entry.clone());
            }
        }
        self.remove(share);
        None
    }

    /// Para de compartilhar (quem pedir depois ouve que não tem mais).
    pub fn remove(&self, share: &str) -> bool {
        let removed = self.lock().map.remove(&share.to_string()).is_some();
        if removed {
            self.save();
        }
        removed
    }

    fn prune(&self, state: &mut Shares) {
        let now = (self.now)();
        let old: Vec<String> =
            state.map.values().filter(|e| now.utc_ticks - e.created.utc_ticks > LIFETIME_TICKS).map(|e| e.share.clone()).collect();
        for share in old {
            state.map.remove(&share);
        }
        if state.map.len() <= MAX_SHARES {
            return;
        }
        let mut by_age: Vec<&FileShareEntry> = state.map.values().collect();
        by_age.sort_by_key(|e| e.created);
        let old: Vec<String> = by_age.iter().take(state.map.len() - MAX_SHARES).map(|e| e.share.clone()).collect();
        for share in old {
            state.map.remove(&share);
        }
    }

    /// O JSON gravado (o mesmo da versão em C#).
    pub fn to_json(&self) -> String {
        let state = self.lock();
        format!("[{}]", state.map.values().map(FileShareEntry::to_json).collect::<Vec<_>>().join(","))
    }

    fn save(&self) {
        let Some(log) = &self.log else { return };
        let json = self.to_json();
        if let Err(e) = log.rewrite([json.as_bytes()]) {
            self.warn(format!("A lista de arquivos mandados não foi gravada: {e}"));
        }
    }

    fn load(&self) {
        let Some(log) = &self.log else { return };
        let records = match log.read_all(1) {
            Ok(records) => records,
            Err(e) => return self.warn(format!("A lista de arquivos mandados não abriu: {e}")),
        };
        let Some(record) = records.first() else { return };
        let Some(list) = read_list(record, read_entry) else {
            return self.warn("A lista de arquivos mandados não abriu: JSON inválido".into());
        };
        let mut state = self.lock();
        for RawEntry { share, path, name, size, write_ticks, hash, key, created, peer } in list {
            if !text::is_hex(share.as_deref(), SHARE_BYTES)
                || !text::is_hex(hash.as_deref(), HASH_BYTES)
                || !attachments::is_key(key.as_deref())
                || path.as_deref().is_none_or(str::is_empty)
                || size <= 0
            {
                continue;
            }
            let entry = FileShareEntry {
                share: share.unwrap(),
                path: path.unwrap(),
                name: files::clean(name.as_deref()),
                size,
                write_ticks,
                hash: hash.unwrap(),
                key: key.unwrap(),
                created,
                peer,
            };
            state.map.insert(entry.share.clone(), entry);
        }
        self.prune(&mut state);
    }
}

/// SHA-256 de um arquivo inteiro, lendo aos pedaços de 1 MB (nunca o arquivo inteiro na memória). `progress` recebe de 0
/// a 1 a cada 16 MB e no fim.
pub fn hash_file(path: &Path, mut progress: impl FnMut(f64)) -> io::Result<[u8; HASH_BYTES]> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut hash = Sha256::new();
    append_hash(&mut hash, &mut file, length, &mut progress)?;
    Ok(hash.finalize().into())
}

/// Soma ao hash os próximos `count` bytes de `stream` (erro se ele acabar antes).
pub fn append_hash(hash: &mut Sha256, stream: &mut impl Read, count: u64, progress: &mut impl FnMut(f64)) -> io::Result<()> {
    const BUFFER_BYTES: usize = 1024 * 1024;
    let mut buffer = vec![0u8; BUFFER_BYTES];
    let (mut done, mut last_report) = (0u64, 0u64);
    while done < count {
        let want = BUFFER_BYTES.min((count - done) as usize);
        let read = stream.read(&mut buffer[..want])?;
        if read == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "O arquivo acabou antes do esperado."));
        }
        hash.update(&buffer[..read]);
        done += read as u64;
        if done - last_report >= 16 * BUFFER_BYTES as u64 || done == count {
            last_report = done;
            progress(if count == 0 { 1.0 } else { done as f64 / count as f64 });
        }
    }
    Ok(())
}

/// Um arquivo do chat que este PC baixou (e conferiu): onde ele ficou.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileReceipt {
    pub share: String,
    pub path: String,
    pub completed: NetTime,
}

impl FileReceipt {
    fn to_json(&self) -> String {
        format!("{{\"Share\":{},\"Path\":{},\"Completed\":\"{}\"}}", json::string(&self.share), json::string(&self.path), self.completed.to_json())
    }
}

/// Os arquivos do chat que este PC já baixou, para o cartão da mensagem mostrar "Abrir" e "Mostrar na pasta" depois que
/// o ScreenFlow abre de novo. Cifrado (os nomes e as pastas são da sua conta).
pub struct FileReceipts {
    log: Option<EncryptedLog>,
    map: Mutex<DotnetDict<String, FileReceipt>>,
    last_warning: Mutex<Option<String>>,
}

impl FileReceipts {
    pub fn new(path: Option<&Path>, key: Option<&[u8]>) -> Self {
        let log = match (path, key) {
            (Some(path), Some(key)) if key.len() == 32 => EncryptedLog::new(path, key).ok(),
            _ => None,
        };
        let receipts = Self { log, map: Mutex::new(DotnetDict::new()), last_warning: Mutex::new(None) };
        receipts.load();
        receipts
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, DotnetDict<String, FileReceipt>> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn warn(&self, text: String) {
        *self.last_warning.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
    }

    pub fn take_warning(&self) -> Option<String> {
        self.last_warning.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    pub fn find(&self, share: &str) -> Option<FileReceipt> {
        self.lock().get(&share.to_string()).cloned()
    }

    /// Todos, na ordem em que são gravados.
    pub fn receipts(&self) -> Vec<FileReceipt> {
        self.lock().values().cloned().collect()
    }

    pub fn add(&self, share: &str, path: &str, now: NetTime) {
        {
            let mut map = self.lock();
            map.insert(share.to_string(), FileReceipt { share: share.to_string(), path: path.to_string(), completed: now });
            if map.len() > MAX_RECEIPTS {
                let mut by_age: Vec<&FileReceipt> = map.values().collect();
                by_age.sort_by_key(|r| r.completed);
                let old: Vec<String> = by_age.iter().take(map.len() - MAX_RECEIPTS).map(|r| r.share.clone()).collect();
                for share in old {
                    map.remove(&share);
                }
            }
        }
        self.save();
    }

    pub fn remove(&self, share: &str) {
        let removed = self.lock().remove(&share.to_string()).is_some();
        if removed {
            self.save();
        }
    }

    /// O JSON gravado (o mesmo da versão em C#).
    pub fn to_json(&self) -> String {
        format!("[{}]", self.lock().values().map(FileReceipt::to_json).collect::<Vec<_>>().join(","))
    }

    fn save(&self) {
        let Some(log) = &self.log else { return };
        let json = self.to_json();
        if let Err(e) = log.rewrite([json.as_bytes()]) {
            self.warn(format!("A lista de arquivos baixados não foi gravada: {e}"));
        }
    }

    fn load(&self) {
        let Some(log) = &self.log else { return };
        let records = match log.read_all(1) {
            Ok(records) => records,
            Err(e) => return self.warn(format!("A lista de arquivos baixados não abriu: {e}")),
        };
        let Some(record) = records.first() else { return };
        let read = |object: &serde_json::Map<String, Value>| -> StjRead<(Option<String>, Option<String>, NetTime)> {
            Ok((stj::string_field(object, "Share")?, stj::string_field(object, "Path")?, time_field(object, "Completed")?))
        };
        let Some(list) = read_list(record, read) else {
            return self.warn("A lista de arquivos baixados não abriu: JSON inválido".into());
        };
        let mut map = self.lock();
        for (share, path, completed) in list {
            if text::is_hex(share.as_deref(), SHARE_BYTES) && !text::is_null_or_white_space(path.as_deref()) {
                let share = share.unwrap();
                map.insert(share.clone(), FileReceipt { share, path: path.unwrap(), completed });
            }
        }
    }
}
