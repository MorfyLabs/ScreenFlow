//! Serviço de rendezvous P2P. Não implementa relay de mídia: só TCP cifrado de controle e um UDP de registro.

use crate::protocol::{
    read_plain, read_secure, udp_ack, write_plain, write_secure, Candidate, CandidateKind, ClientAuth, ClientHello,
    ClientMessage, PeerRole, PeerSnapshot, ServerChallenge, ServerMessage, MAX_CANDIDATES, PROTOCOL_VERSION,
};
use rand_core::{OsRng, RngCore};
use screenflow_security::{b64, cipher::PacketCipher, key_exchange::KeyExchange, session};
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use uuid::Uuid;

const MAX_ACTIVE_PEERS: usize = 2048;
const MAX_PEERS_PER_ROOM: usize = 64;
const TCP_READ_TIMEOUT: Duration = Duration::from_secs(45);
const TCP_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const ACCEPT_POLL: Duration = Duration::from_millis(50);
const UDP_POLL: Duration = Duration::from_millis(100);

#[derive(Clone)]
pub struct CoordinatorOptions {
    pub tcp_bind: SocketAddr,
    pub udp_bind: SocketAddr,
    /// IP público anunciado aos clientes; obrigatório se udp_bind for um endereço curinga.
    pub udp_advertise_ip: Option<IpAddr>,
    /// Token compartilhado pelos clientes. Exigimos 20 bytes ou mais.
    pub token: String,
}

impl CoordinatorOptions {
    pub fn new(tcp_bind: SocketAddr, udp_bind: SocketAddr, token: impl Into<String>) -> Self {
        Self { tcp_bind, udp_bind, udp_advertise_ip: None, token: token.into() }
    }
}

struct SecureWriter {
    stream: TcpStream,
    cipher: PacketCipher,
    sequence: u64,
}

struct Peer {
    id: Uuid,
    room_id: Uuid,
    display_name: String,
    role: PeerRole,
    udp_cookie: [u8; 16],
    last_udp_sequence: AtomicU64,
    local_candidates: Mutex<Vec<Candidate>>,
    public_candidate: Mutex<Option<Candidate>>,
    writer: Mutex<SecureWriter>,
}

impl Peer {
    fn send(&self, message: &ServerMessage) -> io::Result<()> {
        let mut writer = lock(&self.writer);
        let SecureWriter { stream, cipher, sequence } = &mut *writer;
        write_secure(stream, cipher, sequence, message)
    }

    fn close(&self) {
        let writer = lock(&self.writer);
        let _ = writer.stream.shutdown(Shutdown::Both);
    }

    fn snapshot(&self) -> PeerSnapshot {
        let mut candidates = lock(&self.local_candidates).clone();
        if let Some(candidate) = lock(&self.public_candidate).clone()
            && !candidates.iter().any(|existing| existing.address == candidate.address)
        {
            candidates.push(candidate);
        }
        PeerSnapshot {
            peer_id: self.id,
            display_name: self.display_name.clone(),
            role: self.role,
            candidates,
        }
    }
}

#[derive(Default)]
struct State {
    peers: HashMap<Uuid, Arc<Peer>>,
    rooms: HashMap<Uuid, HashMap<Uuid, Arc<Peer>>>,
}

struct Shared {
    options: CoordinatorOptions,
    state: Mutex<State>,
    stopping: AtomicBool,
    udp_endpoint: SocketAddr,
}

