//! O estado da sala em memória: quem está nela, a entrega do chat com reenvio, os ids já vistos, o limite de mensagens
//! por PC e o histórico da sessão. Porta de `Room/RoomState.cs`. Horas em ms desde 1970.
//!
//! As listas que o C# percorre na ordem de um `Dictionary`/`HashSet` usam [`DotnetDict`], para os empates e a ordem dos
//! reenvios saírem iguais.

use std::collections::{HashSet, VecDeque};
use std::hash::Hash;
use std::net::{IpAddr, SocketAddr};

use uuid::Uuid;

use crate::culture;
use crate::dict::DotnetDict;
use crate::packet::{RoomChatMessage, RoomPresence};

// ───────────────────────── Redes ─────────────────────────

/// O tipo de rede de um endereço (`LocalNetworks.Classify` sem o nome do adaptador).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NetworkKind {
    Tailscale,
    Radmin,
    Local,
    Other,
}

/// 100.64.0.0/10 (Tailscale).
pub fn is_tailscale(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(v4) if v4.octets()[0] == 100 && v4.octets()[1] & 0xC0 == 64)
}

/// 26.0.0.0/8 (Radmin VPN).
pub fn is_radmin(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(v4) if v4.octets()[0] == 26)
}

/// 10/8, 172.16/12 e 192.168/16.
pub fn is_private(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(v4) if { let b = v4.octets(); b[0] == 10 || (b[0] == 172 && b[1] & 0xF0 == 16) || (b[0] == 192 && b[1] == 168) })
}

pub fn classify(address: IpAddr) -> NetworkKind {
    if is_tailscale(address) {
        NetworkKind::Tailscale
    } else if is_radmin(address) {
        NetworkKind::Radmin
    } else if is_private(address) {
        NetworkKind::Local
    } else {
        NetworkKind::Other
    }
}

// ───────────────────────── Quem está na sala ─────────────────────────

/// Um PC visto na sala da rede.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomPeer {
    pub id: Uuid,
    pub end_point: SocketAddr,
    pub presence: RoomPresence,
    pub first_seen: i64,
    pub last_seen: i64,
    end_point_seen: i64,
    /// O caminho direto até ela (fora do servidor ScreenFlow), se já se viu um.
    direct: Option<(SocketAddr, i64)>,
    /// Último quadro de voz recebido (`i64::MIN` se nunca) e o volume dele.
    pub last_voice: i64,
    pub voice_level: u8,
}

impl RoomPeer {
    fn new(id: Uuid, end_point: SocketAddr, presence: RoomPresence, now: i64) -> Self {
        Self { id, end_point, presence, first_seen: now, last_seen: now, end_point_seen: now, direct: None, last_voice: i64::MIN, voice_level: 0 }
    }

    /// Chegou um quadro de voz desta pessoa (com o volume da fala).
    pub fn record_voice(&mut self, level: u8, now: i64) {
        self.last_voice = now;
        self.voice_level = level;
    }

    /// Endereço para assistir a transmissão: o IP que o host anuncia ou, sem ele, o de onde a presença veio.
    pub fn watch_address(&self) -> IpAddr {
        self.presence.live_address.unwrap_or_else(|| self.direct_end_point().unwrap_or(self.end_point).ip())
    }

    /// O endereço da própria pessoa, sem o servidor ScreenFlow no meio (nada: só se fala com ela por ele).
    pub fn direct_end_point(&self) -> Option<SocketAddr> {
        self.direct.map(|(end_point, _)| end_point)
    }

    pub fn is_speaking(&self, now: i64) -> bool {
        self.presence.in_any_voice() && !self.presence.muted() && now.saturating_sub(self.last_voice) < 320 && self.voice_level > 24
    }
}

/// O que mudou com uma presença: se a pessoa é nova e a presença de antes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerUpdate {
    pub is_new: bool,
    pub previous: Option<RoomPresence>,
}

