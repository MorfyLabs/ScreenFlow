//! O host prova quem é no handshake ("host-auth-v1") e quem assiste decide se confia (TOFU). Porta de `HostAuth.cs`.

use crate::{b64, session, signer};
use screenflow_protocol::control::Challenge;
use crate::signer::SpaceSigner;
use std::collections::HashMap;
use std::time::SystemTime;

pub const FEATURE: &str = "host-auth-v1";
const LABEL: &[u8] = b"SF host transmite1|";

/// O que o host assina: rótulo, transcrição, PinRequired/MembersOnly e o nome, cada parte com o tamanho na frente.
pub fn statement(transcript: &[u8], pin_required: bool, members_only: bool, host_name: &str) -> Vec<u8> {
    let name = host_name.as_bytes();
    let mut data = Vec::with_capacity(LABEL.len() + 4 + transcript.len() + 1 + 4 + name.len());
    data.extend_from_slice(LABEL);
    data.extend_from_slice(&(transcript.len() as i32).to_be_bytes());
    data.extend_from_slice(transcript);
    data.push(u8::from(pin_required) | if members_only { 2 } else { 0 });
    data.extend_from_slice(&(name.len() as i32).to_be_bytes());
    data.extend_from_slice(name);
    data
}

/// A chave pública e a assinatura (base64) que vão no Challenge.
pub fn sign(signer: &SpaceSigner, transcript: &[u8], pin_required: bool, members_only: bool, host_name: &str) -> (String, String) {
    (signer.public_key_text(), b64::encode(signer.sign(&statement(transcript, pin_required, members_only, host_name))))
}

/// Confere a assinatura do host e devolve a chave (65 bytes). `None` para chave ou assinatura mal formadas ou de outra conexão.
pub fn verify(
    host_key: Option<&str>, host_signature: Option<&str>, transcript: &[u8], pin_required: bool, members_only: bool, host_name: &str,
) -> Option<Vec<u8>> {
    let key = signer::decode_public_key(host_key)?;
    let signature_text = host_signature.filter(|s| !s.is_empty() && s.len() <= 200)?;
    let signature = b64::decode(signature_text)?;
    signer::verify(&key, &statement(transcript, pin_required, members_only, host_name), &signature).then_some(key)
}

/// O que fazer com a chave que o host mostrou.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostTrustDecision {
    /// A chave é a esperada: segue.
    Match,
    /// Primeira vez com este host e ele assinou: a chave fica fixada e a impressão digital é mostrada.
    New,
    /// A chave é outra: bloqueia com aviso. Só a ação explícita de quem assiste aceita a chave nova.
    Changed,
    /// Havia chave fixada, mas o host não assinou: bloqueia (alguém no meio tirando a assinatura).
    Downgrade,
    /// Host antigo, nunca visto com chave: só segue com a confirmação de quem assiste.
    Legacy,
}

/// A chave mostrada precisa bater com todas as que este PC conhece (a da presença e a fixada).
pub fn evaluate(presence_key: &[u8], pinned_key: &[u8], presented_key: &[u8]) -> HostTrustDecision {
    if presented_key.is_empty() {
        return if pinned_key.is_empty() { HostTrustDecision::Legacy } else { HostTrustDecision::Downgrade };
    }
    if !pinned_key.is_empty() && pinned_key != presented_key {
        return HostTrustDecision::Changed;
    }
    if !presence_key.is_empty() && presence_key != presented_key {
        return HostTrustDecision::Changed;
    }
    if presence_key.is_empty() && pinned_key.is_empty() { HostTrustDecision::New } else { HostTrustDecision::Match }
}

/// Uma chave de host fixada: a chave em base64 e a última vez que foi vista.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedHostKey {
    pub key: String,
    pub last_seen: SystemTime,
}

pub mod pins {
    use super::*;

    pub const CAPACITY: usize = 256;

