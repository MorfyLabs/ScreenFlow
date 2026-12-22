//! (1.5.0) Uma sala como servidor de uma rede do Radmin (porta de `NetworkRoom.Space.cs` e `NetworkRoom.Governance.cs`
//! da 1.8.5): tudo lacrado com a chave do servidor (quem não tem a chave não vê nem ouve nada, mesmo na mesma rede), os
//! canais guardados em todos os PCs (`SpaceChannelTable`), cada um conta para os outros quem mais está no servidor (para
//! que todos se achem mesmo quando o broadcast não chega) e (1.6.0) os cargos e o dono: cada PC manda a certidão do
//! dono e os registros assinados para quem chega e de minuto em minuto, junta o que recebe (`SpaceGovernance` confere
//! tudo) e deixa de ouvir quem está expulso ou banido. (1.8.3) Os castigos por enquete valem aqui: microfone
//! silenciado, fora da chamada, ensurdecida, proibida de escrever, modo lento, canal travado e canal limpo.

use super::*;
use screenflow_room::admin::AdminAction;
use screenflow_room::governance::{self as gov_packet, GovernanceEntry, GovernancePacket, permission};
use screenflow_room::rules::{CharterMerge, SpaceGovernance, SpaceGovernanceState};
use screenflow_room::server::{self as server_packet, RoomPeerHint};
use screenflow_room::spaces::{SpaceChannel, SpaceChannelTable};

const GOSSIP_INTERVAL_MS: i64 = 20_000;
const TABLE_INTERVAL_MS: i64 = 60_000;
const CANDIDATE_LIFE_MS: i64 = 120_000;
const MAX_CANDIDATES: usize = 64;

/// O que faz da sala um servidor por rede: os canais dele, a etiqueta e (1.6.0) os cargos. Os mesmos objetos que a
/// tela usa (a sala junta o que chega neles).
#[derive(Clone)]
pub struct SpaceOptions {
    pub channels: Arc<Mutex<SpaceChannelTable>>,
    /// A etiqueta do servidor em hexa (a mesma do `RoomSpace::tag`).
    pub tag: String,
    pub governance: Option<Arc<Mutex<SpaceGovernance>>>,
    /// A chave fixada no cadastro do servidor para o membro (nada: não é membro; vale a que ele anuncia). É chamada com
    /// a trava da sala presa: não pode chamar a sala. Num servidor com cargos, sem ela a sala não aceita reação, exclusão
    /// nem aviso do Palco de ninguém (como a 1.8.5 sem `KnownMemberKey`): o app precisa ligar.
    pub pinned_member_key: Option<PinnedMemberKey>,
}

/// A chave pública fixada de um membro do servidor (o `PinnedSigningKeyOf` da 1.8.5).
pub type PinnedMemberKey = Arc<dyn Fn(Uuid) -> Option<Vec<u8>> + Send + Sync>;

pub(super) struct SpaceState {
    pub(super) candidates: HashMap<SocketAddr, i64>,
    table_limit: RateLimiter<Uuid>,
    gossip_limit: RateLimiter<Uuid>,
    governance_limit: RateLimiter<Uuid>,
    last_gossip: i64,
    last_table: i64,
    slow_last: HashMap<Uuid, i64>,
    next_restriction_check: i64,
}

impl SpaceState {
    pub(super) fn new(now: i64) -> Self {
        Self {
            candidates: HashMap::new(),
            table_limit: RateLimiter::new(8, 2.0),
            gossip_limit: RateLimiter::new(2, 0.2),
            governance_limit: RateLimiter::new(24, 4.0),
            last_gossip: now,
            last_table: now,
            slow_last: HashMap::new(),
            next_restriction_check: i64::MIN,
        }
    }
}

/// O endereço é de uma das redes ligadas deste PC (Radmin, rede local, Tailscale): o padrão de `RoomOptions::is_local_network`.
pub fn is_local_network(address: IpAddr) -> bool {
    let IpAddr::V4(address) = address else { return false };
    if address.is_loopback() {
        return false;
    }
    let value = u32::from(address);
    // Vazio, broadcast ou multicast.
    if value == 0 || value == u32::MAX || (value >> 28) == 0xE {
        return false;
    }
    screenflow_net::local_networks::ipv4_networks().into_iter().any(|(ip, mask)| {
        let mask = u32::from(mask);
        mask != 0 && (value & mask) == (u32::from(ip) & mask)
    })
}

