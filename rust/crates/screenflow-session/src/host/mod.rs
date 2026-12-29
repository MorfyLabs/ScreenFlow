//! Quem transmite (`HostSession.cs`): aceita quem assiste pelo canal TCP, captura e codifica a tela (ou a câmera) uma vez
//! só e manda o mesmo vídeo, cifrado para cada pessoa, por UDP. No modo festa de música não há vídeo: só o som do PC em
//! qualidade de música, com redundância. Com "câmera junto", a câmera vai numa segunda faixa de vídeo.
//!
//! As threads: uma por conexão (handshake e mensagens de quem assiste), o pipeline de vídeo, o da câmera, o ritmo de
//! envio, as estatísticas (1 s), o anúncio na rede, o dreno do UDP e, com servidor, a conexão com ele.

mod pacer;
mod pipeline;
mod publish;
mod relayed;
mod viewer;

use crate::discovery::DiscoveryAnnouncer;
use crate::media::{AudioSource, CameraOverlay, MediaBackend};
use crate::{tick_ms, Signal, DISPLAY_VERSION};
use pacer::Pacer;
use screenflow_control::area::RemoteInputArea;
use screenflow_control::gate::RemoteControlScope;
use screenflow_control::host::{GrantOutcome, RemoteControlHost};
use screenflow_control::requests::RemoteControlRequest;
use screenflow_media::adaptive::{AdaptiveBitrateController, StreamTarget};
use screenflow_media::aggregator::LinkAggregator;
use screenflow_media::audio::AudioProfile;
use screenflow_media::display::{self, CaptureTarget, DisplayMonitor};
use screenflow_media::layout::CaptureArea;
use screenflow_media::quality::{self, Resolution, VideoCodec};
use screenflow_media::app_audio::CaptureKind;
use screenflow_net::gate::{ConnectionGate, FailureThrottle};
use screenflow_net::sender::MediaSender;
use screenflow_protocol::clock::{now_us, RateMeter};
use screenflow_protocol::control::{
    AudioApps, Bye, ControlGrant, Rumble, ControlMessage, MediaCommandResult, MediaState, RemoteState, StreamConfig, StreamMode,
};
use screenflow_protocol::discovery::{DiscoveryAnnouncement, APP_NAME};
use screenflow_protocol::media::MediaPacketType;
use screenflow_protocol::modes;
use screenflow_protocol::remote;
use screenflow_protocol::retransmit::RetransmitCache;
use screenflow_room::log;
use screenflow_security::signer::SpaceSigner;
use screenflow_security::PROTOCOL_VERSION;
use screenflow_settings::auto_config::EncoderInfo;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;
use uuid::Uuid;
use viewer::RemoteViewer;

pub use viewer::{AUTH_TIMEOUT, HANDSHAKE_TIMEOUT, MAX_WAITING_APPROVAL_PER_ADDRESS};

/// Transmitir também pelo servidor ScreenFlow (1.4.1): uma cópia só vai para o servidor e ele manda para quem assiste por
/// ele. O id é o da pessoa na sala. A senha do servidor vale no lugar do PIN e da aprovação para quem entra por ele.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerPublish {
    pub host: String,
    pub port: u16,
    pub password: Option<String>,
    pub stream_id: Uuid,
}

/// Confere quem assiste numa transmissão só para membros (id e chave de assinatura, já conferida): `None` se pode,
/// senão o motivo da recusa.
pub type MemberGate = Arc<dyn Fn(Uuid, &[u8]) -> Option<String> + Send + Sync>;

/// (2.0.3) De quem é uma chave, para o controle pelo servidor: a pessoa (e o nome dela) que este PC já conhece por
/// aquela chave, ou `None`.
pub type RemoteIdentity = Arc<dyn Fn(&[u8]) -> Option<(Uuid, String)> + Send + Sync>;

#[derive(Clone)]
pub struct HostOptions {
    pub device_name: String,
    pub bind_address: IpAddr,
    pub broadcast_address: IpAddr,
    pub media_port: u16,
    pub control_port: u16,
    pub discovery_port: u16,
    pub pin: Option<String>,
    /// Cifra os quadros de ponta a ponta (as transmissões de um servidor).
    pub seal: Option<screenflow_security::frame_seal::FrameSeal>,
    pub approve_each_viewer: bool,
    pub max_viewers: i32,
    pub target: CaptureTarget,
    pub monitor: Option<DisplayMonitor>,
    pub resolution: Resolution,
    pub fps: i32,
    /// 0: o bitrate da qualidade escolhida.
    pub bitrate_kbps: i32,
    pub preferred_codec: Option<VideoCodec>,
    pub preferred_encoder: Option<String>,
    pub encoders: Vec<EncoderInfo>,
    pub audio_enabled: bool,
    pub audio_bitrate_kbps: i32,
    pub adaptive: bool,
    pub fec_group_size: i32,
    pub upload_mbps: f64,
    pub mode: StreamMode,
    pub music_bitrate_kbps: i32,
    pub overlay_camera: Option<CameraOverlay>,
    pub area: Option<CaptureArea>,
    pub server: Option<ServerPublish>,
    /// (1.4.1) PCs que recebem o anúncio direto (os da sala no Tailscale).
    pub announce_to: Option<crate::discovery::DirectTargets>,
    /// (1.6.0) Os outros IPs deste PC em que a transmissão também atende.
    pub extra_bind_addresses: Vec<IpAddr>,
    /// (1.6.0) A transmissão é só para quem está num servidor: entra na prova do PIN.
    pub server_access: Option<String>,
    pub member_gate: Option<MemberGate>,
    pub remote_identity: Option<RemoteIdentity>,
}

impl HostOptions {
    /// As opções de sempre para uma transmissão da tela.
    pub fn new(device_name: &str, bind_address: IpAddr, target: CaptureTarget, encoders: Vec<EncoderInfo>) -> Self {
        Self {
            device_name: device_name.into(),
            bind_address,
            broadcast_address: IpAddr::V4(Ipv4Addr::BROADCAST),
            media_port: 47800,
            control_port: 47801,
            discovery_port: 47802,
            pin: None,
            seal: None,
            approve_each_viewer: false,
            max_viewers: 10,
            target,
            monitor: None,
            resolution: Resolution::p1080(),
            fps: 60,
            bitrate_kbps: 0,
            preferred_codec: None,
            preferred_encoder: None,
            encoders,
            audio_enabled: false,
            audio_bitrate_kbps: 128,
            adaptive: true,
            fec_group_size: 10,
            upload_mbps: 0.0,
            mode: StreamMode::Screen,
            music_bitrate_kbps: 256,
            overlay_camera: None,
            area: None,
            server: None,
            announce_to: None,
            extra_bind_addresses: Vec::new(),
            server_access: None,
            member_gate: None,
            remote_identity: None,
        }
    }
}

/// Como está a transmissão pelo servidor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ServerLinkState {
    #[default]
    Off,
    Connecting,
    Live,
    NeedsPassword,
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerState {
    Authenticating = 0,
    WaitingApproval = 1,
    Streaming = 2,
}

