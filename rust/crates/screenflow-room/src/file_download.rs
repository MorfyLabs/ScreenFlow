//! O download de um arquivo do chat, direto do PC de quem mandou. Porta de `Files/FileDownload.cs`. Aqui fica o ponto
//! guardado (cifrado, no mesmo formato da versão em C#), para continuar depois, mesmo com o PC desligado no meio, e o
//! download em si, numa thread própria.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use screenflow_security::b64;
use serde_json::Value;
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

use crate::attachments::ChatFile;
use crate::direct_store::file_json;
use crate::file_shares::full_path;
use crate::file_transfer::{
    self as protocol, CHUNK_BYTES, FRAME_HEADER_BYTES, FileTransferStatus, FrameCipher, KEY_BYTES, RANDOM_BYTES, RESPONSE_BYTES, SHARE_BYTES,
    TAG_BYTES,
};
use crate::files;
use crate::json;
use crate::net_time::NetTime;
use crate::stj::{self, Bad};
use crate::text;
use screenflow_security::encrypted_log::EncryptedLog;

/// O pedaço baixado fica ao lado do destino com este fim, até conferir.
pub const PART_SUFFIX: &str = ".sfpart";

/// Onde guardar o ponto do download de `share`.
pub fn state_path(folder: &Path, share: &str) -> PathBuf {
    folder.join(format!("{share}.state"))
}

/// Onde um download parou.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDownloadCheckpoint {
    pub file: ChatFile,
    pub destination: String,
    pub confirmed: i64,
    pub updated: NetTime,
}

impl FileDownloadCheckpoint {
    /// O JSON gravado (o mesmo da versão em C#).
    pub fn to_json(&self) -> String {
        format!(
            "{{\"File\":{},\"Destination\":{},\"Confirmed\":{},\"Updated\":\"{}\"}}",
            file_json(&self.file),
            json::string(&self.destination),
            self.confirmed,
            self.updated.to_json()
        )
    }

    /// Lê o JSON. `None` se não abre (JSON ruim, tipo errado, sem o arquivo).
    pub fn parse(data: &[u8]) -> Option<Self> {
        let Ok(Value::Object(object)) = serde_json::from_slice::<Value>(data) else { return None };
        let read = || -> Result<Option<Self>, Bad> {
            let file = match stj::object_field(&object, "File")? {
                Some(file) => stj::read_file(file)?,
                None => None,
            };
            let destination = stj::string_field(&object, "Destination")?;
            let confirmed = stj::int_field::<i64>(&object, "Confirmed")?;
            let updated = match object.get("Updated") {
                None => NetTime::MIN,
                Some(Value::String(s)) => NetTime::parse_json(s).ok_or(Bad)?,
                _ => return Err(Bad),
            };
            // Sem o arquivo ou com um texto nulo, não tem o que continuar (no C# isso quebra e vira "não abriu").
            let (Some(file), Some(destination)) = (file, destination) else { return Ok(None) };
            Ok(Some(Self { file, destination, confirmed, updated }))
        };
        read().ok().flatten()
    }

    /// Grava cifrado em `path`.
    pub fn save(&self, path: &Path, key: &[u8]) -> std::io::Result<()> {
        let log = EncryptedLog::new(path, key).map_err(std::io::Error::other)?;
        log.rewrite([self.to_json().as_bytes()])
    }

    /// Lê o ponto guardado em `path` (`None` se não existe ou não abre).
    pub fn read(path: &Path, key: &[u8]) -> Option<Self> {
        if !path.exists() {
            return None;
        }
        let records = EncryptedLog::new(path, key).ok()?.read_all(1).ok()?;
        Self::parse(records.first()?)
    }
}

/// Um download que tinha parado (o ScreenFlow fechou no meio): volta pausado, a partir do que já tinha confirmado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoredDownload {
    pub file: ChatFile,
    /// O destino completo (`Path.GetFullPath`).
    pub destination: String,
    pub received: i64,
}

