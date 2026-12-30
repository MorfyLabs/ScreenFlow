//! A sala pelo servidor ScreenFlow (1.4.1; porta de `NetworkRoom.Server.cs` da 1.8.5). Em vez de cada PC falar com cada
//! outro, tudo vai para o servidor num envelope com a lista de quem recebe (vazia: todo mundo) e o servidor repassa. O
//! pacote de dentro é o mesmo da sala direta (na sala privada, lacrado: o servidor repassa sem conseguir ler). O
//! servidor guarda o chat aberto e manda o histórico para quem entra, e os canais são do servidor (qualquer um cria,
//! renomeia e apaga).

use super::*;
use screenflow_room::server::{self as server_packet, RoomChannelOperation, RoomServerInfo};

const PROBE_INTERVAL_MS: i64 = 2000;
const KEEP_ALIVE_PROBE_MS: i64 = 10_000;
/// (2.2.3) Eram 8 s: uma falha curta de internet tirava todo mundo da lista.
const SERVER_SILENCE_MS: i64 = 20_000;
/// Calado por este tempo, o servidor passa a ser chamado a cada 2 s até responder.
const SERVER_QUIET_MS: i64 = 4000;
/// Sem entrar no servidor por este tempo, a sala vai direto de um PC para o outro até ele responder.
const DIRECT_AFTER_MS: i64 = 6000;
/// A primeira versão em que os servidores criados também falam pelo servidor ScreenFlow.
const RELAYED_SPACES_VERSION: u32 = 2;
/// Quantas vezes a prova da senha vai para o mesmo desafio (o UDP pode perder uma; senha errada para aqui).
const MAX_PROOFS_PER_CHALLENGE: u32 = 3;

/// Como está a sala pelo servidor ScreenFlow (1.4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomServerState {
    Connecting,
    Connected,
    NeedsPassword,
    WrongPassword,
    NoAnswer,
}

/// O servidor da sala visto daqui: nome, estado, quantas pessoas e os canais dele.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomServerStatus {
    pub address: String,
    pub state: RoomServerState,
    pub text: String,
    pub name: Option<String>,
    pub members: i32,
    pub streams: i32,
    pub channels: Vec<RoomChannel>,
}

pub(super) struct ServerLink {
    end_point: SocketAddr,
    password: Option<String>,
    id: Uuid,
    info: Option<RoomServerInfo>,
    authorized: bool,
    state: RoomServerState,
    name: Option<String>,
    proved_nonce: Option<String>,
    proofs_sent: u32,
    channels: Vec<RoomChannel>,
    last_heard: i64,
    last_probe: i64,
    /// Desde quando está fora do servidor.
    out_since: i64,
    /// O servidor não deixou entrar ou não responde: por enquanto a sala vai direto.
    direct: bool,
}

impl ServerLink {
    fn new(end_point: SocketAddr, password: Option<String>) -> Self {
        Self {
            end_point,
            password,
            id: Uuid::nil(),
            info: None,
            authorized: false,
            state: RoomServerState::Connecting,
            name: None,
            proved_nonce: None,
            proofs_sent: 0,
            channels: Vec::new(),
            last_heard: now_ms(),
            last_probe: i64::MIN,
            out_since: now_ms(),
            direct: false,
        }
    }

    fn status(&self) -> RoomServerStatus {
        let name = self.name.clone().or_else(|| self.info.as_ref().map(|i| i.name.clone()));
        let address = self.end_point.ip().to_string();
        let label = name.clone().unwrap_or_else(|| address.clone());
        let mut text = match self.state {
            RoomServerState::Connected => match &self.info {
                None => format!("No servidor {label}."),
                Some(info) if info.members <= 1 => format!("No servidor {label} (só você por enquanto)."),
                Some(info) => format!("No servidor {label} ({} pessoas).", info.members),
            },
            RoomServerState::NeedsPassword => format!("O servidor {label} pede senha. Coloque a senha em Configurações › Servidor."),
            RoomServerState::WrongPassword => format!("Senha do servidor {label} incorreta. Confira em Configurações › Servidor."),
            RoomServerState::NoAnswer => format!("O servidor {label} parou de responder. Tentando de novo…"),
            RoomServerState::Connecting => format!("Conectando ao servidor {label}…"),
        };
        if self.direct {
            text.push_str(" Enquanto isso, a sala vai direto de um PC para o outro.");
        }
        RoomServerStatus {
            address,
            state: self.state,
            text,
            name,
            members: self.info.as_ref().map_or(0, |i| i.members),
            streams: self.info.as_ref().map_or(0, |i| i.streams),
            channels: self.channels.clone(),
        }
    }
}

