//! Pacotes do servidor ScreenFlow (1.4.1): o envelope para o servidor repassar, a sondagem e a resposta do servidor
//! (nome, senha, quantos estão nele) e a operação nos canais. Porta de `RoomServerPackets.cs`.

use hmac::{Hmac, Mac};
use std::collections::HashMap;

use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::channels::{self, RoomChannel, RoomChannelKind};
use crate::packet::{self, RoomPacketType, HEADER_SIZE, MAXIMUM_SIZE, MAX_CHANNEL_BYTES, MAX_RELAY_TARGETS};
use crate::{json, text};

pub const DEFAULT_SERVER_CONTROL_PORT: i32 = 47810;
const SERVER_PROBE_KIND: u8 = 0;
const SERVER_INFO_KIND: u8 = 1;
pub const PROOF_BYTES: usize = 32;

/// O que o servidor responde à sondagem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomServerInfo {
    pub name: String,
    pub version: String,
    pub nonce: String,
    pub password_required: bool,
    pub authorized: bool,
    pub members: i32,
    pub streams: i32,
    pub control_port: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RoomChannelOperation {
    Create = 1,
    Rename = 2,
    Delete = 3,
}

impl RoomChannelOperation {
    pub fn from_byte(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Create),
            2 => Some(Self::Rename),
            3 => Some(Self::Delete),
            _ => None,
        }
    }
}

// ───────────────────────── Envelope ─────────────────────────

/// Um pacote para o servidor repassar a uma lista de pessoas (vazia, ou com mais de 32: a todo mundo).
pub fn relay(sender: Uuid, inner: &[u8], targets: Option<&[Uuid]>) -> Vec<u8> {
    let targets = targets.filter(|t| t.len() <= MAX_RELAY_TARGETS).unwrap_or(&[]);
    let mut out = Vec::with_capacity(HEADER_SIZE + 1 + targets.len() * 16 + inner.len());
    packet::write_header(&mut out, RoomPacketType::Relay, sender);
    out.push(targets.len() as u8);
    for target in targets {
        out.extend_from_slice(target.as_bytes());
    }
    out.extend_from_slice(inner);
    out
}

/// Para quem repassar e o pacote de dentro (de quem mandou, nunca outro envelope nem um pacote do servidor).
pub fn read_relay(body: &[u8], sender: Uuid) -> Option<(Vec<Uuid>, &[u8])> {
    let count = *body.first()? as usize;
    if count > MAX_RELAY_TARGETS || body.len() < 1 + count * 16 + HEADER_SIZE {
        return None;
    }
    let targets = (0..count).map(|i| Uuid::from_bytes(body[1 + i * 16..17 + i * 16].try_into().unwrap())).collect();
    let inner = &body[1 + count * 16..];
    let (kind, inner_sender) = packet::read_header(inner)?;
    if inner_sender != sender || matches!(kind, RoomPacketType::Relay | RoomPacketType::ServerInfo | RoomPacketType::ChannelOp) {
        return None;
    }
    Some((targets, inner))
}

// ───────────────────────── Sondagem ─────────────────────────

pub fn server_probe(sender: Uuid, version: &str, proof: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_SIZE + 2 + 64 + PROOF_BYTES);
    packet::write_header(&mut out, RoomPacketType::ServerInfo, sender);
    out.push(SERVER_PROBE_KIND);
    packet::write_short_string(&mut out, text::truncate(version, 24), 64);
    if proof.len() == PROOF_BYTES {
        out.extend_from_slice(proof);
    }
    out
}

/// A versão de quem sondou e a prova da senha (se veio).
pub fn read_server_probe(body: &[u8]) -> Option<(String, Option<Vec<u8>>)> {
    if body.len() < 2 || body[0] != SERVER_PROBE_KIND {
        return None;
    }
    let mut offset = 1;
    let version = packet::read_short_string(body, &mut offset)?;
    let proof = (body.len() - offset == PROOF_BYTES).then(|| body[offset..].to_vec());
    Some((version, proof))
}

/// A resposta do servidor: JSON com os nomes em camelCase, como o .NET escreve.
pub fn server_info(server: Uuid, info: &RoomServerInfo) -> Option<Vec<u8>> {
    let json = format!(
        "{{\"name\":{},\"version\":{},\"nonce\":{},\"passwordRequired\":{},\"authorized\":{},\"members\":{},\"streams\":{},\"controlPort\":{}}}",
        json::string(&text::clean_name(Some(&info.name))),
        json::string(text::truncate(&info.version, 24)),
        json::string(&info.nonce),
        info.password_required,
        info.authorized,
        info.members,
        info.streams,
        info.control_port
    );
    if json.len() > MAXIMUM_SIZE - HEADER_SIZE - 1 {
        return None;
    }
    let mut out = Vec::with_capacity(HEADER_SIZE + 1 + json.len());
    packet::write_header(&mut out, RoomPacketType::ServerInfo, server);
    out.push(SERVER_INFO_KIND);
    out.extend_from_slice(json.as_bytes());
    Some(out)
}