/// `FileDownload.Restore`: o ponto guardado em `state_path`, se ele vale (arquivo válido, destino, e o nome do arquivo de
/// estado bate com o id do arquivo).
pub fn restore(state_path: &Path, key: &[u8]) -> Option<RestoredDownload> {
    if key.len() != 32 {
        return None;
    }
    let records = EncryptedLog::new(state_path, key).ok()?.read_all(1).ok()?;
    let checkpoint = FileDownloadCheckpoint::parse(records.first()?)?;
    if !checkpoint.file.is_valid() || text::is_null_or_white_space(Some(&checkpoint.destination)) {
        return None;
    }
    if state_path.file_name()?.to_str()? != format!("{}.state", checkpoint.file.share) {
        return None;
    }
    Some(RestoredDownload {
        destination: full_path(&checkpoint.destination),
        received: checkpoint.confirmed.clamp(0, checkpoint.file.size),
        file: checkpoint.file,
    })
}

// ───────────────────────── O download ─────────────────────────

const MAX_ATTEMPTS: u32 = 6;
const CHECKPOINT_BYTES: i64 = 8 * 1024 * 1024;
const CHECKPOINT_EVERY: Duration = Duration::from_secs(2);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
const CHANGED_EVERY: Duration = Duration::from_millis(250);

const DISK_FULL: &str = "O disco encheu. Libere espaço e clique em Continuar.";
const NO_SOURCES: &str = "Quem mandou não está em nenhuma sala ou servidor agora.";
const UNREACHABLE: &str =
    "Não deu para falar com o PC de quem mandou (ele pode ter fechado o ScreenFlow, ou o firewall bloqueia a porta TCP de arquivos).";
const CONNECTION_LOST: &str = "A conexão com o PC de quem mandou caiu.";

/// Em que pé está um download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileDownloadState {
    Waiting,
    Connecting,
    Downloading,
    Verifying,
    Completed,
    Paused,
    Failed,
    Canceled,
}

/// O que a interface mostra de um download.
#[derive(Clone, Debug, PartialEq)]
pub struct FileDownloadStatus {
    pub state: FileDownloadState,
    pub received: i64,
    pub bytes_per_second: f64,
    /// Por que parou (`None` quando está tudo certo).
    pub error: Option<String>,
}

type Sources = Arc<dyn Fn() -> Vec<SocketAddr> + Send + Sync>;
type Changed = Arc<dyn Fn(&FileDownloadStatus) + Send + Sync>;
type RetryDelay = Arc<dyn Fn(u32) -> Duration + Send + Sync>;
type Random = Box<dyn FnMut(usize) -> Vec<u8> + Send>;

struct Inner {
    file: ChatFile,
    destination: String,
    part_path: PathBuf,
    state_path: PathBuf,
    store_key: Zeroizing<Vec<u8>>,
    status: Mutex<FileDownloadStatus>,
    last_changed: Mutex<Instant>,
    gate: Mutex<()>,
    running: AtomicBool,
    /// Pediram para pausar ou cancelar.
    stop: AtomicBool,
    cancel_requested: AtomicBool,
    wake: Condvar,
    sleeping: Mutex<()>,
    stream: Mutex<Option<TcpStream>>,
    handle: Mutex<Option<thread::JoinHandle<()>>>,
    retry_delay: Mutex<RetryDelay>,
    stall_timeout: Mutex<Duration>,
    changed: Mutex<Option<Changed>>,
    random: Mutex<Random>,
    last_warning: Mutex<Option<String>>,
}

/// Por que uma conexão parou.
enum Stop {
    /// Pausa ou cancelamento.
    Canceled,
    /// Quem tem o arquivo respondeu que não dá.
    Refused(FileTransferStatus),
    /// Nenhum endereço respondeu.
    Unreachable(&'static str),
    Io(io::Error),
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Stop::Io(error)
    }
}

