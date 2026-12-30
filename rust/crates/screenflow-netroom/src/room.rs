//! O núcleo da sala da rede (o `NetworkRoom.cs` sem as partes parciais ainda não portadas).

use rand_core::{OsRng, RngCore};
use screenflow_protocol::control::StreamMode;
use screenflow_protocol::discovery::DiscoveryAnnouncement;
use screenflow_room::attachments::{ChatFile, ChatReply, ChatSticker, ChatVoice};
use screenflow_room::blob::{self, RoomBlobRef};
use screenflow_room::blob_store::RoomBlobDownloads;
use screenflow_room::channels::{self, RoomChannel, RoomChannelKind};
use screenflow_room::log;
use screenflow_room::net_time::NetTime;
use screenflow_room::packet::{self, ChatImage, PresenceFlags, RoomChatMessage, RoomPacketType, RoomPresence};
use screenflow_room::private_room::{self, RoomInvite, RoomKeyExchange, RoomKeyring, SECRET_BYTES};
use screenflow_room::reactions::ReactionBook;
use screenflow_room::room_state::{ChatHistory, ChatOutbox, RateLimiter, RoomPeer, RoomPeerTable};
use screenflow_room::status::UserStatus;
use screenflow_room::text;
use screenflow_room::typing::{TypingSender, TypingTracker};
use screenflow_security::signer::SpaceSigner;
use screenflow_session::discovery::DiscoveredHost;
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

mod chat_control;
mod polls;
mod server;
mod space;
mod stage;
mod voice;

pub use server::{RoomServerState, RoomServerStatus};
pub use space::{PinnedMemberKey, SpaceOptions, is_local_network};
pub use voice::{MicrophoneOpener, SpeakerAllowed};

/// Pacotes para pessoas: pelo servidor, vão com o id de cada uma; direto, para o endereço dela.
type Sends = Vec<(Vec<u8>, Uuid, SocketAddr)>;

/// Uma pessoa como destino: o id (pelo servidor) e o endereço (direto).
type Dest = (Uuid, SocketAddr);

/// A porta da sala (UDP), a mesma que o instalador libera no firewall.
pub const DEFAULT_PORT: u16 = 47802;
const DEFAULT_CONTROL_PORT: i32 = 47801;
const PRESENCE_INTERVAL_MS: i64 = 2000;
const TICK: Duration = Duration::from_millis(100);
const UPLOAD_SLOTS: usize = 3;

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A sala privada em uso: quem é o dono e se ela é só para quem ele aprovou.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateRoomPolicy {
    pub owner: Uuid,
    pub approved_only: bool,
}

/// O que este PC mostra para a sala: nome, foto e se está ao vivo (e o quê).
#[derive(Clone, Debug, PartialEq)]
pub struct RoomLocalState {
    pub name: String,
    pub live: bool,
    pub live_mode: StreamMode,
    pub live_audio: bool,
    pub live_camera: bool,
    pub viewers: i32,
    pub pin_required: bool,
    pub live_address: Option<IpAddr>,
    pub watching: bool,
    pub control_port: i32,
    pub avatar: Option<RoomBlobRef>,
    pub live_via_server: bool,
    pub live_addresses: Vec<IpAddr>,
    pub members_only: bool,
    pub status: UserStatus,
    pub activity: Option<String>,
    pub custom_status: Option<String>,
    /// A imagem pequena da transmissão, para o quadro da chamada.
    pub live_preview: Option<RoomBlobRef>,
}

impl RoomLocalState {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            live: false,
            live_mode: StreamMode::Screen,
            live_audio: false,
            live_camera: false,
            viewers: 0,
            pin_required: false,
            live_address: None,
            watching: false,
            control_port: DEFAULT_CONTROL_PORT,
            avatar: None,
            live_via_server: false,
            live_addresses: Vec::new(),
            members_only: false,
            status: UserStatus::Available,
            activity: None,
            custom_status: None,
            live_preview: None,
        }
    }
}

/// O que acontece na sala. Chamado fora da thread da interface, sem nenhuma trava da sala.
#[derive(Clone, Debug)]
pub enum RoomEvent {
    /// Alguém entrou, saiu ou mudou (voz, mudo, ao vivo).
    PeersChanged,
    PeerJoined(RoomPeer),
    PeerLeft(RoomPeer),
    PeerJoinedVoice(RoomPeer),
    PeerLeftVoice(RoomPeer),
    PeerWentLive(RoomPeer),
    /// Mensagem nova no chat (inclusive as suas e as antigas que chegaram para quem acabou de entrar).
    MessageReceived(RoomChatMessage),
    /// Você entrou ou saiu da voz, ou mudou mudo/ensurdecer.
    VoiceChanged,
    HostsChanged,
    /// Alguém pediu para entrar na sala privada (ou foi aprovado).
    PendingChanged,
    /// O dono trocou a chave da sala: o convite novo.
    KeyChanged(RoomInvite),
    /// Um arquivo chegou inteiro e conferido.
    BlobReceived(String, Vec<u8>),
    /// Ninguém mandou o arquivo.
    BlobFailed(String),
    /// (1.5.0) Chegou uma mensagem privada (ou a confirmação de uma) para este PC, de alguém que está na sala e
    /// anuncia a chave do chat privado.
    DirectReceived(RoomDirectPacket),
    /// Quem está digitando mudou, ou um aviso venceu.
    TypingChanged,
    /// Uma mensagem foi excluída por alguém (autor e id).
    MessageDeleted(Uuid, u64),
    /// (2.1.2) O texto de uma mensagem mudou (a mensagem já com o texto novo).
    MessageEdited(RoomChatMessage),
    /// (1.7.0) Alguém reagiu a uma mensagem (autor e id).
    ReactionsChanged(Uuid, u64),
    /// (1.5.0) Os canais do servidor por rede mudaram por causa de alguém.
    SpaceChannelsChanged,
    /// (1.6.0) Chegou algo novo dos cargos ou do dono (chame `apply_exclusions` e `apply_clears`).
    GovernanceChanged,
    /// (1.4.1) O estado do servidor, o nome ou os canais dele mudaram.
    ServerChanged,
    /// (1.7.0) As mãos ou as palavras do Palco mudaram.
    StageChanged,
    /// (1.6.0) Uma enquete foi aberta, recebeu voto ou acabou.
    PollsChanged,
}

/// Um pacote do chat privado que chegou, com quem mandou e a chave que ele anuncia nesta sala. Quem cifra, abre,
/// guarda e confirma é o chat privado (`screenflow_room::direct_chat`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomDirectPacket {
    pub kind: RoomPacketType,
    pub sender: Uuid,
    pub sender_name: String,
    pub identity_key: String,
    pub body: Vec<u8>,
}

pub type RoomEventSink = Arc<dyn Fn(RoomEvent) + Send + Sync>;
/// Os bytes de um arquivo que este PC tem (pelo id), ou nada.
pub type BlobSource = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;
/// Este PC já tem o arquivo (pelo id).
pub type HasBlob = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Como a sala é aberta.
#[derive(Clone)]
pub struct RoomOptions {
    pub self_id: Uuid,
    pub port: u16,
    /// A versão anunciada na presença.
    pub version: String,
    /// Endereços de broadcast para a presença. Padrão: os adaptadores do Radmin (como na 1.8.5).
    pub broadcast_targets: Arc<dyn Fn() -> Vec<IpAddr> + Send + Sync>,
    /// Arquivos que este PC tem para mandar (a própria foto e as imagens do chat). Nada: não tem o arquivo.
    pub blob_source: Option<BlobSource>,
    /// Este PC já tem o arquivo (não precisa baixar).
    pub has_blob: Option<HasBlob>,
    pub events: Option<RoomEventSink>,
    /// (1.5.0) A chave de identidade do chat privado e (1.6.0) a de assinatura, anunciadas na presença.
    pub identity_key: Option<String>,
    pub signing_key: Option<String>,
    /// Quem abre a placa de som da voz (nada: este PC não toca a voz dos outros, como o `OutputEnabled = false`).
    pub voice_output: Option<screenflow_session::stream_audio::OutputOpener>,
    /// Quem abre o microfone ao entrar na voz sem uma fonte dada.
    pub microphone: Option<MicrophoneOpener>,
    /// (1.5.0) A porta dividida: com ela, a sala não abre porta própria e recebe só o que é dela.
    pub hub: Option<Arc<crate::hub::RoomHub>>,
    /// (1.5.0) Um servidor por rede do Radmin (nada: a sala da rede ou a de um servidor ScreenFlow).
    pub space: Option<SpaceOptions>,
    /// Nada direto de outro PC vale: só o que vem pelo servidor ScreenFlow.
    pub relay_only: bool,
    /// O endereço é de uma rede deste PC (só para esses a sala chama quem os outros do servidor contaram).
    pub is_local_network: Arc<dyn Fn(IpAddr) -> bool + Send + Sync>,
}