/// Uma linha da lista de quem assiste. `is_server`: é o servidor ScreenFlow, por onde `audience` pessoas assistem.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewerInfo {
    pub id: Uuid,
    pub name: String,
    pub address: String,
    pub state: ViewerState,
    pub round_trip_ms: f64,
    pub loss_rate: f64,
    pub received_mbps: f64,
    pub latency_ms: f64,
    pub is_server: bool,
    pub audience: i32,
    pub audience_names: Vec<String>,
    /// (1.6.0) Quem é a pessoa no servidor, com a assinatura conferida.
    pub member: Option<Uuid>,
}

impl ViewerInfo {
    /// Quantas pessoas esta linha representa (o servidor conta quem assiste por ele).
    pub fn people(&self) -> i32 {
        if self.is_server { self.audience } else { 1 }
    }
}

/// O que a tela Transmissão mostra (a cada segundo).
#[derive(Clone, Debug, PartialEq)]
pub struct HostStatistics {
    pub viewers: i32,
    pub encode_fps: f64,
    pub bitrate_mbps: f64,
    pub upload_mbps: f64,
    pub encoder: String,
    pub capture: String,
    pub target: StreamTarget,
    pub reason: String,
    pub mode: StreamMode,
    pub audio_kbps: f64,
    /// A câmera que vai junto ("1280×720 · 30 FPS · 2,1 Mbps"), o problema dela, ou vazio.
    pub camera: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalRequest {
    pub id: Uuid,
    pub name: String,
    pub address: String,
}

/// Um pedido de quem assiste (qualidade, comando de mídia ou apps no som), já conferido contra o que foi oferecido. Pelo
/// servidor, o nome é o de quem pediu.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteRequest {
    pub viewer_id: Uuid,
    pub viewer_name: String,
    pub message: ControlMessage,
}

/// O que acontece na transmissão. Chamado fora da thread da interface.
#[derive(Clone, Debug, PartialEq)]
pub enum HostEvent {
    Status(String),
    /// A captura se perdeu de vez (janela fechada, monitor desligado): quem assiste já foi avisado e o pipeline parou.
    CaptureLost(String),
    ViewersChanged,
    Statistics(HostStatistics),
    BandwidthMeasured { name: String, mbps: f64 },
    RemoteRequested(RemoteRequest),
    /// Uma pessoa pediu para controlar o PC. É só um pedido: nada é liberado até o host aceitar.
    ControlRequested(RemoteControlRequest),
    ServerChanged,
}

pub type EventSink = Arc<dyn Fn(HostEvent) + Send + Sync>;

/// Decide se alguém que espera aprovação entra. A resposta vai pelo canal; sem resposta em 2 min, não entra.
pub type ApprovalHandler = Arc<dyn Fn(ApprovalRequest, std::sync::mpsc::Sender<bool>) + Send + Sync>;

/// O codec, o encoder e a qualidade (o `_configGate` do C#).
struct Config {
    profile: StreamTarget,
    target: StreamTarget,
    codec: VideoCodec,
    encoder_name: String,
    adaptive: Option<AdaptiveBitrateController>,
    reason: String,
}

#[derive(Default)]
struct ServerLink {
    state: ServerLinkState,
    status: String,
    name: Option<String>,
    sender: Option<Arc<MediaSender>>,
    socket: Option<Arc<UdpSocket>>,
    /// A conexão de controle com o servidor (para a parada não esperar o handshake dela).
    conn: Option<Arc<screenflow_net::conn::Conn>>,
}

#[derive(Default)]
struct Published {
    remote: RemoteState,
    media: MediaState,
    media_at_ms: i64,
    apps: AudioApps,
}

pub(crate) struct Inner {
    options: RwLock<Arc<HostOptions>>,
    capture_area: Mutex<(u64, Arc<CaptureArea>)>,
    backend: Arc<dyn MediaBackend>,
    events: EventSink,
    viewers: Mutex<HashMap<Uuid, Arc<RemoteViewer>>>,
    failures: FailureThrottle,
    handshakes: ConnectionGate,
    stopping: AtomicBool,
    retransmit: Mutex<RetransmitCache>,
    camera_retransmit: Mutex<RetransmitCache>,
    wake: Signal,
    camera_wake: Signal,
    camera_frames: RateMeter,
    camera_bytes: RateMeter,
    encoded_frames: RateMeter,
    encoded_bytes: RateMeter,
    audio_bytes: RateMeter,
    audio_profile: AudioProfile,
    sender: Mutex<Option<Arc<MediaSender>>>,
    pacer: Mutex<Option<Arc<Pacer>>>,
    keyframe_requested: AtomicBool,
    camera_keyframe_requested: AtomicBool,
    camera_problem: Mutex<Option<String>>,
    camera_format: Mutex<String>,
    camera_kbps: AtomicI32,
    config: Mutex<Config>,
    links: LinkAggregator,
    capture_backend: Mutex<String>,
    source_size: Mutex<(i32, i32)>,
    server: Mutex<ServerLink>,
    remote_input: RwLock<Option<Arc<RemoteControlHost>>>,
    relayed: relayed::Shared,
    published: Mutex<Published>,
    adaptive_paused_until_ms: AtomicI64,
    self_view_token: String,
    identity: Option<Arc<SpaceSigner>>,
    approval: RwLock<Option<ApprovalHandler>>,
    farewell: Mutex<Bye>,
    listening: Mutex<Vec<SocketAddr>>,
    /// As portas abertas de verdade (mídia, controle): as das opções, ou as que o sistema deu para a porta 0.
    ports: Mutex<(u16, u16)>,
    audio: Mutex<Option<Box<dyn AudioSource>>>,
    audio_sequence: Mutex<(u32, Vec<u8>)>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// A sessão de quem transmite. Solta (ou [`HostSession::stop`]), avisa quem assiste e libera tudo.
pub struct HostSession {
    inner: Arc<Inner>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    announcer: Mutex<Option<DiscoveryAnnouncer>>,
    performance: Mutex<Option<Box<dyn std::any::Any + Send>>>,
    started: AtomicBool,
}

impl HostSession {
    /// `identity`: a chave persistente deste PC, que assina o Challenge para quem pede ("host-auth-v1"). Nada: o
    /// Challenge vai sem assinatura, como nas versões antigas. `self_view_token`: a chave para quem transmite assistir a
    /// própria tela (nada: uma nova).
    pub fn new(options: HostOptions, backend: Arc<dyn MediaBackend>, events: EventSink, identity: Option<Arc<SpaceSigner>>, self_view_token: Option<String>) -> Self {
        let codec = options.preferred_codec.unwrap_or(VideoCodec::Hevc);
        let bitrate = if options.bitrate_kbps > 0 { options.bitrate_kbps } else { quality::target_bitrate_kbps(&options.resolution, options.fps, codec) };
        let profile = StreamTarget { bitrate_kbps: bitrate, fps: options.fps, resolution: options.resolution.clone() };
        let audio_profile = AudioProfile::for_mode(options.mode, options.audio_bitrate_kbps, options.music_bitrate_kbps);
        let camera_kbps = match (&options.overlay_camera, options.mode) {
            (Some(camera), StreamMode::Screen) => quality::camera_overlay_bitrate_kbps(camera.width, camera.height, camera.fps, codec),
            _ => 0,
        };
        let area = Arc::new(options.area.clone().unwrap_or_default());
        let source_size = (options.target.width, options.target.height);
        let token = self_view_token.unwrap_or_else(random_hex::<16>);
        let inner = Inner {
            options: RwLock::new(Arc::new(options)),
            capture_area: Mutex::new((0, area)),
            backend,
            events,
            viewers: Mutex::new(HashMap::new()),
            failures: FailureThrottle::default(),
            handshakes: ConnectionGate::default(),
            stopping: AtomicBool::new(false),
            // ~1,5 s a 165 FPS e mais de 4 s a 60 FPS: cobre o prazo de remontagem de quem assiste com folga.
            retransmit: Mutex::new(RetransmitCache::new(256, MediaPacketType::Video)),
            camera_retransmit: Mutex::new(RetransmitCache::new(96, MediaPacketType::CameraVideo)),
            wake: Signal::new(),
            camera_wake: Signal::new(),
            camera_frames: RateMeter::default(),
            camera_bytes: RateMeter::default(),
            encoded_frames: RateMeter::default(),
            encoded_bytes: RateMeter::default(),
            audio_bytes: RateMeter::default(),
            audio_profile,
            sender: Mutex::new(None),
            pacer: Mutex::new(None),
            keyframe_requested: AtomicBool::new(false),
            camera_keyframe_requested: AtomicBool::new(false),
            camera_problem: Mutex::new(None),
            camera_format: Mutex::new(String::new()),
            camera_kbps: AtomicI32::new(camera_kbps),
            config: Mutex::new(Config {
                target: profile.clone(),
                profile,
                codec: VideoCodec::H264,
                encoder_name: String::new(),
                adaptive: None,
                reason: "perfil escolhido".into(),
            }),
            links: LinkAggregator::new(),
            capture_backend: Mutex::new(String::new()),
            source_size: Mutex::new(source_size),
            server: Mutex::new(ServerLink::default()),
            remote_input: RwLock::new(None),
            relayed: Default::default(),
            published: Mutex::new(Published::default()),
            adaptive_paused_until_ms: AtomicI64::new(0),
            self_view_token: token,
            identity,
            approval: RwLock::new(None),
            farewell: Mutex::new(Bye {
                reason: "O host encerrou a transmissão.".into(),
                code: Some(Bye::ENDED.into()),
                resume_seconds: Bye::ENDED_RESUME_SECONDS,
                next_mode: None,
            }),
            listening: Mutex::new(Vec::new()),
            ports: Mutex::new((0, 0)),
            audio: Mutex::new(None),
            audio_sequence: Mutex::new((0, Vec::new())),
        };
        Self { inner: Arc::new(inner), threads: Mutex::new(Vec::new()), announcer: Mutex::new(None), performance: Mutex::new(None), started: AtomicBool::new(false) }
    }