/// O download de um arquivo do chat, direto do PC de quem mandou. Grava num ".sfpart" ao lado do destino, confere cada
/// bloco (AES-GCM) e o arquivo inteiro (SHA-256) antes de dar o nome de verdade, e continua de onde parou: se a conexão
/// cair, tenta de novo sozinho; se você pausar ou fechar o ScreenFlow, continua depois. Nunca abre o arquivo: no
/// Windows, ele ganha a marca de "veio da internet", então o próprio Windows avisa antes de rodar um programa baixado.
#[derive(Clone)]
pub struct FileDownload {
    inner: Arc<Inner>,
}

fn os_random(length: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; length];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut bytes);
    bytes
}

impl FileDownload {
    /// `destination` é onde o arquivo fica quando terminar; o ponto guardado vai em `state_folder`, cifrado com
    /// `store_key` (32 bytes).
    pub fn new(file: ChatFile, destination: &str, state_folder: &Path, store_key: &[u8]) -> Result<Self, &'static str> {
        if !file.is_valid() {
            return Err("Arquivo inválido.");
        }
        if store_key.len() != 32 {
            return Err("A chave precisa ter 32 bytes.");
        }
        let destination = full_path(destination);
        Ok(Self {
            inner: Arc::new(Inner {
                part_path: PathBuf::from(format!("{destination}{PART_SUFFIX}")),
                state_path: state_path(state_folder, &file.share),
                file,
                destination,
                store_key: Zeroizing::new(store_key.to_vec()),
                status: Mutex::new(FileDownloadStatus { state: FileDownloadState::Waiting, received: 0, bytes_per_second: 0.0, error: None }),
                last_changed: Mutex::new(Instant::now()),
                gate: Mutex::new(()),
                running: AtomicBool::new(false),
                stop: AtomicBool::new(false),
                cancel_requested: AtomicBool::new(false),
                wake: Condvar::new(),
                sleeping: Mutex::new(()),
                stream: Mutex::new(None),
                handle: Mutex::new(None),
                stall_timeout: Mutex::new(STALL_TIMEOUT),
                retry_delay: Mutex::new(Arc::new(|attempt| Duration::from_secs(16.min(1u64 << attempt.min(16))))),
                changed: Mutex::new(None),
                random: Mutex::new(Box::new(os_random)),
                last_warning: Mutex::new(None),
            }),
        })
    }

    /// Um download que tinha parado (o ScreenFlow fechou no meio): volta pausado, pronto para continuar.
    pub fn restore(state_path: &Path, store_key: &[u8]) -> Option<Self> {
        let restored = restore(state_path, store_key)?;
        let download = Self::new(restored.file, &restored.destination, state_path.parent()?, store_key).ok()?;
        {
            let mut status = download.inner.status.lock().unwrap();
            status.state = FileDownloadState::Paused;
            status.received = restored.received;
        }
        Some(download)
    }

    /// Quanto esperar antes da tentativa `n` (2, 4, 8, 16 s; os testes encurtam).
    pub fn with_retry_delay(self, delay: impl Fn(u32) -> Duration + Send + Sync + 'static) -> Self {
        *self.inner.retry_delay.lock().unwrap() = Arc::new(delay);
        self
    }

    /// Quanto esperar cada bloco antes de desistir da conexão (30 s; os testes encurtam).
    pub fn with_stall_timeout(self, timeout: Duration) -> Self {
        *self.inner.stall_timeout.lock().unwrap() = timeout;
        self
    }

    /// Troca o sorteio de quem pede (nos testes).
    pub fn with_random(self, random: impl FnMut(usize) -> Vec<u8> + Send + 'static) -> Self {
        *self.inner.random.lock().unwrap() = Box::new(random);
        self
    }

    /// Mudou o estado ou o progresso (fora da thread da interface; o progresso no máximo 4 vezes por segundo).
    pub fn on_changed(&self, changed: impl Fn(&FileDownloadStatus) + Send + Sync + 'static) {
        *self.inner.changed.lock().unwrap() = Some(Arc::new(changed));
    }

    pub fn file(&self) -> &ChatFile {
        &self.inner.file
    }

    /// Onde o arquivo fica quando terminar (o que você escolheu).
    pub fn destination(&self) -> &str {
        &self.inner.destination
    }

    pub fn part_path(&self) -> &Path {
        &self.inner.part_path
    }

    pub fn status(&self) -> FileDownloadStatus {
        self.inner.status.lock().unwrap().clone()
    }

    pub fn state(&self) -> FileDownloadState {
        self.inner.status.lock().unwrap().state
    }

    pub fn received(&self) -> i64 {
        self.inner.status.lock().unwrap().received
    }

    pub fn is_running(&self) -> bool {
        self.inner.running.load(Ordering::SeqCst)
    }

    /// O último aviso (o ponto do download que não foi guardado), uma vez só.
    pub fn take_warning(&self) -> Option<String> {
        self.inner.last_warning.lock().unwrap().take()
    }

    /// Começa ou continua. `sources` dá os endereços de quem mandou (tentados em ordem).
    pub fn start(&self, sources: impl Fn() -> Vec<SocketAddr> + Send + Sync + 'static) {
        let inner = &self.inner;
        let _gate = inner.gate.lock().unwrap();
        if self.is_running() || matches!(self.state(), FileDownloadState::Completed | FileDownloadState::Canceled) {
            return;
        }
        // O anterior já terminou: junta a thread dele antes de abrir outra.
        if let Some(handle) = inner.handle.lock().unwrap().take() {
            let _ = handle.join();
        }
        inner.cancel_requested.store(false, Ordering::SeqCst);
        inner.stop.store(false, Ordering::SeqCst);
        inner.status.lock().unwrap().error = None;
        inner.running.store(true, Ordering::SeqCst);
        inner.set_state(FileDownloadState::Connecting);
        let worker = inner.clone();
        let sources: Sources = Arc::new(sources);
        let handle = thread::Builder::new().name("download do chat".into()).spawn(move || {
            worker.run(&sources);
            worker.running.store(false, Ordering::SeqCst);
        });
        match handle {
            Ok(handle) => *inner.handle.lock().unwrap() = Some(handle),
            Err(e) => {
                inner.running.store(false, Ordering::SeqCst);
                inner.fail(format!("Não deu para começar o download: {e}"));
            }
        }
    }

    /// Espera a vez (já tem downloads demais acontecendo): fica "na fila" até alguém chamar [`Self::start`].
    pub fn queue(&self) {
        {
            let _gate = self.inner.gate.lock().unwrap();
            if self.is_running() || matches!(self.state(), FileDownloadState::Completed | FileDownloadState::Canceled) {
                return;
            }
            self.inner.status.lock().unwrap().error = None;
        }
        self.inner.set_state(FileDownloadState::Waiting);
    }

    /// Para e guarda onde parou (Continuar segue daqui). Um que estava na fila sai dela e fica pausado.
    pub fn pause(&self) {
        {
            let _gate = self.inner.gate.lock().unwrap();
            if self.is_running() {
                self.inner.interrupt();
                return;
            }
            if self.state() != FileDownloadState::Waiting {
                return;
            }
        }
        self.inner.status.lock().unwrap().bytes_per_second = 0.0;
        self.inner.set_state(FileDownloadState::Paused);
    }

    /// Para e apaga o que já tinha baixado.
    pub fn cancel(&self) {
        {
            let _gate = self.inner.gate.lock().unwrap();
            self.inner.cancel_requested.store(true, Ordering::SeqCst);
            if self.is_running() {
                self.inner.interrupt();
                return;
            }
        }
        self.inner.delete_partial();
        self.inner.status.lock().unwrap().received = 0;
        self.inner.set_state(FileDownloadState::Canceled);
    }

    /// Espera terminar (nos testes e ao fechar o ScreenFlow).
    pub fn wait(&self) {
        let handle = self.inner.handle.lock().unwrap().take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }
}

