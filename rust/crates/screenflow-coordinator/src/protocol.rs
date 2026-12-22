//! Protocolo privado do ScreenFlow Coordinator.
//!
//! O handshake inicial contém somente chaves públicas, nonce e prova HMAC derivada de ECDH + token. Depois dele, todas
//! as mensagens TCP usam AES-256-GCM com sequência estritamente crescente por direção. O UDP só aceita registros
//! autenticados por um cookie aleatório entregue dentro do canal TCP cifrado.

use screenflow_security::cipher::PacketCipher;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::str::FromStr;
use uuid::Uuid;

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_CONTROL_FRAME: usize = 64 * 1024;
pub const MAX_CANDIDATES: usize = 8;
pub const MAX_ROOM_NAME_BYTES: usize = 96;
pub const MAX_DISPLAY_NAME_BYTES: usize = 96;
pub const UDP_REGISTER_MAGIC: &[u8; 4] = b"SFCU";
pub const UDP_ACK_MAGIC: &[u8; 4] = b"SFCA";
pub const UDP_PUNCH_MAGIC: &[u8; 4] = b"SFCP";
pub const UDP_REGISTER_SIZE: usize = 4 + 16 + 16 + 8;
pub const UDP_ACK_SIZE: usize = 4 + 8;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PeerRole {
    Host,
    Viewer,
    Peer,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CandidateKind {
    Host,
    ServerReflexive,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    /// Endereço IP:porta em formato SocketAddr, por exemplo 192.168.1.20:47800 ou [2001:db8::1]:47800.
    pub address: String,
    pub kind: CandidateKind,
}

impl Candidate {
    pub fn socket_addr(&self) -> Option<SocketAddr> {
        SocketAddr::from_str(&self.address).ok().filter(is_usable_candidate)
    }

    pub fn from_socket_addr(address: SocketAddr, kind: CandidateKind) -> Option<Self> {
        is_usable_candidate(&address).then(|| Self { address: address.to_string(), kind })
    }
}

pub fn is_usable_candidate(address: &SocketAddr) -> bool {
    let ip = address.ip();
    address.port() != 0 && !ip.is_unspecified() && !ip.is_multicast()
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientHello {
    pub protocol: u32,
    pub peer_id: Uuid,
    pub room_id: Uuid,
    pub display_name: String,
    pub role: PeerRole,
    #[serde(default)]
    pub local_candidates: Vec<String>,
    pub public_key: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerChallenge {
    pub protocol: u32,
    pub public_key: String,
    pub nonce: String,
    pub client_to_server_salt: String,
    pub server_to_client_salt: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientAuth {
    pub proof: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerSnapshot {
    pub peer_id: Uuid,
    pub display_name: String,
    pub role: PeerRole,
    pub candidates: Vec<Candidate>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ClientMessage {
    KeepAlive,
    UpdateLocalCandidates { candidates: Vec<String> },
    Leave,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ServerMessage {
    Welcome {
        peer_id: Uuid,
        udp_cookie: String,
        udp_endpoint: String,
        peers: Vec<PeerSnapshot>,
    },
    SelfCandidate {
        candidate: Candidate,
    },
    PeerJoined {
        peer: PeerSnapshot,
    },
    PeerUpdated {
        peer: PeerSnapshot,
    },
    PeerLeft {
        peer_id: Uuid,
    },
    Pong {
        server_time_ms: i64,
    },
    Error {
        code: String,
        message: String,
    },
}

/// Frame JSON simples, usado somente antes da autenticação por ECDH.
pub fn write_plain<W: Write, T: Serialize>(writer: &mut W, value: &T) -> io::Result<()> {
    let payload = serde_json::to_vec(value).map_err(invalid_data)?;
    if payload.is_empty() || payload.len() > MAX_CONTROL_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "quadro de handshake fora do limite"));
    }
    writer.write_all(&(payload.len() as u32).to_be_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()
}

pub fn read_plain<R: Read, T: DeserializeOwned>(reader: &mut R) -> io::Result<T> {
    let mut length = [0u8; 4];
    reader.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length == 0 || length > MAX_CONTROL_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "tamanho de handshake inválido"));
    }
    let mut payload = vec![0u8; length];
    reader.read_exact(&mut payload)?;
    serde_json::from_slice(&payload).map_err(invalid_data)
}

/// Frame cifrado: u32 tamanho | u64 sequência | ciphertext + tag AES-GCM.
/// O cabeçalho "SFC1" + sequência é AAD; os dois sentidos usam chaves derivadas diferentes.
pub fn write_secure<W: Write, T: Serialize>(
    writer: &mut W,
    cipher: &PacketCipher,
    sequence: &mut u64,
    value: &T,
) -> io::Result<()> {
    let payload = serde_json::to_vec(value).map_err(invalid_data)?;
    if payload.is_empty() || payload.len() + 8 + 16 > MAX_CONTROL_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "quadro cifrado fora do limite"));
    }
    let seq = *sequence;
    let encrypted = cipher.encrypt_to_vec(seq, &aad(seq), &payload);
    let length = 8 + encrypted.len();
    writer.write_all(&(length as u32).to_be_bytes())?;
    writer.write_all(&seq.to_be_bytes())?;
    writer.write_all(&encrypted)?;
    writer.flush()?;
    *sequence = (*sequence).checked_add(1).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "sequência esgotada"))?;
    Ok(())
}