    pub fn options(&self) -> Arc<HostOptions> {
        self.inner.options()
    }

    pub fn mode(&self) -> StreamMode {
        self.inner.options().mode
    }

    pub fn has_video(&self) -> bool {
        self.inner.has_video()
    }

    pub fn audio_enabled(&self) -> bool {
        self.inner.audio_enabled()
    }

    /// A câmera vai junto com a tela (modo tela com "câmera junto" ligado).
    pub fn has_camera_overlay(&self) -> bool {
        self.inner.has_camera_overlay()
    }

    /// O que vai para quem assiste, em poucas palavras: "tela, câmera e áudio".
    pub fn summary(&self) -> String {
        modes::summary(self.mode(), self.audio_enabled(), self.has_camera_overlay())
    }

    pub fn audio_profile(&self) -> AudioProfile {
        self.inner.audio_profile
    }

    pub fn audio_description(&self) -> Option<String> {
        lock(&self.inner.audio).as_ref().map(|a| a.description())
    }

    /// (1.7.2) A chave para quem transmite assistir a própria tela (só vale numa conexão do próprio PC).
    pub fn self_view_token(&self) -> &str {
        &self.inner.self_view_token
    }

    pub fn set_approval_handler(&self, handler: Option<ApprovalHandler>) {
        *self.inner.approval.write().unwrap_or_else(|e| e.into_inner()) = handler;
    }

    /// Quem assiste, o servidor primeiro e depois por nome (quem vê a própria tela não aparece).
    pub fn viewers(&self) -> Vec<ViewerInfo> {
        let mut list: Vec<ViewerInfo> = self.inner.viewer_list().iter().filter(|v| !v.is_self).map(|v| v.info()).collect();
        list.sort_by(|a, b| b.is_server.cmp(&a.is_server).then_with(|| a.name.cmp(&b.name)));
        list
    }

    /// Quantas pessoas estão assistindo: as diretas e as que assistem pelo servidor.
    pub fn watching_count(&self) -> i32 {
        self.inner.watching_count()
    }

    pub fn server_state(&self) -> ServerLinkState {
        lock(&self.inner.server).state
    }

    /// Uma frase sobre a transmissão pelo servidor, ou vazio sem servidor.
    pub fn server_status(&self) -> String {
        lock(&self.inner.server).status.clone()
    }

    pub fn server_name(&self) -> Option<String> {
        lock(&self.inner.server).name.clone()
    }

    pub fn capture_area(&self) -> CaptureArea {
        (*lock(&self.inner.capture_area).1).clone()
    }

    /// Troca o cursor, a região ou as áreas tapadas ao vivo: a captura é refeita no próximo quadro.
    pub fn set_capture_area(&self, area: CaptureArea) {
        {
            let mut current = lock(&self.inner.capture_area);
            *current = (current.0 + 1, Arc::new(area));
        }
        self.inner.wake.set();
    }

    /// Alguém assistindo tem os controles de quem assiste (1.2.0 ou mais nova).
    pub fn has_remote_viewers(&self) -> bool {
        self.inner.viewer_list().iter().any(|v| v.state() == ViewerState::Streaming && v.remote)
    }

    /// Todos os IPs em que a transmissão atende (o principal primeiro).
    pub fn listening_addresses(&self) -> Vec<SocketAddr> {
        lock(&self.inner.listening).clone()
    }

    /// A despedida que vai para quem assiste quando a transmissão acaba (por padrão, o host encerrou e pode começar outra).
    pub fn set_farewell(&self, farewell: Bye) {
        *lock(&self.inner.farewell) = farewell;
    }

    // ───────────────────────── Controle remoto do PC (1.6.0) ─────────────────────────