pub const MAX_PEERS: usize = 512;
pub const DEFAULT_PEER_TIMEOUT_MS: i64 = 15_000;
const END_POINT_STALE_MS: i64 = 5000;

/// Quem está na sala. Um PC some depois de alguns segundos sem presença. Se o mesmo PC aparece por dois caminhos, fica
/// no primeiro enquanto ele continuar respondendo (o Tailscale vale mais que o Radmin VPN).
#[derive(Clone, Debug)]
pub struct RoomPeerTable {
    peers: DotnetDict<Uuid, RoomPeer>,
    pub timeout_ms: i64,
    /// O servidor ScreenFlow por onde esta sala também fala: quem chega por ele fica nele enquanto ele responder.
    server: Option<SocketAddr>,
    known_server: Option<SocketAddr>,
}

impl Default for RoomPeerTable {
    fn default() -> Self {
        Self::new(DEFAULT_PEER_TIMEOUT_MS)
    }
}

impl RoomPeerTable {
    pub fn new(timeout_ms: i64) -> Self {
        Self { peers: DotnetDict::new(), timeout_ms, server: None, known_server: None }
    }

    /// O endereço do servidor configurado: o que chega dele nunca é o caminho direto de ninguém.
    pub fn set_known_server(&mut self, server: Option<SocketAddr>) {
        self.known_server = server;
    }

    /// O servidor por onde o pacote veio, para `touch`.
    fn path(&self, from: SocketAddr) -> Option<SocketAddr> {
        if self.known_server == Some(from) { self.known_server } else { self.server }
    }