impl Inner {
    fn interrupt(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(stream) = self.stream.lock().unwrap().as_ref() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        let _sleeping = self.sleeping.lock().unwrap();
        self.wake.notify_all();
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn snapshot(&self) -> FileDownloadStatus {
        self.status.lock().unwrap().clone()
    }

    fn notify(&self) {
        let changed = self.changed.lock().unwrap().clone();
        if let Some(changed) = changed {
            changed(&self.snapshot());
        }
    }

    fn set_state(&self, state: FileDownloadState) {
        self.status.lock().unwrap().state = state;
        *self.last_changed.lock().unwrap() = Instant::now();
        self.notify();
    }

    fn raise_progress(&self) {
        {
            let mut last = self.last_changed.lock().unwrap();
            if last.elapsed() < CHANGED_EVERY {
                return;
            }
            *last = Instant::now();
        }
        self.notify();
    }

    fn set_received(&self, received: i64) {
        self.status.lock().unwrap().received = received;
    }

    fn fail(&self, message: String) {
        {
            let mut status = self.status.lock().unwrap();
            status.error = Some(message);
            status.bytes_per_second = 0.0;
        }
        self.set_state(FileDownloadState::Failed);
    }

    fn pause_with(&self, message: String) {
        {
            let mut status = self.status.lock().unwrap();
            status.error = Some(message);
            status.bytes_per_second = 0.0;
        }
        self.set_state(FileDownloadState::Paused);
    }

    fn run(&self, sources: &Sources) {
        let mut part = None;
        match self.run_inner(sources, &mut part) {
            Ok(()) => {}
            Err(Stop::Canceled) => {
                if let Some(part) = part.take() {
                    let _ = self.checkpoint(&part, self.snapshot().received);
                }
                if self.cancel_requested.load(Ordering::SeqCst) {
                    self.delete_partial();
                    self.set_received(0);
                    self.set_state(FileDownloadState::Canceled);
                } else {
                    self.status.lock().unwrap().bytes_per_second = 0.0;
                    self.set_state(FileDownloadState::Paused);
                }
            }
            Err(Stop::Io(e)) => {
                drop(part.take());
                self.fail(if is_disk_full(&e) { DISK_FULL.into() } else { format!("Não deu para gravar o arquivo: {e}") });
            }
            Err(Stop::Refused(_) | Stop::Unreachable(_)) => unreachable!("tratados no laço"),
        }
    }

    fn run_inner(&self, sources: &Sources, slot: &mut Option<File>) -> Result<(), Stop> {
        let size = self.file.size;
        let folder = Path::new(&self.destination).parent();
        if folder.is_none_or(|f| !f.is_dir()) {
            self.fail("A pasta escolhida não existe mais. Baixe de novo e escolha outra.".into());
            return Ok(());
        }
        let (part, mut hash, mut written) = self.open_part()?;
        let part = slot.insert(part);
        self.set_received(written);
        if written < size
            && let Err(problem) = has_room(&self.destination, size - written)
        {
            self.fail(problem);
            return Ok(());
        }
        let mut attempts = 0;
        let mut last_problem: Option<String> = None;
        while written < size {
            if self.stopped() {
                return Err(Stop::Canceled);
            }
            let before = written;
            // A versão em C# perdia o que avançou quando a conexão caía no meio (e o arquivo saía errado na conferência);
            // aqui o ponto avança junto com o que foi gravado.
            match self.download_once(sources(), part, &mut hash, &mut written) {
                Ok(()) => {}
                Err(_) if self.stopped() => return Err(Stop::Canceled),
                Err(Stop::Canceled) => return Err(Stop::Canceled),
                Err(Stop::Refused(status)) => {
                    self.checkpoint(part, written)?;
                    if status != FileTransferStatus::Busy {
                        self.fail(status.describe().into());
                        return Ok(());
                    }
                    last_problem = Some(status.describe().into());
                }
                Err(Stop::Unreachable(message)) => last_problem = Some(message.into()),
                Err(Stop::Io(e)) => {
                    last_problem = Some(CONNECTION_LOST.into());
                    if is_disk_full(&e) {
                        self.checkpoint(part, written)?;
                        self.fail(DISK_FULL.into());
                        return Ok(());
                    }
                }
            }
            self.checkpoint(part, written)?;
            if written >= size {
                break;
            }
            // Avançou alguma coisa: a rede está funcionando, então as tentativas recomeçam.
            attempts = if written > before { 1 } else { attempts + 1 };
            if attempts >= MAX_ATTEMPTS {
                self.pause_with(last_problem.unwrap_or_else(|| "Não deu para continuar o download.".into()));
                return Ok(());
            }
            self.set_state(FileDownloadState::Connecting);
            let delay = (self.retry_delay.lock().unwrap())(attempts);
            let sleeping = self.sleeping.lock().unwrap();
            let _ = self.wake.wait_timeout_while(sleeping, delay, |_| !self.stopped());
            if self.stopped() {
                return Err(Stop::Canceled);
            }
        }
        self.set_state(FileDownloadState::Verifying);
        part.sync_all()?;
        let actual = text::hex(&hash.finalize());
        drop(slot.take());
        if actual != self.file.hash {
            self.delete_partial();
            self.set_received(0);
            self.fail("O arquivo chegou diferente do original (a conferência SHA-256 não bateu) e foi apagado. Tente baixar de novo.".into());
            return Ok(());
        }
        if let Err(e) = fs::rename(&self.part_path, &self.destination) {
            self.save_checkpoint(size);
            let name = Path::new(&self.destination).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.pause_with(format!(
                "O arquivo chegou certo, mas não deu para dar o nome final ({e}). Feche o que estiver usando \"{name}\" e clique em Continuar."
            ));
            return Ok(());
        }
        mark_from_internet(&self.destination);
        let _ = fs::remove_file(&self.state_path);
        self.set_received(size);
        self.set_state(FileDownloadState::Completed);
        Ok(())
    }

    /// Abre o .sfpart. Se já tinha um (com o ponto onde parou guardado), confere o que já estava lá refazendo o SHA-256
    /// daquele começo e continua do fim dele; senão começa do zero.
    fn open_part(&self) -> Result<(File, Sha256, i64), Stop> {
        let size = self.file.size;
        let mut confirmed = 0;
        if let Some(checkpoint) = FileDownloadCheckpoint::read(&self.state_path, &self.store_key)
            && checkpoint.file.hash == self.file.hash
            && checkpoint.file.size == size
            && text::upper_invariant(&checkpoint.destination) == text::upper_invariant(&self.destination)
            && self.part_path.exists()
        {
            confirmed = checkpoint.confirmed;
        }
        let mut part = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&self.part_path)?;
        let mut start = confirmed.min(part.metadata()?.len() as i64);
        start -= start % CHUNK_BYTES as i64;
        if start != size && start > size {
            start = 0;
        }
        part.set_len(start as u64)?;
        let mut hash = Sha256::new();
        if start > 0 {
            self.set_state(FileDownloadState::Verifying);
            part.seek(SeekFrom::Start(0))?;
            let mut buffer = vec![0u8; 1024 * 1024];
            let mut done = 0i64;
            while done < start {
                if self.stopped() {
                    return Err(Stop::Canceled);
                }
                let want = buffer.len().min((start - done) as usize);
                part.read_exact(&mut buffer[..want])?;
                hash.update(&buffer[..want]);
                done += want as i64;
            }
            buffer.zeroize();
        }
        part.seek(SeekFrom::Start(start as u64))?;
        Ok((part, hash, start))
    }