pub struct CoordinatorServer {
    listener: TcpListener,
    udp_socket: Arc<UdpSocket>,
    shared: Arc<Shared>,
    started: AtomicBool,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl CoordinatorServer {
    pub fn bind(options: CoordinatorOptions) -> io::Result<Arc<Self>> {
        if options.token.len() < 20 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "SCREENFLOW_COORDINATOR_TOKEN precisa ter pelo menos 20 bytes"));
        }
        let listener = TcpListener::bind(options.tcp_bind)?;
        listener.set_nonblocking(true)?;
        let udp_socket = Arc::new(UdpSocket::bind(options.udp_bind)?);
        udp_socket.set_read_timeout(Some(UDP_POLL))?;
        let udp_bound = udp_socket.local_addr()?;
        let advertised_ip = options.udp_advertise_ip.unwrap_or(udp_bound.ip());
        if advertised_ip.is_unspecified() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "informe udp_advertise_ip: o IP público anunciado não pode ser curinga"));
        }
        let udp_endpoint = SocketAddr::new(advertised_ip, udp_bound.port());
        Ok(Arc::new(Self {
            listener,
            udp_socket,
            shared: Arc::new(Shared { options, state: Mutex::new(State::default()), stopping: AtomicBool::new(false), udp_endpoint }),
            started: AtomicBool::new(false),
            threads: Mutex::new(Vec::new()),
        }))
    }

    pub fn tcp_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub fn udp_addr(&self) -> SocketAddr {
        self.shared.udp_endpoint
    }

    pub fn start(self: &Arc<Self>) -> io::Result<()> {
        if self.started.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let listener = self.listener.try_clone()?;
        let shared = self.shared.clone();
        let accept = thread::Builder::new().name("ScreenFlow Coordinator: TCP".into()).spawn(move || accept_loop(listener, shared))?;

        let socket = self.udp_socket.try_clone()?;
        let shared = self.shared.clone();
        let udp = thread::Builder::new().name("ScreenFlow Coordinator: UDP".into()).spawn(move || udp_loop(socket, shared))?;

        lock(&self.threads).extend([accept, udp]);
        eprintln!(
            "ScreenFlow Coordinator no ar: TCP {} · UDP {} · máximo {} pares por sala · mídia não é retransmitida.",
            self.tcp_addr()?,
            self.udp_addr(),
            MAX_PEERS_PER_ROOM
        );
        Ok(())
    }

    pub fn shutdown(&self) {
        if self.shared.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        let peers: Vec<Arc<Peer>> = lock(&self.shared.state).peers.values().cloned().collect();
        for peer in peers {
            peer.close();
        }
        for thread in lock(&self.threads).drain(..) {
            if thread.thread().id() != thread::current().id() {
                let _ = thread.join();
            }
        }
    }

    pub fn is_stopping(&self) -> bool {
        self.shared.stopping.load(Ordering::SeqCst)
    }
}

impl Drop for CoordinatorServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    while !shared.stopping.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, remote)) => {
                let shared = shared.clone();
                let _ = thread::Builder::new().name("ScreenFlow Coordinator: peer".into()).spawn(move || {
                    if let Err(error) = handle_connection(stream, remote, shared) {
                        eprintln!("Coordinator: conexão encerrada ({error}).");
                    }
                });
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(ACCEPT_POLL),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => {
                eprintln!("Coordinator: erro no accept TCP ({error}).");
                thread::sleep(ACCEPT_POLL);
            }
        }
    }
}