    /// O controle remoto de quem transmite (nada: o app não liga o recurso). Nada é liberado ao ligar.
    pub fn set_remote_input(&self, control: Option<Arc<RemoteControlHost>>) {
        if let Some(control) = &control {
            // (2.0.3) O jogo vibrou o controle virtual: volta para o controle que a pessoa tem na mão.
            let inner = Arc::downgrade(&self.inner);
            control.on_rumble(move |viewer_id, large, small| {
                let Some(inner) = inner.upgrade() else { return };
                let rumble = ControlMessage::Rumble(Rumble { large, small });
                if let Some(viewer) = inner.viewer(viewer_id).filter(|v| v.rumble) {
                    viewer.send(&rumble);
                }
                relayed::send_to(&inner, viewer_id, &rumble);
            });
        }
        *self.inner.remote_input.write().unwrap_or_else(|e| e.into_inner()) = control;
    }

    pub fn remote_input(&self) -> Option<Arc<RemoteControlHost>> {
        self.inner.remote_input()
    }

    /// Libera (ou muda) o controle de uma pessoa: vale exatamente `scope`. Só para quem está assistindo de verdade,
    /// direto e com um app que entende o recurso. `expires_at_ms`: prazo no relógio de [`tick_ms`].
    pub fn grant_control(&self, viewer_id: Uuid, scope: RemoteControlScope, expires_at_ms: Option<i64>) -> Option<GrantOutcome> {
        if let Some((name, member)) = relayed::find(&self.inner, viewer_id) {
            let outcome = self.inner.remote_input()?.grant(viewer_id, &name, scope, member, expires_at_ms);
            self.inner.tell_relayed(viewer_id, outcome);
            return Some(outcome);
        }
        let (control, viewer) = self.inner.controllable(viewer_id)?;
        let outcome = control.grant(viewer_id, &viewer.name, scope, viewer.member, expires_at_ms);
        self.inner.send_grant_outcome(&control, &viewer, outcome);
        Some(outcome)
    }

    /// (1.7.7) Liga ou desliga só o controle de jogo de uma pessoa.
    pub fn set_gamepad_control(&self, viewer_id: Uuid, enabled: bool) -> Option<GrantOutcome> {
        if let Some((name, member)) = relayed::find(&self.inner, viewer_id) {
            let outcome = self.inner.remote_input()?.set_gamepad(viewer_id, &name, enabled, member);
            self.inner.tell_relayed(viewer_id, outcome);
            return Some(outcome);
        }
        let (control, viewer) = self.inner.controllable(viewer_id)?;
        let outcome = control.set_gamepad(viewer_id, &viewer.name, enabled, viewer.member);
        self.inner.send_grant_outcome(&control, &viewer, outcome);
        Some(outcome)
    }

    /// Corta o mouse e o teclado de uma pessoa (com `include_gamepad`, o controle de jogo também).
    pub fn revoke_control(&self, viewer_id: Uuid, include_gamepad: bool) {
        let control = self.inner.remote_input();
        if let Some(control) = &control {
            control.revoke(viewer_id, include_gamepad);
        }
        if let Some(viewer) = self.inner.viewer(viewer_id).filter(|v| v.remote_input) {
            let scope = control.map_or(RemoteControlScope::NONE, |c| c.scope_of(viewer_id));
            viewer.send(&grant_message(scope, None));
        }
        relayed::tell(&self.inner, Some(viewer_id), None);
    }

    /// (Segurança) Quem transmite recusou o pedido desta pessoa: ela fica sabendo (o que já estava liberado não muda).
    pub fn deny_control(&self, viewer_id: Uuid) {
        if let Some(viewer) = self.inner.viewer(viewer_id).filter(|v| v.remote_input && !v.is_server && !v.is_self) {
            let scope = self.inner.remote_input().map_or(RemoteControlScope::NONE, |c| c.scope_of(viewer_id));
            viewer.send(&grant_message(scope, Some(ControlGrant::NOTE_DENIED)));
        }
        relayed::tell(&self.inner, Some(viewer_id), Some(ControlGrant::NOTE_DENIED));
    }

    /// Corta o controle de todo mundo (tecla de pânico), até o controle de jogo.
    pub fn revoke_all_control(&self) {
        let control = self.inner.remote_input();
        if let Some(control) = &control {
            control.revoke_all();
        }
        for viewer in self.inner.viewer_list().iter().filter(|v| v.remote_input) {
            let scope = control.as_ref().map_or(RemoteControlScope::NONE, |c| c.scope_of(viewer.id));
            viewer.send(&grant_message(scope, None));
        }
        relayed::tell(&self.inner, None, None);
    }

    /// (2.0.3) Quem abriu o controle pelo servidor (assiste por ele).
    pub fn relayed_viewers(&self) -> Vec<ViewerInfo> {
        relayed::viewers(&self.inner)
    }

    /// (1.6.0, segurança) Onde o mouse do controle remoto pode andar agora. Nada fora da transmissão de tela.
    pub fn input_area(&self) -> Option<RemoteInputArea> {
        let options = self.inner.options();
        if options.mode != StreamMode::Screen {
            return None;
        }
        let area = lock(&self.inner.capture_area).1.clone();
        self.inner.backend.input_area(&options.target, options.monitor.as_ref(), &area)
    }

    // ───────────────────────── Controles de quem assiste (1.2.0) ─────────────────────────

    /// O que quem assiste pode fazer e as qualidades que pode pedir. Vai na hora para quem está assistindo.
    pub fn publish_remote_state(&self, state: RemoteState) {
        lock(&self.inner.published).remote = state.clone();
        self.inner.send_to_remote_viewers(&ControlMessage::RemoteState(state));
    }

    /// O que está tocando agora (ou um `MediaState` vazio).
    pub fn publish_media(&self, media: MediaState) {
        let trimmed = remote::trim(&media);
        {
            let mut published = lock(&self.inner.published);
            published.media = trimmed.clone();
            published.media_at_ms = tick_ms();
        }
        self.inner.send_to_remote_viewers(&ControlMessage::MediaState(trimmed));
    }

    /// Os apps com som e quais ficam fora da transmissão.
    pub fn publish_audio_apps(&self, mut apps: AudioApps) {
        apps.apps.truncate(remote::MAX_APPS);
        lock(&self.inner.published).apps = apps.clone();
        self.inner.send_to_remote_viewers(&ControlMessage::AudioApps(apps));
    }

    pub fn published_audio_apps(&self) -> AudioApps {
        lock(&self.inner.published).apps.clone()
    }

    /// Conta a quem pediu como o comando de mídia terminou (só para quem entende, 1.4.0).
    pub fn send_media_result(&self, viewer_id: Uuid, result: MediaCommandResult) {
        if result.request_id == 0 {
            return;
        }
        if let Some(viewer) = self.inner.viewer(viewer_id).filter(|v| v.state() == ViewerState::Streaming && v.supports_media_seek) {
            viewer.send(&ControlMessage::MediaCommandResult(result));
        }
    }

    // ───────────────────────── Ciclo de vida ─────────────────────────

