//! Base64 como o `Convert` do .NET: com `=` no fim, ignorando espaços e quebras de linha ao ler.

use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use base64::engine::DecodePaddingMode;

const ENGINE: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true).with_decode_padding_mode(DecodePaddingMode::RequireCanonical),
);

pub fn encode(data: impl AsRef<[u8]>) -> String {
    ENGINE.encode(data)
}

/// `None` quando o texto não é base64 válido (o `FormatException` do C#).
pub fn decode(text: &str) -> Option<Vec<u8>> {
    if text.bytes().any(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')) {
        let clean: String = text.chars().filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n')).collect();
        return ENGINE.decode(clean).ok();
    }
    ENGINE.decode(text).ok()
}