    /// O servidor ScreenFlow entrou, saiu ou mudou. Quem estava nele volta na hora para o caminho direto, se há um.
    pub fn set_server(&mut self, server: Option<SocketAddr>, now: i64) {
        let old = std::mem::replace(&mut self.server, server);
        if old == server {
            return;
        }
        let stranded: Vec<RoomPeer> = self.peers.values().filter(|p| Some(p.end_point) == old && p.direct.is_some()).cloned().collect();
        for mut peer in stranded {
            if let Some((direct, _)) = peer.direct {
                peer.end_point = direct;
                peer.end_point_seen = now;
                self.peers.insert(peer.id, peer);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.peers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.peers.is_empty()
    }

    /// Chegou a presença de alguém. `None` quando a sala está cheia e a pessoa é nova (ignorada).
    pub fn update(&mut self, id: Uuid, presence: RoomPresence, from: SocketAddr, now: i64) -> Option<PeerUpdate> {
        let Some(mut peer) = self.peers.get(&id).cloned() else {
            if self.peers.len() >= MAX_PEERS {
                return None;
            }
            let mut peer = RoomPeer::new(id, from, presence, now);
            touch(&mut peer, from, now, self.path(from));
            self.peers.insert(id, peer);
            return Some(PeerUpdate { is_new: true, previous: None });
        };
        let previous = std::mem::replace(&mut peer.presence, presence);
        peer.last_seen = now;
        touch(&mut peer, from, now, self.path(from));
        self.peers.insert(id, peer);
        Some(PeerUpdate { is_new: false, previous: Some(previous) })
    }

    /// Qualquer pacote de um PC conhecido conta como sinal de vida e atualiza o caminho até ele.
    pub fn touch(&mut self, id: Uuid, from: SocketAddr, now: i64) -> Option<&RoomPeer> {
        let mut peer = self.peers.get(&id)?.clone();
        touch(&mut peer, from, now, self.path(from));
        self.peers.insert(id, peer);
        self.peers.get(&id)
    }

    pub fn find(&self, id: Uuid) -> Option<&RoomPeer> {
        self.peers.get(&id)
    }

    /// Chegou um quadro de voz de alguém da sala. `false` se a pessoa não está na sala.
    pub fn record_voice(&mut self, id: Uuid, level: u8, now: i64) -> bool {
        let Some(mut peer) = self.peers.get(&id).cloned() else { return false };
        peer.record_voice(level, now);
        self.peers.insert(id, peer);
        true
    }

    pub fn remove(&mut self, id: Uuid) -> Option<RoomPeer> {
        self.peers.remove(&id)
    }

    /// Tira quem não deu sinal dentro do prazo e devolve quem saiu.
    pub fn expire(&mut self, now: i64) -> Vec<RoomPeer> {
        let gone: Vec<RoomPeer> = self.peers.values().filter(|p| now - p.last_seen > self.timeout_ms).cloned().collect();
        for peer in &gone {
            self.peers.remove(&peer.id);
        }
        gone
    }

    /// Quem está na sala, em ordem de nome (para a tela).
    pub fn snapshot(&self) -> Vec<RoomPeer> {
        let mut list: Vec<RoomPeer> = self.peers.values().cloned().collect();
        list.sort_by(|a, b| culture::compare_ignore_case(&a.presence.name, &b.presence.name));
        list
    }

    /// Quem está na sala, sem ordem: para enviar.
    pub fn all(&self) -> impl Iterator<Item = &RoomPeer> {
        self.peers.values()
    }
}

fn touch(peer: &mut RoomPeer, from: SocketAddr, now: i64, server: Option<SocketAddr>) {
    if Some(from) == server {
        peer.end_point = from;
        peer.end_point_seen = now;
        return;
    }
    if peer.direct.is_none_or(|(direct, seen)| direct == from || now - seen > END_POINT_STALE_MS || prefers(from.ip(), direct.ip())) {
        peer.direct = Some((from, now));
    }
    // Pelo servidor ScreenFlow primeiro: o caminho direto só vale quando ele para de responder.
    if server == Some(peer.end_point) && now - peer.end_point_seen <= END_POINT_STALE_MS {
        return;
    }
    if peer.end_point == from {
        peer.end_point_seen = now;
    } else if now - peer.end_point_seen > END_POINT_STALE_MS || prefers(from.ip(), peer.end_point.ip()) {
        peer.end_point = from;
        peer.end_point_seen = now;
    }
}

/// O caminho novo é do Tailscale e o atual é do Radmin VPN.
pub fn prefers(candidate: IpAddr, current: IpAddr) -> bool {
    classify(candidate) == NetworkKind::Tailscale && classify(current) == NetworkKind::Radmin
}

// ───────────────────────── Entrega do chat ─────────────────────────

pub const MAX_ATTEMPTS: u32 = 6;
pub const RETRY_INTERVAL_MS: i64 = 450;
const MAX_OUTBOX: usize = 200;

#[derive(Clone, Debug)]
struct Pending {
    author: Uuid,
    message_id: u64,
    packet: Vec<u8>,
    targets: DotnetDict<Uuid, ()>,
    attempts: u32,
    next_attempt: i64,
}

/// Entrega do chat: cada mensagem vai direto para cada PC da sala e é reenviada até ele confirmar (ou desistir depois de
/// algumas tentativas).
#[derive(Clone, Debug, Default)]
pub struct ChatOutbox {
    pending: Vec<Pending>,
}

impl ChatOutbox {
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Registra a mensagem já enviada uma vez para `targets`.
    pub fn add(&mut self, message: &RoomChatMessage, packet: Vec<u8>, targets: impl IntoIterator<Item = Uuid>, now: i64) {
        let mut set = DotnetDict::new();
        for target in targets {
            if !set.contains_key(&target) {
                set.insert(target, ());
            }
        }
        if set.is_empty() {
            return;
        }
        self.pending.push(Pending { author: message.author_id, message_id: message.message_id, packet, targets: set, attempts: 0, next_attempt: now + RETRY_INTERVAL_MS });
        if self.pending.len() > MAX_OUTBOX {
            self.pending.remove(0);
        }
    }

    pub fn acknowledge(&mut self, peer: Uuid, author: Uuid, message_id: u64) {
        for pending in self.pending.iter_mut().filter(|p| p.message_id == message_id && p.author == author) {
            pending.targets.remove(&peer);
        }
        self.pending.retain(|p| !p.targets.is_empty());
    }

    /// A mensagem foi cancelada ou excluída: para de reenviar. `true` se ainda estava esperando alguém.
    pub fn cancel(&mut self, author: Uuid, message_id: u64) -> bool {
        let before = self.pending.len();
        self.pending.retain(|p| !(p.author == author && p.message_id == message_id));
        self.pending.len() < before
    }

    /// A mensagem ainda está sendo entregue (alguém não confirmou).
    pub fn is_pending(&self, author: Uuid, message_id: u64) -> bool {
        self.pending.iter().any(|p| p.author == author && p.message_id == message_id)
    }

    /// Quem saiu da sala não vai confirmar: para de tentar.
    pub fn forget(&mut self, peer: Uuid) {
        for pending in &mut self.pending {
            pending.targets.remove(&peer);
        }
        self.pending.retain(|p| !p.targets.is_empty());
    }

    /// Reenvios que vencem agora. Mensagens sem resposta depois de [`MAX_ATTEMPTS`] tentativas são largadas.
    pub fn due(&mut self, now: i64) -> Vec<(Uuid, Vec<u8>)> {
        let mut sends = Vec::new();
        for pending in &mut self.pending {
            if now < pending.next_attempt {
                continue;
            }
            pending.attempts += 1;
            pending.next_attempt = now + RETRY_INTERVAL_MS;
            if pending.attempts >= MAX_ATTEMPTS {
                pending.targets = DotnetDict::new();
                continue;
            }
            for (peer, _) in pending.targets.iter() {
                sends.push((*peer, pending.packet.clone()));
            }
        }
        self.pending.retain(|p| !p.targets.is_empty());
        sends
    }
}

// ───────────────────────── Ids vistos e limite ─────────────────────────

/// Lembra os últimos N ids vistos (descarta repetidos sem crescer para sempre).
#[derive(Clone, Debug)]
pub struct RecentIds<T> {
    capacity: usize,
    set: HashSet<T>,
    order: VecDeque<T>,
}

impl<T: Eq + Hash + Clone> RecentIds<T> {
    pub fn new(capacity: usize) -> Self {
        Self { capacity, set: HashSet::new(), order: VecDeque::new() }
    }

    /// `true` se o id é novo.
    pub fn add(&mut self, id: T) -> bool {
        if !self.set.insert(id.clone()) {
            return false;
        }
        self.order.push_back(id);
        while self.order.len() > self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.set.remove(&old);
            }
        }
        true
    }

