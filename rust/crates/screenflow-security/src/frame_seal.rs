//! Cifra de ponta a ponta dos quadros das transmissões de um servidor. O servidor ScreenFlow repassa os pacotes sem
//! olhar o conteúdo, então só quem tem a chave do servidor (o acesso de [`crate::stream_access`]) vê e ouve.

use crate::b64;
use aes_gcm::aead::{Aead, AeadCore, OsRng};
use aes_gcm::{Aes256Gcm, Key, KeyInit};
use hkdf::Hkdf;
use sha2::Sha256;
use std::borrow::Cow;

/// O começo de um quadro cifrado. Nem o H.264/HEVC (começam com zeros) nem o Opus começam assim.
const MAGIC: &[u8; 8] = b"SFSELO1\xF7";
const NONCE: usize = 12;

#[derive(Clone)]
pub struct FrameSeal(Aes256Gcm);

impl std::fmt::Debug for FrameSeal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FrameSeal")
    }
}

impl FrameSeal {
    pub fn new(access: &str) -> Self {
        let mut key = [0u8; 32];
        let secret = b64::decode(access).unwrap_or_else(|| access.as_bytes().to_vec());
        Hkdf::<Sha256>::new(Some(b"ScreenFlow selo dos quadros v1"), &secret).expand(b"midia", &mut key).expect("32 bytes cabem no HKDF");
        Self(Aes256Gcm::new(&Key::<Aes256Gcm>::from(key)))
    }

    /// A chave de uma senha digitada. As voltas do SHA-256 encarecem ficar tentando senhas.
    pub fn from_password(password: &str) -> Self {
        let mut hash = crate::hash::sha256(format!("senha|{password}").as_bytes());
        for _ in 0..200_000 {
            hash = crate::hash::sha256(&hash);
        }
        Self::new(&b64::encode(hash))
    }

    pub fn seal(&self, plain: &[u8]) -> Vec<u8> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let sealed = self.0.encrypt(&nonce, plain).expect("quadro cabe no AES-GCM");
        [&MAGIC[..], &nonce[..], &sealed[..]].concat()
    }

    /// O quadro aberto. Um quadro sem selo passa como veio; um selado sem a chave certa não passa.
    pub fn open<'a>(seal: Option<&Self>, data: &'a [u8]) -> Option<Cow<'a, [u8]>> {
        let Some(rest) = data.strip_prefix(&MAGIC[..]) else { return Some(Cow::Borrowed(data)) };
        let (nonce, sealed) = rest.split_at_checked(NONCE)?;
        let nonce: [u8; NONCE] = nonce.try_into().ok()?;
        seal?.0.decrypt(&nonce.into(), sealed).ok().map(Cow::Owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_who_has_the_access_opens_the_frame() {
        let (mine, other) = (FrameSeal::new("YWNlc3NvIGRvIHNlcnZpZG9y"), FrameSeal::new("b3V0cm8gc2Vydmlkb3I="));
        let sealed = mine.seal(b"quadro");
        assert!(!sealed.windows(6).any(|part| part == b"quadro"));
        assert_eq!(FrameSeal::open(Some(&mine), &sealed).as_deref(), Some(&b"quadro"[..]));
        assert_eq!(FrameSeal::open(Some(&other), &sealed), None);
        assert_eq!(FrameSeal::open(None, &sealed), None);
        assert_eq!(FrameSeal::open(None, b"sem selo").as_deref(), Some(&b"sem selo"[..]));
    }

    /// Os mesmos quadros do FrameSealTests.cs do Android: o celular precisa abrir o que o PC sela.
    #[test]
    fn frames_the_phone_is_tested_with() {
        let hex = |text: &str| (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect::<Vec<_>>();
        let access = hex("534653454c4f31f75bf082f2a0b7d7dad3089563db93058a14fd3265f3d97bd8a63d8ce7c197745e7e5d02bc8af582c7");
        let password = hex("534653454c4f31f7e1655583f69fc6a2d5a790a4a47e5192d9b23d9344966f5db60148e3d7a0827183623f447c129167");
        assert_eq!(FrameSeal::open(Some(&FrameSeal::new("YWNlc3NvIGRvIHNlcnZpZG9y")), &access).as_deref(), Some(&b"quadro do PC"[..]));
        assert_eq!(FrameSeal::open(Some(&FrameSeal::from_password("segredo123")), &password).as_deref(), Some(&b"quadro do PC"[..]));
    }
}