fn handle_connection(mut stream: TcpStream, remote: SocketAddr, shared: Arc<Shared>) -> io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(TCP_READ_TIMEOUT))?;
    stream.set_write_timeout(Some(TCP_WRITE_TIMEOUT))?;

    let hello: ClientHello = read_plain(&mut stream)?;
    validate_hello(&hello)?;
    if shared.stopping.load(Ordering::SeqCst) {
        return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "servidor desligando"));
    }

    let exchange = KeyExchange::new();
    let nonce = session::create_nonce();
    let mut c2s_salt = [0u8; 4];
    let mut s2c_salt = [0u8; 4];
    OsRng.fill_bytes(&mut c2s_salt);
    OsRng.fill_bytes(&mut s2c_salt);
    let challenge = ServerChallenge {
        protocol: PROTOCOL_VERSION,
        public_key: exchange.public_key().to_string(),
        nonce: nonce.clone(),
        client_to_server_salt: b64::encode(c2s_salt),
        server_to_client_salt: b64::encode(s2c_salt),
    };
    write_plain(&mut stream, &challenge)?;

    let auth: ClientAuth = read_plain(&mut stream)?;
    let secret = exchange
        .derive_shared_secret(&hello.public_key)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "chave pública do cliente inválida"))?;
    let transcript = session::transcript(&hello.public_key, exchange.public_key(), &nonce);
    if !session::verify_proof(&secret, Some(&shared.options.token), &transcript, &auth.proof) {
        let _ = write_plain(&mut stream, &ServerMessage::Error {
            code: "authentication".into(),
            message: "Token do Coordinator inválido.".into(),
        });
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "prova de autenticação inválida"));
    }

    let c2s_transcript = directional_transcript(&transcript, b"client-to-server");
    let s2c_transcript = directional_transcript(&transcript, b"server-to-client");
    let c2s_key = session::derive_media_key(&secret, &c2s_transcript);
    let s2c_key = session::derive_media_key(&secret, &s2c_transcript);
    drop(secret);

    let c2s_cipher = PacketCipher::new(&c2s_key[..], &c2s_salt)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "chave de entrada inválida"))?;
    let s2c_cipher = PacketCipher::new(&s2c_key[..], &s2c_salt)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "chave de saída inválida"))?;
    let cookie = random_bytes::<16>();
    let writer_stream = stream.try_clone()?;
    let peer = Arc::new(Peer {
        id: hello.peer_id,
        room_id: hello.room_id,
        display_name: clean_name(&hello.display_name),
        role: hello.role,
        udp_cookie: cookie,
        last_udp_sequence: AtomicU64::new(0),
        local_candidates: Mutex::new(clean_candidates(hello.local_candidates)),
        public_candidate: Mutex::new(None),
        writer: Mutex::new(SecureWriter { stream: writer_stream, cipher: s2c_cipher, sequence: 0 }),
    });

    let existing = register_peer(&shared, peer.clone())?;
    let welcome = ServerMessage::Welcome {
        peer_id: peer.id,
        udp_cookie: b64::encode(cookie),
        udp_endpoint: shared.udp_endpoint.to_string(),
        peers: existing.iter().map(|p| p.snapshot()).collect(),
    };
    if let Err(error) = peer.send(&welcome) {
        remove_peer(&shared, peer.id);
        return Err(error);
    }

    for other in existing {
        let _ = other.send(&ServerMessage::PeerJoined { peer: peer.snapshot() });
    }

    let mut expected_sequence = 0u64;
    loop {
        if shared.stopping.load(Ordering::SeqCst) {
            break;
        }
        let message: ClientMessage = match read_secure(&mut stream, &c2s_cipher, &mut expected_sequence) {
            Ok(message) => message,
            Err(error) if error.kind() == io::ErrorKind::TimedOut => break,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
            Err(error) => {
                if error.kind() != io::ErrorKind::ConnectionReset && error.kind() != io::ErrorKind::UnexpectedEof {
                    eprintln!("Coordinator: pacote TCP inválido de {remote}: {error}");
                }
                break;
            }
        };

        match message {
            ClientMessage::KeepAlive => {
                let _ = peer.send(&ServerMessage::Pong { server_time_ms: epoch_ms() });
            }
            ClientMessage::UpdateLocalCandidates { candidates } => {
                *lock(&peer.local_candidates) = clean_candidates(candidates);
                broadcast_peer_update(&shared, &peer);
            }
            ClientMessage::Leave => break,
        }
    }

    remove_peer(&shared, peer.id);
    Ok(())
}

fn validate_hello(hello: &ClientHello) -> io::Result<()> {
    if hello.protocol != PROTOCOL_VERSION {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "versão do protocolo Coordinator incompatível"));
    }
    if hello.peer_id.is_nil() || hello.room_id.is_nil() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "peer_id ou room_id vazio"));
    }
    let name = clean_name(&hello.display_name);
    if name.is_empty() || name.len() > 96 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "nome do dispositivo inválido"));
    }
    if hello.local_candidates.len() > MAX_CANDIDATES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "quantidade de candidatos acima do limite"));
    }
    Ok(())
}

fn register_peer(shared: &Arc<Shared>, peer: Arc<Peer>) -> io::Result<Vec<Arc<Peer>>> {
    let mut state = lock(&shared.state);
    if state.peers.len() >= MAX_ACTIVE_PEERS {
        return Err(io::Error::new(io::ErrorKind::ConnectionRefused, "Coordinator cheio"));
    }
    if state.peers.contains_key(&peer.id) {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "peer_id já está conectado"));
    }
    let room = state.rooms.entry(peer.room_id).or_default();
    if room.len() >= MAX_PEERS_PER_ROOM {
        return Err(io::Error::new(io::ErrorKind::ConnectionRefused, "sala cheia"));
    }
    let existing = room.values().cloned().collect::<Vec<_>>();
    room.insert(peer.id, peer.clone());
    state.peers.insert(peer.id, peer);
    Ok(existing)
}

fn remove_peer(shared: &Arc<Shared>, peer_id: Uuid) {
    let removed = {
        let mut state = lock(&shared.state);
        let Some(peer) = state.peers.remove(&peer_id) else { return };
        let room_id = peer.room_id;
        let mut remove_room = false;
        if let Some(room) = state.rooms.get_mut(&room_id) {
            room.remove(&peer_id);
            remove_room = room.is_empty();
        }
        if remove_room {
            state.rooms.remove(&room_id);
        }
        let others = state.rooms.get(&room_id).map(|r| r.values().cloned().collect::<Vec<_>>()).unwrap_or_default();
        (peer, others)
    };
    let (peer, others) = removed;
    for other in others {
        let _ = other.send(&ServerMessage::PeerLeft { peer_id: peer.id });
    }
}