/// Lê o JSON como o System.Text.Json lê o registro: chave repetida vale a última, chave desconhecida é ignorada, campo
/// que falta fica com o valor padrão, e número inteiro só no formato de inteiro (aceita "-0").
pub fn read_server_info(body: &[u8]) -> Option<RoomServerInfo> {
    if body.len() < 3 || body[0] != SERVER_INFO_KIND {
        return None;
    }
    let fields: HashMap<String, &RawValue> = serde_json::from_slice(&body[1..]).ok()?;
    let string = |key: &str| -> Option<Option<String>> {
        match fields.get(key) {
            None => Some(None),
            Some(raw) if raw.get() == "null" => Some(None),
            Some(raw) => serde_json::from_str::<String>(raw.get()).ok().map(Some),
        }
    };
    let flag = |key: &str| -> Option<bool> {
        match fields.get(key).map(|raw| raw.get()) {
            None | Some("false") => Some(false),
            Some("true") => Some(true),
            Some(_) => None,
        }
    };
    let number = |key: &str, default: i32| -> Option<i32> {
        match fields.get(key) {
            None => Some(default),
            Some(raw) => raw.get().parse::<i32>().ok(),
        }
    };
    let name = text::clean_name(string("name")?.as_deref());
    let version = string("version")?;
    let nonce = string("nonce")?;
    let (password_required, authorized) = (flag("passwordRequired")?, flag("authorized")?);
    let (members, streams, control_port) = (number("members", 0)?, number("streams", 0)?, number("controlPort", DEFAULT_SERVER_CONTROL_PORT)?);
    let nonce = nonce.filter(|n| !n.is_empty() && text::utf16_len(n) <= 128)?;
    if name.is_empty() {
        return None;
    }
    Some(RoomServerInfo {
        name,
        version: text::truncate(version.as_deref().unwrap_or(""), 24).to_string(),
        nonce,
        password_required,
        authorized,
        members,
        streams,
        control_port,
    })
}

/// A prova da senha do servidor: HMAC-SHA256(SHA256("screenflow-servidor|" + senha), nonce + quem).
pub fn server_proof(password: &str, nonce: &str, member: Uuid) -> [u8; PROOF_BYTES] {
    let key = Zeroizing::new(Sha256::digest(format!("screenflow-servidor|{password}").as_bytes()));
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&key).expect("HMAC aceita qualquer chave");
    mac.update(nonce.as_bytes());
    mac.update(member.as_bytes());
    mac.finalize().into_bytes().into()
}

pub fn verify_server_proof(password: &str, nonce: &str, member: Uuid, proof: &[u8]) -> bool {
    proof.len() == PROOF_BYTES && bool::from(server_proof(password, nonce, member).ct_eq(proof))
}

// ───────────────────────── Canais do servidor ─────────────────────────

pub fn channel_op(sender: Uuid, operation: RoomChannelOperation, kind: RoomChannelKind, name: &str, new_name: Option<&str>) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_SIZE + 2 + 2 * (1 + MAX_CHANNEL_BYTES));
    packet::write_header(&mut out, RoomPacketType::ChannelOp, sender);
    out.push(operation as u8);
    out.push(kind as u8);
    packet::write_short_string(&mut out, &channels::clean_name(kind, Some(name)), MAX_CHANNEL_BYTES);
    if operation == RoomChannelOperation::Rename {
        packet::write_short_string(&mut out, &channels::clean_name(kind, new_name), MAX_CHANNEL_BYTES);
    }
    out
}

pub fn read_channel_op(body: &[u8]) -> Option<(RoomChannelOperation, RoomChannel, Option<RoomChannel>)> {
    if body.len() < 3 {
        return None;
    }
    let operation = RoomChannelOperation::from_byte(body[0])?;
    let kind = RoomChannelKind::from_byte(body[1])?;
    let mut offset = 2;
    let name = packet::read_short_string(body, &mut offset)?;
    let channel = channels::create(kind, Some(&name))?;
    let renamed = if operation == RoomChannelOperation::Rename {
        let next = packet::read_short_string(body, &mut offset)?;
        Some(channels::create(kind, Some(&next))?)
    } else {
        None
    };
    Some((operation, channel, renamed))
}

// ───────────────────────── Servidores por rede (1.5.0) ─────────────────────────

/// Alguém que está no servidor e onde ele atende (para quem o broadcast não alcança).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomPeerHint {
    pub id: Uuid,
    pub end_point: std::net::SocketAddr,
}

pub const MAX_PEER_HINTS: usize = 48;
const PEER_HINT_BYTES: usize = 16 + 4 + 2;
const CHANNEL_DELETED_FLAG: u8 = 1;

