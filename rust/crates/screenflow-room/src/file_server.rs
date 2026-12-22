//! Entrega os arquivos que este PC mandou no chat ([`FileShareRegistry`]), por TCP, para quem tem a mensagem
//! ([`crate::file_transfer`]). Porta de `Files/FileTransferServer.cs`: lê o arquivo um bloco por vez (a memória não
//! cresce com o tamanho do arquivo), limita quantos downloads acontecem juntos e derruba quem fica parado.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use zeroize::Zeroize;

use crate::file_shares::{FileShareRegistry, ticks_of};
use crate::file_transfer::{self as protocol, CHUNK_BYTES, FileTransferStatus, FrameCipher, RANDOM_BYTES, REQUEST_BYTES};
use crate::text;

pub const MAX_CONNECTIONS: usize = 12;
pub const MAX_PER_ADDRESS: usize = 3;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Quem baixa tem até 30 segundos para aceitar cada bloco (a rede pode estar lenta, não parada).
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

/// Alguém baixando um arquivo deste PC (para o cartão da mensagem mostrar).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileUploadProgress {
    pub share: String,
    pub remote: IpAddr,
    pub sent: i64,
    pub total: i64,
    pub finished: bool,
    pub failed: bool,
}

type Progress = Arc<dyn Fn(&FileUploadProgress) + Send + Sync>;
type Random = Arc<Mutex<Box<dyn FnMut(usize) -> Vec<u8> + Send>>>;

#[derive(Default)]
struct Limits {
    active: usize,
    per_address: HashMap<IpAddr, usize>,
}

struct Shared {
    shares: Arc<FileShareRegistry>,
    stop: AtomicBool,
    limits: Mutex<Limits>,
    /// As conexões abertas (para derrubar ao desligar).
    connections: Mutex<HashMap<u64, TcpStream>>,
    next_id: AtomicU64,
    progress: Mutex<Option<Progress>>,
    random: Random,
    /// Quanto quem pede tem para mandar o pedido inteiro.
    request_timeout: Duration,
    /// Quanto quem baixa tem para aceitar cada bloco.
    stall_timeout: Duration,
}

/// O servidor de arquivos do chat. Desliga ao sair de escopo.
pub struct FileTransferServer {
    shared: Arc<Shared>,
    listening: Option<(SocketAddr, thread::JoinHandle<()>)>,
}

fn os_random(length: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; length];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut bytes);
    bytes
}

impl FileTransferServer {
    pub fn new(shares: Arc<FileShareRegistry>) -> Self {
        Self {
            shared: Arc::new(Shared {
                shares,
                stop: AtomicBool::new(false),
                limits: Mutex::new(Limits::default()),
                connections: Mutex::new(HashMap::new()),
                next_id: AtomicU64::new(0),
                progress: Mutex::new(None),
                random: Arc::new(Mutex::new(Box::new(os_random))),
                request_timeout: REQUEST_TIMEOUT,
                stall_timeout: STALL_TIMEOUT,
            }),
            listening: None,
        }
    }

    /// Troca o sorteio de quem tem o arquivo (nos testes).
    pub fn with_random(self, random: impl FnMut(usize) -> Vec<u8> + Send + 'static) -> Self {
        *self.shared.random.lock().unwrap() = Box::new(random);
        self
    }

    /// Troca os prazos do pedido e de cada bloco (nos testes). Só antes de [`Self::start`].
    pub fn with_timeouts(mut self, request: Duration, stall: Duration) -> Self {
        let shared = Arc::get_mut(&mut self.shared).expect("antes de começar");
        shared.request_timeout = request;
        shared.stall_timeout = stall;
        self
    }

    /// Progresso de quem está baixando (chamado fora da thread da interface, no máximo 4 vezes por segundo por download).
    pub fn on_progress(&self, progress: impl Fn(&FileUploadProgress) + Send + Sync + 'static) {
        *self.shared.progress.lock().unwrap() = Some(Arc::new(progress));
    }

    /// A porta em que está escutando (0 enquanto desligado).
    pub fn port(&self) -> u16 {
        self.listening.as_ref().map_or(0, |(address, _)| address.port())
    }

