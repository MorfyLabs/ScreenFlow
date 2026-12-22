//! Prova do PIN e chave de mídia. Porta de `SessionCrypto`: a prova é derivada do segredo ECDH, então quem só escuta a
//! rede não consegue testar PINs fora dela.

use crate::{b64, PROTOCOL_VERSION};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub fn create_nonce() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    b64::encode(bytes)
}

/// Vazio (sem PIN) ou de 4 a 32 caracteres (contados em UTF-16, como no C#) sem caracteres de controle.
pub fn is_valid_pin(pin: Option<&str>) -> bool {
    match pin {
        None | Some("") => true,
        Some(pin) => (4..=32).contains(&pin.encode_utf16().count()) && !pin.chars().any(char::is_control),
    }
}

/// Transcrição do handshake: liga a prova às duas chaves públicas e ao nonce do host.
pub fn transcript(viewer_public_key: &str, host_public_key: &str, nonce: &str) -> Vec<u8> {
    format!("screenflow-v{PROTOCOL_VERSION}|{viewer_public_key}|{host_public_key}|{nonce}").into_bytes()
}

pub fn create_proof(shared_secret: &[u8], pin: Option<&str>, transcript: &[u8]) -> String {
    b64::encode(proof_bytes(shared_secret, pin, transcript))
}

fn proof_bytes(shared_secret: &[u8], pin: Option<&str>, transcript: &[u8]) -> [u8; 32] {
    let key = derive_key(shared_secret, transcript, "screenflow-auth", pin);
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&key[..]).expect("HMAC aceita qualquer tamanho");
    mac.update(transcript);
    mac.finalize().into_bytes().into()
}

/// Confere a prova em tempo constante.
pub fn verify_proof(shared_secret: &[u8], pin: Option<&str>, transcript: &[u8], proof: &str) -> bool {
    let Some(received) = b64::decode(proof) else { return false };
    let expected = proof_bytes(shared_secret, pin, transcript);
    received.len() == expected.len() && bool::from(received.ct_eq(&expected))
}

/// Chave de mídia de 32 bytes, separada por direção (host→viewer).
pub fn derive_media_key(shared_secret: &[u8], transcript: &[u8]) -> Zeroizing<[u8; 32]> {
    derive_key(shared_secret, transcript, "screenflow-media-h2v", None)
}

fn derive_key(shared_secret: &[u8], transcript: &[u8], purpose: &str, pin: Option<&str>) -> Zeroizing<[u8; 32]> {
    let info = format!("{purpose}|{}", pin.unwrap_or(""));
    let salt = Sha256::digest(transcript);
    let mut key = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(Some(&salt), shared_secret).expand(info.as_bytes(), &mut key[..]).expect("32 bytes cabem no HKDF");
    key
}
