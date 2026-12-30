//! Quem assiste (`Session/ViewerSession.cs` da 1.8.5): conecta no host pelo IP (ou pelo servidor), confere a identidade
//! do host antes de pedir o PIN, faz o handshake, recebe a mídia por UDP, remonta, pede o que faltou (NACK), decodifica e
//! reconecta sozinho com backoff. Quando o host se despede avisando que volta (trocou de modo, ou pode começar outra),
//! espera por ele e entra sozinho na próxima transmissão.
//!
//! O vídeo sai em BGRA pela CPU ([`ViewerEvent::Frame`]); o desenho direto na GPU (o `D3D11VideoPresenter` do C#) fica
//! para a janela do player no Windows. O som vai para o [`PlaybackBackend`].

mod connection;
mod relayed;

use crate::media::{AudioPlayer, PlaybackBackend};
pub(crate) use crate::mark_session_thread;
use crate::{on_session_thread, Signal, DISPLAY_VERSION};
use connection::Active;
use screenflow_control::event::{RemoteInputEvent, RemoteInputKind};
use screenflow_control::gate::RemoteControlScope;
use screenflow_ffmpeg::video::SharedFrame;
use screenflow_media::quality::VideoCodec;
use screenflow_net::backoff::Backoff;
use screenflow_net::candidates::{self, RaceError};
use screenflow_net::conn::{Conn, Reader};
use screenflow_net::local_networks;
use screenflow_protocol::clock::now_us;
use screenflow_protocol::control::{
    framing, AudioApps, AudioAppsRequest, Auth, Bye, Challenge, ControlGrant, ControlInput, ControlMessage, ControlRequest, Rumble, FramingError, Hello,
    MediaCommand, MediaCommandResult, MediaState, QualityRequest, Received, Rejected, RemoteState, StreamConfig, StreamMode,
};
use screenflow_protocol::{modes, remote};
use screenflow_room::log;
use screenflow_security::cipher::PacketCipher;
use screenflow_security::host_auth::{self, pins, HostIdentityCheck, HostKeyStore, HostTrustDecision};
use screenflow_security::input_sealer::InputSealer;
use screenflow_security::key_exchange::KeyExchange;
use screenflow_security::path_probe::PathProbeKey;
use screenflow_security::stream_access::{self, StreamMemberProof};
use screenflow_security::{b64, session, PROTOCOL_VERSION};
use screenflow_settings::settings::DEFAULT_CONTROL_PORT;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Idle,
    Connecting,
    WaitingApproval,
    Connected,
    Reconnecting,
    Error,
    Closed,
}

/// Assina a transcrição do handshake com a chave de assinatura de quem assiste (transmissões só para membros).
pub type MemberProofFn = Arc<dyn Fn(&[u8]) -> Option<StreamMemberProof> + Send + Sync>;

/// Como conectar (o `ViewerOptions` do C#).
#[derive(Clone)]
pub struct ViewerOptions {
    /// Um IP (26.x do Radmin, 100.x do Tailscale, da rede local), com ou sem porta; para o servidor, também o nome dele.
    pub host: String,
    pub control_port: i32,
    pub device_name: String,
    pub pin: Option<String>,
    pub volume: f32,
    pub decoders: Vec<VideoCodec>,
    pub max_width: i32,
    pub max_height: i32,
    pub max_fps: i32,
    pub audio_output: bool,
    /// Pelo servidor ScreenFlow: qual transmissão assistir (o id de quem transmite).
    pub stream_id: Option<String>,
    /// Está assistindo pelo servidor: `pin` é a senha do servidor.
    pub via_server: bool,
    /// (1.6.0) Os outros IPs em que o host atende; fica com o primeiro que conectar.
    pub alternate_hosts: Vec<String>,
    /// (1.6.0) O acesso do servidor, para as transmissões só para membros.
    pub server_access: Option<String>,
    pub member_proof: Option<MemberProofFn>,
    /// A chave para abrir os quadros cifrados.
    pub seal: Option<screenflow_security::frame_seal::FrameSeal>,
    /// Os acessos de quem transmite nos servidores de quem assiste: um quadro selado é testado com eles antes de perguntar
    /// senha (quem transmite pode ter passado de "todo mundo" para um servidor com esta conexão aberta).
    pub server_keys: Vec<String>,
    /// (1.7.2) Quem transmite vendo a própria tela (o `self_view_token` da sessão de quem transmite do mesmo processo).
    pub self_view_token: Option<String>,
    pub speaker_id: Option<String>,
    /// (2.0.3) A chave deste PC: sem ela não se controla pelo servidor.
    pub signer: Option<Arc<screenflow_security::signer::SpaceSigner>>,
    /// (2.0.3) A chave de quem transmite, se este PC já a conhece: outra resposta é recusada.
    pub host_key: Option<Vec<u8>>,
}

impl ViewerOptions {
    pub fn new(host: impl Into<String>, device_name: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            control_port: DEFAULT_CONTROL_PORT,
            device_name: device_name.into(),
            pin: None,
            volume: 1.0,
            decoders: vec![VideoCodec::H264],
            max_width: 1920,
            max_height: 1080,
            max_fps: 60,
            audio_output: true,
            stream_id: None,
            signer: None,
            host_key: None,
            via_server: false,
            alternate_hosts: Vec::new(),
            server_access: None,
            seal: None,
            server_keys: Vec::new(),
            member_proof: None,
            self_view_token: None,
            speaker_id: None,
        }
    }
}

/// O que o player mostra nas estatísticas (o `ViewerStatistics` do C#).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewerStatistics {
    pub fps: f64,
    pub bitrate_mbps: f64,
    pub latency_ms: f64,
    pub round_trip_ms: f64,
    pub loss_rate: f64,
    pub codec: String,
    pub width: i32,
    pub height: i32,
    pub decoder: String,
    pub frames_dropped: i64,
    pub fec_recovered: i64,
    pub quality_reason: String,
    pub mode: StreamMode,
    pub audio_buffer_ms: f64,
    pub audio_recovered: i64,
    pub audio_kbps: f64,
    pub gpu_rendering: bool,
    pub camera_fps: f64,
    pub camera_width: i32,
    pub camera_height: i32,
    /// Perda de pacotes desde que conectou (`loss_rate` é só o último segundo).
    pub total_loss_rate: f64,
    pub frames_expired: i64,
    pub frames_missing: i64,
    pub frames_superseded: i64,
    pub nack_recovered: i64,
    pub decoder_late: i64,
}

/// Em que etapa o vídeo da tela parou (conectado, mas sem imagem).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoStall {
    /// Nenhum pacote chega: a rede não está entregando (NAT, firewall ou UDP bloqueado).
    NoPackets,
    /// Outras coisas chegam (o som), mas o vídeo não: quem transmite parou de mandar a imagem, ou ela se perde toda.
    NoVideo,
    /// Chegam pacotes, mas nenhum quadro fecha: perda demais.
    Incomplete,
    /// Os quadros fecham, mas o decoder não mostra nada.
    NoImage,
}