    pub fn is_running(&self) -> bool {
        self.listening.is_some()
    }

    /// Quantos downloads estão acontecendo agora.
    pub fn active(&self) -> usize {
        self.shared.limits.lock().unwrap().active
    }

    /// Começa a escutar (em todos os IPv4, ou só em `bind`). Erro quando a porta está em uso.
    pub fn start(&mut self, port: u16, bind: Option<IpAddr>) -> io::Result<()> {
        if self.listening.is_some() {
            return Ok(());
        }
        let listener = listen(SocketAddr::new(bind.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED)), port))?;
        let address = listener.local_addr()?;
        self.shared.stop.store(false, Ordering::SeqCst);
        let shared = self.shared.clone();
        let handle = thread::Builder::new().name("arquivos do chat".into()).spawn(move || accept_loop(listener, shared))?;
        self.listening = Some((address, handle));
        Ok(())
    }

    /// Desliga: para de aceitar e derruba os downloads em andamento (quem baixa continua de onde parou depois).
    pub fn stop(&mut self) {
        let Some((address, handle)) = self.listening.take() else { return };
        self.shared.stop.store(true, Ordering::SeqCst);
        // O `accept` só volta com uma conexão: esta acorda ele para ver que é para parar.
        let wake = if address.ip().is_unspecified() { SocketAddr::new(Ipv4Addr::LOCALHOST.into(), address.port()) } else { address };
        // Se nem isso der, a thread fica para trás e termina na próxima conexão (desligar nunca trava o ScreenFlow).
        if TcpStream::connect_timeout(&wake, Duration::from_secs(1)).is_ok() {
            let _ = handle.join();
        }
        for (_, connection) in self.shared.connections.lock().unwrap().drain() {
            let _ = connection.shutdown(Shutdown::Both);
        }
    }
}

impl Drop for FileTransferServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Escuta com fila de 32 e, no Windows, com a porta só deste programa (ninguém mais pode escutar nela e pegar os pedidos).
fn listen(address: SocketAddr) -> io::Result<TcpListener> {
    let socket = socket2::Socket::new(socket2::Domain::for_address(address), socket2::Type::STREAM, Some(socket2::Protocol::TCP))?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{SO_EXCLUSIVEADDRUSE, SOL_SOCKET, setsockopt};
        let on: i32 = 1;
        // SAFETY: o socket é válido e o valor tem o tamanho que a opção pede.
        let result = unsafe {
            setsockopt(socket.as_raw_socket() as usize, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, (&on as *const i32).cast(), size_of::<i32>() as i32)
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(windows))]
    socket.set_reuse_address(true)?;
    socket.bind(&address.into())?;
    socket.listen(32)?;
    Ok(socket.into())
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    loop {
        let accepted = listener.accept();
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok((stream, remote)) = accepted else {
            // Erro passageiro (sem memória, muitas conexões abertas): espera um pouco em vez de girar em falso.
            thread::sleep(Duration::from_millis(20));
            continue;
        };
        let remote = match remote.ip() {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
            ip => ip,
        };
        if !try_enter(&shared, remote) {
            continue;
        }
        let id = shared.next_id.fetch_add(1, Ordering::SeqCst);
        if let Ok(clone) = stream.try_clone() {
            shared.connections.lock().unwrap().insert(id, clone);
        }
        let worker = shared.clone();
        let spawned = thread::Builder::new().name("arquivo do chat".into()).spawn(move || {
            // A pessoa fechou, a rede caiu ou ficou parada: o download dela tenta de novo de onde parou.
            let _ = serve(&worker, stream, remote);
            worker.connections.lock().unwrap().remove(&id);
            leave(&worker, remote);
        });
        if spawned.is_err() {
            shared.connections.lock().unwrap().remove(&id);
            leave(&shared, remote);
        }
    }
}

fn try_enter(shared: &Shared, remote: IpAddr) -> bool {
    let mut limits = shared.limits.lock().unwrap();
    if limits.active >= MAX_CONNECTIONS {
        return false;
    }
    let count = limits.per_address.get(&remote).copied().unwrap_or(0);
    if count >= MAX_PER_ADDRESS {
        return false;
    }
    limits.per_address.insert(remote, count + 1);
    limits.active += 1;
    true
}