impl NetworkRoom {
    /// É um servidor por rede do Radmin (1.5.0).
    pub fn is_space(&self) -> bool {
        self.inner.is_space()
    }

    /// (1.6.0) A etiqueta do servidor em hexa; nada fora dos servidores.
    pub fn space_tag(&self) -> Option<String> {
        self.inner.options.space.as_ref().map(|s| s.tag.clone())
    }

    /// Passa a usar a chave do servidor: a partir daqui tudo vai e vem lacrado com ela.
    pub fn use_space_key(&self, secret: &[u8]) {
        self.inner.keys.use_secret(Some(secret), 0, Instant::now(), false);
        self.inner.announce_soon.store(true, Ordering::SeqCst);
    }

    /// Manda os canais que mudaram aqui para todo mundo do servidor, na hora.
    pub fn publish_channels(&self, changed: &[SpaceChannel]) {
        if changed.is_empty() {
            return;
        }
        let peers = self.inner.all_peers();
        for data in server_packet::channel_table(self.self_id(), changed) {
            self.inner.send_to_many(&data, &peers);
        }
    }

    /// A rede voltou (ou o servidor acabou de conectar): chama todo mundo de novo pedindo resposta, lê os adaptadores
    /// outra vez e pede as mensagens recentes para os primeiros que responderem.
    pub fn reconnect(&self) {
        let mut state = lock(&self.inner.state);
        state.wants_reply_ticks = 3;
        state.broadcasts_at = i64::MIN;
        state.started = now_ms();
        state.history_requests = 0;
        self.inner.announce_soon.store(true, Ordering::SeqCst);
    }

    /// Põe mensagens guardadas neste PC no histórico da sala (quem chegar e pedir recebe também), sem avisar.
    pub fn preload(&self, messages: impl IntoIterator<Item = RoomChatMessage>) {
        let mut state = lock(&self.inner.state);
        for mut message in messages {
            message.history = false;
            state.history.add(message);
        }
    }

    /// A chave de assinatura que a pessoa anuncia nesta sala (nada: não está aqui ou está numa versão antiga).
    pub fn signing_key_of(&self, peer: Uuid) -> Option<String> {
        lock(&self.inner.state).peers.find(peer).and_then(|p| p.presence.signing_key.clone())
    }

    /// Manda a certidão do dono para todo mundo do servidor, na hora (ao criar, reivindicar ou transferir).
    pub fn publish_charters(&self) {
        let Some(governance) = self.inner.governance() else { return };
        let packets = {
            let governance = lock(governance);
            let chain = governance.charters();
            if chain.is_empty() {
                return;
            }
            let mut packets = vec![gov_packet::charter_chain(self.self_id(), chain)];
            packets.extend(gov_packet::charter_steps(self.self_id(), chain));
            packets
        };
        let peers = self.inner.all_peers();
        for data in packets {
            self.inner.send_to_many(&data, &peers);
        }
    }

    /// Manda registros novos (feitos aqui) para todo mundo do servidor, na hora.
    pub fn publish_governance(&self, entries: &[GovernanceEntry]) {
        if self.inner.governance().is_none() || entries.is_empty() {
            return;
        }
        let peers = self.inner.all_peers();
        for data in gov_packet::entry_batch(self.self_id(), entries) {
            self.inner.send_to_many(&data, &peers);
        }
    }

    /// (1.8.3) Castigos por tempo decididos em enquete, vistos agora (só nos servidores; o dono nunca).
    pub fn is_voice_muted(&self, peer: Uuid) -> bool {
        self.inner.is_voice_muted(peer)
    }

    pub fn is_voice_banned(&self, peer: Uuid) -> bool {
        self.inner.is_voice_banned(peer)
    }

    pub fn is_chat_muted(&self, peer: Uuid) -> bool {
        self.inner.is_chat_muted(peer)
    }

    pub fn is_deafened_by_poll(&self, peer: Uuid) -> bool {
        self.inner.is_deafened_by_poll(peer)
    }

    pub fn is_chat_slowed(&self, peer: Uuid) -> bool {
        self.inner.rules(|s, now| s.is_chat_slowed(peer, now))
    }

    pub fn is_chat_banned(&self, peer: Uuid) -> bool {
        self.inner.rules(|s, now| s.is_chat_banned(peer, now))
    }

    /// (1.8.3) O canal está travado por enquete agora.
    pub fn is_channel_locked(&self, channel: Option<&str>) -> bool {
        self.inner.rules(|s, now| s.is_channel_locked(channel, now))
    }

