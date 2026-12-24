//! A sala do servidor (1.4.1): presença, chat, voz, arquivos e canais de todo mundo passam por aqui. Cada PC manda um
//! envelope (`RoomPacketType::Relay`) e o servidor entrega o pacote de dentro para quem deve receber. Assim funciona no
//! Tailscale (que não tem broadcast) e cada PC manda uma cópia só da voz, em vez de uma para cada pessoa.
//!
//! O servidor guarda o chat aberto (para quem chegar depois ver a conversa, mesmo com todo mundo desligado) e os canais.
//! Na sala privada tudo vai lacrado com a chave do convite: o servidor só repassa e não consegue ler nem guardar. Porta
//! de `Server/RoomRelay.cs`.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use screenflow_protocol::discovery::DiscoveryAnnouncement;
use screenflow_room::archive::ChatArchive;
use screenflow_room::channels::RoomChannel;
use screenflow_room::control::{read_chat_control, ChatControlMessage};
use screenflow_room::log;
use screenflow_room::packet::{self, PresenceFlags, RoomPacketType, RoomPresence};
use screenflow_room::room_state::{ChatHistory, HISTORY_CAPACITY};
use screenflow_room::server::{self as server_packets, RoomChannelOperation, RoomServerInfo};
use screenflow_room::culture;
use socket2::{Domain, Protocol, Socket, Type};
use uuid::Uuid;

use crate::channel_store::ChannelStore;
use crate::options::{ServerOptions, DISPLAY_VERSION};
use crate::Listeners;

const PRESENCE_INTERVAL_MS: i64 = 2_000;
const MEMBER_TIMEOUT_MS: i64 = 15_000;

/// Quem ainda não provou a senha ocupa pouco lugar: no máximo tantos ao todo e tantos por IP.
pub const MAX_PENDING: usize = 32;
pub const MAX_PENDING_PER_ADDRESS: usize = 4;

/// Senhas erradas por IP num minuto: passando disso, as provas desse IP são ignoradas até o minuto acabar.
pub const MAX_WRONG_PASSWORDS_PER_MINUTE: i32 = 10;

/// Uma pessoa na sala do servidor, para a tela do servidor e o console.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerMemberInfo {
    pub id: Uuid,
    pub name: String,
    pub address: String,
    pub voice_channel: Option<String>,
    pub live: bool,
}

/// A hora de agora em milissegundos desde 1970 (UTC).
pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

struct Member {
    id: Uuid,
    end_point: SocketAddr,
    last_seen: i64,
    last_info: i64,
    last_history: i64,
    authorized: bool,
    welcomed: bool,
    name: String,
    presence: Option<RoomPresence>,
    tokens: f64,
    tokens_at: i64,
}

impl Member {
    const BURST: f64 = 40_000.0;
    const PER_SECOND: f64 = 20_000.0;

    fn new(id: Uuid, end_point: SocketAddr, now: i64, authorized: bool) -> Self {
        Self {
            id,
            end_point,
            last_seen: now,
            last_info: i64::MIN,
            last_history: i64::MIN,
            authorized,
            welcomed: false,
            name: String::new(),
            presence: None,
            tokens: Self::BURST,
            tokens_at: now,
        }
    }

    fn rebind(&mut self, end_point: SocketAddr, now: i64, authorized: bool) {
        self.end_point = end_point;
        self.last_seen = now;
        self.authorized = authorized;
        self.welcomed = false;
    }

    /// Limite de entregas por segundo (um pacote para todo mundo conta uma vez para cada pessoa).
    fn try_take(&mut self, cost: f64, now: i64) -> bool {
        self.tokens = Self::BURST.min(self.tokens + (now - self.tokens_at) as f64 / 1000.0 * Self::PER_SECOND);
        self.tokens_at = now;
        if self.tokens < cost {
            return false;
        }
        self.tokens -= cost;
        true
    }
}

