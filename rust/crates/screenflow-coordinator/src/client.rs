//! Cliente reutilizável do Coordinator. O app deve fornecer o mesmo socket UDP que usará para a mídia P2P.

use crate::protocol::{
    read_plain, read_secure, udp_punch, udp_register, write_plain, write_secure, ClientAuth, ClientHello,
    ClientMessage, PeerRole, PeerSnapshot, ServerChallenge, ServerMessage, PROTOCOL_VERSION,
};
use screenflow_security::{b64, cipher::PacketCipher, key_exchange::KeyExchange, session};
use std::io;
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use uuid::Uuid;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const READ_TIMEOUT: Duration = Duration::from_secs(45);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

pub struct CoordinatorClientOptions {
    pub tcp_server: SocketAddr,
    pub token: String,
    pub peer_id: Uuid,
    pub room_id: Uuid,
    pub display_name: String,
    pub role: PeerRole,
    pub local_candidates: Vec<String>,
}

struct SecureWriter {
    stream: TcpStream,
    cipher: PacketCipher,
    sequence: u64,
}

pub struct CoordinatorClient {
    reader: TcpStream,
    writer: Mutex<SecureWriter>,
    receive_cipher: PacketCipher,
    receive_sequence: u64,
    udp_server: SocketAddr,
    udp_cookie: [u8; 16],
    peer_id: Uuid,
    udp_sequence: AtomicU64,
    welcome_peers: Vec<PeerSnapshot>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl CoordinatorClient {
    pub fn connect(options: CoordinatorClientOptions) -> io::Result<Self> {
        if options.token.len() < 20 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "o token do Coordinator precisa ter pelo menos 20 bytes"));
        }
        if options.peer_id.is_nil() || options.room_id.is_nil() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "peer_id e room_id não podem ser vazios"));
        }

        let stream = TcpStream::connect_timeout(&options.tcp_server, CONNECT_TIMEOUT)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(READ_TIMEOUT))?;
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;

        let exchange = KeyExchange::new();
        let hello = ClientHello {
            protocol: PROTOCOL_VERSION,
            peer_id: options.peer_id,
            room_id: options.room_id,
            display_name: options.display_name,
            role: options.role,
            local_candidates: options.local_candidates,
            public_key: exchange.public_key().to_string(),
        };
        let mut handshake = stream.try_clone()?;
        write_plain(&mut handshake, &hello)?;
        let challenge: ServerChallenge = read_plain(&mut handshake)?;
        if challenge.protocol != PROTOCOL_VERSION {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "versão do Coordinator incompatível"));
        }

        let secret = exchange
            .derive_shared_secret(&challenge.public_key)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "chave pública do Coordinator inválida"))?;
        let transcript = session::transcript(exchange.public_key(), &challenge.public_key, &challenge.nonce);
        let proof = session::create_proof(&secret, Some(&options.token), &transcript);
        write_plain(&mut handshake, &ClientAuth { proof })?;

        let c2s_salt = decode_salt(&challenge.client_to_server_salt)?;
        let s2c_salt = decode_salt(&challenge.server_to_client_salt)?;
        let c2s_key = session::derive_media_key(&secret, &directional_transcript(&transcript, b"client-to-server"));
        let s2c_key = session::derive_media_key(&secret, &directional_transcript(&transcript, b"server-to-client"));
        drop(secret);

        let send_cipher = PacketCipher::new(&c2s_key[..], &c2s_salt)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "chave de envio inválida"))?;
        let receive_cipher = PacketCipher::new(&s2c_key[..], &s2c_salt)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "chave de recepção inválida"))?;

        let mut reader = stream.try_clone()?;
        let mut receive_sequence = 0u64;
        let welcome: ServerMessage = read_secure(&mut reader, &receive_cipher, &mut receive_sequence)?;
        let ServerMessage::Welcome { peer_id, udp_cookie, udp_endpoint, peers } = welcome else {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "o Coordinator não enviou Welcome"));
        };
        if peer_id != options.peer_id {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "o Coordinator devolveu outro peer_id"));
        }
        let cookie = b64::decode(&udp_cookie)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "cookie UDP inválido"))?;
        let udp_cookie: [u8; 16] = cookie.try_into().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "tamanho do cookie UDP inválido"))?;
        let udp_server = udp_endpoint.parse::<SocketAddr>()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "endereço UDP do Coordinator inválido"))?;

        let writer_stream = stream.try_clone()?;
        Ok(Self {
            reader,
            writer: Mutex::new(SecureWriter { stream: writer_stream, cipher: send_cipher, sequence: 0 }),
            receive_cipher,
            receive_sequence,
            udp_server,
            udp_cookie,
            peer_id: options.peer_id,
            udp_sequence: AtomicU64::new(0),
            welcome_peers: peers,
        })
    }

    pub fn peer_id(&self) -> Uuid {
        self.peer_id
    }

    pub fn udp_server(&self) -> SocketAddr {
        self.udp_server
    }

    pub fn initial_peers(&self) -> &[PeerSnapshot] {
        &self.welcome_peers
    }

    /// Registra no Coordinator o endpoint observado pelo servidor. Passe o MESMO UdpSocket reservado para a mídia.
    /// O Coordinator devolve o candidato observado pelo canal TCP cifrado como ServerMessage::SelfCandidate.
    pub fn register_udp(&self, socket: &UdpSocket) -> io::Result<()> {
        let sequence = self.udp_sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let packet = udp_register(self.peer_id, &self.udp_cookie, sequence);
        let sent = socket.send_to(&packet, self.udp_server)?;
        if sent != packet.len() {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "registro UDP incompleto"));
        }
        Ok(())
    }

    pub fn punch_udp(&self, socket: &UdpSocket, peer_id: Uuid, target: SocketAddr, nonce: u64) -> io::Result<()> {
        let packet = udp_punch(self.peer_id, peer_id, nonce);
        let sent = socket.send_to(&packet, target)?;
        if sent != packet.len() {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "sondagem P2P incompleta"));
        }
        Ok(())
    }

    pub fn send_keepalive(&self) -> io::Result<()> {
        self.send(&ClientMessage::KeepAlive)
    }

    pub fn update_local_candidates(&self, candidates: Vec<String>) -> io::Result<()> {
        self.send(&ClientMessage::UpdateLocalCandidates { candidates })
    }

    pub fn leave(&self) -> io::Result<()> {
        self.send(&ClientMessage::Leave)
    }

    pub fn receive_event(&mut self) -> io::Result<ServerMessage> {
        read_secure(&mut self.reader, &self.receive_cipher, &mut self.receive_sequence)
    }

    fn send(&self, message: &ClientMessage) -> io::Result<()> {
        let mut writer = lock(&self.writer);
        let SecureWriter { stream, cipher, sequence } = &mut *writer;
        write_secure(stream, cipher, sequence, message)
    }
}