impl NetworkRoom {
    /// A sala está indo pelo servidor (ou ainda entrando nele; se ele não responde, ela vai direto até ele voltar).
    pub fn via_server(&self) -> bool {
        self.inner.server_end_point().is_some()
    }

    /// O estado da sala pelo servidor (nada: sala direta da rede).
    pub fn server_status(&self) -> Option<RoomServerStatus> {
        lock(&self.inner.server).as_ref().map(ServerLink::status)
    }

    /// Os canais do servidor (vazio fora do servidor ou antes de entrar).
    pub fn server_channels(&self) -> Vec<RoomChannel> {
        lock(&self.inner.server).as_ref().filter(|s| !s.direct).map(|s| s.channels.clone()).unwrap_or_default()
    }

    /// Passa a sala para o servidor em `server` (nada volta para a sala direta da rede). Quem estava na sala de antes
    /// some da lista; quem está no servidor aparece em instantes.
    pub fn use_server(&self, server: Option<SocketAddr>, password: Option<&str>) {
        let password = password.filter(|p| !p.is_empty()).map(str::to_string);
        let previous = {
            let mut link = lock(&self.inner.server);
            match (&*link, server) {
                (None, None) => return,
                (Some(old), Some(new)) if old.end_point == new && old.password == password => return,
                _ => {}
            }
            let previous = link.take().filter(|old| old.authorized).map(|old| old.end_point);
            *link = server.map(|end_point| ServerLink::new(end_point, password));
            previous
        };
        // Os servidores criados precisam saber o endereço já: um pacote repassado pode chegar antes de o caminho ser anunciado.
        if let Some(hub) = self.inner.options.hub.as_ref().filter(|_| !self.inner.is_space()) {
            hub.set_server_address(server);
        }
        if let Some(previous) = previous {
            self.inner.send_relay(&packet::leave(self.self_id()), None, previous);
        }
        let mut events = Events::default();
        {
            let mut state = lock(&self.inner.state);
            self.inner.change_route(&mut state, server.is_some(), &mut events);
        }
        match server {
            None => log::info("Sala da rede: de volta à sala direta da rede."),
            Some(server) => log::info(&format!("Sala da rede: pelo servidor {server}.")),
        }
        self.inner.probe_now(now_ms());
        self.inner.finish(events);
    }

    /// Este servidor criado também está indo pelo servidor ScreenFlow agora.
    pub fn relayed(&self) -> bool {
        self.inner.space_relay().is_some()
    }

    /// Quantas pessoas deste servidor criado falam com este PC pelo servidor ScreenFlow agora.
    pub fn relayed_peers(&self) -> usize {
        let Some(relay) = self.inner.space_relay() else { return 0 };
        lock(&self.inner.state).peers.all().filter(|p| p.end_point == relay.server).count()
    }

    /// Cria, renomeia ou apaga um canal do servidor (qualquer pessoa no servidor pode). `false` fora do servidor.
    pub fn change_server_channel(&self, operation: RoomChannelOperation, kind: RoomChannelKind, name: &str, new_name: Option<&str>) -> bool {
        let Some((server, true)) = self.inner.server_link() else { return false };
        self.inner.transmit(&server_packet::channel_op(self.self_id(), operation, kind, name, new_name), server);
        true
    }
}

impl Inner {
    /// A sala trocou de caminho (servidor ou direta): quem estava no de antes some, quem está no novo aparece em instantes.
    fn change_route(&self, state: &mut State, to_server: bool, events: &mut Events) {
        let ids: Vec<Uuid> = state.peers.all().map(|p| p.id).collect();
        let reason = if to_server { "ficou na sala direta" } else { "ficou no servidor" };
        for id in ids {
            if let Some(gone) = state.peers.remove(id) {
                self.on_peer_gone(state, gone, reason, events);
            }
        }
        state.hosts.clear();
        state.history_asked.clear();
        state.wants_reply_ticks = 2;
        self.announce_soon.store(true, Ordering::SeqCst);
        events.push(RoomEvent::HostsChanged);
        events.push(RoomEvent::ServerChanged);
    }

