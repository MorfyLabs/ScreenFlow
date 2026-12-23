//! O canal do controle remoto entre quem assiste e quem transmite quando há um servidor no meio. O servidor só repassa:
//! as duas pontas trocam chaves ECDH, cada uma assina a conversa com a chave deste PC e tudo depois vai cifrado, num
//! sentido com uma chave e no outro com outra. O servidor não lê, não altera, não repete e não inventa nada sem a sessão
//! cair. Quem transmite confere a chave de quem pede com a que já conhece da pessoa; quem assiste, a de quem transmite.

use crate::cipher::{PacketCipher, TAG_SIZE};
use crate::key_exchange::KeyExchange;
use crate::signer::{self, SpaceSigner};
use crate::{b64, session};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const LABEL: &[u8] = b"SF controle-remoto v1|";
const HEADER: &[u8] = b"sf-remote1";
/// O maior conteúdo cifrado de uma vez (um pacote de entrada tem pouco mais de 1 KB).
pub const MAX_PLAIN_BYTES: usize = 4096;
const HOST: u8 = 1;
const VIEWER: u8 = 2;

/// O pedido de abertura de quem assiste.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Open {
    pub stream_id: String,
    pub identity: String,
    pub ephemeral: String,
    pub nonce: String,
}

/// A resposta assinada de quem transmite.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Accept {
    pub identity: String,
    pub ephemeral: String,
    pub nonce: String,
    pub signature: String,
}

/// A assinatura de quem assiste, que fecha a abertura.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Confirm {
    pub signature: String,
    /// Como a pessoa se apresenta: não é prova de nada, só aparece para quem transmite junto do código da chave.
    #[serde(default)]
    pub name: String,
}

/// O que viaja dentro do repasse do servidor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "f", rename_all = "camelCase")]
pub enum Frame {
    Open(Open),
    Accept(Accept),
    Confirm(Confirm),
    Sealed { sequence: u64, data: String },
    Close,
}

impl Frame {
    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("o quadro sempre vira JSON")
    }

    pub fn decode(text: &str) -> Option<Frame> {
        (text.len() <= MAX_PLAIN_BYTES * 2).then(|| serde_json::from_str(text).ok()).flatten()
    }
}

/// Cada parte com o tamanho na frente, para uma não poder se passar por pedaço de outra.
fn transcript(open: &Open, host_identity: &str, host_ephemeral: &str, host_nonce: &str) -> Vec<u8> {
    let mut data = LABEL.to_vec();
    for part in [&open.stream_id, &open.identity, &open.ephemeral, &open.nonce].into_iter().map(String::as_str).chain([host_identity, host_ephemeral, host_nonce]) {
        data.extend_from_slice(&(part.len() as u32).to_be_bytes());
        data.extend_from_slice(part.as_bytes());
    }
    data
}

/// O que cada lado assina: o papel entra para a assinatura de um não servir como a do outro.
fn statement(role: u8, transcript: &[u8]) -> Vec<u8> {
    [&[role][..], transcript].concat()
}

fn signed(identity: &[u8], role: u8, transcript: &[u8], signature: &str) -> bool {
    signature.len() <= 200 && b64::decode(signature).is_some_and(|s| signer::verify(identity, &statement(role, transcript), &s))
}

/// Um canal aberto: o que se manda usa uma chave e o que se recebe, outra. Os números têm de chegar em ordem e sem falta:
/// um pacote engolido no caminho poderia deixar uma tecla presa, então a falta derruba o canal.
pub struct Channel {
    send: PacketCipher,
    receive: PacketCipher,
    sent: u64,
    received: u64,
}

impl Channel {
    fn new(shared: &[u8], transcript: &[u8], role: u8) -> Self {
        let salt = Sha256::digest(transcript);
        let cipher = |label: &[u8]| {
            let mut material = zeroize::Zeroizing::new([0u8; 36]);
            Hkdf::<Sha256>::new(Some(&salt), shared).expand(label, &mut material[..]).expect("36 bytes cabem no HKDF");
            PacketCipher::new(&material[..32], &material[32..]).expect("tamanhos fixos")
        };
        let (to_host, to_viewer) = (cipher(b"screenflow-remote-v2h"), cipher(b"screenflow-remote-h2v"));
        let (send, receive) = if role == VIEWER { (to_host, to_viewer) } else { (to_viewer, to_host) };
        Channel { send, receive, sent: 0, received: 0 }
    }

