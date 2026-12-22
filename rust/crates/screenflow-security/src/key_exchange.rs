//! Troca de chaves ECDH P-256 da conexão. Porta de `KeyExchange` (`SessionCrypto.cs`): a chave pública vai em base64 no
//! formato SubjectPublicKeyInfo (DER) e o segredo é a coordenada x do ponto (o `DeriveRawSecretAgreement` do .NET).

use crate::b64;
use p256::ecdh::EphemeralSecret;
use p256::pkcs8::{DecodePublicKey, EncodePublicKey};
use p256::PublicKey;
use rand_core::OsRng;
use zeroize::Zeroizing;

pub struct KeyExchange {
    secret: EphemeralSecret,
    public_key: String,
}

impl Default for KeyExchange {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyExchange {
    pub fn new() -> Self {
        let secret = EphemeralSecret::random(&mut OsRng);
        let der = secret.public_key().to_public_key_der().expect("chave P-256 sempre codifica");
        Self { public_key: b64::encode(der.as_bytes()), secret }
    }

    /// A chave pública em base64 (SubjectPublicKeyInfo).
    pub fn public_key(&self) -> &str {
        &self.public_key
    }

    /// O segredo compartilhado (32 bytes). `None` se a chave da outra ponta não for uma chave P-256 válida.
    pub fn derive_shared_secret(&self, peer_public_key: &str) -> Option<Zeroizing<Vec<u8>>> {
        let peer = decode_public_key(peer_public_key)?;
        let shared = self.secret.diffie_hellman(&peer);
        Some(Zeroizing::new(shared.raw_secret_bytes().to_vec()))
    }
}

pub fn decode_public_key(text: &str) -> Option<PublicKey> {
    PublicKey::from_public_key_der(&b64::decode(text)?).ok()
}

/// Segredo compartilhado a partir de uma chave privada fixa (só para conferir com vetores da versão em C#).
#[doc(hidden)]
pub fn derive_with_scalar(private_scalar: &[u8], peer_public_key: &str) -> Option<Vec<u8>> {
    let secret = p256::SecretKey::from_slice(private_scalar).ok()?;
    let peer = decode_public_key(peer_public_key)?;
    let shared = p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), peer.as_affine());
    Some(shared.raw_secret_bytes().to_vec())
}