type Announcements = Arc<dyn Fn() -> Vec<DiscoveryAnnouncement> + Send + Sync>;
type ControlPort = Arc<dyn Fn() -> i32 + Send + Sync>;

struct Shared {
    options: ServerOptions,
    server_id: Uuid,
    nonce: String,
    announcements: Announcements,
    control_port: ControlPort,
    members: Mutex<HashMap<Uuid, Member>>,
    wrong_passwords: Mutex<HashMap<IpAddr, (i64, i32)>>,
    history: Mutex<ChatHistory>,
    channels: ChannelStore,
    archive: Option<ChatArchive>,
    socket: Mutex<Option<Arc<UdpSocket>>>,
    sequence: AtomicU32,
    announce_soon: AtomicBool,
    stopping: AtomicBool,
    changed: Listeners,
}

pub struct RoomRelay {
    shared: Arc<Shared>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

/// O que um pacote recebido pede: mandar algo para alguém, e avisar que a sala mudou.
#[derive(Default)]
struct Outcome {
    sends: Vec<(Vec<u8>, SocketAddr)>,
    changed: bool,
}

impl Outcome {
    fn send(&mut self, packet: Vec<u8>, to: SocketAddr) {
        self.sends.push((packet, to));
    }
}

impl RoomRelay {
    pub fn new(
        options: ServerOptions,
        server_id: Uuid,
        announcements: impl Fn() -> Vec<DiscoveryAnnouncement> + Send + Sync + 'static,
        control_port: impl Fn() -> i32 + Send + Sync + 'static,
        changed: Listeners,
    ) -> Self {
        let folder = options.data_directory.clone();
        let channels = ChannelStore::new(folder.as_ref().map(|f| f.join("canais.json")));
        let mut history = ChatHistory::default();
        let mut archive = None;
        if let Some(folder) = &folder {
            match std::fs::create_dir_all(folder).and_then(|_| ChatArchive::new(folder)) {
                Ok(opened) => {
                    for mut message in opened.load_recent(HISTORY_CAPACITY) {
                        message.history = false;
                        history.add(message);
                    }
                    archive = Some(opened);
                }
                Err(error) => log::warn(&format!("Servidor: o chat não vai ser guardado ({error}).")),
            }
        }
        let mut nonce = [0u8; 24];
        rand_bytes(&mut nonce);
        Self {
            shared: Arc::new(Shared {
                options,
                server_id,
                nonce: base64::engine::general_purpose::STANDARD.encode(nonce),
                announcements: Arc::new(announcements),
                control_port: Arc::new(control_port),
                members: Mutex::new(HashMap::new()),
                wrong_passwords: Mutex::new(HashMap::new()),
                history: Mutex::new(history),
                channels,
                archive,
                socket: Mutex::new(None),
                sequence: AtomicU32::new(0),
                announce_soon: AtomicBool::new(false),
                stopping: AtomicBool::new(false),
                changed,
            }),
            threads: Mutex::new(Vec::new()),
        }
    }

    pub fn server_id(&self) -> Uuid {
        self.shared.server_id
    }

    /// A porta UDP de verdade (com a porta 0 nas opções, a que o sistema escolheu).
    pub fn port(&self) -> u16 {
        self.shared.socket.lock().unwrap().as_ref().and_then(|s| s.local_addr().ok()).map_or(self.shared.options.room_port as u16, |a| a.port())
    }

    pub fn channels(&self) -> Vec<RoomChannel> {
        self.shared.channels.all()
    }

    pub fn message_count(&self) -> usize {
        self.shared.history.lock().unwrap().len()
    }

    pub fn members(&self) -> Vec<ServerMemberInfo> {
        let mut list: Vec<ServerMemberInfo> = self
            .shared
            .members
            .lock()
            .unwrap()
            .values()
            .filter(|m| m.authorized)
            .map(|m| ServerMemberInfo {
                id: m.id,
                name: if m.name.is_empty() { "…".into() } else { m.name.clone() },
                address: m.end_point.ip().to_string(),
                voice_channel: m.presence.as_ref().and_then(|p| p.current_voice_channel().map(str::to_string)),
                live: m.presence.as_ref().is_some_and(RoomPresence::live),
            })
            .collect();
        list.sort_by(|a, b| culture::compare_ignore_case(&a.name, &b.name));
        list
    }