    /// Cifra um conteúdo. `None` se for grande demais.
    pub fn seal(&mut self, plain: &[u8]) -> Option<Frame> {
        if plain.is_empty() || plain.len() > MAX_PLAIN_BYTES {
            return None;
        }
        self.sent += 1;
        Some(Frame::Sealed { sequence: self.sent, data: b64::encode(self.send.encrypt_to_vec(self.sent, HEADER, plain)) })
    }

    /// Abre o próximo conteúdo. `None` (mexido, repetido, fora de ordem ou de outro canal): o canal deve ser fechado.
    pub fn open(&mut self, sequence: u64, data: &str) -> Option<Vec<u8>> {
        if sequence != self.received + 1 || data.len() > (MAX_PLAIN_BYTES + TAG_SIZE) * 2 {
            return None;
        }
        let sealed = b64::decode(data)?;
        if sealed.len() <= TAG_SIZE || sealed.len() > MAX_PLAIN_BYTES + TAG_SIZE {
            return None;
        }
        let mut plain = vec![0u8; sealed.len() - TAG_SIZE];
        if !self.receive.try_decrypt(sequence, HEADER, &sealed, &mut plain) {
            return None;
        }
        self.received = sequence;
        Some(plain)
    }
}

/// O lado de quem assiste, entre o pedido e a resposta.
pub struct Offer {
    exchange: KeyExchange,
    open: Open,
}

impl Offer {
    pub fn new(stream_id: &str, me: &SpaceSigner) -> (Offer, Open) {
        let exchange = KeyExchange::new();
        let open = Open {
            stream_id: stream_id.to_string(),
            identity: me.public_key_text(),
            ephemeral: exchange.public_key().to_string(),
            nonce: session::create_nonce(),
        };
        (Offer { exchange, open: open.clone() }, open)
    }

    /// Confere a resposta. `host` é a chave que este PC já conhece de quem transmite: outra chave é recusada.
    pub fn finish(self, accept: &Accept, host: &[u8], me: &SpaceSigner) -> Option<(Channel, Confirm)> {
        let identity = signer::decode_public_key(Some(&accept.identity))?;
        if identity != host {
            return None;
        }
        let transcript = transcript(&self.open, &accept.identity, &accept.ephemeral, &accept.nonce);
        if !signed(&identity, HOST, &transcript, &accept.signature) {
            return None;
        }
        let shared = self.exchange.derive_shared_secret(&accept.ephemeral)?;
        let confirm = Confirm { signature: b64::encode(me.sign(&statement(VIEWER, &transcript))), name: String::new() };
        Some((Channel::new(&shared, &transcript, VIEWER), confirm))
    }
}

/// O lado de quem transmite, esperando a assinatura de quem pediu. Nada é aceito antes dela.
pub struct Pending {
    channel: Channel,
    viewer: Vec<u8>,
    transcript: Vec<u8>,
}

impl Pending {
    /// Responde a um pedido para esta transmissão.
    pub fn accept(open: &Open, stream_id: &str, me: &SpaceSigner) -> Option<(Pending, Accept)> {
        if open.stream_id != stream_id || open.nonce.len() > 100 || open.ephemeral.len() > 200 {
            return None;
        }
        let viewer = signer::decode_public_key(Some(&open.identity))?;
        let exchange = KeyExchange::new();
        let shared = exchange.derive_shared_secret(&open.ephemeral)?;
        let identity = me.public_key_text();
        let ephemeral = exchange.public_key().to_string();
        let nonce = session::create_nonce();
        let transcript = transcript(open, &identity, &ephemeral, &nonce);
        let signature = b64::encode(me.sign(&statement(HOST, &transcript)));
        let pending = Pending { channel: Channel::new(&shared, &transcript, HOST), viewer, transcript };
        Some((pending, Accept { identity, ephemeral, nonce, signature }))
    }