    fn connect(&self, sources: Vec<SocketAddr>) -> Result<TcpStream, Stop> {
        if sources.is_empty() {
            return Err(Stop::Unreachable(NO_SOURCES));
        }
        let mut tried = Vec::new();
        for source in sources {
            if tried.contains(&source) {
                continue;
            }
            tried.push(source);
            if self.stopped() {
                return Err(Stop::Canceled);
            }
            if let Ok(stream) = TcpStream::connect_timeout(&source, CONNECT_TIMEOUT) {
                return Ok(stream);
            }
        }
        Err(Stop::Unreachable(UNREACHABLE))
    }

    /// Uma conexão: pede a partir de `written` e grava até acabar ou cair (`written` acompanha o que foi gravado).
    fn download_once(&self, sources: Vec<SocketAddr>, part: &mut File, hash: &mut Sha256, written: &mut i64) -> Result<(), Stop> {
        self.set_state(FileDownloadState::Connecting);
        let stream = self.connect(sources)?;
        *self.stream.lock().unwrap() = stream.try_clone().ok();
        let mut plain = vec![0u8; CHUNK_BYTES + TAG_BYTES];
        let result = self.receive(stream, part, hash, written, &mut plain);
        plain.zeroize();
        *self.stream.lock().unwrap() = None;
        result
    }