    pub fn start(&self) -> io::Result<()> {
        let options = &self.shared.options;
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        let _ = socket.set_recv_buffer_size(4 * 1024 * 1024);
        let _ = socket.set_send_buffer_size(4 * 1024 * 1024);
        #[cfg(windows)]
        screenflow_net::media_socket::disable_connection_reset(&socket);
        socket.bind(&SocketAddr::V4(SocketAddrV4::new(options.bind_address, options.room_port as u16)).into())?;
        socket.set_read_timeout(Some(Duration::from_millis(500)))?;
        let socket: Arc<UdpSocket> = Arc::new(socket.into());
        *self.shared.socket.lock().unwrap() = Some(socket.clone());
        let shared = self.shared.clone();
        let receiver = std::thread::Builder::new().name("ScreenFlow servidor: sala".into()).spawn(move || receive_loop(&shared, &socket))?;
        let shared = self.shared.clone();
        let ticker = std::thread::Builder::new().name("ScreenFlow servidor: sala (presença)".into()).spawn(move || tick_loop(&shared))?;
        self.threads.lock().unwrap().extend([receiver, ticker]);
        log::info(&format!(
            "Servidor: sala na porta UDP {} ({} canais, {} mensagens guardadas).",
            self.port(),
            self.shared.channels.all().len(),
            self.message_count()
        ));
        Ok(())
    }

    /// Desliga: para as threads e grava o chat que falta.
    pub fn stop(&self) {
        if self.shared.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        for thread in self.threads.lock().unwrap().drain(..) {
            let _ = thread.join();
        }
        *self.shared.socket.lock().unwrap() = None;
        if let Some(archive) = &self.shared.archive {
            archive.flush(Duration::from_secs(2));
        }
    }