pub fn read_secure<R: Read, T: DeserializeOwned>(
    reader: &mut R,
    cipher: &PacketCipher,
    expected_sequence: &mut u64,
) -> io::Result<T> {
    let mut length = [0u8; 4];
    reader.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if !(8 + 16..=MAX_CONTROL_FRAME).contains(&length) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "tamanho de quadro cifrado inválido"));
    }

    let mut frame = vec![0u8; length];
    reader.read_exact(&mut frame)?;
    let sequence = u64::from_be_bytes(frame[..8].try_into().expect("8 bytes"));
    if sequence != *expected_sequence {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "sequência de controle repetida ou fora de ordem"));
    }
    let encrypted = &frame[8..];
    let mut plaintext = vec![0u8; encrypted.len().saturating_sub(16)];
    if !cipher.try_decrypt(sequence, &aad(sequence), encrypted, &mut plaintext) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "autenticação AES-GCM falhou"));
    }
    let message = serde_json::from_slice(&plaintext).map_err(invalid_data)?;
    *expected_sequence = (*expected_sequence).checked_add(1).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "sequência esgotada"))?;
    Ok(message)
}

fn aad(sequence: u64) -> [u8; 12] {
    let mut result = [0u8; 12];
    result[..4].copy_from_slice(b"SFC1");
    result[4..].copy_from_slice(&sequence.to_be_bytes());
    result
}

fn invalid_data(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

/// Pacote UDP enviado pelo cliente ao Coordinator. O cookie só é entregue após autenticação no TCP cifrado.
pub fn udp_register(peer_id: Uuid, cookie: &[u8; 16], sequence: u64) -> [u8; UDP_REGISTER_SIZE] {
    let mut packet = [0u8; UDP_REGISTER_SIZE];
    packet[..4].copy_from_slice(UDP_REGISTER_MAGIC);
    packet[4..20].copy_from_slice(peer_id.as_bytes());
    packet[20..36].copy_from_slice(cookie);
    packet[36..44].copy_from_slice(&sequence.to_be_bytes());
    packet
}

pub fn parse_udp_register(packet: &[u8]) -> Option<(Uuid, [u8; 16], u64)> {
    if packet.len() != UDP_REGISTER_SIZE || &packet[..4] != UDP_REGISTER_MAGIC {
        return None;
    }
    let peer_id = Uuid::from_slice(&packet[4..20]).ok()?;
    let cookie = packet[20..36].try_into().ok()?;
    let sequence = u64::from_be_bytes(packet[36..44].try_into().ok()?);
    (sequence > 0 && !peer_id.is_nil()).then_some((peer_id, cookie, sequence))
}

pub fn udp_ack(sequence: u64) -> [u8; UDP_ACK_SIZE] {
    let mut packet = [0u8; UDP_ACK_SIZE];
    packet[..4].copy_from_slice(UDP_ACK_MAGIC);
    packet[4..].copy_from_slice(&sequence.to_be_bytes());
    packet
}

pub fn parse_udp_ack(packet: &[u8]) -> Option<u64> {
    if packet.len() != UDP_ACK_SIZE || &packet[..4] != UDP_ACK_MAGIC {
        return None;
    }
    Some(u64::from_be_bytes(packet[4..12].try_into().ok()?))
}

/// Sondagem P2P: não é encaminhada pelo servidor. Cada cliente a envia diretamente aos candidatos do outro par.
pub fn udp_punch(from_peer: Uuid, to_peer: Uuid, nonce: u64) -> [u8; 44] {
    let mut packet = [0u8; 44];
    packet[..4].copy_from_slice(UDP_PUNCH_MAGIC);
    packet[4..20].copy_from_slice(from_peer.as_bytes());
    packet[20..36].copy_from_slice(to_peer.as_bytes());
    packet[36..44].copy_from_slice(&nonce.to_be_bytes());
    packet
}

pub fn parse_udp_punch(packet: &[u8], expected_recipient: Uuid) -> Option<(Uuid, u64)> {
    if packet.len() != 44 || &packet[..4] != UDP_PUNCH_MAGIC {
        return None;
    }
    let sender = Uuid::from_slice(&packet[4..20]).ok()?;
    let recipient = Uuid::from_slice(&packet[20..36]).ok()?;
    let nonce = u64::from_be_bytes(packet[36..44].try_into().ok()?);
    (recipient == expected_recipient && !sender.is_nil()).then_some((sender, nonce))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn udp_register_round_trips_and_rejects_bad_lengths() {
        let peer = Uuid::new_v4();
        let cookie = [7u8; 16];
        let packet = udp_register(peer, &cookie, 9);
        assert_eq!(parse_udp_register(&packet), Some((peer, cookie, 9)));
        assert_eq!(parse_udp_register(&packet[..packet.len() - 1]), None);
    }

    #[test]
    fn udp_punch_is_bound_to_its_recipient() {
        let sender = Uuid::new_v4();
        let recipient = Uuid::new_v4();
        let packet = udp_punch(sender, recipient, 123);
        assert_eq!(parse_udp_punch(&packet, recipient), Some((sender, 123)));
        assert_eq!(parse_udp_punch(&packet, sender), None);
    }

    #[test]
    fn rejects_unspecified_and_zero_port_candidates() {
        assert!(!is_usable_candidate(&"0.0.0.0:1000".parse().unwrap()));
        assert!(!is_usable_candidate(&"192.0.2.1:0".parse().unwrap()));
        assert!(is_usable_candidate(&"192.168.1.10:47800".parse().unwrap()));
        assert!(is_usable_candidate(&"[2001:db8::1]:47800".parse().unwrap()));
    }
}