    /// Abre as portas, anuncia na rede e liga o que vai junto. Erro: a porta de controle ou a de mídia não abriu.
    pub fn start(&self) -> std::io::Result<()> {
        // A lista de threads fica presa durante o início: dois `start` ao mesmo tempo não abrem as portas duas vezes.
        let mut threads = lock(&self.threads);
        if self.started.load(Ordering::SeqCst) || self.inner.stopping.load(Ordering::SeqCst) {
            return Ok(());
        }
        let inner = &self.inner;
        let options = inner.options();
        let extras: Vec<IpAddr> = {
            let mut list = Vec::new();
            for address in &options.extra_bind_addresses {
                if address.is_ipv4() && *address != options.bind_address && !address.is_unspecified() && !list.contains(address) {
                    list.push(*address);
                }
            }
            list
        };
        // (1.6.0) Atendendo em mais de uma rede, a mídia sai por um socket em todas: o Windows escolhe a rede de cada um.
        let media_bind = if extras.is_empty() { options.bind_address } else { IpAddr::V4(Ipv4Addr::UNSPECIFIED) };
        // Tudo o que pode falhar vem antes de qualquer coisa ligada: um erro aqui não deixa nada pela metade.
        // Ao trocar de modo, a transmissão anterior pode levar um instante para soltar as portas: espera um pouco.
        let udp = Arc::new(when_free(|| screenflow_net::media_socket::create_udp(media_bind, options.media_port))?);
        let media_port = udp.local_addr()?.port();
        let listener = when_free(|| TcpListener::bind(SocketAddr::new(options.bind_address, options.control_port)))?;
        let main = listener.local_addr()?;
        let mut listening = vec![main];
        let mut listeners = vec![listener];
        for extra in extras {
            let bound = TcpListener::bind(SocketAddr::new(extra, main.port())).and_then(|l| l.local_addr().map(|a| (l, a)));
            match bound {
                Ok((listener, address)) => {
                    listening.push(address);
                    listeners.push(listener);
                }
                Err(error) => log::warn(&format!("Não deu para atender também em {extra}: {error}")),
            }
        }
        self.started.store(true, Ordering::SeqCst);
        *lock(&inner.ports) = (media_port, main.port());
        *lock(&inner.listening) = listening.clone();
        let sender = Arc::new(MediaSender::new(udp.clone()));
        *lock(&inner.sender) = Some(sender.clone());
        *lock(&self.performance) = Some(inner.backend.performance());
        let pacer = Pacer::start(sender, inner.pacing_rate());
        *lock(&inner.pacer) = Some(pacer);

        for listener in listeners {
            let inner = inner.clone();
            threads.push(spawn("ScreenFlow host: conexões", move || viewer::accept_loop(&inner, &listener)));
        }
        // (1.6.0) Só para membros: nada de anúncio aberto na rede.
        if options.server_access.is_none() {
            let weak = Arc::downgrade(inner);
            let extra_addresses: Vec<String> = listening.iter().skip(1).map(|a| a.ip().to_string()).collect();
            let fallback = inner.announcement(&extra_addresses);
            let snapshot: crate::discovery::Snapshot = Arc::new(move || match weak.upgrade() {
                Some(inner) => inner.announcement(&extra_addresses),
                None => fallback.clone(),
            });
            *lock(&self.announcer) = Some(DiscoveryAnnouncer::start(
                options.bind_address,
                options.broadcast_address,
                options.discovery_port,
                snapshot,
                options.announce_to.clone(),
            ));
        }
        {
            let inner = inner.clone();
            threads.push(spawn("ScreenFlow host: dreno UDP", move || drain_udp(&inner, &udp)));
        }
        if inner.has_video() {
            let inner = inner.clone();
            threads.push(spawn("ScreenFlow pipeline", move || pipeline::video_loop(&inner)));
        }
        if inner.has_camera_overlay() {
            let inner = inner.clone();
            threads.push(spawn("ScreenFlow câmera junto", move || pipeline::camera_loop(&inner)));
        }
        pipeline::start_audio(inner);
        {
            let inner = inner.clone();
            threads.push(spawn("ScreenFlow host: estatísticas", move || stats_loop(&inner)));
        }
        if options.server.is_some() {
            let inner = inner.clone();
            threads.push(spawn("ScreenFlow host: servidor", move || publish::publish_loop(&inner)));
        }
        let profile = lock(&inner.config).profile.clone();
        log::info(&format!(
            "Host iniciado em {} (controle TCP {}, mídia UDP {}), modo {}, {}{}",
            options.bind_address,
            main.port(),
            media_port,
            options.mode.name(),
            if inner.has_video() { format!("perfil {profile}") } else { format!("áudio {} kbps", inner.audio_profile.bitrate_kbps) },
            match (&options.overlay_camera, inner.has_camera_overlay()) {
                (Some(camera), true) => format!(", câmera junto ({})", camera.name),
                _ => String::new(),
            }
        ));
        inner.status(format!("Transmitindo em {}. Aguardando viewers.", options.bind_address));
        Ok(())
    }

    /// Confere de novo quem assiste numa transmissão só para membros (os cargos mudaram). Quantos saíram.
    pub fn recheck_members(&self) -> usize {
        let Some(gate) = self.inner.options().member_gate.clone() else { return 0 };
        let mut removed = 0;
        for viewer in self.inner.viewer_list() {
            let (Some(member), Some(key)) = (viewer.member, viewer.member_key.as_ref()) else { continue };
            let Some(refusal) = gate(member, key) else { continue };
            log::warn(&format!("{} saiu da transmissão só para membros: {refusal}", viewer.name));
            viewer.kick(bye(&refusal, Bye::REMOVED, 0));
            removed += 1;
        }
        removed
    }

    pub fn kick(&self, id: Uuid) {
        if let Some(viewer) = self.inner.viewer(id) {
            viewer.kick(bye("O host removeu você da transmissão.", Bye::REMOVED, 0));
        }
    }

    /// Manda tráfego de teste para uma pessoa por alguns segundos. O resultado chega como
    /// [`HostEvent::BandwidthMeasured`].
    pub fn run_bandwidth_test(&self, id: Uuid, seconds: i32, target_mbps: i32) {
        viewer::run_bandwidth_test(&self.inner, id, seconds, target_mbps);
    }

    /// Troca a qualidade durante a transmissão: resolução, FPS e se ela se adapta à rede. Vale na hora (o encoder é
    /// refeito com um quadro-chave). O limite de quem assiste continua valendo. Falso se nada mudou.
    pub fn change_quality(&self, resolution: Resolution, fps: i32, adaptive: bool) -> bool {
        self.inner.change_quality(resolution, fps, adaptive)
    }

    /// A qualidade se adapta à rede (falso: fixa).
    pub fn adaptive_quality(&self) -> bool {
        self.inner.options().adaptive
    }

    /// O alvo de agora (resolução, FPS e bitrate).
    pub fn target(&self) -> StreamTarget {
        lock(&self.inner.config).target.clone()
    }

    /// O codec e o encoder escolhidos (vazio antes de alguém entrar).
    pub fn encoder(&self) -> (VideoCodec, String) {
        let config = lock(&self.inner.config);
        (config.codec, config.encoder_name.clone())
    }