    /// O endereço do servidor em uso (nada: sala direta).
    pub(super) fn server_end_point(&self) -> Option<SocketAddr> {
        self.server_link().map(|(end_point, _)| end_point)
    }

    /// O endereço do servidor configurado, mesmo que agora a sala esteja indo direto.
    pub(super) fn configured_server(&self) -> Option<SocketAddr> {
        lock(&self.server).as_ref().map(|s| s.end_point)
    }

    /// Num servidor criado: o servidor ScreenFlow por onde ele também pode ir (nada: só direto).
    pub(super) fn space_relay(&self) -> Option<Arc<crate::hub::HubRelay>> {
        if !self.is_space() {
            return None;
        }
        self.options.hub.as_ref()?.relay()
    }

    /// Por onde vai o que é para quem está em `end_point`: o servidor desta sala ou, num servidor criado, o ScreenFlow.
    fn relay_to(&self, end_point: SocketAddr) -> Option<SocketAddr> {
        self.server_end_point().or_else(|| self.space_relay().map(|relay| relay.server).filter(|server| *server == end_point))
    }

    /// A sala da rede conta aos servidores criados se está num servidor ScreenFlow e quem está nele.
    pub(super) fn share_relay(&self, state: &State) {
        let Some(hub) = self.options.hub.as_ref().filter(|_| !self.is_space()) else { return };
        let relay = self.server_link().filter(|(_, authorized)| *authorized).map(|(server, _)| {
            let understands = |version: &str| version.split('.').next().and_then(|major| major.trim().parse::<u32>().ok()).is_some_and(|major| major >= RELAYED_SPACES_VERSION);
            let mut members: Vec<Uuid> = state.peers.all().filter(|p| understands(&p.presence.version)).map(|p| p.id).collect();
            members.sort();
            crate::hub::HubRelay { server, members }
        });
        hub.set_relay(relay);
    }

    /// A presença (ou a saída) de um servidor criado para quem está no servidor ScreenFlow.
    pub(super) fn send_to_relay_members(&self, data: &[u8]) {
        let Some(relay) = self.space_relay() else { return };
        for group in relay.members.chunks(packet::MAX_RELAY_TARGETS) {
            self.send_relay(data, Some(group), relay.server);
        }
    }

    /// O endereço do servidor em uso e se já entrou.
    pub(super) fn server_link(&self) -> Option<(SocketAddr, bool)> {
        lock(&self.server).as_ref().filter(|s| !s.direct).map(|s| (s.end_point, s.authorized))
    }

    /// O pacote é do próprio servidor (a resposta da sondagem, ou qualquer coisa com o id dele).
    pub(super) fn is_server_packet(&self, kind: RoomPacketType, sender: Uuid) -> bool {
        kind == RoomPacketType::ServerInfo || lock(&self.server).as_ref().is_some_and(|s| s.id == sender && !s.id.is_nil())
    }

    /// Para uma pessoa: pelo servidor (com o id dela) ou direto para o endereço dela.
    pub(super) fn send_to(&self, data: &[u8], peer: Uuid, end_point: SocketAddr) {
        match self.relay_to(end_point) {
            Some(server) => self.send_relay(data, Some(&[peer]), server),
            None => self.send(data, end_point),
        }
    }

    /// Para várias pessoas: pelo servidor, um envelope por até 32 pessoas; direto, um pacote para cada uma.
    pub(super) fn send_to_many(&self, data: &[u8], peers: &[(Uuid, SocketAddr)]) {
        if peers.is_empty() {
            return;
        }
        let shared = self.server_end_point();
        let relay = shared.or_else(|| self.space_relay().map(|relay| relay.server));
        let (relayed, direct): (Vec<_>, Vec<_>) = peers.iter().partition(|(_, end_point)| shared.is_some() || relay == Some(*end_point));
        if let Some(server) = relay {
            for group in relayed.chunks(packet::MAX_RELAY_TARGETS) {
                let ids: Vec<Uuid> = group.iter().map(|(id, _)| *id).collect();
                self.send_relay(data, Some(&ids), server);
            }
        }
        for (_, end_point) in direct {
            self.send(data, end_point);
        }
    }