    /// Trata um pacote recebido (`now` em milissegundos desde 1970). Usado pela thread de recepção e pelos testes.
    pub fn handle(&self, data: &[u8], from: SocketAddr, now: i64) {
        handle_and_send(&self.shared, data, from, now);
    }
}

impl Drop for RoomRelay {
    fn drop(&mut self) {
        self.stop();
    }
}

fn rand_bytes(buffer: &mut [u8]) {
    use rand_core::{OsRng, RngCore};
    OsRng.fill_bytes(buffer);
}

// ───────────────────────── Recepção ─────────────────────────

fn receive_loop(shared: &Arc<Shared>, socket: &UdpSocket) {
    let mut buffer = [0u8; 4096];
    while !shared.stopping.load(Ordering::SeqCst) {
        let (length, from) = match socket.recv_from(&mut buffer) {
            Ok(received) => received,
            Err(_) => continue,
        };
        if length == 0 {
            continue;
        }
        handle_and_send(shared, &buffer[..length], from, now_ms());
    }
}

fn handle_and_send(shared: &Shared, data: &[u8], from: SocketAddr, now: i64) {
    let mut outcome = Outcome::default();
    handle(shared, data, from, now, &mut outcome);
    deliver(shared, outcome);
}

fn deliver(shared: &Shared, outcome: Outcome) {
    if let Some(socket) = shared.socket.lock().unwrap().clone() {
        for (packet, to) in &outcome.sends {
            let _ = socket.send_to(packet, to);
        }
    }
    if outcome.changed {
        shared.changed.notify();
    }
}

fn handle(shared: &Shared, data: &[u8], from: SocketAddr, now: i64, out: &mut Outcome) {
    let Some((kind, sender)) = packet::read_header(data) else { return };
    if sender == shared.server_id {
        return;
    }
    let body = packet::body(data);
    match kind {
        RoomPacketType::ServerInfo => on_probe(shared, sender, body, from, now, out),
        RoomPacketType::Relay => on_relay(shared, sender, body, from, now, out),
        RoomPacketType::ChannelOp if authorized(shared, sender, from, now) => on_channel_op(shared, sender, body, now, out),
        RoomPacketType::Presence | RoomPacketType::HistoryRequest | RoomPacketType::Leave if authorized(shared, sender, from, now) => {
            handle_local(shared, sender, kind, data, now, out);
        }
        _ => {}
    }
}

/// A sondagem de um PC: registra quem é, confere a senha e responde com o estado do servidor.
fn on_probe(shared: &Shared, sender: Uuid, body: &[u8], from: SocketAddr, now: i64, out: &mut Outcome) {
    let Some((_, proof)) = server_packets::read_server_probe(body) else { return };
    let mut members = shared.members.lock().unwrap();
    let Some(member) = bind(shared, &mut members, sender, from, now, true) else { return };
    let mut just_authorized = false;
    if !member.authorized
        && let Some(proof) = proof
        && shared.options.has_password()
        && !too_many_wrong_passwords(shared, from.ip(), now)
    {
        let password = shared.options.password.as_deref().unwrap_or_default();
        if server_packets::verify_server_proof(password, &shared.nonce, sender, &proof) {
            member.authorized = true;
            just_authorized = true;
            shared.wrong_passwords.lock().unwrap().remove(&from.ip());
            log::info(&format!("Servidor: {} entrou na sala com a senha.", from.ip()));
            shared.announce_soon.store(true, Ordering::SeqCst);
            out.changed = true;
        } else {
            wrong_password(shared, from.ip(), now);
        }
    }
    // Uma resposta a cada 150 ms por PC (a sondagem não vira amplificador), mas quem acabou de entrar sempre ouve.
    if !just_authorized && now.saturating_sub(member.last_info) < 150 {
        return;
    }
    member.last_info = now;
    let (authorized, end_point) = (member.authorized, member.end_point);
    let welcome = authorized && !member.welcomed;
    if welcome {
        member.welcomed = true;
    }
    let info = info(shared, &members, authorized);
    drop(members);
    if let Some(packet) = server_packets::server_info(shared.server_id, &info) {
        out.send(packet, end_point);
    }
    if welcome {
        out.send(presence_packet(shared), end_point);
        for announcement in (shared.announcements)() {
            out.send(announcement.to_bytes(), end_point);
        }
    }
}

fn info(shared: &Shared, members: &HashMap<Uuid, Member>, authorized: bool) -> RoomServerInfo {
    RoomServerInfo {
        name: shared.options.name.clone(),
        version: DISPLAY_VERSION.into(),
        nonce: shared.nonce.clone(),
        password_required: shared.options.has_password(),
        authorized,
        members: members.values().filter(|m| m.authorized).count() as i32,
        streams: (shared.announcements)().len() as i32,
        control_port: (shared.control_port)(),
    }
}

fn on_relay(shared: &Shared, sender: Uuid, body: &[u8], from: SocketAddr, now: i64, out: &mut Outcome) {
    if !authorized(shared, sender, from, now) {
        // Quem não entrou (ou o servidor reiniciou e esqueceu) fica sabendo e manda a sondagem de novo.
        let mut members = shared.members.lock().unwrap();
        if let Some(stranger) = bind(shared, &mut members, sender, from, now, true)
            && now.saturating_sub(stranger.last_info) > 1000
        {
            stranger.last_info = now;
            let (authorized, end_point) = (stranger.authorized, stranger.end_point);
            let info = info(shared, &members, authorized);
            if let Some(packet) = server_packets::server_info(shared.server_id, &info) {
                out.send(packet, end_point);
            }
        }
        return;
    }
    let Some((targets, inner)) = server_packets::read_relay(body, sender) else { return };
    let to_server = targets.len() == 1 && targets[0] == shared.server_id;
    {
        let mut members = shared.members.lock().unwrap();
        let cost = if to_server {
            1
        } else if targets.is_empty() {
            members.len().saturating_sub(1).max(1)
        } else {
            targets.len()
        };
        let Some(member) = members.get_mut(&sender) else { return };
        if !member.try_take(cost as f64, now) {
            return;
        }
    }
    let Some((inner_kind, _)) = packet::read_header(inner) else { return };
    if to_server {
        handle_local(shared, sender, inner_kind, inner, now, out);
        return;
    }
    inspect(shared, sender, inner_kind, inner, now, out);
    {
        let members = shared.members.lock().unwrap();
        if targets.is_empty() {
            for other in members.values().filter(|o| o.authorized && o.id != sender) {
                out.send(inner.to_vec(), other.end_point);
            }
        } else {
            for target in &targets {
                if *target != sender
                    && let Some(other) = members.get(target).filter(|o| o.authorized)
                {
                    out.send(inner.to_vec(), other.end_point);
                }
            }
        }
    }
    if inner_kind == RoomPacketType::Leave {
        remove(shared, sender, "saiu", out);
    }
}

/// Pacotes para o próprio servidor: a presença (para a lista), o pedido do histórico e a saída.
fn handle_local(shared: &Shared, sender: Uuid, kind: RoomPacketType, packet_data: &[u8], now: i64, out: &mut Outcome) {
    match kind {
        RoomPacketType::Presence => inspect(shared, sender, kind, packet_data, now, out),
        RoomPacketType::HistoryRequest => {
            let end_point = {
                let mut members = shared.members.lock().unwrap();
                let Some(member) = members.get_mut(&sender) else { return };
                if now.saturating_sub(member.last_history) < 10_000 {
                    return;
                }
                member.last_history = now;
                member.end_point
            };
            send_history(shared, end_point, out);
        }
        RoomPacketType::Leave => remove(shared, sender, "saiu", out),
        _ => {}
    }
}

/// O servidor lê o que vai aberto: a presença (nome e voz, para a lista) e o chat (para guardar).
fn inspect(shared: &Shared, sender: Uuid, kind: RoomPacketType, packet_data: &[u8], now: i64, out: &mut Outcome) {
    let body = packet::body(packet_data);
    match kind {
        RoomPacketType::Presence => {
            let Some(presence) = packet::read_presence(body) else { return };
            let mut members = shared.members.lock().unwrap();
            let Some(member) = members.get_mut(&sender) else { return };
            let changed = member.presence.as_ref().is_none_or(|previous| {
                previous.name != presence.name || previous.current_voice_channel() != presence.current_voice_channel() || previous.live() != presence.live()
            });
            if member.name.is_empty() {
                log::info(&format!("Servidor: {} ({}) entrou na sala.", presence.name, member.end_point.ip()));
            }
            member.name = presence.name.clone();
            member.presence = Some(presence);
            if changed {
                out.changed = true;
            }
        }
        RoomPacketType::Chat => {
            let Some(mut message) = packet::read_chat(body) else { return };
            if message.history {
                return;
            }
            let name = shared.members.lock().unwrap().get(&sender).map(|m| m.name.clone()).unwrap_or_default();
            message.author_id = sender;
            if !name.is_empty() {
                message.author_name = name;
            }
            if (message.time_ms - now).abs() > 120_000 {
                message.time_ms = now;
            }
            // Quem ainda não viu que o canal mudou de nome manda no nome antigo: guarda no nome de agora.
            message.channel = shared.channels.current_text_name(message.channel.as_deref());
            if shared.history.lock().unwrap().add(message.clone()).is_some()
                && let Some(archive) = &shared.archive
            {
                archive.add(&message, None);
            }
        }
        // (1.6.0) Quem escreveu excluiu a mensagem: o servidor também esquece (não volta para quem chega depois).
        RoomPacketType::ChatControl => {
            // (2.1.2) Editou: quem chega depois já recebe o texto novo.
            if let Some(ChatControlMessage::Edit { message_id, text: new, .. }) = read_chat_control(body) {
                let edited = shared.history.lock().unwrap().edit(sender, message_id, &screenflow_room::text::clean_text(Some(&new), screenflow_room::packet::MAX_TEXT_LENGTH));
                if let (Some(edited), Some(archive)) = (edited.filter(|m| !m.text.is_empty()), &shared.archive) {
                    archive.edit(&edited);
                }
            }
            if let Some(ChatControlMessage::Delete { author, message_id, .. }) = read_chat_control(body)
                && author == sender
            {
                let removed = shared.history.lock().unwrap().remove(author, message_id);
                if let (Some(removed), Some(archive)) = (removed, &shared.archive) {
                    archive.delete(author, message_id, removed.time_ms);
                }
            }
        }
        _ => {}
    }
}

fn on_channel_op(shared: &Shared, sender: Uuid, body: &[u8], now: i64, out: &mut Outcome) {
    let who = {
        let mut members = shared.members.lock().unwrap();
        let Some(member) = members.get_mut(&sender) else { return };
        if !member.try_take(50.0, now) {
            return;
        }
        if member.name.is_empty() { member.end_point.ip().to_string() } else { member.name.clone() }
    };
    let Some((operation, channel, renamed)) = server_packets::read_channel_op(body) else { return };
    match shared.channels.apply(operation, &channel, renamed.as_ref()) {
        None => {
            log::info(&match operation {
                RoomChannelOperation::Create => format!("Servidor: {who} criou o canal {}.", channel.name),
                RoomChannelOperation::Rename => {
                    format!("Servidor: {who} renomeou o canal {} para {}.", channel.name, renamed.map(|r| r.name).unwrap_or_default())
                }
                RoomChannelOperation::Delete => format!("Servidor: {who} apagou o canal {}.", channel.name),
            });
            shared.announce_soon.store(true, Ordering::SeqCst);
            out.changed = true;
        }
        Some(problem) => log::debug(&format!("Servidor: canal de {who} não mudou: {problem}")),
    }
}

fn send_history(shared: &Shared, to: SocketAddr, out: &mut Outcome) {
    let recent: Vec<_> = shared.history.lock().unwrap().recent(80).to_vec();
    for mut message in recent {
        message.history = true;
        message.channel = shared.channels.current_text_name(message.channel.as_deref());
        out.send(packet::chat(shared.server_id, &message), to);
    }
}

// ───────────────────────── Quem está na sala ─────────────────────────

/// O PC com este id, no endereço de sempre. Um id que aparece de outro endereço só troca de endereço depois de alguns
/// segundos sem sinal do antigo (ninguém toma o lugar de quem está conectado).
fn bind<'a>(shared: &Shared, members: &'a mut HashMap<Uuid, Member>, id: Uuid, from: SocketAddr, now: i64, create: bool) -> Option<&'a mut Member> {
    let open = !shared.options.has_password();
    if members.contains_key(&id) {
        let member = members.get_mut(&id)?;
        if member.end_point == from {
            member.last_seen = now;
            return Some(member);
        }
        if now.saturating_sub(member.last_seen) < 6_000 {
            return None;
        }
        member.rebind(from, now, open);
        return Some(member);
    }
    if !create || !has_room_for(shared, members, from.ip()) {
        return None;
    }
    Some(members.entry(id).or_insert_with(|| Member::new(id, from, now, open)))
}