impl RoomOptions {
    pub fn new(self_id: Uuid, port: u16) -> Self {
        Self {
            self_id,
            port,
            version: screenflow_session::DISPLAY_VERSION.to_string(),
            broadcast_targets: Arc::new(|| screenflow_net::local_networks::radmin_broadcasts(false)),
            blob_source: None,
            has_blob: None,
            events: None,
            identity_key: None,
            signing_key: None,
            voice_output: None,
            microphone: None,
            hub: None,
            space: None,
            relay_only: false,
            is_local_network: Arc::new(space::is_local_network),
        }
    }
}

struct State {
    local: RoomLocalState,
    peers: RoomPeerTable,
    history: ChatHistory,
    outbox: ChatOutbox,
    chat_limit: RateLimiter<Uuid>,
    reply_limit: RateLimiter<Uuid>,
    history_limit: RateLimiter<Uuid>,
    blob_limit: RateLimiter<Uuid>,
    direct_limit: RateLimiter<Uuid>,
    downloads: RoomBlobDownloads,
    uploading: HashSet<(Uuid, String)>,
    blob_tried: HashMap<String, i64>,
    history_asked: HashMap<Uuid, i64>,
    history_requests: u32,
    hosts: HashMap<String, DiscoveredHost>,
    manual: Vec<SocketAddr>,
    blocked: HashSet<Uuid>,
    pending: HashMap<Uuid, String>,
    rekeys: HashMap<Uuid, (Vec<u8>, i64)>,
    private: Option<PrivateRoomPolicy>,
    roster: Option<Vec<Uuid>>,
    created_channels: Vec<RoomChannel>,
    in_voice: bool,
    voice_channel: String,
    muted: bool,
    deafened: bool,
    wants_reply_ticks: i32,
    broadcasts: Vec<IpAddr>,
    broadcasts_at: i64,
    started: i64,
    control: chat_control::ChatControlState,
    space: space::SpaceState,
    stage: stage::StageState,
    polls: polls::PollState,
}

pub(crate) struct Inner {
    options: RoomOptions,
    state: Mutex<State>,
    keys: RoomKeyring,
    exchange: RoomKeyExchange,
    socket: Mutex<Option<Arc<UdpSocket>>>,
    /// (1.4.1) O servidor ScreenFlow em uso (nada: sala direta da rede). Nunca trava a sala com esta trava presa.
    server: Mutex<Option<server::ServerLink>>,
    /// Presa à porta dividida (só com `options.hub`).
    attached: AtomicBool,
    stop: AtomicBool,
    announce_soon: AtomicBool,
    presence_sequence: AtomicU32,
    threads: Mutex<Vec<JoinHandle<()>>>,
    error: Mutex<Option<String>>,
    uploads: (Mutex<usize>, Condvar),
    control_signer: Mutex<Option<Arc<SpaceSigner>>>,
    /// (1.6.0) A identidade que assina os votos das enquetes (a mesma dos cargos).
    poll_signer: Mutex<Option<Arc<SpaceSigner>>>,
    clock: Instant,
    voice: Mutex<Option<Arc<screenflow_session::voice_engine::VoiceEngine>>>,
    voice_settings: Mutex<voice::VoiceSettings>,
}

/// Uma sala da rede, aberta na porta dela.
pub struct NetworkRoom {
    inner: Arc<Inner>,
}

/// Eventos juntados com a trava da sala e entregues depois de soltá-la.
#[derive(Default)]
struct Events {
    list: Vec<RoomEvent>,
    voice: Vec<voice::VoiceAction>,
}


impl Events {
    fn push(&mut self, event: RoomEvent) {
        self.list.push(event);
    }
}

impl NetworkRoom {
    pub fn new(options: RoomOptions, local: RoomLocalState) -> Self {
        assert!(!options.self_id.is_nil(), "Id da sala vazio.");
        let state = State {
            local,
            peers: RoomPeerTable::default(),
            history: ChatHistory::default(),
            outbox: ChatOutbox::default(),
            chat_limit: RateLimiter::new(8, 1.0),
            reply_limit: RateLimiter::new(2, 0.5),
            history_limit: RateLimiter::new(1, 0.1),
            blob_limit: RateLimiter::new(12, 4.0),
            direct_limit: RateLimiter::new(24, 8.0),
            downloads: RoomBlobDownloads::new(),
            uploading: HashSet::new(),
            blob_tried: HashMap::new(),
            history_asked: HashMap::new(),
            history_requests: 0,
            hosts: HashMap::new(),
            manual: Vec::new(),
            blocked: HashSet::new(),
            pending: HashMap::new(),
            rekeys: HashMap::new(),
            private: None,
            roster: None,
            created_channels: Vec::new(),
            in_voice: false,
            voice_channel: channels::default_voice().name,
            muted: false,
            deafened: false,
            wants_reply_ticks: 2,
            broadcasts: Vec::new(),
            broadcasts_at: i64::MIN,
            started: now_ms(),
            control: chat_control::ChatControlState::new(),
            space: space::SpaceState::new(now_ms()),
            stage: stage::StageState::new(),
            polls: polls::PollState::default(),
        };
        Self {
            inner: Arc::new(Inner {
                options,
                state: Mutex::new(state),
                keys: RoomKeyring::new(),
                exchange: RoomKeyExchange::new(),
                socket: Mutex::new(None),
                server: Mutex::new(None),
                attached: AtomicBool::new(false),
                stop: AtomicBool::new(false),
                announce_soon: AtomicBool::new(false),
                presence_sequence: AtomicU32::new(0),
                threads: Mutex::new(Vec::new()),
                error: Mutex::new(None),
                uploads: (Mutex::new(0), Condvar::new()),
                control_signer: Mutex::new(None),
                poll_signer: Mutex::new(None),
                clock: Instant::now(),
                voice: Mutex::new(None),
                voice_settings: Mutex::new(voice::VoiceSettings::new()),
            }),
        }
    }

    pub fn self_id(&self) -> Uuid {
        self.inner.options.self_id
    }

    /// A porta em que a sala está (a pedida, ou a que o sistema escolheu se a pedida era 0).
    pub fn port(&self) -> u16 {
        if let Some(hub) = &self.inner.options.hub {
            return hub.port();
        }
        lock(&self.inner.socket).as_ref().and_then(|s| s.local_addr().ok()).map_or(self.inner.options.port, |a| a.port())
    }

    /// Por que a sala não abriu (porta ocupada, por exemplo). Nada quando está funcionando.
    pub fn error(&self) -> Option<String> {
        lock(&self.inner.error).clone()
    }

    pub fn is_running(&self) -> bool {
        let open = match &self.inner.options.hub {
            Some(hub) => self.inner.attached.load(Ordering::SeqCst) && hub.is_running(),
            None => lock(&self.inner.socket).is_some(),
        };
        open && !self.inner.stop.load(Ordering::SeqCst)
    }

    /// Abre a porta (exclusiva; ou compartilhada, quando outro programa já está nela) e começa a anunciar.
    pub fn start(&self) {
        if let Some(hub) = &self.inner.options.hub {
            // (1.5.0) Pela porta dividida: o hub já abriu a porta; esta sala só passa a receber o que é dela.
            if self.inner.attached.load(Ordering::SeqCst) || self.inner.stopped() {
                return;
            }
            if !hub.is_running() {
                let text = hub.error().unwrap_or_else(|| format!("A porta {} (UDP) não abriu: a sala ficou desligada.", hub.port()));
                *lock(&self.inner.error) = Some(text);
                return;
            }
            hub.attach(&self.inner, self.inner.is_space());
            self.inner.attached.store(true, Ordering::SeqCst);
            let inner = self.inner.clone();
            let ticker = std::thread::Builder::new().name("ScreenFlow sala da rede (tempo)".into()).spawn(move || inner.tick_loop());
            lock(&self.inner.threads).extend(ticker.ok());
            log::info(&format!("Sala da rede aberta na porta UDP {}.", hub.port()));
            return;
        }
        let port = self.inner.options.port;
        let socket = match bind(port, true) {
            Ok(socket) => socket,
            Err(first) => match bind(port, false) {
                Ok(socket) => {
                    log::warn(&format!("Porta {port} da sala já estava em uso ({first}); abrindo compartilhada."));
                    socket
                }
                Err(error) => {
                    let text = format!("A porta {port} (UDP) está em uso por outro programa: a sala da rede ficou desligada.");
                    log::warn(&format!("{text} ({error})"));
                    *lock(&self.inner.error) = Some(text);
                    return;
                }
            },
        };
        let socket = Arc::new(socket);
        *lock(&self.inner.socket) = Some(socket.clone());
        let receiver = {
            let inner = self.inner.clone();
            std::thread::Builder::new().name("ScreenFlow sala da rede".into()).spawn(move || inner.receive_loop(&socket))
        };
        let ticker = {
            let inner = self.inner.clone();
            std::thread::Builder::new().name("ScreenFlow sala da rede (tempo)".into()).spawn(move || inner.tick_loop())
        };
        let mut threads = lock(&self.inner.threads);
        threads.extend(receiver.ok());
        threads.extend(ticker.ok());
        log::info(&format!("Sala da rede aberta na porta UDP {}.", self.port()));
    }