    pub fn contains(&self, id: &T) -> bool {
        self.set.contains(id)
    }
}

impl<T: Eq + Hash + Clone> Default for RecentIds<T> {
    fn default() -> Self {
        Self::new(1024)
    }
}

const MAX_BUCKETS: usize = 256;

/// Limite de mensagens por PC (balde de fichas): uma rajada curta passa, uma enxurrada não.
#[derive(Clone, Debug)]
pub struct RateLimiter<K> {
    burst: i32,
    per_second: f64,
    buckets: DotnetDict<K, (f64, i64)>,
}

impl<K: Eq + Hash + Clone> RateLimiter<K> {
    pub fn new(burst: i32, per_second: f64) -> Self {
        Self { burst, per_second, buckets: DotnetDict::new() }
    }

    pub fn try_take(&mut self, key: K, now: i64) -> bool {
        let burst = self.burst as f64;
        let (tokens, at) = self.buckets.get(&key).copied().unwrap_or((burst, now));
        let tokens = burst.min(tokens + (now - at) as f64 / 1000.0 * self.per_second);
        if tokens < 1.0 {
            self.buckets.insert(key, (tokens, now));
            return false;
        }
        self.buckets.insert(key, (tokens - 1.0, now));
        if self.buckets.len() > MAX_BUCKETS {
            // O primeiro dos mais antigos, como o `MinBy` do C#.
            let oldest = self.buckets.iter().min_by_key(|(_, (_, at))| *at).map(|(k, _)| k.clone());
            if let Some(oldest) = oldest {
                self.buckets.remove(&oldest);
            }
        }
        true
    }
}