    /// Avisa quem assiste, para tudo e libera as portas.
    pub fn stop(&self) {
        let inner = &self.inner;
        if inner.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        let farewell = ControlMessage::Bye(lock(&inner.farewell).clone());
        let viewers = inner.viewer_list();
        for viewer in &viewers {
            viewer.conn.send_then_close(&farewell);
        }
        // Até 300 ms para as despedidas saírem.
        let deadline = std::time::Instant::now() + Duration::from_millis(300);
        while std::time::Instant::now() < deadline && viewers.iter().any(|v| !v.conn.is_closed()) {
            std::thread::sleep(Duration::from_millis(10));
        }
        if let Some(control) = inner.remote_input() {
            control.revoke_all();
        }
        inner.wake.set();
        inner.camera_wake.set();
        // Acorda os accept com uma conexão a eles mesmos.
        for mut address in lock(&inner.listening).clone() {
            if address.ip().is_unspecified() {
                address.set_ip(IpAddr::V4(Ipv4Addr::LOCALHOST));
            }
            let _ = TcpStream::connect_timeout(&address, Duration::from_millis(500));
        }
        lock(&self.announcer).take();
        lock(&inner.audio).take();
        for viewer in viewers {
            viewer.conn.close_now();
        }
        let (socket, conn) = {
            let mut server = lock(&inner.server);
            (server.socket.take(), server.conn.take())
        };
        if let Some(conn) = conn {
            conn.close_now();
        }
        if let Some(socket) = socket {
            publish::wake_socket(&socket);
        }
        let threads: Vec<JoinHandle<()>> = lock(&self.threads).drain(..).collect();
        // Chamado de dentro de um aviso (de uma thread da sessão): não espera, as threads terminam sozinhas.
        if !crate::on_session_thread() {
            for thread in threads {
                let _ = thread.join();
            }
        }
        lock(&inner.viewers).clear();
        if let Some(pacer) = lock(&inner.pacer).take() {
            pacer.stop();
        }
        lock(&self.performance).take();
        log::info("Host encerrado e recursos liberados.");
        inner.status("Transmissão encerrada.".into());
    }
}

impl Drop for HostSession {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(crate) fn spawn(name: &str, body: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            crate::mark_session_thread();
            body()
        })
        .expect("thread do host")
}

pub(crate) fn bye(reason: &str, code: &str, resume_seconds: i32) -> ControlMessage {
    ControlMessage::Bye(Bye { reason: reason.into(), code: Some(code.into()), resume_seconds, next_mode: None })
}

fn grant_message(scope: RemoteControlScope, note: Option<&str>) -> ControlMessage {
    ControlMessage::ControlGrant(ControlGrant { scope: scope.0 as i32, note: note.map(str::to_string), relative_mouse: !scope.is_none(), clipboard: scope.has(RemoteControlScope::KEYBOARD) })
}

fn random_hex<const N: usize>() -> String {
    crate::random_bytes::<N>().iter().map(|b| format!("{b:02X}")).collect()
}

/// Lê (e descarta) os "keepalive" de quem assiste, que abrem o firewall deles para o nosso tráfego.
/// Tenta abrir uma porta por até 5 s enquanto ela estiver ocupada.
fn when_free<T>(mut open: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match open() {
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse && std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            other => return other,
        }
    }
}

fn drain_udp(inner: &Inner, socket: &UdpSocket) {
    let _ = socket.set_read_timeout(Some(Duration::from_millis(250)));
    let mut buffer = [0u8; 2048];
    while !inner.stopping.load(Ordering::SeqCst) {
        let _ = socket.recv_from(&mut buffer);
    }
}