/// Cabe mais um PC? Quem já entrou conta até o máximo de pessoas. Com senha, quem ainda não provou a senha fica num
/// espaço à parte e pequeno (por IP e ao todo), então ids inventados não tomam o lugar de quem tem a senha.
fn has_room_for(shared: &Shared, members: &HashMap<Uuid, Member>, address: IpAddr) -> bool {
    let (mut authorized, mut pending, mut pending_here) = (0usize, 0usize, 0usize);
    for member in members.values() {
        if member.authorized {
            authorized += 1;
        } else {
            pending += 1;
            if member.end_point.ip() == address {
                pending_here += 1;
            }
        }
    }
    if authorized >= shared.options.max_members as usize {
        return false;
    }
    !shared.options.has_password() || (pending < MAX_PENDING && pending_here < MAX_PENDING_PER_ADDRESS)
}

fn too_many_wrong_passwords(shared: &Shared, address: IpAddr, now: i64) -> bool {
    shared
        .wrong_passwords
        .lock()
        .unwrap()
        .get(&address)
        .is_some_and(|(start, count)| *count >= MAX_WRONG_PASSWORDS_PER_MINUTE && now - start < 60_000)
}

fn wrong_password(shared: &Shared, address: IpAddr, now: i64) {
    let mut wrong = shared.wrong_passwords.lock().unwrap();
    let entry = wrong.entry(address).or_insert((now, 0));
    if now - entry.0 > 60_000 {
        *entry = (now, 1);
    } else {
        entry.1 += 1;
    }
    if entry.1 == MAX_WRONG_PASSWORDS_PER_MINUTE {
        log::warn(&format!("Servidor: senhas erradas demais de {address}; as próximas tentativas esperam um minuto."));
    }
    if wrong.len() > 1024 {
        wrong.retain(|_, (start, _)| now - *start <= 60_000);
    }
}

