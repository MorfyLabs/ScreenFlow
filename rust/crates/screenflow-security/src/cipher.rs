//! AES-256-GCM por pacote de mídia. Porta de `PacketCipher`: o nonce é salt(4) + número do pacote(8, big-endian), único
//! por sessão e direção; o cabeçalho de 32 bytes vai como dado autenticado (AAD).

use aes_gcm::aead::AeadInPlace;
use aes_gcm::{Aes256Gcm, Key, KeyInit, Nonce, Tag};

pub const TAG_SIZE: usize = 16;

pub struct PacketCipher {
    aes: Aes256Gcm,
    salt: [u8; 4],
}

#[derive(Debug, PartialEq, Eq)]
pub enum CipherError {
    KeySize,
    SaltSize,
}

impl PacketCipher {
    pub fn new(key: &[u8], salt: &[u8]) -> Result<Self, CipherError> {
        let key: [u8; 32] = key.try_into().map_err(|_| CipherError::KeySize)?;
        let salt: [u8; 4] = salt.try_into().map_err(|_| CipherError::SaltSize)?;
        Ok(Self { aes: Aes256Gcm::new(&Key::<Aes256Gcm>::from(key)), salt })
    }

    fn nonce(&self, packet_number: u64) -> [u8; 12] {
        let mut nonce = [0u8; 12];
        nonce[..4].copy_from_slice(&self.salt);
        nonce[4..].copy_from_slice(&packet_number.to_be_bytes());
        nonce
    }

    /// Cifra `plain` em `out` (`plain.len() + TAG_SIZE` bytes: o texto cifrado e a etiqueta no fim).
    pub fn encrypt(&self, packet_number: u64, header: &[u8], plain: &[u8], out: &mut [u8]) {
        assert!(out.len() >= plain.len() + TAG_SIZE, "saída pequena demais");
        let (body, rest) = out.split_at_mut(plain.len());
        body.copy_from_slice(plain);
        let tag = self
            .aes
            .encrypt_in_place_detached(&Nonce::from(self.nonce(packet_number)), header, body)
            .expect("AES-GCM não falha com pacotes deste tamanho");
        rest[..TAG_SIZE].copy_from_slice(&tag);
    }

    pub fn encrypt_to_vec(&self, packet_number: u64, header: &[u8], plain: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; plain.len() + TAG_SIZE];
        self.encrypt(packet_number, header, plain, &mut out);
        out
    }

    /// Decifra em `plain` (`cipher_and_tag.len() - TAG_SIZE` bytes). Falso: etiqueta não confere (pacote mexido ou de outra sessão).
    pub fn try_decrypt(&self, packet_number: u64, header: &[u8], cipher_and_tag: &[u8], plain: &mut [u8]) -> bool {
        if cipher_and_tag.len() < TAG_SIZE {
            return false;
        }
        let length = cipher_and_tag.len() - TAG_SIZE;
        if plain.len() < length {
            return false;
        }
        let body = &mut plain[..length];
        body.copy_from_slice(&cipher_and_tag[..length]);
        let ok = self
            .aes
            .decrypt_in_place_detached(&Nonce::from(self.nonce(packet_number)), header, body, &Tag::from(<[u8; TAG_SIZE]>::try_from(&cipher_and_tag[length..]).expect("etiqueta de 16 bytes")))
            .is_ok();
        if !ok {
            body.fill(0);
        }
        ok
    }
}
