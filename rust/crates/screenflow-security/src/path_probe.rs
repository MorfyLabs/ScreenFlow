//! O sinal de caminho de quem assiste (2.0.1): um datagrama que prova, para o servidor, de qual endereço UDP aquela
//! pessoa está saindo de verdade. Atrás de um NAT a porta que o app informa no Hello não é a que chega no servidor.
//!
//! É só autenticação (HMAC-SHA256), com uma chave própria derivada da chave de mídia da sessão (HKDF). Não cifra nada,
//! então não divide chave nem contador com os pacotes de mídia. O número do sinal só anda para a frente: um sinal
//! gravado na rede e repetido de outro lugar é recusado.

use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

/// O tamanho da assinatura que vai depois do cabeçalho.
pub const TAG_BYTES: usize = 32;

pub struct PathProbeKey(Zeroizing<[u8; 32]>);

impl PathProbeKey {
    pub fn new(media_key: &[u8]) -> Self {
        let mut key = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(None, media_key).expand(b"screenflow-path-probe-v1", &mut key[..]).expect("32 bytes cabem no HKDF");
        Self(key)
    }

    fn mac(&self, header: &[u8]) -> Hmac<Sha256> {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.0[..]).expect("HMAC aceita qualquer tamanho");
        mac.update(header);
        mac
    }

    /// A assinatura do cabeçalho do sinal (que leva o número dele).
    pub fn sign(&self, header: &[u8]) -> [u8; TAG_BYTES] {
        self.mac(header).finalize().into_bytes().into()
    }

    /// Confere em tempo constante.
    pub fn verify(&self, header: &[u8], tag: &[u8]) -> bool {
        tag.len() == TAG_BYTES && self.mac(header).verify_slice(tag).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_session_key_and_the_same_header_are_accepted() {
        let key = PathProbeKey::new(&[7u8; 32]);
        let header: Vec<u8> = (0..32).collect();
        let tag = key.sign(&header);
        assert!(key.verify(&header, &tag));
        let mut other = header.clone();
        other[11] ^= 1;
        assert!(!key.verify(&other, &tag));
        assert!(!key.verify(&header, &tag[..31]));
        assert!(!PathProbeKey::new(&[8u8; 32]).verify(&header, &tag));
    }

    /// O mesmo valor é conferido no app Android (C#): os dois lados precisam assinar igual.
    #[test]
    fn known_vector() {
        let tag = PathProbeKey::new(&[1u8; 32]).sign(&[2u8; 32]);
        let hex: String = tag.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "9df166593789cc72f16bef25ab5237d817c243c67072cb85e17fda0e19b16d36");
    }
}