    /// Fecha a abertura: devolve o canal e a chave provada de quem assiste.
    pub fn confirm(self, confirm: &Confirm) -> Option<(Channel, Vec<u8>)> {
        signed(&self.viewer, VIEWER, &self.transcript, &confirm.signature).then_some((self.channel, self.viewer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened() -> (Channel, Channel, Vec<u8>) {
        let (host, viewer) = (SpaceSigner::create(), SpaceSigner::create());
        let (offer, open) = Offer::new("abc", &viewer);
        let (pending, accept) = Pending::accept(&open, "abc", &host).unwrap();
        let (v, confirm) = offer.finish(&accept, host.public_key(), &viewer).unwrap();
        let (h, key) = pending.confirm(&confirm).unwrap();
        (v, h, key)
    }

    fn send(from: &mut Channel, plain: &[u8]) -> (u64, String) {
        match from.seal(plain).unwrap() {
            Frame::Sealed { sequence, data } => (sequence, data),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn both_sides_talk_and_nothing_replayed_or_missing_gets_in() {
        let (mut viewer, mut host, _) = opened();
        let (n1, first) = send(&mut viewer, b"tecla desce");
        let (n2, second) = send(&mut viewer, b"tecla sobe");
        let (n3, third) = send(&mut viewer, b"outra");
        assert_eq!(host.open(n1, &first).as_deref(), Some(&b"tecla desce"[..]));
        assert_eq!(host.open(n1, &first), None, "repetido");
        assert_eq!(host.open(n3, &third), None, "pulou um");
        assert_eq!(host.open(n2, &second).as_deref(), Some(&b"tecla sobe"[..]));
        let (n, back) = send(&mut host, b"liberado");
        assert_eq!(viewer.open(n, &back).as_deref(), Some(&b"liberado"[..]));
    }

    #[test]
    fn altered_reflected_and_foreign_packets_are_refused() {
        let (mut viewer, mut host, _) = opened();
        let (mut other, _, _) = opened();
        let (n, data) = send(&mut viewer, b"clique");
        let mut bytes = b64::decode(&data).unwrap();
        bytes[0] ^= 1;
        assert_eq!(host.open(n, &b64::encode(bytes)), None, "mexido");
        assert_eq!(viewer.open(n, &data), None, "devolvido para quem mandou");
        let (n2, foreign) = send(&mut other, b"clique");
        assert_eq!(host.open(n2, &foreign), None, "de outro canal");
        assert!(host.open(n, &data).is_some());
    }

    #[test]
    fn a_server_in_the_middle_cannot_open_a_channel() {
        let (host, viewer, server) = (SpaceSigner::create(), SpaceSigner::create(), SpaceSigner::create());
        // O servidor responde no lugar de quem transmite, com a chave dele.
        let (offer, open) = Offer::new("abc", &viewer);
        let (_, forged) = Pending::accept(&open, "abc", &server).unwrap();
        assert!(offer.finish(&forged, host.public_key(), &viewer).is_none());
        // Ou troca a chave efêmera na resposta verdadeira.
        let (offer, open) = Offer::new("abc", &viewer);
        let (_, mut accept) = Pending::accept(&open, "abc", &host).unwrap();
        accept.ephemeral = KeyExchange::new().public_key().to_string();
        assert!(offer.finish(&accept, host.public_key(), &viewer).is_none());
        // Ou pede em nome de quem assiste sem ter a chave dele.
        let (_, mut open) = Offer::new("abc", &server);
        open.identity = viewer.public_key_text();
        let (pending, accept) = Pending::accept(&open, "abc", &host).unwrap();
        let forged = Confirm { signature: b64::encode(server.sign(accept.identity.as_bytes())), name: String::new() };
        assert!(pending.confirm(&forged).is_none());
        // Outra transmissão não serve.
        let (_, open) = Offer::new("outra", &viewer);
        assert!(Pending::accept(&open, "abc", &host).is_none());
    }

    #[test]
    fn a_signature_of_one_side_does_not_serve_as_the_other() {
        let me = SpaceSigner::create();
        let (_, open) = Offer::new("abc", &me);
        let (pending, accept) = Pending::accept(&open, "abc", &me).unwrap();
        assert!(pending.confirm(&Confirm { signature: accept.signature, name: String::new() }).is_none());
    }

    #[test]
    fn frames_survive_the_text_form() {
        let (mut viewer, _, _) = opened();
        let frame = viewer.seal(b"x").unwrap();
        assert_eq!(Frame::decode(&frame.encode()), Some(frame));
        assert_eq!(Frame::decode("{\"f\":\"nada\"}"), None);
        assert!(viewer.seal(&vec![0; MAX_PLAIN_BYTES + 1]).is_none());
    }
}