    /// A pessoa está expulsa ou banida deste servidor agora (o que ela manda é ignorado).
    pub fn is_excluded(&self, peer: Uuid) -> bool {
        self.inner.is_excluded(peer, now_ms())
    }

    /// (1.8.3) Uma enquete limpou um canal: tira do histórico o que veio antes (e avisa, para sair da tela). Chamar
    /// depois de os cargos mudarem (`RoomEvent::GovernanceChanged`), junto com `apply_exclusions`.
    pub fn apply_clears(&self) {
        let Some(governance) = self.inner.governance().filter(|_| self.inner.is_space()) else { return };
        if !lock(governance).state().decrees.keys().any(|(_, action)| *action == AdminAction::ClearChat) {
            return;
        }
        let mut events = Events::default();
        {
            let mut state = lock(&self.inner.state);
            let cleared: Vec<(Uuid, u64)> = state.history.all().iter().filter(|m| self.inner.was_cleared(m)).map(|m| (m.author_id, m.message_id)).collect();
            for (author, id) in cleared {
                if state.history.remove(author, id).is_none() {
                    continue;
                }
                state.control.reactions.forget(author, id);
                events.push(RoomEvent::MessageDeleted(author, id));
            }
        }
        self.inner.finish(events);
    }

    /// Os cargos mudaram: quem acabou de ser expulso sai da lista na hora (sem esperar a presença dele parar de chegar).
    pub fn apply_exclusions(&self) {
        if self.inner.governance().is_none() {
            return;
        }
        let now = now_ms();
        let mut events = Events::default();
        {
            let mut state = lock(&self.inner.state);
            let excluded: Vec<Uuid> = state.peers.all().map(|p| p.id).filter(|id| self.inner.is_excluded(*id, now)).collect();
            for id in excluded {
                if let Some(gone) = state.peers.remove(id) {
                    self.inner.on_peer_gone(&mut state, gone, "foi tirado do servidor", &mut events);
                }
            }
        }
        self.inner.finish(events);
    }
}

impl Inner {
    pub(super) fn is_space(&self) -> bool {
        self.options.space.is_some()
    }

    pub(super) fn governance(&self) -> Option<&Arc<Mutex<SpaceGovernance>>> {
        self.options.space.as_ref().and_then(|s| s.governance.as_ref())
    }

    /// Uma regra dos cargos vista agora (falso fora dos servidores).
    pub(super) fn rules(&self, check: impl FnOnce(&SpaceGovernanceState, i64) -> bool) -> bool {
        match self.governance() {
            Some(governance) if self.is_space() => check(lock(governance).state(), now_ms()),
            _ => false,
        }
    }

    pub(super) fn is_voice_muted(&self, peer: Uuid) -> bool {
        self.rules(|s, now| s.is_voice_muted(peer, now))
    }

    pub(super) fn is_voice_banned(&self, peer: Uuid) -> bool {
        self.rules(|s, now| s.is_voice_banned(peer, now))
    }

    pub(super) fn is_chat_muted(&self, peer: Uuid) -> bool {
        self.rules(|s, now| s.is_chat_muted(peer, now))
    }

    pub(super) fn is_deafened_by_poll(&self, peer: Uuid) -> bool {
        self.rules(|s, now| s.is_deafened(peer, now))
    }

    pub(super) fn is_excluded(&self, peer: Uuid, now: i64) -> bool {
        self.governance().is_some_and(|g| lock(g).state().is_excluded(peer, now))
    }

    /// (1.8.3) O canal está travado e a pessoa não é o dono nem gerencia o servidor: o que ela escreve nele não vale.
    pub(super) fn lock_blocks(&self, peer: Uuid, channel: Option<&str>) -> bool {
        self.rules(|s, now| s.is_channel_locked(channel, now) && !s.is_owner(peer) && !s.can(peer, permission::MANAGE_SERVER))
    }

    /// (1.8.3) A mensagem é de antes de uma enquete limpar o canal dela (não vale mais, nem no histórico que alguém repassa).
    pub(super) fn was_cleared(&self, message: &RoomChatMessage) -> bool {
        self.rules(|s, _| s.channel_cleared_at(message.channel.as_deref()).is_some_and(|cleared| message.time_ms <= cleared))
    }