    /// Avisa que saiu e fecha a porta.
    pub fn stop(&self) {
        if self.inner.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        let leave = packet::leave(self.self_id());
        if let Some(server) = self.inner.server_end_point() {
            self.inner.send_relay(&leave, None, server);
        } else {
            for target in self.inner.presence_targets() {
                self.inner.send(&leave, target);
            }
            self.inner.send_to_relay_members(&leave);
        }
        let threads: Vec<JoinHandle<()>> = lock(&self.inner.threads).drain(..).collect();
        for thread in threads {
            let _ = thread.join();
        }
        if self.inner.attached.swap(false, Ordering::SeqCst)
            && let Some(hub) = &self.inner.options.hub
        {
            hub.detach(&self.inner);
        }
        lock(&self.inner.socket).take();
        lock(&self.inner.voice).take();
        lock(&self.inner.state).in_voice = false;
        log::info("Sala da rede fechada.");
    }

    // ───────────────────────── Estado local ─────────────────────────

    pub fn local(&self) -> RoomLocalState {
        lock(&self.inner.state).local.clone()
    }

    /// Nome, transmissão e afins mudaram: avisa a sala na hora.
    pub fn update_local(&self, local: RoomLocalState) {
        let mut state = lock(&self.inner.state);
        if state.local == local {
            return;
        }
        let went_live = local.live && !state.local.live;
        state.local = local;
        drop(state);
        self.inner.announce_soon.store(true, Ordering::SeqCst);
        // O mesmo aviso de quem está na chamada, para você saber que entrou ao vivo.
        if went_live {
            self.inner.play_cue(screenflow_media::voice_mix::VoiceCue::Live);
        }
    }

    pub fn announce_now(&self) {
        self.inner.announce_soon.store(true, Ordering::SeqCst);
    }

    /// Adiciona um PC pelo IP (quando o broadcast não chega até ele) e pede a presença dele.
    pub fn add_manual_peer(&self, address: IpAddr, port: Option<u16>) {
        let target = SocketAddr::new(address, port.unwrap_or(self.inner.options.port));
        {
            let mut state = lock(&self.inner.state);
            if !state.manual.contains(&target) {
                state.manual.push(target);
            }
        }
        if self.inner.server_end_point().is_none() {
            let presence = self.inner.presence_packet(true);
            self.inner.send(&presence, target);
        }
    }

    pub fn remove_manual_peer(&self, address: IpAddr) {
        let port = self.inner.options.port;
        lock(&self.inner.state).manual.retain(|m| *m != SocketAddr::new(address, port));
    }

    pub fn peers(&self) -> Vec<RoomPeer> {
        lock(&self.inner.state).peers.snapshot()
    }

    /// Quem está falando agora na voz (sem contar você).
    pub fn speaking(&self) -> Vec<Uuid> {
        let now = now_ms();
        lock(&self.inner.state).peers.all().filter(|peer| peer.is_speaking(now)).map(|peer| peer.id).collect()
    }

    /// Mensagens suas que ainda esperam a confirmação de alguém (são reenviadas a cada segundo, até 5 vezes).
    pub fn awaiting_ack(&self) -> usize {
        lock(&self.inner.state).outbox.len()
    }

    pub fn messages(&self) -> Vec<RoomChatMessage> {
        lock(&self.inner.state).history.all().to_vec()
    }

    /// (1.4.1) Os endereços de quem está na sala direta: a transmissão também é anunciada direto para eles.
    pub fn peer_addresses(&self) -> Vec<IpAddr> {
        if self.via_server() {
            return Vec::new();
        }
        let state = lock(&self.inner.state);
        let mut out: Vec<IpAddr> = Vec::new();
        for peer in state.peers.all() {
            if let Some(address) = peer.direct_end_point().map(|direct| direct.ip()).filter(|address| !out.contains(address)) {
                out.push(address);
            }
        }
        out
    }

    /// Os canais que você criou (aparecem para todo mundo da sala enquanto você estiver nela).
    pub fn created_channels(&self) -> Vec<RoomChannel> {
        lock(&self.inner.state).created_channels.clone()
    }

    pub fn set_created_channels(&self, value: &[RoomChannel]) {
        let list = channels::normalize(value, channels::MAX_PER_PERSON);
        let mut state = lock(&self.inner.state);
        if state.created_channels == list {
            return;
        }
        state.created_channels = list;
        self.inner.announce_soon.store(true, Ordering::SeqCst);
    }

    /// Transmissões anunciadas na rede (inclusive de versões antigas), vistas nos últimos 5 segundos, mais quem está ao
    /// vivo pela presença (1.5.1: o broadcast não passa pelo Tailscale, a presença leva o endereço, a porta e o PIN).
    pub fn hosts(&self) -> Vec<DiscoveredHost> {
        let mut state = lock(&self.inner.state);
        self.inner.hosts_locked(&mut state)
    }

    // ───────────────────────── Chat ─────────────────────────

    /// As mensagens que esta sala guarda agora (de todos os canais).
    pub fn chat_messages(&self) -> Vec<RoomChatMessage> {
        lock(&self.inner.state).history.all().to_vec()
    }

    /// Manda uma mensagem para todo mundo da sala num canal de texto (nada é o "geral"), com anexos se quiser. As
    /// mensagens dos outros canais só vão para quem entende canais (1.3.0 ou mais nova). A mensagem (já no histórico), ou
    /// nada se vazia.
    #[allow(clippy::too_many_arguments)]
    pub fn send_chat(
        &self, text: &str, image: Option<ChatImage>, channel: Option<&str>, file: Option<ChatFile>, voice: Option<ChatVoice>,
        sticker: Option<ChatSticker>, reply: Option<ChatReply>,
    ) -> Option<RoomChatMessage> {
        self.send_chat_marked(text, image, channel, file, voice, sticker, reply, false)
    }

    /// (2.0.4) Como `send_chat`, dizendo se a mensagem foi encaminhada de outra conversa.
    #[allow(clippy::too_many_arguments)]
    pub fn send_chat_marked(
        &self, text: &str, image: Option<ChatImage>, channel: Option<&str>, file: Option<ChatFile>, voice: Option<ChatVoice>,
        sticker: Option<ChatSticker>, reply: Option<ChatReply>, forwarded: bool,
    ) -> Option<RoomChatMessage> {
        let mut text = text::clean_text(Some(text), packet::MAX_TEXT_LENGTH);
        let file = file.filter(|f| f.is_valid());
        // Na sala a mensagem de voz e a figurinha vão sem chave (o arquivo é aberto, como as imagens).
        let voice = voice.filter(|v| v.is_valid() && v.key.is_none());
        let sticker = sticker.filter(|s| s.is_valid() && s.key.is_none());
        if text.is_empty() && image.is_none() && file.is_none() && voice.is_none() && sticker.is_none() {
            return None;
        }
        let me = self.self_id();
        // (1.8.3) Proibida de escrever por enquete; canal travado por enquete (só o dono e quem gerencia o servidor
        // escrevem); modo lento por enquete: uma mensagem a cada 15 s (a mensagem de agora só conta se sair).
        if self.inner.is_chat_muted(me) || self.inner.lock_blocks(me, channel) {
            return None;
        }
        if !self.inner.slow_chat_allows(&mut lock(&self.inner.state), me, now_ms()) {
            return None;
        }
        if text.is_empty() {
            text = sticker
                .as_ref()
                .map(|s| s.placeholder())
                .or_else(|| voice.as_ref().map(|v| v.placeholder()))
                .or_else(|| file.as_ref().map(|f| f.placeholder()))
                .unwrap_or_else(|| packet::IMAGE_PLACEHOLDER.to_string());
        }
        let channel_name = if channels::is_default_text(channel) {
            None
        } else {
            let clean = channels::clean_name(RoomChannelKind::Text, channel);
            if clean.is_empty() {
                return None;
            }
            Some(clean)
        };
        let self_id = self.self_id();
        let now = now_ms();
        let mut message = RoomChatMessage::new(self_id, lock(&self.inner.state).local.name.clone(), OsRng.next_u64(), now, text);
        message.image = image;
        message.channel = channel_name;
        message.file = file;
        message.voice = voice;
        message.sticker = sticker;
        message.reply = reply.filter(|r| r.is_valid());
        message.forwarded = forwarded;
        let data = packet::chat(self_id, &message);
        let targets: Vec<(Uuid, SocketAddr)>;
        let stopped_typing;
        {
            let mut state = lock(&self.inner.state);
            state.history.add(message.clone());
            // Mandou a mensagem: o aviso de "digitando" acabou.
            stopped_typing = self.inner.stopped_typing(&mut state);
            let peers: Vec<&RoomPeer> =
                state.peers.all().filter(|p| message.in_default_channel() || p.presence.supports_channels()).collect();
            targets = peers.iter().map(|p| (p.id, p.end_point)).collect();
            let ids: Vec<Uuid> = peers.iter().map(|p| p.id).collect();
            state.outbox.add(&message, data.clone(), ids, now);
        }
        if let Some((typing, typing_targets)) = stopped_typing {
            self.inner.send_to_many(&typing, &typing_targets);
        }
        self.inner.send_to_many(&data, &targets);
        self.inner.emit(vec![RoomEvent::MessageReceived(message.clone())]);
        Some(message)
    }

