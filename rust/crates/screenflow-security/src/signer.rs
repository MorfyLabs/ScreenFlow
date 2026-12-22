//! A chave de assinatura desta pessoa (ECDSA P-256, SHA-256, assinatura r||s de 64 bytes). Porta de `SpaceSigner`
//! (`Room/SpaceSigning.cs`): assina o que precisa provar quem fez (dono, cargos, entrar só para membros, o host no handshake).

use crate::b64;
use p256::ecdsa::signature::{Signer, Verifier};
use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::SecretKey;
use rand_core::OsRng;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub const PUBLIC_KEY_BYTES: usize = 65;
pub const SIGNATURE_BYTES: usize = 64;

pub struct SpaceSigner {
    key: SigningKey,
    public_key: [u8; PUBLIC_KEY_BYTES],
}

impl SpaceSigner {
    fn from_secret(secret: SecretKey) -> Self {
        let point = secret.public_key().to_encoded_point(false);
        let public_key = point.as_bytes().try_into().expect("ponto não comprimido tem 65 bytes");
        Self { key: SigningKey::from(secret), public_key }
    }

    pub fn create() -> Self {
        Self::from_secret(SecretKey::random(&mut OsRng))
    }

    /// Abre a chave guardada (ECPrivateKey/SEC1 em DER, o `ExportECPrivateKey` do .NET). `None` se não for P-256 válida.
    pub fn import(private_key: &[u8]) -> Option<Self> {
        crate::ec_key::import_sec1(private_key).map(Self::from_secret)
    }

    /// A chave privada para guardar (cifrada) nas configurações, no mesmo DER do `ExportECPrivateKey` do .NET.
    pub fn export(&self) -> Zeroizing<Vec<u8>> {
        crate::ec_key::export_sec1(&self.key.to_bytes(), &self.public_key)
    }

    /// A chave pública (65 bytes, formato não comprimido).
    pub fn public_key(&self) -> &[u8; PUBLIC_KEY_BYTES] {
        &self.public_key
    }

    pub fn public_key_text(&self) -> String {
        b64::encode(self.public_key)
    }

    pub fn sign(&self, data: &[u8]) -> [u8; SIGNATURE_BYTES] {
        let signature: Signature = self.key.sign(data);
        signature.to_bytes().into()
    }
}

/// Um ponto P-256 bem formado (65 bytes começando com 0x04).
pub fn is_valid_public_key(public_key: &[u8]) -> bool {
    public_key.len() == PUBLIC_KEY_BYTES && public_key[0] == 0x04
}

/// Lê uma chave pública em base64. `None` se não for uma chave bem formada.
pub fn decode_public_key(text: Option<&str>) -> Option<Vec<u8>> {
    let text = text?;
    if text.is_empty() || text.len() > 100 {
        return None;
    }
    b64::decode(text).filter(|bytes| is_valid_public_key(bytes))
}

/// Confere a assinatura. Falso para chave fora da curva, assinatura com tamanho errado ou que não bate.
pub fn verify(public_key: &[u8], data: &[u8], signature: &[u8]) -> bool {
    if !is_valid_public_key(public_key) || signature.len() != SIGNATURE_BYTES {
        return false;
    }
    let Ok(key) = VerifyingKey::from_sec1_bytes(public_key) else { return false };
    let Ok(signature) = Signature::from_slice(signature) else { return false };
    key.verify(data, &signature).is_ok()
}

/// "7F3A-91C2-04BD": um resumo curto da chave, para as pessoas conferirem quem é quem.
pub fn fingerprint(public_key: &[u8]) -> String {
    let hash = Sha256::digest(public_key);
    format!("{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}", hash[0], hash[1], hash[2], hash[3], hash[4], hash[5])
}

/// Os primeiros 8 bytes do SHA-256 da chave (vai no convite).
pub fn short_hash(public_key: &[u8]) -> [u8; 8] {
    Sha256::digest(public_key)[..8].try_into().unwrap()
}
