//! Sela os eventos de entrada do controle remoto com AES-GCM antes de irem pelo canal de controle. Porta de
//! `Control/InputSealer.cs`: a chave vem da chave da sessão (HKDF, "screenflow-input-v1"), vale só na direção
//! viewer→host e só aceita número maior que o último (sem repetição e sem volta).

use crate::cipher::{PacketCipher, TAG_SIZE};
use hkdf::Hkdf;
use sha2::Sha256;
use std::sync::Mutex;
use zeroize::Zeroizing;

const HEADER: &[u8] = b"sf-input-v1";
/// O maior pacote de eventos (`RemoteInputCodec.MaxPacketBytes`: 1 + 64 eventos de 16 bytes).
pub const MAX_PACKET_BYTES: usize = 1 + 64 * 16;
/// (2.1.2) O maior pedaço de um colar (conteúdo e cabeçalho).
pub const MAX_CLIPBOARD_BYTES: usize = 16 * 1024 + 64;

pub struct InputSealer {
    cipher: PacketCipher,
    state: Mutex<(u64, u64)>, // (próximo a mandar, último aceito)
}

impl InputSealer {
    pub fn new(session_key: &[u8]) -> Self {
        let mut material = Zeroizing::new([0u8; 36]);
        // O HKDF do .NET sem salt usa um salt de zeros do tamanho do hash, como o RFC 5869.
        Hkdf::<Sha256>::new(None, session_key).expand(b"screenflow-input-v1", &mut material[..]).expect("36 bytes cabem no HKDF");
        let cipher = PacketCipher::new(&material[..32], &material[32..]).expect("tamanhos fixos");
        Self { cipher, state: Mutex::new((1, 0)) }
    }

    /// Sela um pacote de eventos. Devolve o número e os bytes (cifra + etiqueta).
    pub fn seal(&self, plain: &[u8]) -> (u64, Vec<u8>) {
        let sequence = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.0 += 1;
            state.0 - 1
        };
        (sequence, self.cipher.encrypt_to_vec(sequence, HEADER, plain))
    }

    pub fn try_open(&self, sequence: u64, sealed: &[u8]) -> Option<Vec<u8>> {
        self.try_open_up_to(sequence, sealed, MAX_PACKET_BYTES)
    }

    /// Como [`Self::try_open`], com outro tamanho máximo.
    pub fn try_open_up_to(&self, sequence: u64, sealed: &[u8], maximum: usize) -> Option<Vec<u8>> {
        if sequence == 0 || sealed.len() <= TAG_SIZE || sealed.len() > maximum + TAG_SIZE {
            return None;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if sequence <= state.1 {
            return None;
        }
        let mut plain = vec![0u8; sealed.len() - TAG_SIZE];
        if !self.cipher.try_decrypt(sequence, HEADER, sealed, &mut plain) {
            return None;
        }
        state.1 = sequence;
        Some(plain)
    }
}