    // ───────────────────────── Voz (estado; o áudio entra com a porta do VoiceEngine) ─────────────────────────

    pub fn in_voice(&self) -> bool {
        lock(&self.inner.state).in_voice
    }

    pub fn voice_channel(&self) -> Option<String> {
        let state = lock(&self.inner.state);
        state.in_voice.then(|| state.voice_channel.clone())
    }

    pub fn muted(&self) -> bool {
        lock(&self.inner.state).muted
    }

    pub fn deafened(&self) -> bool {
        lock(&self.inner.state).deafened
    }


    // ───────────────────────── Sala privada e moderação (1.4.0) ─────────────────────────

    pub fn keys(&self) -> &RoomKeyring {
        &self.inner.keys
    }

    pub fn private_room(&self) -> Option<PrivateRoomPolicy> {
        lock(&self.inner.state).private
    }

    /// Entra numa sala privada (ou sai, com nada). A partir daqui tudo da sala vai lacrado com a chave dela, e o que
    /// chega aberto ou de outra sala é ignorado.
    pub fn use_private_room(&self, invite: Option<&RoomInvite>, approved_only: bool, roster: Option<Vec<Uuid>>) {
        self.inner.keys.use_secret(invite.map(|i| i.secret.as_slice()), invite.map_or(0, |i| i.epoch), Instant::now(), false);
        {
            let mut state = lock(&self.inner.state);
            state.private = invite.map(|i| PrivateRoomPolicy { owner: i.owner, approved_only });
            state.roster = match invite {
                Some(i) if i.owner == self.self_id() => Some(roster.unwrap_or_default()),
                _ => None,
            };
            state.pending.clear();
            state.rekeys.clear();
        }
        self.inner.announce_soon.store(true, Ordering::SeqCst);
        self.inner.emit(vec![RoomEvent::PeersChanged, RoomEvent::PendingChanged]);
    }

    /// O dono muda quem foi aprovado e se a sala é só para eles (vai para todos na próxima presença).
    pub fn set_roster(&self, approved_only: bool, roster: Vec<Uuid>) {
        {
            let mut state = lock(&self.inner.state);
            let Some(policy) = state.private.filter(|p| p.owner == self.self_id()) else { return };
            state.private = Some(PrivateRoomPolicy { approved_only, ..policy });
            for id in &roster {
                state.pending.remove(id);
            }
            state.roster = Some(roster);
        }
        self.inner.announce_soon.store(true, Ordering::SeqCst);
        self.inner.emit(vec![RoomEvent::PendingChanged, RoomEvent::PeersChanged]);
    }

    /// Quem tem o convite mas ainda não foi aprovado pelo dono (só o dono vê).
    pub fn pending(&self) -> HashMap<Uuid, String> {
        lock(&self.inner.state).pending.clone()
    }

    /// Bloqueia (ou desbloqueia) alguém só para você: nada dele chega aqui.
    pub fn set_blocked(&self, id: Uuid, blocked: bool) {
        if id == self.self_id() {
            return;
        }
        let mut events = Events::default();
        {
            let mut state = lock(&self.inner.state);
            if blocked {
                state.blocked.insert(id);
                if let Some(gone) = state.peers.remove(id) {
                    self.inner.on_peer_gone(&mut state, gone, "bloqueado", &mut events);
                }
            } else {
                state.blocked.remove(&id);
            }
        }
        events.push(RoomEvent::PeersChanged);
        self.inner.finish(events);
    }

    pub fn is_blocked(&self, id: Uuid) -> bool {
        lock(&self.inner.state).blocked.contains(&id)
    }

    /// O dono troca a chave da sala: um segredo novo vai para cada pessoa que está na sala agora, cifrado só para ela.
    /// Quem está em `exclude` não recebe e fica de fora. O convite novo, ou nada se este PC não é o dono.
    pub fn rotate_key(&self, exclude: &[Uuid]) -> Option<RoomInvite> {
        let self_id = self.self_id();
        let now = now_ms();
        let mut secret = vec![0u8; SECRET_BYTES];
        OsRng.fill_bytes(&mut secret);
        let next = RoomInvite { secret, owner: self_id, epoch: self.inner.keys.epoch() + 1 };
        let mut sends = Vec::new();
        {
            let mut state = lock(&self.inner.state);
            let policy = state.private.filter(|p| p.owner == self_id)?;
            let mut packets = Vec::new();
            for peer in state.peers.all() {
                let Some(key) = peer.presence.exchange_key.as_deref() else { continue };
                if exclude.contains(&peer.id) {
                    continue;
                }
                if policy.approved_only && state.roster.as_ref().is_some_and(|r| !r.contains(&peer.id)) {
                    continue;
                }
                match self.inner.exchange.wrap(key, &next.secret, next.epoch, peer.id) {
                    Some(wrapped) => {
                        if let Some(data) = packet::rekey(self_id, peer.id, next.epoch, self.inner.exchange.public_key(), &wrapped) {
                            packets.push((peer.id, peer.end_point, data));
                        }
                    }
                    None => log::debug(&format!("Sala privada: chave de troca inválida de {}", peer.presence.name)),
                }
            }
            // Manda com a chave antiga (todos ainda estão nela) e repete até cada um aparecer na chave nova.
            for (id, end_point, data) in packets {
                let sealed = self.inner.keys.seal(&data, self_id).unwrap_or_else(|| data.clone());
                state.rekeys.insert(id, (sealed, now + 20_000));
                sends.push((data, id, end_point));
            }
        }
        let count = sends.len();
        for (data, id, end_point) in sends {
            self.inner.send_to(&data, id, end_point);
        }
        for id in exclude {
            self.set_blocked(*id, true);
        }
        self.inner.keys.use_secret(Some(&next.secret), next.epoch, Instant::now(), true);
        self.inner.announce_soon.store(true, Ordering::SeqCst);
        log::info(&format!("Sala privada: chave trocada (geração {}) para {count} pessoas.", next.epoch));
        Some(next)
    }

    // ───────────────────────── Arquivos (foto do perfil e imagens do chat) ─────────────────────────

    /// Baixa um arquivo de quem tem (na ordem de `sources`), se este PC ainda não tiver.
    pub fn fetch_blob(&self, blob: &RoomBlobRef, sources: &[Uuid]) {
        let mut state = lock(&self.inner.state);
        self.inner.fetch_blob_locked(&mut state, blob, sources);
    }
}

// ───────────────────────── Chat privado (NetworkRoom.Direct.cs) ─────────────────────────

impl NetworkRoom {
    /// A chave do chat privado que a pessoa anuncia nesta sala (nada: não está aqui, ou está numa versão antiga).
    pub fn identity_key_of(&self, peer: Uuid) -> Option<String> {
        lock(&self.inner.state).peers.find(peer).and_then(|p| p.presence.identity_key.clone())
    }

    /// O IP de onde a pessoa fala com esta sala (para baixar os arquivos dela direto).
    pub fn address_of(&self, peer: Uuid) -> Option<IpAddr> {
        if self.via_server() {
            return None;
        }
        lock(&self.inner.state).peers.find(peer).and_then(|p| p.direct_end_point()).map(|direct| direct.ip())
    }

    /// O nome de quem está na sala com este IP (para "Fulano está baixando"). Nada se ninguém.
    pub fn name_at(&self, address: IpAddr) -> Option<String> {
        if self.via_server() {
            return None;
        }
        lock(&self.inner.state).peers.all().into_iter().find(|p| p.direct_end_point().is_some_and(|direct| direct.ip() == address)).map(|p| p.presence.name.clone())
    }

