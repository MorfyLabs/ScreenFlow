//! Criptografia do ScreenFlow em Rust. Porta de `src/ScreenFlow.Core/Security` (e das partes de `Room` que assinam):
//! os mesmos algoritmos e os mesmos bytes da versão em C#, para as duas conversarem durante a migração. Nada aqui
//! inventa criptografia: ECDH e ECDSA P-256, HKDF e HMAC com SHA-256 e AES-256-GCM, pelas bibliotecas RustCrypto.

pub mod b64;
pub mod cipher;
pub mod ec_key;
pub mod encrypted_log;
pub mod frame_seal;
pub mod host_auth;
pub mod input_sealer;
pub mod key_exchange;
pub mod path_probe;
pub mod remote_link;
pub mod secret;
pub mod session;
pub mod signer;
pub mod stream_access;

/// Versão do protocolo que entra na transcrição do handshake (`AppInfo.ProtocolVersion` do C#).
pub const PROTOCOL_VERSION: i32 = 1;

/// Resumos usados pelos outros pacotes (para eles não dependerem direto do `sha2`).
pub mod hash {
    use sha2::{Digest, Sha256};

    pub fn sha256(data: &[u8]) -> [u8; 32] {
        Sha256::digest(data).into()
    }
}