    /// O envelope para o servidor: o pacote de dentro vai lacrado na sala privada, o envelope nunca.
    pub(super) fn send_relay(&self, data: &[u8], targets: Option<&[Uuid]>, server: SocketAddr) {
        let sealed = if data.len() > packet::HEADER_SIZE && data[3] != RoomPacketType::Sealed as u8 {
            self.keys.seal(data, self.self_id())
        } else {
            None
        };
        self.transmit(&server_packet::relay(self.self_id(), sealed.as_deref().unwrap_or(data), targets), server);
    }

    /// A cada 100 ms: sonda o servidor até entrar (e de vez em quando depois) e percebe quando ele some.
    pub(super) fn server_tick(&self, state: &mut State, now: i64, events: &mut Events) {
        let mut gave_up = false;
        let probe = {
            let mut link = lock(&self.server);
            let Some(server) = link.as_mut() else { return };
            if server.authorized && now - server.last_heard > SERVER_SILENCE_MS {
                server.authorized = false;
                server.state = RoomServerState::NoAnswer;
                server.out_since = now;
                server.direct = true;
                gave_up = true;
                log::info(&format!("Sala da rede: o servidor {} parou de responder.", server.end_point));
                events.push(RoomEvent::ServerChanged);
            }
            if !server.authorized && !server.direct && now - server.out_since > DIRECT_AFTER_MS {
                server.direct = true;
                gave_up = true;
                log::info(&format!("Sala da rede: ainda fora do servidor {}; enquanto isso, a sala vai direto.", server.end_point));
            }
            let interval = if server.authorized && now - server.last_heard <= SERVER_QUIET_MS { KEEP_ALIVE_PROBE_MS } else { PROBE_INTERVAL_MS };
            if now.saturating_sub(server.last_probe) >= interval { self.probe_packet(server, now) } else { None }
        };
        if gave_up {
            self.change_route(state, false, events);
        }
        if let Some((data, target)) = probe {
            self.transmit(&data, target);
        }
    }

    /// Qualquer pacote vindo do servidor (inclusive o repassado de outra pessoa) mostra que o caminho está de pé.
    pub(super) fn server_heard(&self, from: SocketAddr, now: i64) {
        if let Some(server) = lock(&self.server).as_mut().filter(|server| server.end_point == from) {
            server.last_heard = now;
        }
    }

    pub(super) fn probe_now(&self, now: i64) {
        let probe = lock(&self.server).as_mut().and_then(|server| self.probe_packet(server, now));
        if let Some((data, target)) = probe {
            self.transmit(&data, target);
        }
    }

    fn probe_packet(&self, server: &mut ServerLink, now: i64) -> Option<(Vec<u8>, SocketAddr)> {
        server.last_probe = now;
        // Com o desafio do servidor e a senha, manda a prova: até 3 vezes por desafio (uma pode se perder no caminho), e
        // não mais que isso (senha errada não vira repetição sem fim).
        let mut proof: Option<[u8; server_packet::PROOF_BYTES]> = None;
        if !server.authorized
            && let Some(password) = &server.password
            && let Some(info) = server.info.as_ref().filter(|i| i.password_required)
        {
            if server.proved_nonce.as_deref() != Some(info.nonce.as_str()) {
                server.proved_nonce = Some(info.nonce.clone());
                server.proofs_sent = 0;
            }
            if server.proofs_sent < MAX_PROOFS_PER_CHALLENGE {
                proof = Some(server_packet::server_proof(password, &info.nonce, self.self_id()));
                server.proofs_sent += 1;
            }
        }
        let data = server_packet::server_probe(self.self_id(), &self.options.version, proof.as_ref().map_or(&[][..], |p| &p[..]));
        Some((data, server.end_point))
    }

