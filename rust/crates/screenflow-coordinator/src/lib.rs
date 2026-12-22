//! Coordenador P2P independente do servidor legado.
//!
//! Este crate só autentica participantes, mantém presença temporária, observa o endpoint UDP de cada cliente e troca
//! candidatos entre pares. Ele não recebe, descriptografa, encaminha ou retransmite áudio/vídeo.
//!
//! O cliente usa um segredo compartilhado para autenticar um handshake ECDH P-256. Depois do handshake, o canal TCP é
//! cifrado com AES-256-GCM. O socket UDP usado para registrar o endpoint deve ser o mesmo socket que o cliente pretende
//! reutilizar para o transporte P2P de mídia.

pub mod client;
pub mod protocol;
pub mod server;

pub use client::{CoordinatorClient, CoordinatorClientOptions};
pub use protocol::{Candidate, CandidateKind, ClientMessage, PeerRole, PeerSnapshot, ServerMessage};
pub use server::{CoordinatorOptions, CoordinatorServer};