fn broadcast_peer_update(shared: &Arc<Shared>, peer: &Arc<Peer>) {
    let snapshot = peer.snapshot();
    let others = {
        let state = lock(&shared.state);
        state.rooms.get(&peer.room_id).map(|room| room.values().filter(|p| p.id != peer.id).cloned().collect::<Vec<_>>()).unwrap_or_default()
    };
    for other in others {
        let _ = other.send(&ServerMessage::PeerUpdated { peer: snapshot.clone() });
    }
}

fn udp_loop(socket: UdpSocket, shared: Arc<Shared>) {
    let mut buffer = [0u8; 2048];
    while !shared.stopping.load(Ordering::SeqCst) {
        let (length, from) = match socket.recv_from(&mut buffer) {
            Ok(result) => result,
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => continue,
            Err(error) => {
                eprintln!("Coordinator: erro no socket UDP ({error}).");
                continue;
            }
        };
        let Some((peer_id, cookie, sequence)) = crate::protocol::parse_udp_register(&buffer[..length]) else {
            // Punches P2P e pacotes de mídia nunca são repassados pelo Coordinator.
            continue;
        };

        let peer = {
            let state = lock(&shared.state);
            state.peers.get(&peer_id).cloned()
        };
        let Some(peer) = peer else { continue };
        if peer.udp_cookie != cookie {
            continue;
        }
        let previous = peer.last_udp_sequence.load(Ordering::SeqCst);
        if sequence <= previous {
            continue;
        }
        peer.last_udp_sequence.store(sequence, Ordering::SeqCst);
        let candidate = Candidate::from_socket_addr(from, CandidateKind::ServerReflexive);
        let Some(candidate) = candidate else { continue };
        let changed = {
            let mut current = lock(&peer.public_candidate);
            if current.as_ref() == Some(&candidate) {
                false
            } else {
                *current = Some(candidate.clone());
                true
            }
        };
        let _ = socket.send_to(&udp_ack(sequence), from);
        if changed {
            let _ = peer.send(&ServerMessage::SelfCandidate { candidate });
            broadcast_peer_update(&shared, &peer);
            eprintln!("Coordinator: endpoint UDP atualizado para {} em {}.", peer.display_name, from);
        }
    }
}

fn clean_candidates(candidates: Vec<String>) -> Vec<Candidate> {
    let mut clean = Vec::new();
    for address in candidates.into_iter().take(MAX_CANDIDATES) {
        let Ok(socket) = address.parse::<SocketAddr>() else { continue };
        let Some(candidate) = Candidate::from_socket_addr(socket, CandidateKind::Host) else { continue };
        if !clean.iter().any(|other: &Candidate| other.address == candidate.address) {
            clean.push(candidate);
        }
    }
    clean
}

fn clean_name(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(48).collect::<String>().trim().to_string()
}

fn directional_transcript(transcript: &[u8], direction: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(transcript.len() + 40);
    result.extend_from_slice(transcript);
    result.extend_from_slice(b"|screenflow-coordinator-v1|");
    result.extend_from_slice(direction);
    result
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    OsRng.fill_bytes(&mut bytes);
    bytes
}

fn epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_udp_bind_requires_an_advertised_public_ip() {
        let token = "coordinator-test-token-with-more-than-20-bytes";
        let options = CoordinatorOptions::new("[::]:0".parse().unwrap(), "[::]:0".parse().unwrap(), token);
        assert!(CoordinatorServer::bind(options).is_err());

        let mut options = CoordinatorOptions::new("[::]:0".parse().unwrap(), "[::]:0".parse().unwrap(), token);
        options.udp_advertise_ip = Some("203.0.113.10".parse().unwrap());
        let server = CoordinatorServer::bind(options).unwrap();
        assert_eq!(server.udp_addr().ip(), "203.0.113.10".parse::<IpAddr>().unwrap());
        assert_ne!(server.udp_addr().port(), 0);
    }

    #[test]
    fn cleans_candidates_and_names() {
        let candidates = clean_candidates(vec![
            "192.168.1.5:47800".into(),
            "0.0.0.0:47800".into(),
            "192.168.1.5:47800".into(),
            "[2001:db8::5]:47800".into(),
        ]);
        assert_eq!(candidates.len(), 2);
        assert_eq!(clean_name("  PC\n da sala  "), "PC da sala");
    }
}