    pub(super) fn on_server_packet(self: &Arc<Self>, kind: RoomPacketType, sender: Uuid, data: &[u8], now: i64) {
        let body = packet::body(data);
        let mut events = Events::default();
        match kind {
            RoomPacketType::ServerInfo => {
                if let Some(info) = server_packet::read_server_info(body) {
                    self.on_server_info(sender, info, now, &mut events);
                }
            }
            RoomPacketType::Presence => {
                let Some(presence) = packet::read_presence(body).filter(RoomPresence::is_server) else { return };
                let mut link = lock(&self.server);
                let Some(server) = link.as_mut() else { return };
                server.last_heard = now;
                let channels = presence.created_channels().to_vec();
                if server.channels != channels || server.name.as_deref() != Some(presence.name.as_str()) {
                    server.channels = channels;
                    server.name = Some(presence.name.clone());
                    events.push(RoomEvent::ServerChanged);
                }
            }
            // O chat guardado no servidor (aberto). Na sala privada, o servidor não tem nada dela para mostrar.
            RoomPacketType::Chat if !self.keys.active() => {
                let Some(message) = packet::read_chat(body).filter(|m| m.history) else { return };
                if let Some(server) = lock(&self.server).as_mut() {
                    server.last_heard = now;
                }
                let mut state = lock(&self.state);
                if state.history_asked.get(&sender).is_none_or(|asked| now - asked >= 20_000) || state.history.add(message.clone()).is_none() {
                    return;
                }
                let blobs = [message.image.as_ref().map(|i| i.blob()), message.voice.as_ref().map(|v| v.blob()), message.sticker.as_ref().map(|s| s.blob())];
                for blob in blobs.into_iter().flatten() {
                    self.maybe_fetch(&mut state, &blob, now, &[message.author_id]);
                }
                events.push(RoomEvent::MessageReceived(message));
            }
            _ => {}
        }
        self.finish(events);
    }

    fn on_server_info(&self, sender: Uuid, info: RoomServerInfo, now: i64, events: &mut Events) {
        let mut sends: Vec<(Vec<u8>, SocketAddr)> = Vec::new();
        let (mut asked_history, mut came_back) = (false, false);
        {
            let mut link = lock(&self.server);
            let Some(server) = link.as_mut() else { return };
            if server.id != sender {
                if !server.id.is_nil() {
                    log::info("Sala da rede: o servidor reiniciou (id novo).");
                }
                server.id = sender;
            }
            let previous = server.info.replace(info.clone());
            server.last_heard = now;
            let state = server.state;
            if info.authorized {
                if !server.authorized {
                    server.authorized = true;
                    came_back = std::mem::take(&mut server.direct);
                    server.state = RoomServerState::Connected;
                    log::info(&format!("Sala da rede: entrou no servidor {} ({}).", info.name, server.end_point));
                    // Avisa todo mundo que chegou e pede o chat guardado.
                    self.announce_soon.store(true, Ordering::SeqCst);
                    asked_history = true;
                    sends.push((packet::history_request(self.self_id()), server.end_point));
                }
            } else {
                let was_in = server.authorized;
                server.authorized = false;
                // Estava dentro e o servidor esqueceu este PC (ficou um tempo sem sinal ou trocou de endereço): prova a senha de novo.
                if was_in {
                    server.out_since = now;
                    server.proofs_sent = 0;
                }
                server.state = if !info.password_required {
                    // O servidor esqueceu (reiniciou): a próxima sonda entra.
                    RoomServerState::Connecting
                } else if server.password.is_none() {
                    RoomServerState::NeedsPassword
                } else if server.proved_nonce.as_deref() == Some(info.nonce.as_str()) && server.proofs_sent >= MAX_PROOFS_PER_CHALLENGE && !was_in {
                    RoomServerState::WrongPassword
                } else {
                    RoomServerState::Connecting
                };
                // Desafio novo (ou o servidor reiniciou): manda a prova já. Falta tentar de novo: no máximo a cada 300 ms.
                let prove = server.password.is_some() && info.password_required;
                let probe = if prove && server.proved_nonce.as_deref() != Some(info.nonce.as_str()) {
                    true
                } else {
                    (!info.password_required || (prove && server.proofs_sent < MAX_PROOFS_PER_CHALLENGE)) && now.saturating_sub(server.last_probe) > 300
                };
                if probe {
                    sends.extend(self.probe_packet(server, now));
                }
            }
            let changed = previous.as_ref().is_none_or(|p| p.members != info.members || p.streams != info.streams || p.name != info.name);
            if state != server.state || changed {
                events.push(RoomEvent::ServerChanged);
            }
        }
        if came_back || asked_history {
            let mut state = lock(&self.state);
            if came_back {
                self.change_route(&mut state, true, events);
            }
            if asked_history {
                state.history_asked.insert(sender, now);
            }
        }
        for (data, target) in sends {
            self.transmit(&data, target);
        }
    }
}