pub fn peer_list(sender: Uuid, peers: &[RoomPeerHint]) -> Vec<u8> {
    let mut list: Vec<(Uuid, std::net::SocketAddrV4)> = Vec::new();
    for peer in peers {
        let std::net::SocketAddr::V4(end_point) = peer.end_point else { continue };
        if peer.id.is_nil() || end_point.port() == 0 || list.iter().any(|(id, _)| *id == peer.id) || list.len() >= MAX_PEER_HINTS {
            continue;
        }
        list.push((peer.id, end_point));
    }
    let mut out = Vec::with_capacity(HEADER_SIZE + 1 + list.len() * PEER_HINT_BYTES);
    packet::write_header(&mut out, RoomPacketType::PeerList, sender);
    out.push(list.len() as u8);
    for (id, end_point) in list {
        out.extend_from_slice(id.as_bytes());
        out.extend_from_slice(&end_point.ip().octets());
        out.extend_from_slice(&end_point.port().to_be_bytes());
    }
    out
}

pub fn read_peer_list(body: &[u8]) -> Option<Vec<RoomPeerHint>> {
    let count = *body.first()? as usize;
    if count > MAX_PEER_HINTS || body.len() != 1 + count * PEER_HINT_BYTES {
        return None;
    }
    let mut list = Vec::with_capacity(count);
    for entry in body[1..].chunks(PEER_HINT_BYTES) {
        let id = Uuid::from_bytes(entry[..16].try_into().unwrap());
        let address = std::net::Ipv4Addr::from(<[u8; 4]>::try_from(&entry[16..20]).unwrap());
        let port = u16::from_be_bytes([entry[20], entry[21]]);
        if id.is_nil() || port == 0 || address.is_unspecified() || address.is_broadcast() {
            continue;
        }
        list.push(RoomPeerHint { id, end_point: (address, port).into() });
    }
    Some(list)
}

/// A tabela de canais do servidor, em quantos pacotes precisar (até 255 canais por pacote).
pub fn channel_table(sender: Uuid, entries: &[crate::spaces::SpaceChannel]) -> Vec<Vec<u8>> {
    let mut packets = Vec::new();
    let start = || {
        let mut out = Vec::with_capacity(MAXIMUM_SIZE);
        packet::write_header(&mut out, RoomPacketType::ChannelTable, sender);
        out.push(0);
        out
    };
    let finish = |out: &mut Vec<u8>, count: usize, packets: &mut Vec<Vec<u8>>| {
        if count > 0 {
            out[HEADER_SIZE] = count as u8;
            packets.push(std::mem::take(out));
        }
    };
    let mut out = start();
    let mut count = 0;
    for entry in entries {
        if !crate::spaces::is_valid_channel_id(Some(&entry.id)) {
            continue;
        }
        let name = text::trim_to_bytes(&entry.name, MAX_CHANNEL_BYTES).as_bytes();
        let size = 1 + 1 + 8 + 16 + 1 + entry.id.len() + 1 + name.len();
        if out.len() + size > MAXIMUM_SIZE || count == u8::MAX as usize {
            finish(&mut out, count, &mut packets);
            out = start();
            count = 0;
        }
        out.push(entry.kind as u8);
        out.push(if entry.deleted { CHANNEL_DELETED_FLAG } else { 0 });
        out.extend_from_slice(&entry.version.to_be_bytes());
        out.extend_from_slice(entry.author.as_bytes());
        out.push(entry.id.len() as u8);
        out.extend_from_slice(entry.id.as_bytes());
        out.push(name.len() as u8);
        out.extend_from_slice(name);
        count += 1;
    }
    finish(&mut out, count, &mut packets);
    packets
}

pub fn read_channel_table(body: &[u8]) -> Option<Vec<crate::spaces::SpaceChannel>> {
    let count = *body.first()? as usize;
    let mut offset = 1;
    let mut list = Vec::with_capacity(count);
    for _ in 0..count {
        if offset + 27 > body.len() {
            return None;
        }
        let kind = RoomChannelKind::from_byte(body[offset]);
        let deleted = body[offset + 1] & CHANNEL_DELETED_FLAG != 0;
        let version = i64::from_be_bytes(body[offset + 2..offset + 10].try_into().unwrap());
        let author = Uuid::from_bytes(body[offset + 10..offset + 26].try_into().unwrap());
        offset += 26;
        let id = packet::read_short_string(body, &mut offset)?;
        let name = packet::read_short_string(body, &mut offset)?;
        let Some(kind) = kind else { continue };
        if !crate::spaces::is_valid_channel_id(Some(&id)) {
            continue;
        }
        list.push(crate::spaces::SpaceChannel { id, kind, name, version, author, deleted });
    }
    (offset == body.len()).then_some(list)
}
