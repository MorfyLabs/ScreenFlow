//! Chaves privadas P-256 no formato que o .NET grava e lê (`ExportECPrivateKey`/`ImportECPrivateKey`): usado pela chave
//! de assinatura e pela identidade do chat privado.

use p256::SecretKey;
use zeroize::Zeroizing;

/// `SEQUENCE { 1, OCTET STRING d, [0] prime256v1, [1] BIT STRING ponto }`, igual ao .NET (sem a curva o .NET não abre).
pub fn export_sec1(scalar: &[u8], public_key: &[u8; 65]) -> Zeroizing<Vec<u8>> {
    const PREFIX: [u8; 7] = [0x30, 0x77, 0x02, 0x01, 0x01, 0x04, 0x20];
    const MIDDLE: [u8; 16] = [0xa0, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0xa1, 0x44, 0x03, 0x42];
    let mut der = Zeroizing::new(Vec::with_capacity(0x79));
    der.extend_from_slice(&PREFIX);
    der.extend_from_slice(scalar);
    der.extend_from_slice(&MIDDLE);
    der.push(0x00);
    der.extend_from_slice(public_key);
    der
}

/// Abre uma chave guardada (SEC1 em DER). `None` se não for uma chave P-256 válida.
pub fn import_sec1(der: &[u8]) -> Option<SecretKey> {
    if der.is_empty() {
        return None;
    }
    SecretKey::from_sec1_der(der).ok()
}