/// O que a sessão avisa (fora da thread da interface).
#[derive(Clone, Debug)]
pub enum ViewerEvent {
    State(ConnectionState, String),
    /// Um quadro da tela, em BGRA.
    Frame(SharedFrame),
    /// Um quadro da câmera que vai junto com a tela, em BGRA (para o quadrinho do player).
    CameraFrame(SharedFrame),
    Statistics(ViewerStatistics),
    /// O vídeo parou numa etapa (ou, com `None`, voltou).
    VideoStall(Option<VideoStall>),
    Config(StreamConfig),
    /// true: os quadros passam a ser desenhados na GPU; false: vêm pela CPU.
    RenderPath(bool),
    /// Mudou o que o host deixa fazer, a música ou a lista de apps (ou a conexão caiu).
    RemoteChanged,
    /// A resposta do host a um comando de mídia (1.4.0).
    MediaResult(MediaCommandResult),
    /// O host liberou algo, ou cortou. O texto é uma observação do host (ex.: "no-gamepad-driver").
    ControlChanged(RemoteControlScope, Option<String>),
}

pub type ViewerEventSink = Arc<dyn Fn(ViewerEvent) + Send + Sync>;
/// Chamado quando o host exige PIN e nenhum foi informado (true: o informado estava errado). Nada: desistiu.
pub type PinProvider = Arc<dyn Fn(bool) -> Option<String> + Send + Sync>;
/// Chamado quando a identidade do host precisa de quem assiste: chave nova (só informa), chave trocada (true aceita a
/// nova) ou host antigo sem assinatura (true segue mesmo assim).
pub type HostIdentityProvider = Arc<dyn Fn(&HostIdentityCheck) -> bool + Send + Sync>;

/// O que liga a sessão ao resto do app.
#[derive(Default)]
pub struct ViewerHooks {
    pub events: Option<ViewerEventSink>,
    pub pin_provider: Option<PinProvider>,
    /// A senha de uma transmissão cifrada que chega pelo servidor.
    pub password_provider: Option<PinProvider>,
    pub host_identity: Option<HostIdentityProvider>,
    /// (Segurança) As chaves de host fixadas na primeira conexão (TOFU). Sem elas, nada é lembrado.
    pub host_keys: Option<Box<dyn HostKeyStore + Send>>,
    /// (Segurança) A chave que o host deve mostrar: a que a presença da pessoa anuncia. Nada: vale a fixada.
    pub expected_host_key: Option<Vec<u8>>,
    /// A saída de som. Nada: o som que chega é descartado.
    pub playback: Option<Arc<dyn PlaybackBackend>>,
}

/// Os ganchos que as threads usam (as chaves fixadas ficam à parte, atrás de um `Mutex`).
struct Hooks {
    events: Option<ViewerEventSink>,
    pin_provider: Option<PinProvider>,
    password_provider: Option<PinProvider>,
    host_identity: Option<HostIdentityProvider>,
    playback: Option<Arc<dyn PlaybackBackend>>,
}

/// Recusa de identidade do host: a conexão para antes do PIN e não tenta de novo sozinha.
pub const HOST_IDENTITY_REJECTED: &str = "host-identity";

/// De quanto em quanto tempo quem assiste tenta de novo enquanto espera o host voltar (1.5.0).
const FOLLOW_RETRY: Duration = Duration::from_millis(1500);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Por que uma tentativa de conexão acabou.
#[derive(Debug)]
pub(crate) enum Failure {
    Rejected { code: String, message: String },
    /// O host se despediu avisando que pode voltar.
    HostLeft(Bye),
    Cancelled,
    HostNotFound,
    Io(io::Error),
    Protocol(String),
}