    /// A pessoa em modo lento pode mandar agora? Conta a mensagem se pode. Quem não está em modo lento sempre pode.
    pub(super) fn slow_chat_allows(&self, state: &mut State, peer: Uuid, now: i64) -> bool {
        if !self.rules(|s, at| s.is_chat_slowed(peer, at)) {
            state.space.slow_last.remove(&peer);
            return true;
        }
        let gap = (screenflow_room::polls::SLOW_CHAT_SECONDS as i64 - 1) * 1000;
        if state.space.slow_last.get(&peer).is_some_and(|last| now - last < gap) {
            return false;
        }
        state.space.slow_last.insert(peer, now);
        true
    }

    /// Quem está ao vivo neste servidor pode transmitir nele (o "Transmitir" dos cargos).
    pub(super) fn may_stream(&self, peer: Uuid) -> bool {
        self.governance().is_none_or(|g| lock(g).state().can(peer, permission::STREAM))
    }

    pub(super) fn all_peers(&self) -> Vec<Dest> {
        lock(&self.state).peers.all().map(|p| (p.id, p.end_point)).collect()
    }

    /// Quem os outros do servidor disseram que também está nele (e ainda não respondeu).
    pub(super) fn candidates(&self, state: &State, now: i64) -> Vec<SocketAddr> {
        state.space.candidates.iter().filter(|(_, until)| now <= **until).map(|(end_point, _)| *end_point).collect()
    }

    /// Tudo dos cargos, para mandar a alguém (sem dono não há o que mandar: registros sem certidão não valem).
    fn governance_packets(&self) -> Vec<Vec<u8>> {
        let Some(governance) = self.governance() else { return Vec::new() };
        let governance = lock(governance);
        let chain = governance.charters();
        if chain.is_empty() {
            return Vec::new();
        }
        let mut packets = vec![gov_packet::charter_chain(self.self_id(), chain)];
        packets.extend(gov_packet::charter_steps(self.self_id(), chain));
        packets.extend(gov_packet::entry_batch(self.self_id(), &governance.entries()));
        packets
    }

    /// A cada 100 ms: conta quem está no servidor a cada 20 s e manda os canais e os cargos a cada minuto.
    pub(super) fn space_tick(&self, state: &mut State, now: i64, sends: &mut Sends) {
        let Some(space) = &self.options.space else { return };
        let peers: Vec<Dest> = state.peers.all().map(|p| (p.id, p.end_point)).collect();
        if now - state.space.last_gossip >= GOSSIP_INTERVAL_MS {
            state.space.last_gossip = now;
            if peers.len() > 1 {
                let hints: Vec<RoomPeerHint> = state.peers.all().filter_map(|p| p.direct_end_point().map(|end_point| RoomPeerHint { id: p.id, end_point })).collect();
                let data = server_packet::peer_list(self.self_id(), &hints);
                sends.extend(peers.iter().map(|(id, end_point)| (data.clone(), *id, *end_point)));
            }
        }
        if now - state.space.last_table >= TABLE_INTERVAL_MS {
            state.space.last_table = now;
            let snapshot = {
                let mut table = lock(&space.channels);
                table.expire(now);
                table.snapshot()
            };
            let mut packets = server_packet::channel_table(self.self_id(), &snapshot);
            packets.extend(self.governance_packets());
            for data in packets {
                sends.extend(peers.iter().map(|(id, end_point)| (data.clone(), *id, *end_point)));
            }
        }
        state.space.candidates.retain(|_, until| now <= *until);
    }

    /// Quem acabou de aparecer recebe os canais, os cargos e a lista de quem mais está no servidor.
    pub(super) fn on_space_peer_joined(&self, state: &State, peer: &RoomPeer, sends: &mut Sends) {
        let Some(space) = &self.options.space else { return };
        let snapshot = lock(&space.channels).snapshot();
        let mut packets = server_packet::channel_table(self.self_id(), &snapshot);
        packets.extend(self.governance_packets());
        let others: Vec<RoomPeerHint> =
            state.peers.all().filter(|p| p.id != peer.id).filter_map(|p| p.direct_end_point().map(|end_point| RoomPeerHint { id: p.id, end_point })).collect();
        if !others.is_empty() {
            packets.push(server_packet::peer_list(self.self_id(), &others));
        }
        sends.extend(packets.into_iter().map(|data| (data, peer.id, peer.end_point)));
    }

    pub(super) fn on_channel_table(&self, state: &mut State, sender: Uuid, body: &[u8], now: i64, events: &mut Events) {
        let Some(space) = &self.options.space else { return };
        if state.peers.find(sender).is_none() || !state.space.table_limit.try_take(sender, now) {
            return;
        }
        let Some(entries) = server_packet::read_channel_table(body) else { return };
        let mut table = lock(&space.channels);
        let mut changed = false;
        for entry in &entries {
            changed |= table.merge(entry, now);
        }
        if changed {
            events.push(RoomEvent::SpaceChannelsChanged);
        }
    }

