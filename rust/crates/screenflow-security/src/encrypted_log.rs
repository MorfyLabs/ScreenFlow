//! Arquivo de registros cifrados (AES-256-GCM), só acrescentando no fim: o histórico de um servidor ou de uma conversa
//! privada. Porta de `EncryptedLog.cs`, no mesmo formato: "SFL1", depois cada registro como
//! `[tamanho (4, big-endian)][nonce (12)][texto cifrado][etiqueta (16)]`, com "SFL1" como dado autenticado.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, Key, KeyInit, Nonce};
use rand_core::{OsRng, RngCore};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use zeroize::Zeroizing;

const MAGIC: &[u8; 4] = b"SFL1";
pub const MAX_RECORD_BYTES: usize = 256 * 1024;
const NONCE_BYTES: usize = 12;
const TAG_BYTES: usize = 16;

pub struct EncryptedLog {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    gate: Mutex<()>,
}

impl EncryptedLog {
    pub fn new(path: impl Into<PathBuf>, key: &[u8]) -> Result<Self, &'static str> {
        let key: [u8; 32] = key.try_into().map_err(|_| "A chave do histórico precisa ter 32 bytes.")?;
        Ok(Self { path: path.into(), key: Zeroizing::new(key), gate: Mutex::new(()) })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn len(&self) -> u64 {
        fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn aes(&self) -> Aes256Gcm {
        Aes256Gcm::new(&Key::<Aes256Gcm>::from(*self.key))
    }

    fn seal(&self, plain: &[u8]) -> Vec<u8> {
        let mut nonce = [0u8; NONCE_BYTES];
        OsRng.fill_bytes(&mut nonce);
        let sealed = self.aes().encrypt(&Nonce::from(nonce), Payload { msg: plain, aad: MAGIC }).expect("AES-GCM não falha");
        let mut out = Vec::with_capacity(4 + NONCE_BYTES + sealed.len());
        out.extend_from_slice(&((NONCE_BYTES + sealed.len()) as i32).to_be_bytes());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        out
    }

    fn open(&self, data: &[u8]) -> Option<Vec<u8>> {
        let (nonce, sealed) = data.split_at(NONCE_BYTES);
        let nonce: [u8; NONCE_BYTES] = nonce.try_into().ok()?;
        self.aes().decrypt(&Nonce::from(nonce), Payload { msg: sealed, aad: MAGIC }).ok()
    }

    fn has_magic(file: &mut File) -> io::Result<bool> {
        let mut magic = [0u8; 4];
        file.seek(SeekFrom::Start(0))?;
        Ok(read_full(file, &mut magic)? == 4 && &magic == MAGIC)
    }

    /// Acrescenta um registro no fim do arquivo.
    pub fn append(&self, record: &[u8]) -> io::Result<()> {
        if record.is_empty() || record.len() > MAX_RECORD_BYTES {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "registro vazio ou grande demais"));
        }
        let sealed = self.seal(record);
        let _gate = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&self.path)?;
        if file.metadata()?.len() == 0 {
            file.write_all(MAGIC)?;
        } else if !Self::has_magic(&mut file)? {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "O arquivo do histórico não é do ScreenFlow."));
        }
        file.seek(SeekFrom::End(0))?;
        file.write_all(&sealed)?;
        file.flush()
    }

    /// Os registros que abrem com a chave, do mais antigo para o mais novo (só os últimos `max`). Um pedaço quebrado no
    /// fim é ignorado; um registro que não abre (mexido) é pulado.
    pub fn read_all(&self, max: usize) -> io::Result<Vec<Vec<u8>>> {
        let _gate = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let mut file = match File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        if !Self::has_magic(&mut file)? {
            return Ok(Vec::new());
        }
        // Em blocos: são milhares de registros pequenos, e o antivírus olha cada leitura.
        let mut file = io::BufReader::with_capacity(256 * 1024, file);
        let mut records = VecDeque::new();
        let mut header = [0u8; 4];
        loop {
            if read_full(&mut file, &mut header)? != 4 {
                break;
            }
            let length = i32::from_be_bytes(header);
            if length <= (NONCE_BYTES + TAG_BYTES) as i32 || length as usize > MAX_RECORD_BYTES + NONCE_BYTES + TAG_BYTES {
                break;
            }
            let mut data = vec![0u8; length as usize];
            if read_full(&mut file, &mut data)? != data.len() {
                break;
            }
            let Some(plain) = self.open(&data) else { continue };
            records.push_back(plain);
            if records.len() > max {
                records.pop_front();
            }
        }
        Ok(records.into())
    }

    /// Reescreve o arquivo só com estes registros (num temporário, trocado de uma vez).
    pub fn rewrite<'a>(&self, records: impl IntoIterator<Item = &'a [u8]>) -> io::Result<()> {
        let _gate = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut temp = self.path.clone().into_os_string();
        temp.push(".tmp");
        let temp = PathBuf::from(temp);
        {
            let mut file = File::create(&temp)?;
            file.write_all(MAGIC)?;
            for record in records {
                if !record.is_empty() && record.len() <= MAX_RECORD_BYTES {
                    file.write_all(&self.seal(record))?;
                }
            }
            file.sync_all()?;
        }
        fs::rename(&temp, &self.path)
    }

    pub fn delete(&self) -> io::Result<()> {
        let _gate = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

fn read_full(file: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut total = 0;
    while total < buffer.len() {
        match file.read(&mut buffer[total..])? {
            0 => break,
            n => total += n,
        }
    }
    Ok(total)
}

/// Um histórico de mensagens (qualquer tipo que vire JSON) num [`EncryptedLog`]. Porta de `EncryptedHistory<T>`.
pub struct EncryptedHistory<T> {
    log: EncryptedLog,
    keep: usize,
    max_bytes: u64,
    appended: Mutex<u64>,
    _items: std::marker::PhantomData<fn() -> T>,
}

impl<T: Serialize + DeserializeOwned> EncryptedHistory<T> {
    pub fn new(path: impl Into<PathBuf>, key: &[u8]) -> Result<Self, &'static str> {
        Self::with_limits(path, key, 2000, 8 * 1024 * 1024)
    }

    pub fn with_limits(path: impl Into<PathBuf>, key: &[u8], keep: usize, max_bytes: u64) -> Result<Self, &'static str> {
        Ok(Self { log: EncryptedLog::new(path, key)?, keep, max_bytes, appended: Mutex::new(0), _items: std::marker::PhantomData })
    }

    pub fn path(&self) -> &Path {
        self.log.path()
    }

    /// As últimas `max` mensagens guardadas (as que não abrem ou não leem ficam de fora).
    pub fn load(&self, max: usize) -> Vec<T> {
        match self.log.read_all(max) {
            Ok(records) => records.iter().filter_map(|r| serde_json::from_slice(r).ok()).collect(),
            Err(_) => Vec::new(),
        }
    }

    pub fn append(&self, item: &T) -> io::Result<()> {
        let record = serde_json::to_vec(item).map_err(io::Error::other)?;
        self.log.append(&record)?;
        let mut appended = self.appended.lock().unwrap_or_else(|e| e.into_inner());
        *appended += 1;
        if (*appended).is_multiple_of(50) && self.log.len() > self.max_bytes {
            drop(appended);
            self.compact()?;
        }
        Ok(())
    }

    /// Tira as mensagens que `matches` aceita. Devolve quantas saíram.
    pub fn remove(&self, matches: impl Fn(&T) -> bool) -> io::Result<usize> {
        let mut kept = Vec::new();
        let mut removed = 0;
        for record in self.log.read_all(usize::MAX)? {
            if serde_json::from_slice::<T>(&record).is_ok_and(|item| matches(&item)) {
                removed += 1;
                continue;
            }
            kept.push(record);
        }
        if removed > 0 {
            self.log.rewrite(kept.iter().map(Vec::as_slice))?;
        }
        Ok(removed)
    }

    pub fn replace_all<'a>(&self, items: impl IntoIterator<Item = &'a T>) -> io::Result<()>
    where
        T: 'a,
    {
        let records: Vec<Vec<u8>> = items.into_iter().filter_map(|i| serde_json::to_vec(i).ok()).collect();
        self.log.rewrite(records.iter().map(Vec::as_slice))
    }

    /// Fica só com as `keep` mais novas.
    pub fn compact(&self) -> io::Result<()> {
        let records = self.log.read_all(self.keep)?;
        self.log.rewrite(records.iter().map(Vec::as_slice))
    }

    pub fn delete(&self) -> io::Result<()> {
        self.log.delete()
    }
}