    fn receive(&self, mut stream: TcpStream, part: &mut File, hash: &mut Sha256, written: &mut i64, buffer: &mut [u8]) -> Result<(), Stop> {
        if self.stopped() {
            return Err(Stop::Canceled);
        }
        let size = self.file.size;
        stream.set_nodelay(true)?;
        let _ = socket2::SockRef::from(&stream).set_recv_buffer_size(1024 * 1024);
        let stall = *self.stall_timeout.lock().unwrap();
        // O outro PC tem 30 segundos para responder e depois para mandar cada bloco inteiro.
        let mut deadline = Instant::now() + stall;
        let share: [u8; SHARE_BYTES] = text::unhex(&self.file.share).and_then(|s| s.try_into().ok()).ok_or(Stop::Refused(FileTransferStatus::BadRequest))?;
        let key: Zeroizing<[u8; KEY_BYTES]> =
            Zeroizing::new(b64::decode(&self.file.key).and_then(|k| k.try_into().ok()).ok_or(Stop::Refused(FileTransferStatus::BadRequest))?);
        let client_random: [u8; RANDOM_BYTES] =
            (self.random.lock().unwrap())(RANDOM_BYTES).try_into().map_err(|_| Stop::Io(io::Error::other("sorteio")))?;
        protocol::write_until(&mut stream, &protocol::request(&share, *written, &client_random, &key), deadline)?;
        let mut header = [0u8; RESPONSE_BYTES];
        protocol::read_until_or_stop(&mut stream, &mut header, deadline, Some(&self.stop))?;
        let response = protocol::read_response(&header).ok_or_else(|| io::Error::other("Resposta estranha do outro PC."))?;
        if response.status != FileTransferStatus::Ok {
            return Err(Stop::Refused(response.status));
        }
        if response.size != size {
            return Err(Stop::Refused(FileTransferStatus::Changed));
        }
        let cipher = FrameCipher::new(&protocol::session_key(&key[..], &share, &client_random, &response.server_random));
        self.set_state(FileDownloadState::Downloading);
        let mut last_checkpoint = (*written, Instant::now());
        let mut speed_mark = (*written, Instant::now());
        let mut length_bytes = [0u8; FRAME_HEADER_BYTES];
        for index in *written / CHUNK_BYTES as i64..protocol::chunk_count(size) {
            let expected = protocol::chunk_length(size, index);
            protocol::read_until_or_stop(&mut stream, &mut length_bytes, deadline, Some(&self.stop))?;
            // O tamanho do bloco já é sabido: qualquer outro número é o outro lado errado (e nunca vira memória gasta).
            if i32::from_be_bytes(length_bytes) as i64 != expected as i64 {
                return Err(io::Error::other("Bloco de tamanho errado.").into());
            }
            let data = &mut buffer[..expected + TAG_BYTES];
            protocol::read_until_or_stop(&mut stream, data, deadline, Some(&self.stop))?;
            deadline = Instant::now() + stall;
            if cipher.open_in_place(index, data).is_none() {
                return Err(io::Error::other("Um bloco chegou mexido.").into());
            }
            part.write_all(&data[..expected])?;
            hash.update(&data[..expected]);
            *written += expected as i64;
            self.set_received(*written);
            let elapsed = speed_mark.1.elapsed().as_secs_f64();
            if elapsed >= 0.5 {
                let instant = (*written - speed_mark.0) as f64 / elapsed;
                let mut status = self.status.lock().unwrap();
                status.bytes_per_second =
                    if status.bytes_per_second <= 0.0 { instant } else { status.bytes_per_second * 0.7 + instant * 0.3 };
                speed_mark = (*written, Instant::now());
            }
            if *written - last_checkpoint.0 >= CHECKPOINT_BYTES || last_checkpoint.1.elapsed() >= CHECKPOINT_EVERY {
                self.checkpoint(part, *written)?;
                last_checkpoint = (*written, Instant::now());
            }
            self.raise_progress();
        }
        Ok(())
    }