    /// A chave do dicionário: endereço em minúsculas e a porta.
    pub fn key(host: &str, port: u16) -> String {
        format!("{}:{port}", host.trim().to_lowercase())
    }

    pub fn find(pins: &HashMap<String, TrustedHostKey>, key: &str) -> Option<Vec<u8>> {
        pins.get(key).and_then(|pinned| signer::decode_public_key(Some(&pinned.key)))
    }

    /// Fixa (ou atualiza a hora de) uma chave. Passou do limite: saem as vistas há mais tempo.
    pub fn pin(pins: &mut HashMap<String, TrustedHostKey>, key: &str, public_key: &[u8], now: SystemTime) -> Result<(), &'static str> {
        if !signer::is_valid_public_key(public_key) {
            return Err("Chave pública inválida.");
        }
        pins.insert(key.to_string(), TrustedHostKey { key: b64::encode(public_key), last_seen: now });
        if pins.len() > CAPACITY {
            let mut old: Vec<(String, SystemTime)> = pins.iter().filter(|(k, _)| *k != key).map(|(k, v)| (k.clone(), v.last_seen)).collect();
            old.sort_by_key(|(_, seen)| *seen);
            let excess = pins.len() - CAPACITY;
            for (k, _) in old.into_iter().take(excess) {
                pins.remove(&k);
            }
        }
        Ok(())
    }
}

/// Onde ficam as chaves de host fixadas (no app, as configurações).
pub trait HostKeyStore {
    fn find(&self, key: &str) -> Option<Vec<u8>>;
    fn pin(&mut self, key: &str, public_key: &[u8]);
}

/// O que quem assiste precisa decidir (ou só ver) sobre a identidade do host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostIdentityCheck {
    pub decision: HostTrustDecision,
    pub host_name: String,
    pub address: String,
    pub fingerprint: Option<String>,
    pub previous_fingerprint: Option<String>,
    pub pin_required: bool,
}

/// A conferência do lado de quem assiste, sem rede (o `VerifyHostAsync` da `ViewerSession` sem a interface): a
/// assinatura, a decisão e as impressões digitais. `Err` quando a assinatura veio mas não confere.
pub fn check_host(
    challenge: &Challenge, viewer_public_key: &str, address: &str, expected_key: Option<&[u8]>, pinned_key: Option<&[u8]>,
) -> Result<(HostIdentityCheck, Option<Vec<u8>>), String> {
    let transcript = session::transcript(viewer_public_key, &challenge.public_key, &challenge.nonce);
    let (host_key, host_signature) = (challenge.host_key.as_deref(), challenge.host_signature.as_deref());
    let (pin_required, host_name) = (challenge.pin_required, challenge.host_name.as_str());
    let presented = if host_key.is_some() || host_signature.is_some() {
        match verify(host_key, host_signature, &transcript, pin_required, challenge.members_only, host_name) {
            Some(key) => Some(key),
            None => {
                return Err(format!(
                    "A assinatura de {address} não confere com esta conexão. Paramos antes do PIN: alguém pode estar no meio do caminho."
                ))
            }
        }
    } else {
        None
    };
    let empty: &[u8] = &[];
    let decision = evaluate(expected_key.unwrap_or(empty), pinned_key.unwrap_or(empty), presented.as_deref().unwrap_or(empty));
    let fingerprint = presented.as_deref().map(signer::fingerprint);
    // A chave conhecida que não bate com a mostrada (a fixada tem prioridade: é a que este PC viu de verdade).
    let known = match pinned_key {
        Some(pinned) if !pinned.is_empty() && presented.as_deref() != Some(pinned) => Some(pinned),
        _ => expected_key.or(pinned_key),
    };
    let previous_fingerprint = known.filter(|k| !k.is_empty()).map(signer::fingerprint);
    let check = HostIdentityCheck {
        decision, host_name: host_name.to_string(), address: address.to_string(), fingerprint, previous_fingerprint, pin_required,
    };
    Ok((check, presented))
}