impl Failure {
    fn rejected(code: &str, message: impl Into<String>) -> Self {
        Self::Rejected { code: code.into(), message: message.into() }
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<FramingError> for Failure {
    fn from(error: FramingError) -> Self {
        match error {
            FramingError::Io(e) => Self::Io(e),
            FramingError::BadLength(length) => Self::Protocol(format!("Mensagem de tamanho inválido ({length} bytes).")),
            FramingError::Json(e) => Self::Protocol(e.to_string()),
        }
    }
}

/// Esperando o host voltar depois de uma despedida com volta prevista: até quando, e por quê.
#[derive(Clone)]
struct Follow {
    until: Instant,
    farewell: Bye,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// O estado do host remoto que a interface lê (o que ele deixa fazer, a música, os apps).
struct Remote {
    available: bool,
    state: RemoteState,
    media: MediaState,
    media_received_us: i64,
    apps: AudioApps,
}

pub(crate) struct Inner {
    options: ViewerOptions,
    hooks: Hooks,
    cancelled: AtomicBool,
    wake: Signal,
    state: Mutex<(ConnectionState, String)>,
    host_name: Mutex<String>,
    pin: Mutex<Option<String>>,
    /// A senha que já abriu o vídeo: vale nas reconexões, sem perguntar de novo.
    unlocked: Mutex<Option<screenflow_security::frame_seal::FrameSeal>>,
    /// Quem transmite encerrou de vez (não é erro de conexão).
    host_ended: std::sync::atomic::AtomicBool,
    last_worked: Mutex<Option<Ipv4Addr>>,
    legacy_accepted: AtomicBool,
    expected_host_key: Mutex<Option<Vec<u8>>>,
    host_fingerprint: Mutex<Option<String>>,
    config: Mutex<Option<StreamConfig>>,
    last_stats: Mutex<Option<ViewerStatistics>>,
    gpu_rendering: Mutex<Option<bool>>,
    remote: Mutex<Remote>,
    host_media_seek: AtomicBool,
    following: Mutex<Option<Follow>>,
    /// O canal de controle da tentativa em andamento (para `stop` soltar a leitura).
    current: Mutex<Option<Arc<Conn>>>,
    connection: Mutex<Option<Arc<Active>>>,
    input_sealer: Mutex<Option<Arc<InputSealer>>>,
    relayed: Mutex<Option<relayed::Relayed>>,
    /// Selar e mandar juntos, um pacote por vez: o host só aceita número maior que o último (1.6.3).
    input_send: Mutex<()>,
    control_scope: AtomicU8,
    relative_mouse: AtomicBool,
    paste_available: AtomicBool,
    paste_id: std::sync::atomic::AtomicU32,
    /// A vibração pedida agora (pesado no byte de cima, leve no de baixo).
    rumble: AtomicU16,
    volume: Mutex<f32>,
    speaker_id: Mutex<Option<String>>,
    receive_audio: AtomicBool,
    audio: Mutex<Option<Box<dyn AudioPlayer>>>,
    host_keys: Mutex<Option<Box<dyn HostKeyStore + Send>>>,
}

impl Inner {
    fn emit(&self, event: ViewerEvent) {
        if let Some(events) = &self.hooks.events {
            events(event);
        }
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Espera o prazo. Verdadeiro se a sessão foi encerrada no meio.
    fn sleep(&self, duration: Duration) -> bool {
        let deadline = Instant::now() + duration;
        loop {
            if self.cancelled() {
                return true;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else { return false };
            self.wake.wait(left);
        }
    }

    fn state(&self) -> ConnectionState {
        lock(&self.state).0
    }

    pub(crate) fn set_state(&self, state: ConnectionState, message: String) {
        *lock(&self.state) = (state, message.clone());
        log::info(&format!("Viewer: {state:?} — {message}"));
        self.emit(ViewerEvent::State(state, message));
    }

    pub(crate) fn set_config(&self, config: StreamConfig) {
        *lock(&self.config) = Some(config.clone());
        self.emit(ViewerEvent::Config(config));
    }

    pub(crate) fn set_render_path(&self, gpu: bool) {
        {
            let mut current = lock(&self.gpu_rendering);
            if *current == Some(gpu) {
                return;
            }
            *current = Some(gpu);
        }
        log::info(if gpu { "Vídeo desenhado direto na GPU." } else { "Vídeo desenhado pela CPU." });
        self.emit(ViewerEvent::RenderPath(gpu));
    }

    pub(crate) fn set_remote(&self, state: Option<RemoteState>, media: Option<MediaState>, apps: Option<AudioApps>) {
        {
            let mut remote = lock(&self.remote);
            if let Some(state) = state {
                remote.state = state;
            }
            if let Some(media) = media {
                remote.media_received_us = now_us();
                remote.media = remote::trim(&media);
            }
            if let Some(mut apps) = apps {
                apps.apps.truncate(remote::MAX_APPS);
                remote.apps = apps;
            }
        }
        self.emit(ViewerEvent::RemoteChanged);
    }

    fn reset_remote(&self, available: bool) {
        {
            let mut remote = lock(&self.remote);
            remote.available = available;
            remote.state = RemoteState::default();
            remote.media = MediaState::default();
            remote.apps = AudioApps::default();
        }
        self.emit(ViewerEvent::RemoteChanged);
    }

    pub(crate) fn set_control_grant(&self, grant: &ControlGrant) {
        let mut scope = grant.scope as u8 & RemoteControlScope::ALL.0;
        if grant.scope < 0 || (lock(&self.input_sealer).is_none() && !self.relay_available()) {
            scope = 0;
        }
        self.relative_mouse.store(scope != 0 && grant.relative_mouse, Ordering::SeqCst);
        self.paste_available.store(scope != 0 && grant.clipboard, Ordering::SeqCst);
        if !RemoteControlScope(scope).has(RemoteControlScope::GAMEPAD) {
            self.rumble.store(0, Ordering::SeqCst);
        }
        let changed = self.control_scope.swap(scope, Ordering::SeqCst) != scope;
        if changed || grant.note.is_some() {
            let note = grant.note.clone().filter(|n| n.chars().count() <= 64);
            self.emit(ViewerEvent::ControlChanged(RemoteControlScope(scope), note));
        }
    }

    pub(super) fn set_rumble(&self, rumble: Rumble) {
        if RemoteControlScope(self.control_scope.load(Ordering::SeqCst)).has(RemoteControlScope::GAMEPAD) {
            self.rumble.store(u16::from_be_bytes([rumble.large, rumble.small]), Ordering::SeqCst);
        }
    }

    fn is_self_view(&self) -> bool {
        self.options.self_view_token.is_some()
    }

    pub(crate) fn notice(self: &Arc<Self>) -> crate::media::NoticeSink {
        let weak = Arc::downgrade(self);
        Box::new(move |message| {
            if let Some(inner) = weak.upgrade() {
                // Sem som depois de trocar de dispositivo de saída: o aviso aparece na linha de estado (o vídeo segue).
                if inner.state() == ConnectionState::Connected {
                    inner.set_state(ConnectionState::Connected, message);
                }
            }
        })
    }
}

/// A sessão de quem assiste. `start` liga; `stop` (ou soltar) encerra e espera as threads.
pub struct ViewerSession {
    inner: Arc<Inner>,
    runner: Mutex<Option<JoinHandle<()>>>,
}

impl ViewerSession {
    pub fn new(options: ViewerOptions, hooks: ViewerHooks) -> Self {
        let ViewerHooks { events, pin_provider, password_provider, host_identity, host_keys, expected_host_key: expected, playback } = hooks;
        let hooks = Hooks { events, pin_provider, password_provider, host_identity, playback };
        let inner = Arc::new(Inner {
            pin: Mutex::new(options.pin.clone()),
            unlocked: Mutex::new(None),
            host_ended: Default::default(),
            volume: Mutex::new(options.volume.clamp(0.0, 1.0)),
            speaker_id: Mutex::new(options.speaker_id.clone()),
            options,
            hooks,
            cancelled: AtomicBool::new(false),
            wake: Signal::new(),
            state: Mutex::new((ConnectionState::Idle, String::new())),
            host_name: Mutex::new(String::new()),
            last_worked: Mutex::new(None),
            legacy_accepted: AtomicBool::new(false),
            expected_host_key: Mutex::new(expected),
            host_fingerprint: Mutex::new(None),
            config: Mutex::new(None),
            last_stats: Mutex::new(None),
            gpu_rendering: Mutex::new(None),
            remote: Mutex::new(Remote {
                available: false,
                state: RemoteState::default(),
                media: MediaState::default(),
                media_received_us: 0,
                apps: AudioApps::default(),
            }),
            host_media_seek: AtomicBool::new(false),
            following: Mutex::new(None),
            current: Mutex::new(None),
            connection: Mutex::new(None),
            input_sealer: Mutex::new(None),
            input_send: Mutex::new(()),
            relayed: Mutex::new(None),
            control_scope: AtomicU8::new(0),
            relative_mouse: AtomicBool::new(false),
            paste_available: AtomicBool::new(false),
            paste_id: Default::default(),
            rumble: AtomicU16::new(0),
            receive_audio: AtomicBool::new(true),
            audio: Mutex::new(None),
            host_keys: Mutex::new(host_keys),
        });
        Self { inner, runner: Mutex::new(None) }
    }

    /// A conexão terminou porque quem transmite parou (ou tirou você): não há o que esperar nem tentar de novo.
    pub fn host_ended(&self) -> bool {
        self.inner.host_ended.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn start(&self) {
        let mut runner = lock(&self.runner);
        if runner.is_some() {
            return;
        }
        let inner = self.inner.clone();
        *runner = Some(std::thread::Builder::new().name("ScreenFlow viewer".into()).spawn(move || {
            mark_session_thread();
            run(inner)
        }).expect("thread do viewer"));
    }

    /// Encerra: solta a leitura em andamento, espera as threads e fecha o som. Chamado de dentro de um aviso da sessão
    /// (que vem de uma thread dela), só avisa: as threads terminam sozinhas logo depois.
    pub fn stop(&self) {
        self.inner.cancelled.store(true, Ordering::SeqCst);
        self.inner.wake.set();
        if let Some(conn) = lock(&self.inner.current).clone() {
            conn.close_now();
        }
        if on_session_thread() {
            return;
        }
        if let Some(runner) = lock(&self.runner).take() {
            let _ = runner.join();
        }
        lock(&self.inner.audio).take();
    }

    pub fn state(&self) -> ConnectionState {
        self.inner.state()
    }

    pub fn host_name(&self) -> String {
        lock(&self.inner.host_name).clone()
    }

    pub fn last_statistics(&self) -> Option<ViewerStatistics> {
        lock(&self.inner.last_stats).clone()
    }

    /// Configuração atual do host (modo, codec, resolução). Nada antes de conectar.
    pub fn config(&self) -> Option<StreamConfig> {
        lock(&self.inner.config).clone()
    }

    /// A impressão digital da chave do host conferida nesta conexão (nada: host antigo, sem assinatura).
    pub fn host_fingerprint(&self) -> Option<String> {
        lock(&self.inner.host_fingerprint).clone()
    }

    /// Esperando o host voltar (ele trocou de modo, ou encerrou e pode começar outra transmissão).
    pub fn waiting_for_host(&self) -> bool {
        lock(&self.inner.following).is_some()
    }

    /// Derruba a conexão atual para conectar de novo do zero (o botão "Tentar de novo" do player).
    pub fn reconnect(&self) {
        if let Some(conn) = lock(&self.inner.current).clone() {
            conn.close_now();
        }
    }

    // ───────────────────────── Controles de quem assiste (1.2.0) ─────────────────────────

    /// Conectado a um host que aceita os pedidos de quem assiste (1.2.0 ou mais nova).
    pub fn remote_available(&self) -> bool {
        lock(&self.inner.remote).available && lock(&self.inner.connection).is_some()
    }

    pub fn remote_state(&self) -> RemoteState {
        lock(&self.inner.remote).state.clone()
    }

    /// O que está tocando no host, como chegou (veja `media_position` para a posição de agora).
    pub fn media(&self) -> MediaState {
        lock(&self.inner.remote).media.clone()
    }

    /// A posição da música agora, contando o tempo desde que o estado chegou.
    pub fn media_position(&self) -> f64 {
        let remote = lock(&self.inner.remote);
        remote::position_at(&remote.media, (now_us() - remote.media_received_us) as f64 / 1_000_000.0)
    }

    pub fn audio_apps(&self) -> AudioApps {
        lock(&self.inner.remote).apps.clone()
    }

    /// Pede outra qualidade ao host. false se não está conectado ou o host não oferece.
    pub fn request_quality(&self, resolution: &str, fps: i32, adaptive: bool) -> bool {
        let allowed = self.remote_state().can_change_quality;
        self.send_remote(ControlMessage::QualityRequest(QualityRequest { resolution: resolution.into(), fps, adaptive, from: None }), allowed)
    }

    /// Pausa, volta, pula ou muda o ponto do que está tocando no host. Vai com a chave da sessão de mídia que está na
    /// tela, para o host recusar se o app mudou no meio do caminho.
    pub fn send_media_command(&self, command: &str, position_seconds: f64, request_id: i64, delta_seconds: f64) -> bool {
        let seek = self.inner.host_media_seek.load(Ordering::SeqCst);
        if command == MediaCommand::SKIP_BY && !seek {
            return false;
        }
        let (allowed, session_key) = {
            let remote = lock(&self.inner.remote);
            (remote.state.can_control_media, remote.media.session_key.clone())
        };
        let message = MediaCommand {
            command: command.into(),
            position_seconds,
            request_id: if seek { request_id } else { 0 },
            session_key,
            delta_seconds,
            from: None,
        };
        self.send_remote(ControlMessage::MediaCommand(message), allowed)
    }

    /// O host é da 1.4.0 ou mais nova: avança e volta alguns segundos e responde a cada busca.
    pub fn host_confirms_seek(&self) -> bool {
        self.inner.host_media_seek.load(Ordering::SeqCst) && self.remote_available()
    }

    /// Os apps da lista que devem ficar fora do som da transmissão.
    pub fn request_audio_apps<'a>(&self, excluded: impl IntoIterator<Item = &'a str>) -> bool {
        let mut list: Vec<String> = Vec::new();
        for exe in excluded {
            if list.len() >= remote::MAX_APPS {
                break;
            }
            if !list.iter().any(|e| e.eq_ignore_ascii_case(exe) || e.to_lowercase() == exe.to_lowercase()) {
                list.push(exe.to_string());
            }
        }
        let allowed = self.remote_state().can_choose_apps;
        self.send_remote(ControlMessage::AudioAppsRequest(AudioAppsRequest { excluded: list, from: None }), allowed)
    }

    fn send_remote(&self, message: ControlMessage, allowed: bool) -> bool {
        if !allowed || !lock(&self.inner.remote).available {
            return false;
        }
        let connection = lock(&self.inner.connection).clone();
        connection.is_some_and(|c| c.try_send(&message))
    }

    // ───────────────────────── Som ─────────────────────────

    /// (1.8.3) Troca a saída de som desta transmissão sem reconectar (nada: a padrão do sistema).
    pub fn set_speaker(&self, speaker_id: Option<&str>) {
        *lock(&self.inner.speaker_id) = speaker_id.map(str::to_string);
        if let Some(audio) = lock(&self.inner.audio).as_mut() {
            audio.set_speaker(speaker_id);
        }
    }

    pub fn volume(&self) -> f32 {
        *lock(&self.inner.volume)
    }

    pub fn set_volume(&self, value: f32) {
        let value = if value.is_nan() { 0.0 } else { value.clamp(0.0, 1.0) };
        *lock(&self.inner.volume) = value;
        if let Some(audio) = lock(&self.inner.audio).as_mut() {
            audio.set_volume(value);
        }
    }

    /// O medidor do som que está chegando (o desenho da festa de música).
    pub fn meter(&self) -> Option<Arc<screenflow_media::meter::AudioMeter>> {
        lock(&self.inner.audio).as_ref().and_then(|audio| audio.meter())
    }

    /// (1.5.0) false: os pacotes de som que chegam são descartados antes de decodificar.
    pub fn receive_audio(&self) -> bool {
        self.inner.receive_audio.load(Ordering::SeqCst)
    }

    pub fn set_receive_audio(&self, value: bool) {
        self.inner.receive_audio.store(value, Ordering::SeqCst);
    }

    // ───────────────────────── Controle remoto do PC (1.6.0) ─────────────────────────

    /// O que o host deixa controlar. Só o host liga; aqui só se lê o que ele liberou.
    pub fn control_scope(&self) -> RemoteControlScope {
        RemoteControlScope(self.inner.control_scope.load(Ordering::SeqCst))
    }

    /// (2.0.3) Quem transmite entende o movimento relativo (o modo de jogo do mouse).
    pub fn relative_mouse_available(&self) -> bool {
        self.inner.relative_mouse.load(Ordering::SeqCst)
    }

    /// (2.1.2) Quem transmite aceita colar o que foi copiado aqui.
    pub fn paste_available(&self) -> bool {
        self.inner.paste_available.load(Ordering::SeqCst)
    }

    /// (2.1.2) Manda o que foi copiado neste PC, em pedaços e sem pressa (o servidor limita os quadros por segundo).
    /// Demora: chame fora da thread da janela. Falso: grande demais, sem permissão ou a conexão caiu.
    pub fn send_clipboard(&self, clip: &screenflow_control::clipboard::Clip) -> bool {
        if !self.paste_available() {
            return false;
        }
        let Some(blob) = clip.encode() else { return false };
        let relayed = self.inner.relay_available();
        // Cerca de 0,4 MB/s pelo servidor e 1,6 MB/s direto: sobra caminho para o mouse, o teclado e o vídeo.
        let (size, pace) = if relayed { (3000, 7) } else { (16 * 1024, 10) };
        let id = self.inner.paste_id.fetch_add(1, Ordering::SeqCst);
        for chunk in screenflow_control::clipboard::chunks(id, &blob, size) {
            if !self.control_scope().has(RemoteControlScope::KEYBOARD) {
                return false;
            }
            let Some(connection) = lock(&self.inner.connection).clone() else { return false };
            let sent = if relayed {
                let message = ControlMessage::ControlClipboard(ControlInput { sequence: 0, data: b64::encode(chunk) });
                self.inner.relay_send(&connection.conn, &message).unwrap_or(false)
            } else {
                let Some(sealer) = lock(&self.inner.input_sealer).clone() else { return false };
                let _turn = lock(&self.inner.input_send);
                let (sequence, data) = sealer.seal(&chunk);
                connection.try_send(&ControlMessage::ControlClipboard(ControlInput { sequence: sequence as i64, data: b64::encode(data) }))
            };
            if !sent {
                return false;
            }
            std::thread::sleep(Duration::from_millis(pace));
        }
        true
    }

    /// (2.0.3) A vibração que o jogo está pedindo (motor pesado, motor leve). Zeros sem o controle de jogo liberado.
    pub fn rumble(&self) -> (u8, u8) {
        let [large, small] = self.inner.rumble.load(Ordering::SeqCst).to_be_bytes();
        (large, small)
    }

    /// Conectado a um host que entende o controle remoto do PC.
    pub fn control_available(&self) -> bool {
        (lock(&self.inner.input_sealer).is_some() || self.inner.relay_available()) && lock(&self.inner.connection).is_some() && !self.is_self_view()
    }

    /// (2.0.3) Pelo servidor: o código da chave deste PC. Quem transmite vê o mesmo código em quem não conhece; se forem
    /// diferentes, alguém no meio trocou a chave.
    pub fn control_code(&self) -> Option<String> {
        let signer = self.inner.options.signer.as_ref()?;
        self.inner.relay_available().then(|| screenflow_security::signer::fingerprint(signer.public_key()))
    }

    /// (2.0.3) Assistindo pelo servidor sem o controle repassado: o servidor ou quem transmite é de uma versão antiga.
    pub fn control_needs_update(&self) -> bool {
        self.inner.options.via_server && self.inner.options.signer.is_some() && !self.inner.relay_available() && !self.is_self_view() && lock(&self.inner.connection).is_some()
    }

    /// (1.7.6) Quem transmite vendo a própria tela: não há o que controlar.
    pub fn is_self_view(&self) -> bool {
        self.inner.is_self_view()
    }

    /// Pede ao host para controlar o PC dele (o que vai em `scope`). É só um pedido: o host escolhe se libera e o quê.
    pub fn request_control(&self, scope: RemoteControlScope) -> bool {
        if !self.control_available() {
            return false;
        }
        let scope = scope & RemoteControlScope::ALL;
        let request = ControlRequest { wants_gamepad: scope.has(RemoteControlScope::GAMEPAD), scope: Some(i32::from(scope.0)) };
        let Some(connection) = lock(&self.inner.connection).clone() else { return false };
        if self.inner.relay_available() {
            return self.inner.relay_request(&connection.conn, request);
        }
        connection.try_send(&ControlMessage::ControlRequest(request))
    }

    /// Manda entrada (mouse, teclado, controle) para o host, selada com a chave da sessão. Sem liberação do host não
    /// manda nada.
    pub fn send_control_input(&self, events: &[RemoteInputEvent]) -> bool {
        if self.control_scope().is_none() || events.is_empty() {
            return false;
        }
        let Some(connection) = lock(&self.inner.connection).clone() else { return false };
        // Um tipo que o outro lado não conhece derrubaria o pacote inteiro.
        let relative = self.relative_mouse_available();
        let events: Vec<RemoteInputEvent> =
            events.iter().filter(|e| relative || e.kind != RemoteInputKind::MouseDelta).take(screenflow_control::event::MAX_EVENTS_PER_PACKET).copied().collect();
        let Ok(plain) = screenflow_control::event::write(&events) else { return false };
        // Pelo servidor vai no canal cifrado com quem transmite.
        if self.inner.relay_available() {
            let input = ControlMessage::ControlInput(ControlInput { sequence: 0, data: b64::encode(plain) });
            return self.inner.relay_send(&connection.conn, &input).unwrap_or(false);
        }
        let Some(sealer) = lock(&self.inner.input_sealer).clone() else { return false };
        // (1.6.3) Selar e mandar juntos: dois envios ao mesmo tempo podiam sair fora de ordem e o host descartava o mais
        // velho (se fosse o "soltar tudo", uma tecla ficava presa no PC dele).
        let _turn = lock(&self.inner.input_send);
        let (sequence, data) = sealer.seal(&plain);
        connection.try_send(&ControlMessage::ControlInput(ControlInput { sequence: sequence as i64, data: b64::encode(data) }))
    }
}

impl Drop for ViewerSession {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(inner: Arc<Inner>) {
    let mut backoff = Backoff::new(None, None, None);
    let mut wrong_pin = false;
    let host = inner.options.host.clone();
    while !inner.cancelled() {
        let following = lock(&inner.following).clone();
        match &following {
            Some(waiting) => inner.set_state(ConnectionState::Reconnecting, follow_text(&inner, waiting)),
            None if backoff.attempt() == 0 => inner.set_state(ConnectionState::Connecting, format!("Conectando em {host}…")),
            None => inner.set_state(ConnectionState::Reconnecting, format!("Reconectando em {host} (tentativa {})…", backoff.attempt())),
        }
        match connect_once(&inner, wrong_pin, &mut backoff) {
            Ok(()) => {
                wrong_pin = false;
                if inner.cancelled() {
                    break;
                }
                inner.set_state(ConnectionState::Reconnecting, "A conexão caiu. Reconectando…".into());
            }
            Err(Failure::HostLeft(farewell)) => {
                // A despedida diz que o host pode voltar: espera por ele em vez de encerrar.
                let follow = Follow { until: Instant::now() + farewell.resume_window(), farewell: farewell.clone() };
                log::info(&format!("Viewer: {} Esperando o host voltar por até {} s.", farewell.reason, farewell.resume_window().as_secs()));
                inner.set_state(ConnectionState::Reconnecting, follow_text(&inner, &follow));
                *lock(&inner.following) = Some(follow);
            }
            Err(Failure::Rejected { code, .. }) if code == Rejected::WRONG_PIN && inner.hooks.pin_provider.is_some() => {
                *lock(&inner.pin) = None;
                wrong_pin = true;
                continue; // pede o PIN de novo
            }
            Err(Failure::Rejected { code, message }) => {
                let waiting = lock(&inner.following).clone();
                match waiting {
                    // O servidor ainda não tem a transmissão nova (o host está começando): continua esperando.
                    Some(waiting) if still_coming(&inner, &code) => inner.set_state(ConnectionState::Reconnecting, follow_text(&inner, &waiting)),
                    _ => {
                        *lock(&inner.following) = None;
                        inner.host_ended.store(code == "bye", std::sync::atomic::Ordering::SeqCst);
                        inner.set_state(ConnectionState::Error, message);
                        return;
                    }
                }
            }
            Err(_) if inner.cancelled() => break,
            Err(Failure::Cancelled) => break,
            Err(failure) => {
                let waiting = lock(&inner.following).clone();
                let text = failure_text(&inner, &failure);
                match waiting {
                    Some(waiting) => {
                        log::debug(&format!("Esperando o host voltar: {text}"));
                        inner.set_state(ConnectionState::Reconnecting, follow_text(&inner, &waiting));
                    }
                    None => {
                        log::warn(&format!("Falha na conexão: {text}"));
                        inner.set_state(ConnectionState::Reconnecting, friendly_error(&inner, &failure));
                    }
                }
            }
        }

        let waiting = lock(&inner.following).clone();
        if let Some(following) = waiting {
            if Instant::now() >= following.until {
                // O host não voltou a tempo: agora sim acabou.
                *lock(&inner.following) = None;
                inner.set_state(ConnectionState::Error, following.farewell.reason);
                return;
            }
            if inner.sleep(FOLLOW_RETRY) {
                break;
            }
            continue;
        }
        if inner.sleep(backoff.next_delay()) {
            break;
        }
    }
    inner.set_state(ConnectionState::Closed, "Desconectado.".into());
}

/// Recusas que, esperando o host voltar, só querem dizer "ainda não": a transmissão nova não está no servidor.
fn still_coming(inner: &Inner, code: &str) -> bool {
    code == Rejected::NOT_FOUND || (inner.options.via_server && code == Rejected::DENIED)
}

/// O que o player mostra enquanto espera o host voltar.
fn follow_text(inner: &Inner, follow: &Follow) -> String {
    let name = lock(&inner.host_name).clone();
    let host = if name.is_empty() { inner.options.host.clone() } else { name };
    if follow.farewell.code.as_deref() == Some(Bye::SWITCHING) {
        let next = match follow.farewell.next_mode {
            Some(StreamMode::AudioOnly) => "a festa de música",
            Some(StreamMode::Camera) => "a câmera",
            Some(StreamMode::Screen) => "a tela",
            _ => "outra transmissão",
        };
        return format!("{host} está trocando para {next}. Você entra sozinho, não precisa sair.");
    }
    let left = follow.until.saturating_duration_since(Instant::now()).as_secs_f64();
    let minutes = ((left / 60.0).ceil() as i64).max(1);
    format!("{host} encerrou a transmissão. Se começar outra (tela, câmera ou festa de música) em até {minutes} min, você entra sozinho.")
}

fn failure_text(inner: &Inner, failure: &Failure) -> String {
    match failure {
        Failure::Rejected { message, .. } => message.clone(),
        Failure::HostLeft(bye) => bye.reason.clone(),
        Failure::Cancelled => "Cancelado.".into(),
        Failure::HostNotFound => format!("Não achei {}.", inner.options.host),
        Failure::Io(error) => error.to_string(),
        Failure::Protocol(message) => message.clone(),
    }
}

fn friendly_error(inner: &Inner, failure: &Failure) -> String {
    let host = &inner.options.host;
    match failure {
        Failure::HostNotFound => format!("Não achei {host}. Confira o endereço. Tentando de novo…"),
        Failure::Io(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
            if inner.options.via_server {
                format!("O servidor {host} não respondeu (o programa do servidor está aberto?). Tentando de novo…")
            } else {
                format!("O ScreenFlow não está transmitindo em {host}. Tentando de novo…")
            }
        }
        Failure::Io(error)
            if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::HostUnreachable | io::ErrorKind::NetworkUnreachable) =>
        {
            format!("Não deu para alcançar {host}. Confira a internet dos dois PCs. Tentando de novo…")
        }
        other => format!("Conexão perdida ({}). Tentando de novo…", failure_text(inner, other)),
    }
}

/// Um IP, ou o nome (MagicDNS) só com IPv4, dando preferência ao endereço do Tailscale.
fn resolve(host: &str) -> Option<Ipv4Addr> {
    if let Ok(address) = host.parse::<IpAddr>() {
        return match address {
            IpAddr::V4(v4) => Some(v4),
            IpAddr::V6(_) => None,
        };
    }
    let addresses: Vec<Ipv4Addr> = (host, 0)
        .to_socket_addrs()
        .ok()?
        .filter_map(|a| match a.ip() {
            IpAddr::V4(v4) => Some(v4),
            IpAddr::V6(_) => None,
        })
        .collect();
    addresses.iter().copied().find(|a| local_networks::is_tailscale(IpAddr::V4(*a))).or_else(|| addresses.first().copied())
}

fn connect_tcp(address: Ipv4Addr, port: u16) -> io::Result<TcpStream> {
    let stream = TcpStream::connect_timeout(&SocketAddr::new(IpAddr::V4(address), port), CONNECT_TIMEOUT)?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

fn read_handshake(reader: &mut Reader) -> Result<Option<ControlMessage>, Failure> {
    match reader.read(framing::HANDSHAKE_MAXIMUM_MESSAGE_BYTES)? {
        Received::Message(message) => Ok(Some(message)),
        Received::Unknown(_) => Ok(None),
    }
}

fn connect_once(inner: &Arc<Inner>, ask_pin_again: bool, backoff: &mut Backoff) -> Result<(), Failure> {
    let options = &inner.options;
    // Um IP (26.x do Radmin, 100.x do Tailscale, da rede local) ou, para o servidor, também o nome dele (MagicDNS).
    let Some((host_text, control_port)) = local_networks::try_split_host_port(Some(&options.host), options.control_port) else {
        return Err(Failure::rejected("address", "Digite um IP válido, por exemplo 26.12.34.56 ou 100.101.102.103."));
    };
    let port = u16::try_from(control_port).map_err(|_| Failure::rejected("address", "Porta inválida."))?;
    let main = resolve(&host_text).ok_or(Failure::HostNotFound)?;
    // (1.6.0) Todos os IPs do host (Radmin, Tailscale, rede local): tenta primeiro os da rede que este PC também tem.
    let mut addresses = vec![main];
    for alternate in &options.alternate_hosts {
        if let Ok(other) = alternate.parse::<Ipv4Addr>()
            && !addresses.contains(&other)
        {
            addresses.push(other);
        }
    }
    let last_worked = *lock(&inner.last_worked);
    let ordered = if addresses.len() == 1 {
        addresses
    } else {
        let all: Vec<IpAddr> = addresses.iter().map(|a| IpAddr::V4(*a)).collect();
        candidates::order(&all, &local_networks::list(), last_worked.map(IpAddr::V4))
    };
    let (stream, host_address) = match candidates::race(&ordered, move |address, _| connect_tcp(address, port), candidates::DEFAULT_STAGGER, &inner.cancelled) {
        Ok(found) => found,
        Err(RaceError::Cancelled) => return Err(Failure::Cancelled),
        Err(RaceError::NoCandidates) => return Err(Failure::HostNotFound),
        Err(RaceError::Failed(error)) => return Err(Failure::Io(error)),
    };
    if host_address != main && Some(host_address) != last_worked {
        log::info(&format!("Viewer: conectado pelo {host_address} (o host também atende lá)."));
    }
    *lock(&inner.last_worked) = Some(host_address);
    let local = stream.local_addr().map(|a| a.ip()).unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let udp = screenflow_net::media_socket::create_udp(local, 0)?;
    udp.set_read_timeout(Some(Duration::from_millis(250)))?;
    let udp_port = udp.local_addr()?.port();
    let route = if options.via_server {
        "pelo servidor ScreenFlow"
    } else if local_networks::is_radmin(IpAddr::V4(host_address)) {
        "direta pelo Radmin VPN"
    } else if local_networks::is_tailscale(IpAddr::V4(host_address)) {
        "direta pelo Tailscale"
    } else if local_networks::is_private(IpAddr::V4(host_address)) {
        "direta pela rede local"
    } else {
        "direta pela internet"
    };
    log::info(&format!("Viewer: rota {route} (UDP local {udp_port})."));

    let conn = Conn::new(stream)?;
    *lock(&inner.current) = Some(conn.clone());
    let result = handshake_and_run(inner, &conn, udp, udp_port, IpAddr::V4(host_address), &host_text, port, ask_pin_again, backoff);
    conn.close_now();
    lock(&inner.current).take();
    result
}

#[allow(clippy::too_many_arguments)]
fn handshake_and_run(
    inner: &Arc<Inner>, conn: &Arc<Conn>, udp: std::net::UdpSocket, udp_port: u16, host_address: IpAddr, host_text: &str, port: u16,
    ask_pin_again: bool, backoff: &mut Backoff,
) -> Result<(), Failure> {
    if inner.cancelled() {
        return Err(Failure::Cancelled);
    }
    let options = &inner.options;
    let mut reader = conn.reader()?;
    let exchange = KeyExchange::new();
    let mut features = modes::viewer_features();
    features.push(host_auth::FEATURE.into());
    if let Some(token) = &options.self_view_token {
        features.push(format!("{}{token}", modes::SELF_VIEW_PREFIX));
    }
    let hello = Hello {
        protocol: PROTOCOL_VERSION,
        app_version: DISPLAY_VERSION.into(),
        viewer_name: options.device_name.clone(),
        decoders: options.decoders.clone(),
        max_width: options.max_width,
        max_height: options.max_height,
        max_fps: options.max_fps,
        udp_port: i32::from(udp_port),
        public_key: exchange.public_key().into(),
        features: Some({
            let mut features = features;
            if inner.options.signer.is_some() {
                features.push(modes::FEATURE_RELAY_CONTROL.into());
            }
            features.push(modes::FEATURE_RUMBLE.into());
            features
        }),
        stream_id: options.stream_id.clone(),
    };
    if !conn.send(&ControlMessage::Hello(hello)) {
        return Err(io::Error::from(io::ErrorKind::BrokenPipe).into());
    }

    let challenge = match read_handshake(&mut reader)? {
        Some(ControlMessage::Rejected(early)) => return Err(Failure::Rejected { code: early.code, message: early.message }),
        Some(ControlMessage::Challenge(challenge)) => challenge,
        _ => return Err(Failure::Protocol("Resposta inesperada do host.".into())),
    };
    *lock(&inner.host_name) = challenge.host_name.clone();
    // (Segurança) Quem é o host, conferido antes de pedir o PIN ou mandar qualquer prova.
    verify_host(inner, &challenge, exchange.public_key(), host_text, port)?;

    // (1.6.0) Só para membros: o acesso do servidor vai na prova sozinho; o PIN só é pedido se o host recusar.
    let server_access = if challenge.members_only { options.server_access.clone() } else { None };
    if challenge.members_only && (server_access.is_none() || options.member_proof.is_none()) {
        return Err(Failure::rejected(Rejected::DENIED, "Esta transmissão é só para quem está no servidor de quem transmite."));
    }
    let pin_missing = lock(&inner.pin).as_deref().is_none_or(str::is_empty);
    let must_ask = if server_access.is_none() { pin_missing || ask_pin_again } else { ask_pin_again };
    if challenge.pin_required && must_ask {
        let answer = inner.hooks.pin_provider.as_ref().and_then(|provider| provider(ask_pin_again));
        let empty = answer.as_deref().is_none_or(str::is_empty);
        *lock(&inner.pin) = answer;
        if empty {
            let message = if options.via_server { "Este servidor pede senha." } else { "Este host pede PIN." };
            return Err(Failure::rejected(&format!("{}-missing", Rejected::WRONG_PIN), message));
        }
    }
    if inner.cancelled() {
        return Err(Failure::Cancelled);
    }

    let secret = exchange.derive_shared_secret(&challenge.public_key).ok_or_else(|| Failure::Protocol("Chave do host inválida.".into()))?;
    let transcript = session::transcript(exchange.public_key(), &challenge.public_key, &challenge.nonce);
    let pin = lock(&inner.pin).clone();
    let proof_secret = match &server_access {
        Some(access) => stream_access::proof_secret(pin.as_deref(), Some(access)),
        None if challenge.pin_required => pin,
        None => None,
    };
    let member = match (&server_access, &options.member_proof) {
        (Some(_), Some(prove)) => prove(&transcript),
        _ => None,
    };
    if server_access.is_some() && member.is_none() {
        return Err(Failure::rejected(Rejected::DENIED, "Sem a chave de assinatura deste PC não dá para entrar numa transmissão só para membros."));
    }
    let auth = Auth {
        proof: session::create_proof(&secret, proof_secret.as_deref(), &transcript),
        member: member.as_ref().map(StreamMemberProof::member_text),
        member_key: member.as_ref().map(|m| m.public_key.clone()),
        member_signature: member.as_ref().map(|m| m.signature.clone()),
    };
    conn.send(&ControlMessage::Auth(auth));
    let key = session::derive_media_key(&secret, &transcript);

    let welcome = loop {
        match read_handshake(&mut reader)? {
            Some(ControlMessage::PendingApproval(pending)) => {
                inner.set_state(ConnectionState::WaitingApproval, format!("{}: {}", challenge.host_name, pending.message));
            }
            Some(ControlMessage::Rejected(rejected)) => return Err(Failure::Rejected { code: rejected.code, message: rejected.message }),
            Some(ControlMessage::Welcome(welcome)) => break welcome,
            _ => {}
        }
    };

    let salt = b64::decode(&welcome.session_salt).ok_or_else(|| Failure::Protocol("Sal da sessão inválido.".into()))?;
    let cipher = PacketCipher::new(&key[..], &salt).map_err(|e| Failure::Protocol(format!("{e:?}")))?;
    let media_port = u16::try_from(welcome.media_port).map_err(|_| Failure::Protocol("Porta de mídia inválida.".into()))?;
    let connection = Active::new(
        inner.clone(),
        conn.clone(),
        udp,
        SocketAddr::new(host_address, media_port),
        cipher,
        PathProbeKey::new(&key[..]),
        welcome.stream.clone(),
        welcome.supports(modes::HOST_FEATURE_FRAME_NACK),
    );
    backoff.reset();
    if lock(&inner.following).take().is_some() {
        log::info(&format!("Viewer: o host voltou ({:?}); seguindo para a transmissão nova.", welcome.stream.mode));
    }
    inner.emit(ViewerEvent::VideoStall(None));
    inner.set_config(welcome.stream.clone());
    *lock(&inner.connection) = Some(connection.clone());
    inner.host_media_seek.store(welcome.supports(modes::HOST_FEATURE_MEDIA_SEEK), Ordering::SeqCst);
    // Pelo servidor, o "remote-input" do Welcome é o do servidor: o controle só vai pelo canal com quem transmite.
    let direct = !inner.options.via_server && welcome.supports(modes::HOST_FEATURE_REMOTE_INPUT);
    *lock(&inner.input_sealer) = direct.then(|| Arc::new(InputSealer::new(&key[..])));
    inner.reset_relayed(inner.options.via_server && inner.options.signer.is_some() && inner.options.stream_id.is_some() && welcome.supports(modes::FEATURE_RELAY_CONTROL));
    inner.set_control_grant(&ControlGrant::default());
    inner.reset_remote(welcome.supports(modes::HOST_FEATURE_REMOTE_CONTROL));
    let text = if welcome.stream.mode == StreamMode::AudioOnly {
        format!("Na festa de música de {}.", welcome.host_name)
    } else {
        format!("Conectado a {}.", welcome.host_name)
    };
    inner.set_state(ConnectionState::Connected, text);
    let result = connection.run(reader);
    lock(&inner.connection).take();
    lock(&inner.input_sealer).take();
    inner.reset_relayed(false);
    inner.set_control_grant(&ControlGrant::default());
    inner.reset_remote(false);
    result
}

/// Confere quem é o host antes de pedir o PIN ou mandar a prova. Pelo servidor ScreenFlow não vale (quem responde é o
/// servidor, que ainda não assina: docs/SEGURANCA.md), nem vendo a própria tela.
fn verify_host(inner: &Inner, challenge: &Challenge, viewer_public_key: &str, host: &str, port: u16) -> Result<(), Failure> {
    if inner.options.via_server || inner.is_self_view() {
        return Ok(());
    }
    let address = if i32::from(port) == DEFAULT_CONTROL_PORT { host.to_string() } else { format!("{host}:{port}") };
    let pin_key = pins::key(host, port);
    let pinned = lock(&inner.host_keys).as_ref().and_then(|store| store.find(&pin_key));
    let expected = lock(&inner.expected_host_key).clone();
    let (check, presented) = host_auth::check_host(challenge, viewer_public_key, &address, expected.as_deref(), pinned.as_deref())
        .map_err(|message| Failure::rejected(HOST_IDENTITY_REJECTED, message))?;
    let fingerprint = check.fingerprint.clone().unwrap_or_default();
    let previous = check.previous_fingerprint.clone().unwrap_or_default();
    let name = &challenge.host_name;
    let ask = |check: &HostIdentityCheck| inner.hooks.host_identity.as_ref().is_some_and(|provider| provider(check));
    let pin = || {
        if let (Some(store), Some(key)) = (lock(&inner.host_keys).as_mut(), presented.as_deref()) {
            store.pin(&pin_key, key);
        }
    };
    match check.decision {
        HostTrustDecision::Match => pin(),
        HostTrustDecision::New => {
            pin();
            log::info(&format!("Viewer: primeira conexão com {name} ({address}); chave do host {fingerprint} fixada."));
            // Só informa: a resposta é ignorada.
            let _ = ask(&check);
        }
        HostTrustDecision::Changed => {
            log::warn(&format!("Viewer: a chave de {name} ({address}) mudou: era {previous}, agora {fingerprint}."));
            if !ask(&check) {
                return Err(Failure::rejected(
                    HOST_IDENTITY_REJECTED,
                    format!(
                        "A chave de {name} ({address}) mudou (era {previous}, agora {fingerprint}). Paramos antes do PIN: confirme com a pessoa antes de aceitar a chave nova."
                    ),
                ));
            }
            pin();
            // Aceita nesta sessão: as reconexões seguem com a chave nova (a da presença pode demorar a mudar).
            *lock(&inner.expected_host_key) = presented.clone();
        }
        HostTrustDecision::Downgrade => {
            log::warn(&format!("Viewer: {name} ({address}) não assinou, mas este PC já tem a chave dele ({previous})."));
            return Err(Failure::rejected(
                HOST_IDENTITY_REJECTED,
                format!(
                    "{name} ({address}) não provou quem é, mas da outra vez provou (chave {previous}). Paramos antes do PIN: alguém pode estar no meio do caminho, ou a pessoa voltou para uma versão antiga do ScreenFlow."
                ),
            ));
        }
        HostTrustDecision::Legacy => {
            if !inner.legacy_accepted.load(Ordering::SeqCst) {
                log::warn(&format!("Viewer: {name} ({address}) usa uma versão sem a assinatura do host."));
                if !ask(&check) {
                    return Err(Failure::rejected(
                        HOST_IDENTITY_REJECTED,
                        format!("{name} ({address}) usa uma versão antiga do ScreenFlow, que não prova quem é. Peça para atualizar."),
                    ));
                }
                inner.legacy_accepted.store(true, Ordering::SeqCst);
            }
        }
    }
    *lock(&inner.host_fingerprint) = check.fingerprint;
    Ok(())
}