    /// Manda um pacote do chat privado para a pessoa. `false` se ela não está nesta sala.
    pub fn send_direct(&self, peer: Uuid, data: &[u8]) -> bool {
        if !self.is_running() {
            return false;
        }
        let Some(target) = lock(&self.inner.state).peers.find(peer).map(|p| p.end_point) else { return false };
        self.inner.send_to(data, peer, target);
        true
    }
}

impl Drop for NetworkRoom {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Abre a porta UDP da sala (exclusiva; ou compartilhada, quando outro programa já está nela).
pub(crate) fn bind(port: u16, exclusive: bool) -> std::io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_broadcast(true)?;
    let _ = socket.set_recv_buffer_size(1024 * 1024);
    let _ = socket.set_send_buffer_size(1024 * 1024);
    // Um "porta inacessível" (ICMP) de quem fechou o app não pode derrubar o socket no Windows.
    #[cfg(windows)]
    screenflow_net::media_socket::disable_connection_reset(&socket);
    if exclusive {
        // No Windows, sem isto outro programa com SO_REUSEADDR pode tomar a porta (o `ExclusiveAddressUse` do C#).
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawSocket;
            use windows_sys::Win32::Networking::WinSock::{SO_EXCLUSIVEADDRUSE, SOL_SOCKET, setsockopt};
            let on: i32 = 1;
            // SAFETY: o socket é válido e o valor vive durante a chamada.
            unsafe {
                setsockopt(socket.as_raw_socket() as usize, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, (&on as *const i32).cast(), size_of::<i32>() as i32);
            }
        }
    } else {
        socket.set_reuse_address(true)?;
    }
    socket.bind(&SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port).into())?;
    let socket: UdpSocket = socket.into();
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;
    Ok(socket)
}

fn clamp_time(time: i64, now: i64) -> i64 {
    // Relógio do outro PC adiantado ou atrasado demais: usa a hora de chegada.
    if (time - now).abs() > 120_000 { now } else { time }
}

fn presence_without_sequence(presence: &RoomPresence) -> RoomPresence {
    RoomPresence { sequence: 0, ..presence.clone() }
}

fn to_announcement(presence: &RoomPresence, address: IpAddr) -> DiscoveryAnnouncement {
    let others: Vec<String> = presence.watch_addresses().into_iter().filter(|a| *a != address).map(|a| a.to_string()).collect();
    DiscoveryAnnouncement {
        app: "ScreenFlow".into(),
        protocol: 1 /* AppInfo.ProtocolVersion */,
        host_name: presence.name.clone(),
        address: address.to_string(),
        control_port: presence.control_port,
        version: presence.version.clone(),
        pin_required: presence.flags.has(PresenceFlags::PIN_REQUIRED),
        viewers: presence.viewers,
        mode: presence.live_mode as i32,
        camera_overlay: presence.flags.has(PresenceFlags::LIVE_CAMERA),
        stream: None,
        via: None,
        addresses: (!others.is_empty()).then_some(others),
        members_only: presence.members_only(),
    }
}

impl Inner {
    fn self_id(&self) -> Uuid {
        self.options.self_id
    }

    fn emit(&self, events: Vec<RoomEvent>) {
        if let Some(sink) = &self.options.events {
            for event in events {
                sink(event);
            }
        }
    }