    fn checkpoint(&self, part: &File, written: i64) -> io::Result<()> {
        part.sync_all()?;
        self.save_checkpoint(written);
        Ok(())
    }

    fn save_checkpoint(&self, confirmed: i64) {
        let checkpoint =
            FileDownloadCheckpoint { file: self.file.clone(), destination: self.destination.clone(), confirmed, updated: NetTime::now() };
        let saved = self.state_path.parent().map_or(Ok(()), fs::create_dir_all).and_then(|_| checkpoint.save(&self.state_path, &self.store_key));
        if let Err(e) = saved {
            *self.last_warning.lock().unwrap() = Some(format!("O ponto do download não foi guardado: {e}"));
        }
    }

    fn delete_partial(&self) {
        if let Err(e) = fs::remove_file(&self.part_path)
            && e.kind() != io::ErrorKind::NotFound
        {
            *self.last_warning.lock().unwrap() = Some(format!("O pedaço baixado não foi apagado: {e}"));
        }
        let _ = fs::remove_file(&self.state_path);
    }
}

/// O disco encheu (no Windows, os erros 112 e 39).
fn is_disk_full(error: &io::Error) -> bool {
    if cfg!(windows) { matches!(error.raw_os_error(), Some(112 | 39)) } else { error.kind() == io::ErrorKind::StorageFull }
}

/// Tem espaço para `needed` bytes e mais 16 MB? Sem como saber, segue.
fn has_room(destination: &str, needed: i64) -> Result<(), String> {
    let Some(free) = free_space(destination) else { return Ok(()) };
    if free >= needed.saturating_add(16 * 1024 * 1024) {
        return Ok(());
    }
    Err(format!("Falta espaço no disco: o arquivo precisa de {} e tem {} livres.", files::size_text(needed), files::size_text(free)))
}

#[cfg(windows)]
fn free_space(destination: &str) -> Option<i64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let folder = Path::new(destination).parent()?;
    let wide: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: o caminho termina em zero e só o primeiro número é pedido.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free.min(i64::MAX as u64) as i64)
}

#[cfg(not(windows))]
fn free_space(_destination: &str) -> Option<i64> {
    None
}

/// A marca de "veio da internet" (Zone.Identifier): o Windows avisa antes de rodar um programa baixado.
pub fn mark_from_internet(path: &str) {
    if cfg!(windows) {
        // Pen drives em FAT32 e exFAT não guardam a marca.
        let _ = fs::write(format!("{path}:Zone.Identifier"), "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
}