impl Drop for CoordinatorClient {
    fn drop(&mut self) {
        let _ = self.send(&ClientMessage::Leave);
    }
}

fn decode_salt(text: &str) -> io::Result<[u8; 4]> {
    let decoded = b64::decode(text).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "salt da sessão inválido"))?;
    decoded.try_into().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "tamanho do salt inválido"))
}

fn directional_transcript(transcript: &[u8], direction: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(transcript.len() + 40);
    result.extend_from_slice(transcript);
    result.extend_from_slice(b"|screenflow-coordinator-v1|");
    result.extend_from_slice(direction);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{CandidateKind, ServerMessage};
    use crate::server::{CoordinatorOptions, CoordinatorServer};
    use std::net::UdpSocket;
    use std::time::Instant;

    fn next_matching(client: &mut CoordinatorClient, timeout: Duration, predicate: impl Fn(&ServerMessage) -> bool) -> ServerMessage {
        let deadline = Instant::now() + timeout;
        loop {
            assert!(Instant::now() < deadline, "evento do Coordinator não chegou");
            let message = client.receive_event().expect("evento válido");
            if predicate(&message) {
                return message;
            }
        }
    }

    #[test]
    fn two_clients_discover_endpoints_and_send_udp_directly() {
        let token = "coordinator-test-token-with-more-than-20-bytes".to_string();
        let server = CoordinatorServer::bind(CoordinatorOptions::new(
            "127.0.0.1:0".parse().unwrap(),
            "127.0.0.1:0".parse().unwrap(),
            token.clone(),
        )).unwrap();
        let tcp_addr = server.tcp_addr().unwrap();
        server.start().unwrap();

        let room = Uuid::new_v4();
        let id_a = Uuid::new_v4();
        let id_b = Uuid::new_v4();
        let mut a = CoordinatorClient::connect(CoordinatorClientOptions {
            tcp_server: tcp_addr, token: token.clone(), peer_id: id_a, room_id: room,
            display_name: "Host".into(), role: PeerRole::Host, local_candidates: vec![],
        }).unwrap();
        let udp_a = UdpSocket::bind("127.0.0.1:0").unwrap();
        udp_a.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        a.register_udp(&udp_a).unwrap();

        let self_a = next_matching(&mut a, Duration::from_secs(3), |message| matches!(message, ServerMessage::SelfCandidate { .. }));
        let candidate_a = match self_a {
            ServerMessage::SelfCandidate { candidate } => candidate,
            _ => unreachable!(),
        };
        assert_eq!(candidate_a.kind, CandidateKind::ServerReflexive);

        let b = CoordinatorClient::connect(CoordinatorClientOptions {
            tcp_server: tcp_addr, token, peer_id: id_b, room_id: room,
            display_name: "Viewer".into(), role: PeerRole::Viewer, local_candidates: vec![],
        }).unwrap();
        let udp_b = UdpSocket::bind("127.0.0.1:0").unwrap();
        udp_b.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        b.register_udp(&udp_b).unwrap();

        let mut udp_ack = [0u8; 32];
        let _ = udp_b.recv_from(&mut udp_ack);

        let candidate_b = match next_matching(&mut a, Duration::from_secs(3), |message| {
            matches!(message, ServerMessage::PeerUpdated { peer } if peer.peer_id == id_b && !peer.candidates.is_empty())
        }) {
            ServerMessage::PeerUpdated { peer } => peer.candidates.into_iter().find(|c| c.kind == CandidateKind::ServerReflexive).unwrap(),
            _ => unreachable!(),
        };
        assert!(b.initial_peers().iter().any(|peer| peer.peer_id == id_a));

        let target_b = candidate_b.socket_addr().unwrap();
        udp_a.send_to(b"direct-media-path-test", target_b).unwrap();
        let mut buffer = [0u8; 64];
        let (length, source) = udp_b.recv_from(&mut buffer).unwrap();
        assert_eq!(&buffer[..length], b"direct-media-path-test");
        assert_eq!(source, udp_a.local_addr().unwrap());

        server.shutdown();
    }
}