    /// Entrega o que juntou com a trava da sala: primeiro a voz, depois os eventos.
    fn finish(&self, events: Events) {
        self.run_voice(events.voice);
        self.emit(events.list);
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// (1.5.0) Um datagrama desta sala, entregue pelo hub (na thread de recepção dele).
    pub(crate) fn deliver(self: &Arc<Self>, data: &[u8], from: SocketAddr) {
        if !self.stopped() && !data.is_empty() {
            self.handle(data, from);
        }
    }

    pub(crate) fn keys_match(&self, tag: &[u8], now: Instant) -> bool {
        self.keys.matches(tag, now)
    }

    /// (1.7.0) Manda um pacote aberto para as mesmas redes e PCs que a presença (usado pelo anúncio de servidor público).
    pub(crate) fn broadcast_open(&self, data: &[u8]) {
        for target in self.presence_targets() {
            self.transmit(data, target);
        }
    }

    // ───────────────────────── Envio ─────────────────────────

    fn local_presence(&self, state: &State, wants_reply: bool) -> RoomPresence {
        let local = &state.local;
        let channel = &state.voice_channel;
        let default_voice = channels::is_default_voice(Some(channel));
        let mut flags = PresenceFlags::CHANNELS;
        // Na "Geral" as versões antigas também ouvem; nos outros canais, só quem entende canais.
        if state.in_voice {
            flags |= if default_voice { PresenceFlags::IN_VOICE } else { PresenceFlags::IN_VOICE_CHANNEL };
        }
        if state.muted || state.deafened {
            flags |= PresenceFlags::MUTED;
        }
        if state.deafened {
            flags |= PresenceFlags::DEAFENED;
        }
        if local.live {
            flags |= PresenceFlags::LIVE;
            if local.live_audio {
                flags |= PresenceFlags::LIVE_AUDIO;
            }
            if local.live_camera {
                flags |= PresenceFlags::LIVE_CAMERA;
            }
            if local.pin_required {
                flags |= PresenceFlags::PIN_REQUIRED;
            }
            if local.live_via_server {
                flags |= PresenceFlags::VIA_SERVER;
            }
            // Sem esta marca quem assiste não monta a chave do servidor, e o programa pede uma senha que não existe.
            if local.members_only {
                flags |= PresenceFlags::MEMBERS_ONLY;
            }
        }
        if local.watching {
            flags |= PresenceFlags::WATCHING;
        }
        if wants_reply {
            flags |= PresenceFlags::WANTS_REPLY;
        }
        let invisible = local.status == UserStatus::Invisible;
        let mut presence = RoomPresence::new(local.name.clone(), self.options.version.clone(), flags);
        presence.live_mode = local.live_mode;
        presence.viewers = local.viewers;
        presence.control_port = local.control_port;
        presence.live_address = if local.live { local.live_address } else { None };
        presence.sequence = self.presence_sequence.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        presence.avatar = local.avatar.clone();
        presence.voice_channel = (state.in_voice && !default_voice).then(|| channel.clone());
        presence.channels = Some(state.created_channels.clone());
        presence.exchange_key = self.keys.active().then(|| self.exchange.public_key().to_string());
        presence.identity_key = self.options.identity_key.clone();
        presence.live_addresses = (local.live && !local.live_addresses.is_empty()).then(|| local.live_addresses.clone());
        presence.signing_key = self.options.signing_key.clone();
        presence.live_preview = local.live_preview.clone().filter(|_| local.live);
        presence.status = local.status;
        presence.activity = if invisible { None } else { local.activity.clone() };
        presence.custom_status = if invisible { None } else { local.custom_status.clone() };
        presence
    }

    fn presence_packet(&self, wants_reply: bool) -> Vec<u8> {
        let state = lock(&self.state);
        packet::presence(self.self_id(), &self.local_presence(&state, wants_reply))
    }

    fn presence_targets(&self) -> Vec<SocketAddr> {
        let mut state = lock(&self.state);
        self.presence_targets_locked(&mut state)
    }

    fn presence_targets_locked(&self, state: &mut State) -> Vec<SocketAddr> {
        let now = now_ms();
        if now.saturating_sub(state.broadcasts_at) > 5000 {
            state.broadcasts = (self.options.broadcast_targets)();
            state.broadcasts_at = now;
        }
        let port = self.options.port;
        let mut targets: Vec<SocketAddr> = Vec::new();
        let mut add = |target: SocketAddr| {
            if !targets.contains(&target) {
                targets.push(target);
            }
        };
        for address in &state.broadcasts {
            add(SocketAddr::new(*address, port));
        }
        // Direto também para quem já é conhecido ou foi adicionado pelo IP: funciona mesmo se o broadcast não chegar.
        for direct in state.peers.all().filter_map(RoomPeer::direct_end_point) {
            add(direct);
        }
        for manual in &state.manual {
            add(*manual);
        }
        // (1.5.0) Quem os outros do servidor disseram que também está nele (e ainda não respondeu).
        for candidate in self.candidates(state, now) {
            add(candidate);
        }
        targets
    }

    fn send_presence(&self) {
        let (data, roster, targets, rekeys) = {
            let mut state = lock(&self.state);
            let wants_reply = state.wants_reply_ticks > 0;
            if wants_reply {
                state.wants_reply_ticks -= 1;
            }
            let data = packet::presence(self.self_id(), &self.local_presence(&state, wants_reply));
            // O dono manda junto quem aprovou (e se a sala é só para eles).
            let roster = match (state.private, &state.roster) {
                (Some(policy), Some(list)) if policy.owner == self.self_id() => Some(packet::roster(self.self_id(), policy.approved_only, list)),
                _ => None,
            };
            let targets = self.presence_targets_locked(&mut state);
            // Quem ainda não recebeu a chave nova recebe de novo.
            let now = now_ms();
            state.rekeys.retain(|_, (_, until)| now <= *until);
            let rekeys: Sends =
                state.rekeys.iter().filter_map(|(id, (data, _))| state.peers.find(*id).map(|p| (data.clone(), p.id, p.end_point))).collect();
            (data, roster, targets, rekeys)
        };
        if let Some((server, authorized)) = self.server_link() {
            // Pelo servidor: um pacote para todo mundo (o servidor repassa), só depois de entrar.
            if authorized {
                self.send_relay(&data, None, server);
                if let Some(roster) = &roster {
                    self.send_relay(roster, None, server);
                }
            }
        } else {
            for target in targets {
                self.send(&data, target);
                if let Some(roster) = &roster {
                    self.send(roster, target);
                }
            }
            self.send_to_relay_members(&data);
        }
        for (data, id, target) in rekeys {
            self.send_to(&data, id, target);
        }
    }

    /// Na sala privada, tudo vai lacrado com a chave dela (os pacotes de troca de chave já vêm lacrados com a antiga).
    fn send(&self, data: &[u8], target: SocketAddr) {
        let sealed = if data.len() > packet::HEADER_SIZE && data[3] != RoomPacketType::Sealed as u8 {
            self.keys.seal(data, self.self_id())
        } else {
            None
        };
        self.transmit(sealed.as_deref().unwrap_or(data), target);
    }

    fn transmit(&self, data: &[u8], target: SocketAddr) {
        if let Some(hub) = &self.options.hub {
            if self.attached.load(Ordering::SeqCst) {
                hub.send(data, target);
            }
            return;
        }
        let socket = lock(&self.socket).clone();
        if let Some(socket) = socket {
            let _ = socket.send_to(data, target);
        }
    }

    // ───────────────────────── Tempo ─────────────────────────

    fn tick_loop(self: &Arc<Self>) {
        let mut last_presence = i64::MIN;
        let mut last_expire = now_ms();
        while !self.stopped() {
            std::thread::sleep(TICK);
            if self.stopped() {
                break;
            }
            let now = now_ms();
            if self.announce_soon.swap(false, Ordering::SeqCst) || now.saturating_sub(last_presence) >= PRESENCE_INTERVAL_MS {
                last_presence = now;
                self.send_presence();
            }
            let mut sends = Vec::new();
            let mut events = Events::default();
            {
                let mut state = lock(&self.state);
                for (peer, data) in state.outbox.due(now) {
                    if let Some(peer) = state.peers.find(peer) {
                        sends.push((data, peer.id, peer.end_point));
                    }
                }
                let (asks, failed) = state.downloads.due(NetTime::from_unix_ms(now));
                for ask in asks {
                    if let (Some(source), Some(data)) = (state.peers.find(ask.source), packet::blob_request(self.self_id(), &ask.id, &ask.missing)) {
                        sends.push((data, source.id, source.end_point));
                    }
                }
                for id in failed {
                    log::info(&format!("Sala da rede: ninguém mandou o arquivo {id}."));
                    events.push(RoomEvent::BlobFailed(id));
                }
                self.server_tick(&mut state, now, &mut events);
                self.share_relay(&state);
                if self.is_space() {
                    let server = self.space_relay().map(|relay| relay.server);
                    state.peers.set_server(server, now);
                }
                self.space_tick(&mut state, now, &mut sends);
                self.chat_control_tick(&mut state, now, &mut events, &mut sends);
                if now - last_expire >= 1000 {
                    last_expire = now;
                    for gone in state.peers.expire(now) {
                        self.on_peer_gone(&mut state, gone, "sem sinal", &mut events);
                    }
                    let before = state.hosts.len();
                    self.hosts_locked(&mut state);
                    if state.hosts.len() != before {
                        events.push(RoomEvent::HostsChanged);
                    }
                }
            }
            for (data, id, target) in sends {
                self.send_to(&data, id, target);
            }
            self.finish(events);
            self.restriction_tick(now);
        }
    }

    fn hosts_locked(&self, state: &mut State) -> Vec<DiscoveredHost> {
        let cutoff = SystemTime::now() - Duration::from_secs(5);
        state.hosts.retain(|_, h| h.last_seen >= cutoff);
        let mut found: Vec<DiscoveredHost> = state.hosts.values().cloned().collect();
        let now = SystemTime::now();
        let direct = self.server_end_point().is_none();
        for peer in state.peers.all().filter(|_| direct) {
            let presence = &peer.presence;
            if !presence.live() || presence.flags.has(PresenceFlags::VIA_SERVER) || presence.is_server() {
                continue;
            }
            // (1.6.0) Num servidor, só aparece quem tem "Transmitir" nos cargos.
            if !self.may_stream(peer.id) {
                continue;
            }
            let announcement = to_announcement(presence, peer.watch_address());
            let key = announcement.key();
            let space = self.options.space.as_ref().map(|s| s.tag.clone());
            let host = DiscoveredHost { announcement, source: peer.direct_end_point().unwrap_or(peer.end_point).ip(), last_seen: now, person: Some(peer.id), space };
            // A presença lacrada do servidor sabe mais (quem é a pessoa, de qual servidor) que o anúncio aberto.
            match found.iter().position(|h| h.announcement.key() == key) {
                Some(index) if self.is_space() => found[index] = host,
                Some(_) => {}
                None => found.push(host),
            }
        }
        found.sort_by(|a, b| a.announcement.host_name.cmp(&b.announcement.host_name));
        found
    }

    // ───────────────────────── Recepção ─────────────────────────

    fn receive_loop(self: &Arc<Self>, socket: &UdpSocket) {
        let mut buffer = [0u8; 2048];
        while !self.stopped() {
            let (length, from) = match socket.recv_from(&mut buffer) {
                Ok(received) => received,
                Err(_) => continue,
            };
            if length == 0 {
                continue;
            }
            self.handle(&buffer[..length], from);
        }
    }

    fn handle(self: &Arc<Self>, data: &[u8], from: SocketAddr) {
        let server = self.server_end_point();
        // Pela sala do servidor, só vale o que vem do servidor (o resto é a sala direta da rede, que fica de lado).
        if server.is_some_and(|server| server != from) {
            return;
        }
        // (2.2.3) Um servidor criado não tem servidor próprio: o que vale para ele é o do ScreenFlow, o mesmo da sala da rede.
        // Comparando só com o dele, um servidor "só pelo servidor" descartava tudo e ninguém aparecia.
        if self.options.relay_only && server.or_else(|| self.options.hub.as_ref().and_then(|hub| hub.server_address())) != Some(from) {
            return;
        }
        self.server_heard(from, now_ms());
        if data[0] == b'{' {
            // Anúncio de transmissão (JSON), de qualquer versão.
            let Some(mut announcement) = DiscoveryAnnouncement::parse(data) else { return };
            if let Some(server) = server {
                // As transmissões do servidor vêm sem endereço: o endereço é o do próprio servidor.
                if announcement.stream.as_deref().is_none_or(str::is_empty) || announcement.address != "0.0.0.0" {
                    return;
                }
                announcement.address = server.ip().to_string();
            } else if announcement.address == "0.0.0.0" {
                return;
            }
            let key = announcement.key();
            let is_new = {
                let mut state = lock(&self.state);
                let is_new = !state.hosts.contains_key(&key);
                state.hosts.insert(key, DiscoveredHost { announcement, source: from.ip(), last_seen: SystemTime::now(), person: None, space: None });
                is_new
            };
            if is_new {
                self.emit(vec![RoomEvent::HostsChanged]);
            }
            return;
        }
        let Some((mut kind, sender)) = packet::read_header(data) else { return };
        if sender == self.self_id() {
            return;
        }
        let now = now_ms();
        if self.is_space()
            && let Some(hub) = &self.options.hub
        {
            let server = hub.server_address();
            lock(&self.state).peers.set_known_server(server);
        }
        if self.configured_server() == Some(from) && self.is_server_packet(kind, sender) {
            // Do próprio servidor (nunca lacrado: o servidor não tem a chave da sala privada).
            self.on_server_packet(kind, sender, data, now);
            return;
        }
        if lock(&self.state).blocked.contains(&sender) {
            return;
        }
        let opened;
        let mut data = data;
        let was_sealed = kind == RoomPacketType::Sealed;
        if was_sealed {
            // De uma sala privada: só abre com a chave desta sala (outra sala, ou chave velha demais, é ignorada).
            if !self.keys.active() {
                return;
            }
            let Some((plain, sealed_now)) = self.keys.open(data, sender, Instant::now()) else { return };
            opened = plain;
            let Some((inner_kind, _)) = packet::read_header(&opened) else { return };
            kind = inner_kind;
            data = &opened;
            // Esta pessoa já está na chave nova: não precisa mais receber a troca.
            if sealed_now {
                lock(&self.state).rekeys.remove(&sender);
            }
        } else if self.keys.active() || matches!(kind, RoomPacketType::Rekey | RoomPacketType::Roster) {
            // Na sala privada, nada aberto entra; troca de chave e lista do dono nunca valem abertas.
            return;
        }
        // (1.6.0) Quem está expulso ou banido deste servidor não é ouvido.
        if self.is_space() && self.is_excluded(sender, now) {
            return;
        }
        let body = packet::body(data);
        let mut events = Events::default();
        let mut sends: Sends = Vec::new();
        {
            let mut state = lock(&self.state);
            if let Some(policy) = state.private {
                if kind == RoomPacketType::Rekey {
                    drop(state);
                    self.on_rekey(sender, policy, body);
                    return;
                }
                if kind == RoomPacketType::Roster {
                    if sender == policy.owner
                        && let Some((approved_only, members)) = packet::read_roster(body)
                    {
                        state.private = Some(PrivateRoomPolicy { approved_only, ..policy });
                        state.roster = Some(members);
                    }
                    return;
                }
                if !private_room::allows(sender, policy.owner, policy.approved_only, state.roster.as_deref(), &[]) {
                    // O dono vê quem tem o convite e está esperando a aprovação; os outros só ignoram.
                    if policy.owner == self.self_id()
                        && kind == RoomPacketType::Presence
                        && let Some(asking) = packet::read_presence(body)
                        && state.pending.len() < 32
                        && !state.pending.contains_key(&sender)
                    {
                        state.pending.insert(sender, asking.name);
                        drop(state);
                        self.emit(vec![RoomEvent::PendingChanged]);
                    }
                    return;
                }
            }
            match kind {
                RoomPacketType::Presence => {
                    if let Some(presence) = packet::read_presence(body) {
                        self.on_presence(&mut state, sender, presence, from, now, &mut events, &mut sends);
                    }
                }
                RoomPacketType::Leave => {
                    if let Some(leaving) = state.peers.remove(sender) {
                        self.on_peer_gone(&mut state, leaving, "saiu", &mut events);
                    }
                }
                RoomPacketType::Chat => {
                    if let Some(message) = packet::read_chat(body) {
                        self.on_chat(&mut state, sender, message, from, now, &mut events, &mut sends);
                    }
                }
                RoomPacketType::ChatAck => {
                    if let Some((author, id)) = packet::read_chat_ack(body) {
                        state.outbox.acknowledge(sender, author, id);
                    }
                }
                RoomPacketType::Voice => self.on_voice(&mut state, sender, body, from, now, &mut events),
                RoomPacketType::HistoryRequest => self.on_history_request(&mut state, sender, from, now, &mut sends),
                RoomPacketType::BlobRequest => {
                    if let Some((id, missing)) = packet::read_blob_request(body) {
                        let upload = self.on_blob_request(&mut state, sender, &id, &missing, from, now);
                        drop(state);
                        if let Some(upload) = upload {
                            self.upload(upload);
                        }
                        return;
                    }
                }
                RoomPacketType::BlobChunk => {
                    if let Some(chunk) = packet::read_blob_chunk(body) {
                        state.peers.touch(sender, from, now);
                        if let Some(blob) = state.downloads.accept(&chunk.id, sender, chunk.size, chunk.index, chunk.data, NetTime::from_unix_ms(now)) {
                            log::debug(&format!("Sala da rede: arquivo {} chegou ({:.1} KB).", chunk.id, blob.len() as f64 / 1024.0));
                            events.push(RoomEvent::BlobReceived(chunk.id.clone(), blob));
                        }
                    }
                }
                // (1.5.0) Chat privado: em qualquer sala (o conteúdo já vem cifrado só para este PC).
                RoomPacketType::Direct | RoomPacketType::DirectAck => {
                    // Só de quem já está na sala (com a presença) e anuncia a chave: é com ela que a mensagem abre.
                    if let Some(peer) = state.peers.find(sender)
                        && let Some(key) = peer.presence.identity_key.clone()
                        && screenflow_room::direct::read_recipient(body) == Some(self.self_id())
                    {
                        let sender_name = peer.presence.name.clone();
                        if state.direct_limit.try_take(sender, now) {
                            events.push(RoomEvent::DirectReceived(RoomDirectPacket { kind, sender, sender_name, identity_key: key, body: body.to_vec() }));
                        }
                    }
                }
                // (1.6.0) Em servidores, comandos do chat precisam vir lacrados com a chave do servidor.
                RoomPacketType::ChatControl if !self.is_space() || was_sealed => {
                    self.on_chat_control(&mut state, sender, body, from, now, &mut events, &mut sends)
                }
                // (1.5.0) Servidores por rede: só lacrados com a chave do servidor.
                RoomPacketType::PeerList if was_sealed && self.is_space() => self.on_peer_list(&mut state, sender, body, now),
                RoomPacketType::ChannelTable if was_sealed && self.is_space() => self.on_channel_table(&mut state, sender, body, now, &mut events),
                // (1.6.0) Cargos e dono: só lacrados com a chave do servidor.
                RoomPacketType::Governance if was_sealed && self.is_space() => self.on_governance(&mut state, sender, body, now, &mut events),
                _ => {}
            }
        }
        for (data, id, target) in sends {
            self.send_to(&data, id, target);
        }
        self.finish(events);
    }

    /// O dono mandou a chave nova, cifrada só para este PC: passa a usar (a antiga ainda vale por uns minutos).
    fn on_rekey(&self, sender: Uuid, policy: PrivateRoomPolicy, body: &[u8]) {
        let Some(rekey) = packet::read_rekey(body) else { return };
        if sender != policy.owner || rekey.recipient != self.self_id() || rekey.epoch <= self.keys.epoch() {
            return;
        }
        // A chave de troca precisa ser a que o dono anuncia na presença dele.
        let announced = lock(&self.state).peers.find(sender).and_then(|p| p.presence.exchange_key.clone());
        if announced.is_some_and(|a| a != rekey.sender_public_key) {
            return;
        }
        let Some(secret) = self.exchange.unwrap(&rekey.sender_public_key, &rekey.wrapped, rekey.epoch, self.self_id()) else { return };
        self.keys.use_secret(Some(&secret), rekey.epoch, Instant::now(), true);
        self.announce_soon.store(true, Ordering::SeqCst);
        log::info(&format!("Sala privada: chave nova do dono (geração {}).", rekey.epoch));
        self.emit(vec![RoomEvent::KeyChanged(RoomInvite { secret: secret.to_vec(), owner: policy.owner, epoch: rekey.epoch })]);
    }

    #[allow(clippy::too_many_arguments)]
    fn on_presence(
        &self, state: &mut State, sender: Uuid, presence: RoomPresence, from: SocketAddr, now: i64, events: &mut Events,
        sends: &mut Sends,
    ) {
        // O servidor não é uma pessoa da sala.
        if presence.is_server() {
            return;
        }
        let Some(update) = state.peers.update(sender, presence.clone(), from, now) else { return };
        let Some(peer) = state.peers.find(sender).cloned() else { return };
        let previous = update.previous;
        if update.is_new {
            log::info(&format!("Sala da rede: {} ({}) apareceu.", presence.name, from.ip()));
            sends.push((packet::presence(self.self_id(), &self.local_presence(state, false)), sender, from));
            state.space.candidates.remove(&from);
            self.on_space_peer_joined(state, &peer, sends);
            // Acabou de abrir: pede as mensagens recentes para os primeiros que aparecerem (pelo servidor, o histórico
            // vem do próprio servidor, que guarda o chat).
            if self.server_end_point().is_none() && now - state.started < 45_000 && state.history_requests < 3 {
                state.history_requests += 1;
                state.history_asked.insert(sender, now);
                sends.push((packet::history_request(self.self_id()), sender, from));
            }
            events.push(RoomEvent::PeerJoined(peer.clone()));
        } else if presence.flags.has(PresenceFlags::WANTS_REPLY) && state.reply_limit.try_take(sender, now) {
            sends.push((packet::presence(self.self_id(), &self.local_presence(state, false)), sender, from));
        }
        let was_in_voice = previous.as_ref().is_some_and(|p| p.in_any_voice());
        if presence.in_any_voice() != was_in_voice {
            if presence.in_any_voice() {
                events.push(RoomEvent::PeerJoinedVoice(peer.clone()));
            } else if previous.is_some() {
                events.push(RoomEvent::PeerLeftVoice(peer.clone()));
            }
        }
        self.voice_presence(state, sender, previous.as_ref(), &presence, events);
        if presence.live() && previous.as_ref().is_some_and(|p| !p.live()) {
            events.push(RoomEvent::PeerWentLive(peer.clone()));
        }
        if let Some(avatar) = &presence.avatar {
            self.maybe_fetch(state, avatar, now, &[sender]);
        }
        // Só interessa a quem está na mesma chamada (é lá que ela aparece).
        if let Some(preview) = presence.live_preview.as_ref().filter(|_| state.in_voice && presence.live() && presence.in_any_voice()) {
            self.maybe_fetch(state, preview, now, &[sender]);
        }
        let changed = update.is_new
            || previous.as_ref().is_none_or(|p| presence_without_sequence(p) != presence_without_sequence(&presence));
        if changed {
            events.push(RoomEvent::PeersChanged);
        }
    }

    fn on_peer_gone(&self, state: &mut State, peer: RoomPeer, reason: &str, events: &mut Events) {
        log::info(&format!("Sala da rede: {} {reason}.", peer.presence.name));
        state.outbox.forget(peer.id);
        if state.control.typing.clear(peer.id) {
            events.push(RoomEvent::TypingChanged);
        }
        state.downloads.forget(peer.id, NetTime::from_unix_ms(now_ms()));
        self.voice_peer_gone(state, &peer, events);
        if peer.presence.in_any_voice() {
            events.push(RoomEvent::PeerLeftVoice(peer.clone()));
        }
        events.push(RoomEvent::PeerLeft(peer));
        events.push(RoomEvent::PeersChanged);
    }

    #[allow(clippy::too_many_arguments)]
    fn on_chat(
        &self, state: &mut State, sender: Uuid, mut message: RoomChatMessage, from: SocketAddr, now: i64, events: &mut Events,
        sends: &mut Sends,
    ) {
        if message.history {
            // Só aceita histórico de quem foi perguntado agora há pouco.
            if state.history_asked.get(&sender).is_none_or(|asked| now - asked > 15_000) {
                return;
            }
        } else {
            sends.push((packet::chat_ack(self.self_id(), message.author_id, message.message_id), sender, from));
            // (1.8.3) Quem está proibido de escrever (por enquete) não é lido; nem o que vai para um canal travado.
            if self.is_chat_muted(sender) || self.lock_blocks(sender, message.channel.as_deref()) {
                return;
            }
            if state.history.contains(message.author_id, message.message_id) {
                return;
            }
            if !self.slow_chat_allows(state, sender, now) {
                return;
            }
            if !state.chat_limit.try_take(sender, now) {
                return;
            }
            // A mensagem ao vivo é de quem mandou: o nome e o autor vêm da presença, não do pacote.
            let name = state.peers.touch(sender, from, now).map(|p| p.presence.name.clone());
            message.author_id = sender;
            if let Some(name) = name {
                message.author_name = name;
            }
            message.time_ms = clamp_time(message.time_ms, now);
        }
        // Só o histórico repassado é comparado com a hora da limpeza: o relógio de quem escreve ao vivo pode estar atrasado.
        if message.history && self.was_cleared(&message) {
            return;
        }
        if state.history.add(message.clone()).is_none() {
            return;
        }
        // Quem mandou a mensagem não está mais digitando.
        if !message.history && state.control.typing.clear(message.author_id) {
            events.push(RoomEvent::TypingChanged);
        }
        // A imagem vem de quem escreveu ou, se ele já saiu (histórico), de quem repassou a mensagem.
        let sources = [message.author_id, sender];
        let blobs: Vec<RoomBlobRef> = [
            message.image.as_ref().map(|i| i.blob()),
            message.voice.as_ref().map(|v| v.blob()),
            message.sticker.as_ref().map(|s| s.blob()),
        ]
        .into_iter()
        .flatten()
        .collect();
        for blob in blobs {
            self.maybe_fetch(state, &blob, now, &sources);
        }
        events.push(RoomEvent::MessageReceived(message));
    }

    /// Quem acabou de abrir pede as mensagens recentes (de todos os canais; só do "geral" para as versões antigas).
    fn on_history_request(&self, state: &mut State, sender: Uuid, from: SocketAddr, now: i64, sends: &mut Sends) {
        // Pelo servidor, quem guarda e manda o histórico é o servidor.
        if self.server_end_point().is_some() {
            return;
        }
        let Some(channels) = state.peers.find(sender).map(|p| p.presence.supports_channels()) else { return };
        if !state.history_limit.try_take(sender, now) {
            return;
        }
        let matching: Vec<&RoomChatMessage> = state.history.all().iter().filter(|m| channels || m.in_default_channel()).collect();
        let take = if channels { 80 } else { 40 };
        for message in &matching[matching.len().saturating_sub(take)..] {
            let mut copy = (*message).clone();
            copy.history = true;
            sends.push((packet::chat(self.self_id(), &copy), sender, from));
        }
    }

    fn fetch_blob_locked(&self, state: &mut State, blob: &RoomBlobRef, sources: &[Uuid]) {
        if self.options.has_blob.as_ref().is_none_or(|has| has(&blob.id)) || self.stopped() {
            return;
        }
        let sources: Vec<Uuid> = sources.iter().copied().filter(|s| *s != self.self_id()).collect();
        if state.downloads.start(&blob.id, blob.size, &sources, NetTime::from_unix_ms(now_ms())) {
            log::debug(&format!("Sala da rede: baixando o arquivo {} ({:.1} KB).", blob.id, blob.size as f64 / 1024.0));
        }
    }

    /// Baixa se ainda não tem e não tentou há pouco (uma foto que não veio é tentada de novo a cada 30 s).
    fn maybe_fetch(&self, state: &mut State, blob: &RoomBlobRef, now: i64, sources: &[Uuid]) {
        if state.downloads.is_active(&blob.id) {
            return;
        }
        if state.blob_tried.get(&blob.id).is_some_and(|tried| now - tried < 30_000) {
            return;
        }
        if self.options.has_blob.as_ref().is_none_or(|has| has(&blob.id)) {
            return;
        }
        if state.blob_tried.len() > 512 {
            state.blob_tried.clear();
        }
        state.blob_tried.insert(blob.id.clone(), now);
        self.fetch_blob_locked(state, blob, sources);
    }

    /// Alguém pediu um arquivo: só responde a quem está na sala, pelo endereço em que ele está, e com limite.
    fn on_blob_request(&self, state: &mut State, sender: Uuid, id: &str, missing: &[i32], from: SocketAddr, now: i64) -> Option<Upload> {
        let peer = state.peers.find(sender)?;
        if (peer.end_point.ip() != from.ip() && peer.direct_end_point().is_none_or(|direct| direct.ip() != from.ip())) || !state.blob_limit.try_take(sender, now) {
            return None;
        }
        let hash = blob::parse_id(Some(id))?;
        let data = self.options.blob_source.as_ref().and_then(|source| source(id))?;
        if data.is_empty() || data.len() > blob::MAX_IMAGE_BYTES as usize {
            return None;
        }
        if !state.uploading.insert((sender, id.to_string())) {
            return None;
        }
        let count = blob::chunk_count(data.len() as i32);
        let indexes: Vec<i32> = if missing.is_empty() {
            (0..count).collect()
        } else {
            let mut seen = Vec::new();
            for index in missing.iter().copied().filter(|i| *i < count) {
                if !seen.contains(&index) {
                    seen.push(index);
                }
            }
            seen
        };
        Some(Upload { sender, id: id.to_string(), hash, data, indexes, to: from })
    }

    /// Manda os pedaços pedidos em lotes, no máximo três envios de uma vez (sem encher a fila da rede).
    fn upload(self: &Arc<Self>, upload: Upload) {
        let inner = self.clone();
        std::thread::spawn(move || {
            {
                let (count, wake) = &inner.uploads;
                let mut count = lock(count);
                while *count >= UPLOAD_SLOTS && !inner.stopped() {
                    count = wake.wait_timeout(count, Duration::from_millis(200)).unwrap_or_else(PoisonError::into_inner).0;
                }
                *count += 1;
            }
            for (i, index) in upload.indexes.iter().enumerate() {
                if inner.stopped() {
                    break;
                }
                if let Some(data) = packet::blob_chunk(inner.self_id(), &upload.hash, &upload.data, *index) {
                    inner.send_to(&data, upload.sender, upload.to);
                }
                if i % 24 == 23 {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            {
                let (count, wake) = &inner.uploads;
                *lock(count) -= 1;
                wake.notify_one();
            }
            lock(&inner.state).uploading.remove(&(upload.sender, upload.id));
        });
    }
}

struct Upload {
    sender: Uuid,
    id: String,
    hash: [u8; blob::ID_BYTES],
    data: Vec<u8>,
    indexes: Vec<i32>,
    to: SocketAddr,
}