fn authorized(shared: &Shared, id: Uuid, from: SocketAddr, now: i64) -> bool {
    let mut members = shared.members.lock().unwrap();
    match members.get_mut(&id) {
        Some(member) if member.end_point == from && member.authorized => {
            member.last_seen = now;
            true
        }
        _ => false,
    }
}

fn remove(shared: &Shared, id: Uuid, reason: &str, out: &mut Outcome) {
    let Some(member) = shared.members.lock().unwrap().remove(&id) else { return };
    if !member.name.is_empty() {
        log::info(&format!("Servidor: {} {reason}.", member.name));
    }
    out.changed = true;
}

// ───────────────────────── Envio ─────────────────────────

fn presence_packet(shared: &Shared) -> Vec<u8> {
    let mut presence = RoomPresence::new(shared.options.name.clone(), DISPLAY_VERSION, PresenceFlags::CHANNELS | PresenceFlags::SERVER);
    presence.sequence = shared.sequence.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
    presence.channels = Some(shared.channels.all());
    packet::presence(shared.server_id, &presence)
}

fn tick_loop(shared: &Arc<Shared>) {
    let mut last_presence = i64::MIN;
    while !shared.stopping.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(200));
        let now = now_ms();
        if !shared.announce_soon.load(Ordering::SeqCst) && now.saturating_sub(last_presence) < PRESENCE_INTERVAL_MS {
            continue;
        }
        shared.announce_soon.store(false, Ordering::SeqCst);
        last_presence = now;
        let mut out = Outcome::default();
        let presence = presence_packet(shared);
        let announcements: Vec<Vec<u8>> = (shared.announcements)().iter().map(DiscoveryAnnouncement::to_bytes).collect();
        let (expired, targets): (Vec<Uuid>, Vec<SocketAddr>) = {
            let members = shared.members.lock().unwrap();
            let expired = members.values().filter(|m| now - m.last_seen > MEMBER_TIMEOUT_MS).map(|m| m.id).collect();
            let targets = members.values().filter(|m| now - m.last_seen <= MEMBER_TIMEOUT_MS && m.authorized).map(|m| m.end_point).collect();
            (expired, targets)
        };
        for id in expired {
            remove(shared, id, "sem sinal", &mut out);
        }
        for target in targets {
            out.send(presence.clone(), target);
            for announcement in &announcements {
                out.send(announcement.clone(), target);
            }
        }
        deliver(shared, out);
    }
}