impl Inner {
    fn options(&self) -> Arc<HostOptions> {
        self.options.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn has_video(&self) -> bool {
        modes::has_video(self.options().mode)
    }

    fn audio_enabled(&self) -> bool {
        let options = self.options();
        options.audio_enabled || options.mode == StreamMode::AudioOnly
    }

    fn has_camera_overlay(&self) -> bool {
        let options = self.options();
        options.mode == StreamMode::Screen && options.overlay_camera.is_some()
    }

    fn emit(&self, event: HostEvent) {
        (self.events)(event);
    }

    fn status(&self, text: String) {
        self.emit(HostEvent::Status(text));
    }

    fn remote_input(&self) -> Option<Arc<RemoteControlHost>> {
        self.remote_input.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn viewer_list(&self) -> Vec<Arc<RemoteViewer>> {
        lock(&self.viewers).values().cloned().collect()
    }

    fn viewer(&self, id: Uuid) -> Option<Arc<RemoteViewer>> {
        lock(&self.viewers).get(&id).cloned()
    }

    /// Recebe a tela agora: está assistindo e, se for o servidor, tem alguém assistindo por ele.
    fn watching(&self) -> Vec<Arc<RemoteViewer>> {
        self.viewer_list().into_iter().filter(|v| v.is_watching()).collect()
    }

    fn watching_count(&self) -> i32 {
        self.viewer_list().iter().filter(|v| v.state() == ViewerState::Streaming && !v.is_self).map(|v| v.people()).sum()
    }

    fn sender_for(&self, viewer: &RemoteViewer) -> Option<Arc<MediaSender>> {
        viewer.sender.clone().or_else(|| lock(&self.sender).clone())
    }

    fn controllable(&self, viewer_id: Uuid) -> Option<(Arc<RemoteControlHost>, Arc<RemoteViewer>)> {
        // (1.7.6) Quem vê a própria tela não controla.
        let control = self.remote_input()?;
        let viewer = self.viewer(viewer_id)?;
        (viewer.state() == ViewerState::Streaming && !viewer.is_server && !viewer.is_self && viewer.remote_input).then_some((control, viewer))
    }

    fn send_grant_outcome(&self, control: &RemoteControlHost, viewer: &RemoteViewer, outcome: GrantOutcome) {
        if outcome != GrantOutcome::NotAllowed {
            let note = (outcome == GrantOutcome::GrantedWithoutGamepad).then_some(ControlGrant::NOTE_NO_GAMEPAD_DRIVER);
            viewer.send(&grant_message(control.scope_of(viewer.id), note));
        }
    }

    fn tell_relayed(&self, viewer_id: Uuid, outcome: GrantOutcome) {
        if outcome != GrantOutcome::NotAllowed {
            let note = (outcome == GrantOutcome::GrantedWithoutGamepad).then_some(ControlGrant::NOTE_NO_GAMEPAD_DRIVER);
            relayed::tell(self, Some(viewer_id), note);
        }
    }

    fn send_to_remote_viewers(&self, message: &ControlMessage) {
        for viewer in self.viewer_list().iter().filter(|v| v.state() == ViewerState::Streaming && v.remote) {
            viewer.send(message);
        }
    }

    fn announcement(&self, extra_addresses: &[String]) -> DiscoveryAnnouncement {
        let options = self.options();
        DiscoveryAnnouncement {
            app: APP_NAME.into(),
            protocol: PROTOCOL_VERSION,
            host_name: options.device_name.clone(),
            address: options.bind_address.to_string(),
            control_port: i32::from(lock(&self.ports).1),
            version: DISPLAY_VERSION.into(),
            pin_required: options.pin.as_deref().is_some_and(|p| !p.is_empty()),
            viewers: self.watching_count(),
            mode: options.mode as i32,
            camera_overlay: self.has_camera_overlay(),
            stream: None,
            via: None,
            addresses: (!extra_addresses.is_empty()).then(|| extra_addresses.to_vec()),
            members_only: false,
        }
    }

    fn set_server_state(&self, state: ServerLinkState, status: String) {
        {
            let mut server = lock(&self.server);
            if server.state == state && server.status == status {
                return;
            }
            server.state = state;
            server.status = status.clone();
        }
        log::info(&format!("Servidor: {status}"));
        self.emit(HostEvent::ServerChanged);
    }

    // ───────────────────────── Negociação e configuração ─────────────────────────

    /// Escolhe o codec comum a todos que assistem (AV1 > HEVC > H.264) e o melhor encoder para ele.
    fn renegotiate(&self, joining: Option<&Arc<RemoteViewer>>) -> bool {
        let options = self.options();
        let mut config = lock(&self.config);
        let everyone: Vec<Arc<RemoteViewer>> = self
            .viewer_list()
            .into_iter()
            .filter(|v| v.is_watching() || joining.is_some_and(|j| Arc::ptr_eq(j, v)))
            .chain(joining.filter(|j| !lock(&self.viewers).contains_key(&j.id)).cloned())
            .collect();
        if everyone.is_empty() || !modes::has_video(options.mode) {
            return true;
        }
        // (1.7.2) Quem vê a própria tela só conta quando está sozinho.
        let others: Vec<&Arc<RemoteViewer>> = everyone.iter().filter(|v| !v.is_self).collect();
        let audience: Vec<&Arc<RemoteViewer>> = if others.is_empty() { everyone.iter().collect() } else { others };
        let mut common = vec![VideoCodec::Av1, VideoCodec::Hevc, VideoCodec::H264];
        for viewer in &audience {
            let decoders = viewer.hello().decoders;
            common.retain(|c| decoders.contains(c));
        }
        let mut host_codecs: Vec<VideoCodec> = Vec::new();
        for encoder in &options.encoders {
            if !host_codecs.contains(&encoder.codec) {
                host_codecs.push(encoder.codec);
            }
        }
        let Some(codec) = quality::choose_codec(&host_codecs, &common, options.preferred_codec) else { return false };
        if joining.is_some_and(|j| j.is_self && !j.hello().decoders.contains(&codec)) {
            return false;
        }
        let encoder = options
            .encoders
            .iter()
            .find(|e| Some(&e.ffmpeg_name) == options.preferred_encoder.as_ref() && e.codec == codec)
            .or_else(|| {
                // O primeiro de hardware (a ordem da lista desempata, como o OrderByDescending estável do C#).
                let of_codec: Vec<&EncoderInfo> = options.encoders.iter().filter(|e| e.codec == codec).collect();
                of_codec.iter().find(|e| e.hardware).or(of_codec.first()).copied()
            })
            .expect("o codec escolhido tem encoder");

        // Os limites do mais fraco.
        let max_fps = audience.iter().map(|v| v.hello().max_fps).min().unwrap_or(0);
        let max_width = audience.iter().map(|v| v.hello().max_width).min().unwrap_or(0);
        let max_height = audience.iter().map(|v| v.hello().max_height).min().unwrap_or(0);
        let all = Resolution::all();
        let mut resolution = options.resolution.clone();
        while resolution != Resolution::p720() && (resolution.width > max_width.max(1280) || resolution.height > max_height.max(720)) {
            let Some(index) = all.iter().position(|r| *r == resolution).filter(|i| *i > 0) else { break };
            resolution = all[index - 1].clone();
        }
        let fps = options.fps.min(max_fps.max(30));
        let bitrate = if options.bitrate_kbps > 0 { options.bitrate_kbps } else { quality::target_bitrate_kbps(&resolution, fps, codec) };
        let profile = StreamTarget { bitrate_kbps: bitrate, fps, resolution };

        let changed = codec != config.codec || encoder.ffmpeg_name != config.encoder_name || profile != config.profile;
        config.codec = codec;
        config.encoder_name = encoder.ffmpeg_name.clone();
        if changed || config.adaptive.is_none() {
            config.profile = profile.clone();
            config.adaptive = options.adaptive.then(|| AdaptiveBitrateController::new(profile.clone(), codec));
            let budget = self.apply_upload_budget(&options, profile);
            set_target(&mut config, budget, "negociação com os viewers");
            self.wake.set();
        }
        true
    }

    fn apply_upload_budget(&self, options: &HostOptions, target: StreamTarget) -> StreamTarget {
        // Qualidade fixa: nada muda sozinho.
        if !options.adaptive {
            return target;
        }
        // O servidor conta como uma pessoa; ver a própria tela não usa o upload.
        let watching = self.viewer_list().iter().filter(|v| v.is_watching() && !v.is_self).count().max(1) as i32;
        let camera = if self.has_camera_overlay() { self.camera_kbps.load(Ordering::SeqCst) } else { 0 };
        let limit = 1_000.max(quality::per_viewer_bitrate_kbps(target.bitrate_kbps + camera, options.upload_mbps, watching) - camera);
        if limit < target.bitrate_kbps { StreamTarget { bitrate_kbps: limit, ..target } } else { target }
    }

    fn change_quality(&self, resolution: Resolution, fps: i32, adaptive: bool) -> bool {
        if !self.has_video() || fps <= 0 {
            return false;
        }
        let options = self.options();
        if options.resolution == resolution && options.fps == fps && options.adaptive == adaptive {
            return false;
        }
        let mut changed = (*options).clone();
        if changed.target.kind == CaptureKind::Camera {
            changed.target.width = resolution.width;
            changed.target.height = resolution.height;
            changed.target.refresh_rate_hz = fps;
        }
        changed.resolution = resolution.clone();
        changed.fps = fps;
        changed.adaptive = adaptive;
        *self.options.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(changed);
        lock(&self.config).adaptive = None;
        let reason = if adaptive { "qualidade escolhida por quem transmite" } else { "qualidade fixa escolhida por quem transmite" };
        if self.viewer_list().iter().any(|v| v.state() == ViewerState::Streaming) {
            self.renegotiate(None);
        } else {
            let mut config = lock(&self.config);
            let codec = if config.encoder_name.is_empty() { options.preferred_codec.unwrap_or(VideoCodec::Hevc) } else { config.codec };
            let bitrate = if options.bitrate_kbps > 0 { options.bitrate_kbps } else { quality::target_bitrate_kbps(&resolution, fps, codec) };
            config.profile = StreamTarget { bitrate_kbps: bitrate, fps, resolution };
        }
        let options = self.options();
        let profile = lock(&self.config).profile.clone();
        let budget = self.apply_upload_budget(&options, profile.clone());
        set_target(&mut lock(&self.config), budget, reason);
        self.wake.set();
        log::info(&format!("Qualidade trocada ao vivo: {profile} ({}).", if adaptive { "adaptativa" } else { "fixa" }));
        true
    }

    /// O tamanho do vídeo enviado. Todos os monitores juntos (1.8.3) usam o orçamento de pixels da qualidade.
    fn fit_output(&self, resolution: &Resolution, source_width: i32, source_height: i32) -> (i32, i32) {
        let options = self.options();
        if display::is_all(options.monitor.as_ref().map(|m| m.device_name.as_str())) {
            resolution.fit_to_pixels(source_width, source_height)
        } else {
            resolution.fit_to(source_width, source_height)
        }
    }

    fn current_config(&self, reason: &str) -> StreamConfig {
        let options = self.options();
        if !modes::has_video(options.mode) {
            return StreamConfig {
                codec: VideoCodec::H264,
                audio_enabled: true,
                audio_sample_rate: screenflow_media::audio::SAMPLE_RATE,
                audio_channels: screenflow_media::audio::CHANNELS,
                reason: reason.into(),
                video_enabled: false,
                mode: options.mode,
                ..StreamConfig::default()
            };
        }
        let (target, codec, encoder_name) = {
            let config = lock(&self.config);
            (config.target.clone(), config.codec, config.encoder_name.clone())
        };
        let (source_width, source_height) = *lock(&self.source_size);
        let (width, height) = self.fit_output(&target.resolution, source_width, source_height);
        StreamConfig {
            codec,
            width,
            height,
            fps: target.fps,
            bitrate_kbps: target.bitrate_kbps,
            audio_enabled: self.audio_enabled(),
            audio_sample_rate: screenflow_media::audio::SAMPLE_RATE,
            audio_channels: screenflow_media::audio::CHANNELS,
            encoder_name,
            reason: reason.into(),
            video_enabled: true,
            mode: options.mode,
            camera_overlay: self.has_camera_overlay(),
        }
    }

    fn broadcast_config(&self, reason: &str) {
        let config = ControlMessage::StreamConfig(self.current_config(reason));
        for viewer in self.viewer_list().iter().filter(|v| v.state() == ViewerState::Streaming) {
            viewer.send(&config);
        }
    }

    /// Ritmo para o que está indo agora: vídeo, câmera e áudio de cada um, com folga para FEC e cabeçalhos.
    fn pacing_rate(&self) -> f64 {
        let options = self.options();
        let watching = self.viewer_list().iter().filter(|v| v.is_watching()).count().max(1) as f64;
        let video = if modes::has_video(options.mode) { lock(&self.config).target.bitrate_kbps } else { 0 };
        let camera = if self.has_camera_overlay() { self.camera_kbps.load(Ordering::SeqCst) } else { 0 };
        let per_viewer = (video + camera + self.audio_profile.bitrate_kbps * 2) as f64;
        screenflow_protocol::pacing::rate_bytes_per_second(watching * per_viewer * 1.25 / 1000.0, options.upload_mbps)
    }

    fn update_pacing(&self) {
        let pacer = lock(&self.pacer).clone();
        if let Some(pacer) = pacer {
            pacer.set_bytes_per_second(self.pacing_rate());
        }
    }

    fn update_audio_pause(&self) {
        let paused = !self.viewer_list().iter().any(|v| v.is_watching());
        if let Some(audio) = lock(&self.audio).as_ref() {
            audio.set_paused(paused);
        }
    }

    fn request_keyframes(&self) {
        self.keyframe_requested.store(true, Ordering::SeqCst);
        self.camera_keyframe_requested.store(true, Ordering::SeqCst);
        self.wake.set();
        self.camera_wake.set();
    }
}

fn set_target(config: &mut Config, target: StreamTarget, reason: &str) {
    config.target = target;
    config.reason = reason.into();
}

/// A cada segundo: o controle adaptativo pela pior rede e as estatísticas para a tela.
fn stats_loop(inner: &Arc<Inner>) {
    loop {
        for _ in 0..10 {
            if inner.stopping.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let options = inner.options();
        let streaming = inner.watching();
        let now = now_us();

        // O que saiu pelo socket no último segundo (o do servidor soma).
        let mut total = lock(&inner.sender).as_ref().map_or(0, |s| s.bytes_sent.swap(0, Ordering::Relaxed));
        if let Some(server) = lock(&inner.server).sender.as_ref() {
            total += server.bytes_sent.swap(0, Ordering::Relaxed);
        }
        let sent_mbps = total as f64 * 8.0 / 1_000_000.0;

        // Controle adaptativo pela pior rede. Amostras velhas e quem vê a própria tela ficam de fora.
        if !streaming.is_empty() && tick_ms() >= inner.adaptive_paused_until_ms.load(Ordering::SeqCst) {
            let sent_kbps_per_viewer = sent_mbps * 1000.0 / streaming.len() as f64;
            let active: Vec<Uuid> = streaming.iter().filter(|v| !v.is_self).map(|v| v.id).collect();
            let encoded_fps = inner.encoded_frames.per_second(now) as f64;
            let mut config = lock(&inner.config);
            if config.adaptive.is_some()
                && let Some(worst) = inner.links.worst(Duration::from_micros(now as u64), active, encoded_fps, sent_kbps_per_viewer)
            {
                let adaptive = config.adaptive.as_mut().expect("conferido acima");
                let next = adaptive.update(&worst);
                let (current, reason) = (adaptive.current().clone(), adaptive.last_reason().to_string());
                match next {
                    Some(next) => {
                        let budget = inner.apply_upload_budget(&options, next);
                        set_target(&mut config, budget, &reason);
                        inner.wake.set();
                    }
                    None => {
                        let budget = inner.apply_upload_budget(&options, current);
                        if budget != config.target {
                            set_target(&mut config, budget, &format!("upload dividido entre {} viewers", streaming.len()));
                            inner.wake.set();
                        }
                    }
                }
            }
        }
        inner.update_pacing();

        let (codec, encoder_name, target, reason) = {
            let config = lock(&inner.config);
            (config.codec, config.encoder_name.clone(), config.target.clone(), config.reason.clone())
        };
        let has_video = modes::has_video(options.mode);
        let capture = if has_video { lock(&inner.capture_backend).clone() } else { "WASAPI loopback".into() };
        let camera = pipeline::camera_summary(inner, &streaming, now);
        let encoder = if !has_video {
            format!("Opus {} kbps", inner.audio_profile.bitrate_kbps)
        } else if encoder_name.is_empty() {
            "—".into()
        } else {
            format!("{} · {encoder_name}", quality::codec_label(codec))
        };
        inner.emit(HostEvent::Statistics(HostStatistics {
            viewers: streaming.iter().map(|v| v.people()).sum(),
            encode_fps: inner.encoded_frames.per_second(now) as f64,
            bitrate_mbps: inner.encoded_bytes.per_second(now) as f64 * 8.0 / 1_000_000.0,
            upload_mbps: sent_mbps,
            encoder,
            capture,
            target,
            reason: if has_video { reason } else { "festa de música".into() },
            mode: options.mode,
            audio_kbps: inner.audio_bytes.per_second(now) as f64 * 8.0 / 1000.0,
            camera,
        }));
        inner.emit(HostEvent::ViewersChanged);
    }
}