    /// Alguém do servidor contou quem mais está nele: quem este PC ainda não conhece passa a receber a presença direto
    /// por uns minutos (só endereços das redes deste PC, para ninguém usar isso para mandar pacotes para fora).
    pub(super) fn on_peer_list(&self, state: &mut State, sender: Uuid, body: &[u8], now: i64) {
        if state.peers.find(sender).is_none() || !state.space.gossip_limit.try_take(sender, now) {
            return;
        }
        let Some(hints) = server_packet::read_peer_list(body) else { return };
        let mut added = 0;
        for hint in hints {
            if hint.id == self.self_id() || state.blocked.contains(&hint.id) || state.peers.find(hint.id).is_some() {
                continue;
            }
            if state.space.candidates.len() >= MAX_CANDIDATES || !(self.options.is_local_network)(hint.end_point.ip()) {
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(slot) = state.space.candidates.entry(hint.end_point) {
                slot.insert(now + CANDIDATE_LIFE_MS);
                added += 1;
            }
        }
        if added > 0 {
            log::debug(&format!("Servidor por rede: {added} PC(s) a chamar direto, contados por outra pessoa."));
            state.wants_reply_ticks = state.wants_reply_ticks.max(2);
            self.announce_soon.store(true, Ordering::SeqCst);
        }
    }

    pub(super) fn on_governance(&self, state: &mut State, sender: Uuid, body: &[u8], now: i64, events: &mut Events) {
        let Some(governance) = self.governance() else { return };
        if state.peers.find(sender).is_none() || !state.space.governance_limit.try_take(sender, now) {
            return;
        }
        let Some(packet) = gov_packet::read_governance(body) else { return };
        let mut governance = lock(governance);
        let mut changed = false;
        match packet {
            GovernancePacket::Charters(charters) if charters.len() == 1 && charters[0].epoch > 0 => {
                if governance.merge_charter_step(charters[0].clone(), now) {
                    log::info("Servidor por rede: troca de dono recebida.");
                    changed = true;
                }
            }
            GovernancePacket::Charters(charters) => match governance.merge_charters(&charters, now) {
                CharterMerge::Changed => {
                    log::info("Servidor por rede: certidão do dono recebida.");
                    changed = true;
                }
                CharterMerge::Conflict(_) => changed = true,
                CharterMerge::Unchanged => {}
            },
            GovernancePacket::Entries(entries) => {
                let accepted = governance.merge(entries, now);
                if accepted > 0 {
                    log::debug(&format!("Servidor por rede: {accepted} registro(s) de cargos recebidos."));
                    changed = true;
                }
            }
        }
        if changed {
            events.push(RoomEvent::GovernanceChanged);
        }
    }

    /// A cada segundo: quem foi tirado da chamada por enquete sai dela, e quem foi silenciado fica com o microfone mudo
    /// (o app de cada pessoa cumpre o castigo dela; os outros PCs também deixam de tocar a voz).
    pub(super) fn restriction_tick(&self, now: i64) {
        let (in_voice, muted, deafened) = {
            let mut state = lock(&self.state);
            if now < state.space.next_restriction_check || self.governance().is_none() || !self.is_space() {
                return;
            }
            state.space.next_restriction_check = now + 1000;
            (state.in_voice, state.muted, state.deafened)
        };
        let me = self.self_id();
        if self.is_voice_banned(me) {
            if in_voice {
                self.leave_voice();
            }
        } else if self.is_voice_muted(me) && !muted {
            self.set_voice_state(true, deafened);
        }
        if self.is_deafened_by_poll(me) && !deafened {
            let muted = lock(&self.state).muted;
            self.set_voice_state(muted, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_of_this_pc_networks_count() {
        for outside in ["127.0.0.1", "0.0.0.0", "255.255.255.255", "224.0.0.1", "239.1.2.3", "::1"] {
            assert!(!is_local_network(outside.parse().unwrap()), "{outside}");
        }
        // Um endereço da própria placa deste PC está numa rede dele.
        if let Some((ip, _)) = screenflow_net::local_networks::ipv4_networks().into_iter().find(|(ip, _)| !ip.is_unspecified()) {
            assert!(is_local_network(IpAddr::V4(ip)));
        }
    }
}