// ───────────────────────── Histórico da sessão ─────────────────────────

pub const HISTORY_CAPACITY: usize = 600;
/// Quantas mensagens excluídas o histórico lembra (para elas não voltarem quando alguém repassa o histórico).
pub const DELETED_MEMORY: usize = 2048;

/// Histórico do chat desta sessão (todos os canais), em ordem de horário, sem repetidas. Guarda as últimas 600.
#[derive(Clone, Debug, Default)]
pub struct ChatHistory {
    messages: Vec<RoomChatMessage>,
    ids: HashSet<(Uuid, u64)>,
    deleted: HashSet<(Uuid, u64)>,
    deleted_order: VecDeque<(Uuid, u64)>,
}

impl ChatHistory {
    pub fn len(&self) -> usize {
        self.messages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// Adiciona em ordem de horário. A posição, ou `None` se a mensagem já estava lá (ou foi excluída).
    pub fn add(&mut self, message: RoomChatMessage) -> Option<usize> {
        let key = (message.author_id, message.message_id);
        if self.deleted.contains(&key) || !self.ids.insert(key) {
            return None;
        }
        let mut index = self.messages.len();
        while index > 0 && self.messages[index - 1].time_ms > message.time_ms {
            index -= 1;
        }
        self.messages.insert(index, message);
        if self.messages.len() > HISTORY_CAPACITY {
            let oldest = self.messages.remove(0);
            self.ids.remove(&(oldest.author_id, oldest.message_id));
            index = index.saturating_sub(1);
        }
        Some(index)
    }

    pub fn contains(&self, author: Uuid, id: u64) -> bool {
        self.ids.contains(&(author, id))
    }

    /// (2.1.2) Troca o texto. Devolve a mensagem nova, ou nada se não está aqui ou não mudou.
    pub fn edit(&mut self, author: Uuid, id: u64, text: &str) -> Option<RoomChatMessage> {
        let message = self.messages.iter_mut().find(|m| m.author_id == author && m.message_id == id)?;
        if message.text == text {
            return None;
        }
        message.text = text.to_string();
        message.edited = true;
        Some(message.clone())
    }

    /// Tira a mensagem do histórico e lembra que ela foi excluída (se ainda não chegou, não entra quando chegar).
    pub fn remove(&mut self, author: Uuid, id: u64) -> Option<RoomChatMessage> {
        let key = (author, id);
        if self.deleted.insert(key) {
            self.deleted_order.push_back(key);
            while self.deleted_order.len() > DELETED_MEMORY {
                if let Some(old) = self.deleted_order.pop_front() {
                    self.deleted.remove(&old);
                }
            }
        }
        let index = self.messages.iter().position(|m| m.author_id == author && m.message_id == id)?;
        self.ids.remove(&key);
        Some(self.messages.remove(index))
    }

    pub fn is_deleted(&self, author: Uuid, id: u64) -> bool {
        self.deleted.contains(&(author, id))
    }

    pub fn recent(&self, count: usize) -> &[RoomChatMessage] {
        &self.messages[self.messages.len().saturating_sub(count)..]
    }

    pub fn all(&self) -> &[RoomChatMessage] {
        &self.messages
    }
}

#[cfg(test)]
mod relay_address_tests {
    use super::*;
    use crate::packet::PresenceFlags;

    #[test]
    fn what_comes_from_the_configured_server_is_never_a_direct_path() {
        let server: SocketAddr = "127.0.0.1:47810".parse().unwrap();
        let id = Uuid::new_v4();
        let mut table = RoomPeerTable::default();
        // O pacote repassado chega antes de o caminho pelo servidor ser anunciado.
        table.set_known_server(Some(server));
        table.update(id, RoomPresence::new("Bia", "2.0.0", PresenceFlags::default()), server, 0);
        table.touch(id, server, 1);
        assert_eq!(table.find(id).unwrap().direct_end_point(), None);
    }
}