fn leave(shared: &Shared, remote: IpAddr) {
    let mut limits = shared.limits.lock().unwrap();
    limits.active -= 1;
    match limits.per_address.get(&remote).copied() {
        Some(count) if count > 1 => {
            limits.per_address.insert(remote, count - 1);
        }
        _ => {
            limits.per_address.remove(&remote);
        }
    }
}

fn refuse(stream: &mut TcpStream, status: FileTransferStatus, deadline: Instant) -> io::Result<()> {
    let _ = protocol::write_until(stream, &protocol::response(status, 0, &[]), deadline);
    Ok(())
}

fn serve(shared: &Shared, mut stream: TcpStream, remote: IpAddr) -> io::Result<()> {
    // O pedido inteiro (e a resposta) dentro do prazo: quem fica parado, ou manda aos pouquinhos, perde a vaga.
    let deadline = Instant::now() + shared.request_timeout;
    stream.set_nodelay(true)?;
    let _ = socket2::SockRef::from(&stream).set_send_buffer_size(1024 * 1024);
    let mut request = [0u8; REQUEST_BYTES];
    protocol::read_until(&mut stream, &mut request, deadline)?;
    let Some(request) = protocol::read_request(&request) else { return refuse(&mut stream, FileTransferStatus::BadRequest, deadline) };
    let share = text::hex(&request.share);
    // Sem a chave certa a resposta é a mesma de um arquivo que não existe: ninguém descobre o que este PC tem.
    let entry = shared.shares.find(&share);
    let key = entry.as_ref().and_then(|e| e.key_bytes());
    let (Some(entry), Some(key)) = (entry, key) else { return refuse(&mut stream, FileTransferStatus::NotFound, deadline) };
    if !protocol::check_token(&key, &request.share, request.offset, &request.client_random, &request.token) {
        return refuse(&mut stream, FileTransferStatus::NotFound, deadline);
    }
    if request.offset % CHUNK_BYTES as i64 != 0 || request.offset > entry.size {
        return refuse(&mut stream, FileTransferStatus::BadRequest, deadline);
    }
    let opened = (|| -> io::Result<File> {
        let info = std::fs::metadata(&entry.path)?;
        if !info.is_file() || info.len() as i64 != entry.size || ticks_of(info.modified()?) != entry.write_ticks {
            return Err(io::Error::other("mudou"));
        }
        File::open(&entry.path)
    })();
    let Ok(mut file) = opened else { return refuse(&mut stream, FileTransferStatus::Changed, deadline) };
    let server_random = (shared.random.lock().unwrap())(RANDOM_BYTES);
    protocol::write_until(&mut stream, &protocol::response(FileTransferStatus::Ok, entry.size, &server_random), deadline)?;
    let cipher = FrameCipher::new(&protocol::session_key(&key, &request.share, &request.client_random, &server_random));
    let progress = shared.progress.lock().unwrap().clone();
    let report = |sent: i64, finished: bool, failed: bool| {
        if let Some(progress) = &progress {
            progress(&FileUploadProgress { share: share.clone(), remote, sent, total: entry.size, finished, failed });
        }
    };
    let mut plain = vec![0u8; CHUNK_BYTES];
    let mut sent = request.offset;
    let mut last_report = Instant::now();
    let result = (|| -> io::Result<()> {
        file.seek(SeekFrom::Start(request.offset as u64))?;
        for index in request.offset / CHUNK_BYTES as i64..protocol::chunk_count(entry.size) {
            let length = protocol::chunk_length(entry.size, index);
            file.read_exact(&mut plain[..length])?;
            let frame = cipher.seal(index, &plain[..length]);
            // Quem baixa tem até 30 segundos para aceitar cada bloco (a rede pode estar lenta, não parada).
            protocol::write_until(&mut stream, &frame, Instant::now() + shared.stall_timeout)?;
            sent += length as i64;
            if last_report.elapsed() >= PROGRESS_EVERY {
                last_report = Instant::now();
                report(sent, false, false);
            }
        }
        stream.flush()
    })();
    plain.zeroize();
    report(sent, result.is_ok(), result.is_err());
    result
}
