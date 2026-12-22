//! Transmissões só para quem está no servidor. Porta de `Room/StreamAccess.cs`: a chave do servidor entra na prova do
//! PIN e a pessoa assina a transcrição com a chave de assinatura dela.

use crate::signer::{self, SpaceSigner};
use crate::b64;
use hkdf::Hkdf;
use sha2::Sha256;
use uuid::Uuid;

const SALT: &[u8] = "ScreenFlow transmissão só para membros v1".as_bytes();
pub const SERVER_SECRET_BYTES: usize = 32;
const MEMBER_LABEL: &[u8] = b"SF membro assiste1|";

/// O segredo de acesso às transmissões de `host` neste servidor. `None` se a chave do servidor tiver tamanho errado.
pub fn server_access(server_secret: &[u8], host: Uuid) -> Option<String> {
    if server_secret.len() != SERVER_SECRET_BYTES {
        return None;
    }
    let mut info = [0u8; 25];
    info[..9].copy_from_slice(b"transmite");
    info[9..].copy_from_slice(host.as_bytes());
    let mut out = [0u8; 24];
    Hkdf::<Sha256>::new(Some(SALT), server_secret).expand(&info, &mut out).expect("24 bytes cabem no HKDF");
    Some(b64::encode(out))
}

/// O que entra na prova no lugar do PIN: o PIN, o acesso do servidor, ou os dois.
pub fn proof_secret(user_pin: Option<&str>, server_access: Option<&str>) -> Option<String> {
    let pin = user_pin.filter(|p| !p.is_empty());
    match server_access.filter(|s| !s.is_empty()) {
        None => pin.map(str::to_string),
        Some(access) => Some(match pin {
            None => format!("servidor|{access}"),
            Some(pin) => format!("servidor|{access}|pin|{pin}"),
        }),
    }
}

pub fn member_statement(transcript: &[u8], member: Uuid) -> Vec<u8> {
    let mut data = Vec::with_capacity(35 + transcript.len());
    data.extend_from_slice(MEMBER_LABEL);
    data.extend_from_slice(member.as_bytes());
    data.extend_from_slice(transcript);
    data
}

/// Quem está entrando: o id (32 dígitos hex, sem traços), a chave pública e a assinatura, em base64.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamMemberProof {
    pub member: Uuid,
    pub public_key: String,
    pub signature: String,
}

impl StreamMemberProof {
    /// O id no formato "N" do .NET (32 dígitos hex minúsculos).
    pub fn member_text(&self) -> String {
        self.member.simple().to_string()
    }
}

pub fn create_member_proof(signer: &SpaceSigner, member: Uuid, transcript: &[u8]) -> StreamMemberProof {
    StreamMemberProof {
        member,
        public_key: signer.public_key_text(),
        signature: b64::encode(signer.sign(&member_statement(transcript, member))),
    }
}

/// O `Guid.TryParseExact(text, "N")` do .NET: exatamente 32 dígitos hex.
pub fn parse_member(text: &str) -> Option<Uuid> {
    (text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())).then(|| Uuid::try_parse(text).ok()).flatten()
}

/// Confere a prova de quem está entrando e devolve o id e a chave (65 bytes).
pub fn verify_member_proof(member: Option<&str>, public_key: Option<&str>, signature: Option<&str>, transcript: &[u8]) -> Option<(Uuid, Vec<u8>)> {
    let id = parse_member(member?).filter(|id| !id.is_nil())?;
    let key = signer::decode_public_key(public_key)?;
    let signed = b64::decode(signature.unwrap_or(""))?;
    signer::verify(&key, &member_statement(transcript, id), &signed).then_some((id, key))
}
