//! O repasse das transmissões no servidor (1.4.1). Quem transmite manda uma cópia só para o servidor, e o servidor manda
//! para cada pessoa que assiste, cifrado para cada uma. O servidor não decodifica nada: abre cada pacote, guarda o vídeo
//! por alguns segundos (para atender os NACKs na hora) e cifra de novo para cada pessoa.
//!
//! Para quem transmite, o servidor é uma pessoa assistindo (com o pior caso de quem está assistindo por ele: o codec
//! que todos decodificam, a menor tela, o pior RTT e a pior perda). Para quem assiste, o servidor é o host: o
//! handshake, as mensagens e os pacotes são os mesmos de uma conexão direta. Porta de `Server/StreamRelay.cs`.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use base64::Engine;
use screenflow_net::gate::{ConnectionGate, FailureThrottle, Lease};
use screenflow_net::media_socket;
use screenflow_net::sender::MediaSender;
use screenflow_protocol::clock::{now_us, ClockSync, RateMeter};
use screenflow_protocol::control::{
    framing, Audience, AudioApps, Auth, BandwidthTestRequest, BandwidthTestResult, Bye, Challenge, ControlMessage, FramingError, Hello,
    KeyframeRequest, MediaCommandResult, MediaState, Nack, PendingApproval, Ping, Pong, Publish, PublishAccepted, Received, Rejected, Tunnel,
    RemoteState, Stats, StreamConfig, StreamMode, VideoCodec, Welcome,
};
use screenflow_protocol::discovery::{DiscoveryAnnouncement, APP_NAME};
use screenflow_protocol::endpoints;
use screenflow_protocol::media::{flags, packetizer, video_track, MediaHeader, MediaPacketType};
use screenflow_protocol::modes;
use screenflow_protocol::remote::{self, RequestLimiter};
use screenflow_protocol::seek::RequestDeduper;
use screenflow_room::{culture, log, text};
use screenflow_security::cipher::{PacketCipher, TAG_SIZE};
use screenflow_security::key_exchange::KeyExchange;
use screenflow_security::path_probe::{self, PathProbeKey};
use screenflow_security::{session, PROTOCOL_VERSION};
use uuid::Uuid;

use screenflow_net::conn::{Conn, Reader};
use crate::options::{ServerOptions, DISPLAY_VERSION};
use crate::track_cache::RelayTrackCache;
use crate::Listeners;

const ALL_CODECS: [VideoCodec; 3] = [VideoCodec::Av1, VideoCodec::Hevc, VideoCodec::H264];

/// Uma transmissão no servidor, para a tela do servidor e o console.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerStreamInfo {
    pub id: Uuid,
    pub host_name: String,
    pub mode: StreamMode,
    pub online: bool,
    pub viewers: i32,
    pub viewer_names: Vec<String>,
    pub video: String,
    pub in_mbps: f64,
    pub out_mbps: f64,
    pub loss_rate: f64,
}

pub fn codec_label(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::Av1 => "AV1",
        VideoCodec::Hevc => "HEVC",
        VideoCodec::H264 => "H.264",
    }
}

/// Milissegundos de um relógio monotônico (o `Environment.TickCount64` do C#).
fn tick_ms() -> i64 {
    now_us() / 1000
}

fn epoch_ms() -> i64 {
    crate::room_relay::now_ms()
}

fn clean_name(name: &str, fallback: &str) -> String {
    let clean = text::clean_name(Some(name));
    if clean.is_empty() { fallback.to_string() } else { clean }
}

fn bye(reason: &str) -> ControlMessage {
    ControlMessage::Bye(Bye { reason: reason.into(), ..Bye::default() })
}

fn rejected(code: &str, message: impl Into<String>) -> ControlMessage {
    ControlMessage::Rejected(Rejected { code: code.into(), message: message.into() })
}

// ───────────────────────── Estado ─────────────────────────

/// O que todo mundo que assiste uma transmissão aguenta: o codec em comum, a menor tela e o menor FPS.
#[derive(Clone, Debug, PartialEq)]
pub struct AudienceLimits {
    pub viewers: i32,
    pub names: Vec<String>,
    pub decoders: Vec<VideoCodec>,
    pub max_width: i32,
    pub max_height: i32,
    pub max_fps: i32,
}

impl AudienceLimits {
    pub fn nobody() -> Self {
        Self { viewers: 0, names: Vec::new(), decoders: ALL_CODECS.to_vec(), max_width: 7680, max_height: 4320, max_fps: 240 }
    }

    pub fn to_message(&self) -> ControlMessage {
        ControlMessage::Audience(Audience {
            viewers: self.viewers,
            names: self.names.clone(),
            decoders: self.decoders.clone(),
            max_width: self.max_width,
            max_height: self.max_height,
            max_fps: self.max_fps,
        })
    }
}

#[derive(Default)]
struct LossWindow {
    highest: u64,
    window_start: u64,
    received: i64,
    loss_rate: f64,
}

/// A conexão de quem transmite com o servidor.
struct Upstream {
    conn: Arc<Conn>,
    address: IpAddr,
    cipher: PacketCipher,
    media: Mutex<SocketAddr>,
    clock: Mutex<ClockSync>,
    farewell: Mutex<Option<Bye>>,
    window: Mutex<LossWindow>,
    bytes: RateMeter,
    probe_bytes: AtomicI64,
    probe_count: AtomicI64,
    /// Quem transmite sabe receber o controle remoto pelo servidor.
    relays_control: bool,
}

impl Upstream {
    fn media(&self) -> SocketAddr {
        *self.media.lock().unwrap()
    }

    fn send(&self, message: &ControlMessage) {
        self.conn.send(message);
    }

    fn round_trip_ms(&self) -> f64 {
        self.clock.lock().unwrap().round_trip_ms()
    }

    fn loss_rate(&self) -> f64 {
        self.window.lock().unwrap().loss_rate
    }

    fn in_kbps(&self) -> f64 {
        self.bytes.per_second(now_us()) as f64 * 8.0 / 1000.0
    }

    fn count(&self, packet_number: u64, length: usize) {
        let mut window = self.window.lock().unwrap();
        window.received += 1;
        if packet_number > window.highest {
            window.highest = packet_number;
        }
        if window.window_start == 0 {
            window.window_start = packet_number;
        }
        drop(window);
        self.bytes.add(length as i64, now_us());
    }

    /// Fecha a janela de 1 s da perda entre quem transmite e o servidor.
    fn close_window(&self) {
        let mut window = self.window.lock().unwrap();
        let received = std::mem::take(&mut window.received);
        let expected = window.highest.wrapping_sub(window.window_start) as f64;
        window.window_start = window.highest;
        window.loss_rate = if expected <= 0.0 { 0.0 } else { (1.0 - received as f64 / expected).clamp(0.0, 1.0) };
    }
}

impl Drop for Upstream {
    fn drop(&mut self) {
        self.conn.close_now();
    }
}

/// Uma pessoa assistindo pelo servidor.
struct Subscriber {
    id: Uuid,
    name: String,
    conn: Arc<Conn>,
    /// Para onde vai a mídia: começa no IP da conexão com a porta que a pessoa informou e passa a ser o endereço de onde
    /// o sinal de caminho dela chega de verdade (atrás de um NAT a porta muda).
    media_address: Mutex<SocketAddr>,
    probe_key: PathProbeKey,
    /// O número do último sinal aceito (um repetido não muda o endereço).
    probe_sequence: AtomicU64,
    /// Estatísticas seguidas dizendo que nada chega.
    silent_reports: AtomicU32,
    cipher: PacketCipher,
    hello: Hello,
    remote: bool,
    media_seek: bool,
    packet_counter: AtomicU64,
    streaming: AtomicBool,
    left_behind: AtomicBool,
    last_stats: Mutex<Option<Stats>>,
    limiter: Mutex<RequestLimiter>,
    requests: Mutex<RequestDeduper>,
    /// Os quadros do controle remoto desta pessoa (um orçamento só deles).
    tunnel: Mutex<TunnelBudget>,
}

impl Subscriber {
    fn streaming(&self) -> bool {
        self.streaming.load(Ordering::SeqCst)
    }

    fn send(&self, message: &ControlMessage) {
        self.conn.send(message);
    }

    fn media_address(&self) -> SocketAddr {
        *self.media_address.lock().unwrap()
    }

    /// Os primeiros 8 dígitos do id da sessão, para ligar as linhas do registro.
    fn tag(&self) -> String {
        self.id.simple().to_string()[..8].to_string()
    }
}

/// Folga para o mouse e o controle de jogo (no máximo uns 250 quadros por segundo) sem deixar alguém encher a fila de
/// quem transmite.
const TUNNEL_PER_SECOND: f64 = 400.0;
const TUNNEL_BURST: f64 = 800.0;
const TUNNEL_MAX_DATA: usize = 8 * 1024;

#[derive(Default)]
struct TunnelBudget {
    used: bool,
    tokens: f64,
    at_ms: i64,
}

impl TunnelBudget {
    fn take(&mut self, now_ms: i64) -> bool {
        self.tokens = if self.used { (self.tokens + (now_ms - self.at_ms).max(0) as f64 / 1000.0 * TUNNEL_PER_SECOND).min(TUNNEL_BURST) } else { TUNNEL_BURST };
        (self.used, self.at_ms) = (true, now_ms);
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }
}

/// O quadro que avisa uma ponta de que o canal do controle acabou.
fn tunnel_closed(peer: String) -> ControlMessage {
    ControlMessage::Tunnel(Tunnel { peer, data: "{\"f\":\"close\"}".into() })
}

struct StreamState {
    host_name: String,
    host_version: String,
    mode: StreamMode,
    camera_overlay: bool,
    config: StreamConfig,
    remote: RemoteState,
    media: MediaState,
    media_at: i64,
    apps: AudioApps,
    main: Arc<RelayTrackCache>,
    camera: Arc<RelayTrackCache>,
    upstream: Option<Arc<Upstream>>,
    last_address: Option<IpAddr>,
    offline_since: Option<Instant>,
    farewell: Option<Bye>,
    is_ended: bool,
    end_reason: Option<String>,
    subscribers: Vec<Arc<Subscriber>>,
    audience: Arc<Vec<Arc<Subscriber>>>,
    asked: HashMap<(i32, u32, i32), i64>,
    last_keyframe_main: i64,
    last_keyframe_camera: i64,
}

/// Uma transmissão no servidor: a conexão de quem transmite (ou a espera por ela) e quem está assistindo.
struct RelayedStream {
    id: Uuid,
    state: Mutex<StreamState>,
    requests: Mutex<HashMap<i64, (Uuid, i64)>>,
    next_request: AtomicI64,
    out: RateMeter,
    change: (Mutex<u64>, Condvar),
}

fn main_cache() -> Arc<RelayTrackCache> {
    Arc::new(RelayTrackCache::new(256, MediaPacketType::Video))
}

fn camera_cache() -> Arc<RelayTrackCache> {
    Arc::new(RelayTrackCache::new(96, MediaPacketType::CameraVideo))
}

impl RelayedStream {
    fn new(id: Uuid) -> Self {
        Self {
            id,
            state: Mutex::new(StreamState {
                host_name: String::new(),
                host_version: String::new(),
                mode: StreamMode::Screen,
                camera_overlay: false,
                config: StreamConfig {
                    codec: VideoCodec::H264,
                    audio_sample_rate: 48000,
                    audio_channels: 2,
                    video_enabled: false,
                    ..StreamConfig::default()
                },
                remote: RemoteState::default(),
                media: MediaState::default(),
                media_at: 0,
                apps: AudioApps::default(),
                main: main_cache(),
                camera: camera_cache(),
                upstream: None,
                last_address: None,
                offline_since: None,
                farewell: None,
                is_ended: false,
                end_reason: None,
                subscribers: Vec::new(),
                audience: Arc::new(Vec::new()),
                asked: HashMap::new(),
                last_keyframe_main: i64::MIN / 2,
                last_keyframe_camera: i64::MIN / 2,
            }),
            requests: Mutex::new(HashMap::new()),
            next_request: AtomicI64::new(0),
            out: RateMeter::default(),
            change: (Mutex::new(0), Condvar::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, StreamState> {
        self.state.lock().unwrap()
    }

    fn upstream(&self) -> Option<Arc<Upstream>> {
        self.lock().upstream.clone()
    }

    fn host_name(&self) -> String {
        self.lock().host_name.clone()
    }

    fn viewers(&self) -> i32 {
        self.lock().subscribers.iter().filter(|s| s.streaming()).count() as i32
    }

    fn subscribers(&self) -> Vec<Arc<Subscriber>> {
        self.lock().subscribers.clone()
    }

    fn cache_for(&self, track: i32) -> Option<Arc<RelayTrackCache>> {
        let state = self.lock();
        match track {
            video_track::CAMERA => Some(state.camera.clone()),
            video_track::MAIN => Some(state.main.clone()),
            _ => None,
        }
    }

    /// Quem transmite (re)conectou. Devolve a conexão anterior, que precisa ser fechada.
    fn attach(&self, upstream: Arc<Upstream>) -> Option<Arc<Upstream>> {
        let previous = {
            let mut state = self.lock();
            let previous = state.upstream.replace(upstream.clone());
            state.last_address = Some(upstream.address);
            state.offline_since = None;
            // Pacotes e números de frame novos: o que estava guardado é de outra conexão.
            state.main = main_cache();
            state.camera = camera_cache();
            state.asked.clear();
            previous
        };
        self.signal();
        previous
    }

    /// A conexão de quem transmite caiu: quem está assistindo é desconectado sem despedida (reconecta sozinho e espera).
    fn go_offline(&self, farewell: Option<Bye>) {
        let streaming: Vec<Arc<Subscriber>> = {
            let mut state = self.lock();
            state.upstream = None;
            state.farewell = farewell;
            state.offline_since = Some(Instant::now());
            state.subscribers.iter().filter(|s| s.streaming()).cloned().collect()
        };
        for subscriber in streaming {
            if subscriber.tunnel.lock().unwrap().used {
                subscriber.send(&tunnel_closed(String::new()));
            }
            self.left_behind(&subscriber);
        }
        self.signal();
    }

    /// Quem transmite saiu e esta pessoa estava assistindo: (1.5.0) quem entende a despedida com volta espera; os
    /// outros só reconectam (como sempre fizeram numa queda).
    fn left_behind(&self, subscriber: &Subscriber) {
        if subscriber.left_behind.swap(true, Ordering::SeqCst) {
            return;
        }
        let farewell = self.lock().farewell.clone();
        match farewell {
            Some(farewell) if farewell.can_resume() && subscriber.hello.supports(modes::FEATURE_FOLLOW_HOST) => {
                subscriber.conn.send_then_close(&ControlMessage::Bye(farewell));
            }
            _ => subscriber.conn.close_now(),
        }
    }

    fn ended(&self, reason: &str) {
        {
            let mut state = self.lock();
            state.is_ended = true;
            state.end_reason = Some(reason.to_string());
        }
        self.signal();
    }

    fn wait_for_change(&self, timeout: Duration) {
        let (lock, condvar) = &self.change;
        let guard = lock.lock().unwrap();
        let start = *guard;
        let _ = condvar.wait_timeout_while(guard, timeout, |generation| *generation == start).unwrap();
    }

    fn signal(&self) {
        let (lock, condvar) = &self.change;
        *lock.lock().unwrap() += 1;
        condvar.notify_all();
    }

    /// Alguém entrou ou saiu: a lista de quem recebe muda e quem transmite fica sabendo.
    fn audience_changed(&self) {
        let upstream = {
            let mut state = self.lock();
            state.audience = Arc::new(state.subscribers.iter().filter(|s| s.streaming()).cloned().collect());
            state.upstream.clone()
        };
        if let Some(upstream) = upstream {
            upstream.send(&self.limits().to_message());
        }
        self.signal();
    }

    /// O que todo mundo (inclusive quem ainda está entrando) aguenta.
    fn limits(&self) -> AudienceLimits {
        let people = self.subscribers();
        if people.is_empty() {
            return AudienceLimits::nobody();
        }
        let decoders: Vec<VideoCodec> = ALL_CODECS.into_iter().filter(|c| people.iter().all(|p| p.hello.decoders.contains(c))).collect();
        AudienceLimits {
            viewers: people.iter().filter(|p| p.streaming()).count() as i32,
            names: people.iter().filter(|p| p.streaming()).map(|p| p.name.clone()).take(64).collect(),
            decoders: if decoders.is_empty() { ALL_CODECS.to_vec() } else { decoders },
            max_width: people.iter().map(|p| p.hello.max_width).min().unwrap_or(0),
            max_height: people.iter().map(|p| p.hello.max_height).min().unwrap_or(0),
            max_fps: people.iter().map(|p| p.hello.max_fps).min().unwrap_or(0),
        }
    }

    /// Manda uma mensagem de quem transmite para todo mundo que assiste (só para quem entende, se for dos controles).
    fn broadcast(&self, message: &ControlMessage, remote_only: bool) {
        for subscriber in self.subscribers() {
            if subscriber.streaming() && (!remote_only || subscriber.remote) {
                subscriber.send(message);
            }
        }
    }

    /// Quem acabou de entrar recebe o estado atual dos controles (a posição da música é a de agora).
    fn send_snapshot(&self, subscriber: &Subscriber) {
        if !subscriber.remote {
            return;
        }
        let (remote_state, mut media, media_at, apps) = {
            let state = self.lock();
            (state.remote.clone(), state.media.clone(), state.media_at, state.apps.clone())
        };
        subscriber.send(&ControlMessage::RemoteState(remote_state));
        if media.playing {
            let elapsed = (tick_ms() - media_at) as f64 / 1000.0;
            media.position_seconds = remote::position_at(&media, elapsed);
        }
        subscriber.send(&ControlMessage::MediaState(media));
        subscriber.send(&ControlMessage::AudioApps(apps));
    }

    /// Passa o pedido de quem assiste para quem transmite, com o nome da pessoa e um número do servidor (os números de
    /// pessoas diferentes podem coincidir). A resposta volta para quem pediu, com o número dela.
    fn forward_request(&self, subscriber: &Subscriber, message: ControlMessage) {
        let Some(upstream) = self.upstream() else { return };
        if !subscriber.remote || !subscriber.limiter.lock().unwrap().try_take(tick_ms()) {
            return;
        }
        let forwarded = match message {
            ControlMessage::MediaCommand(mut command) => {
                if !subscriber.requests.lock().unwrap().is_new(command.request_id) {
                    return;
                }
                let mut id = 0;
                if command.request_id != 0 {
                    id = self.next_request.fetch_add(1, Ordering::SeqCst) + 1;
                    let mut requests = self.requests.lock().unwrap();
                    requests.insert(id, (subscriber.id, command.request_id));
                    if requests.len() > 512 {
                        requests.retain(|k, _| *k >= id - 256);
                    }
                }
                command.request_id = id;
                command.from = Some(subscriber.name.clone());
                ControlMessage::MediaCommand(command)
            }
            ControlMessage::QualityRequest(mut quality) => {
                quality.from = Some(subscriber.name.clone());
                ControlMessage::QualityRequest(quality)
            }
            ControlMessage::AudioAppsRequest(mut apps) => {
                apps.from = Some(subscriber.name.clone());
                ControlMessage::AudioAppsRequest(apps)
            }
            _ => return,
        };
        upstream.send(&forwarded);
    }

    /// Controle remoto de quem assiste para quem transmite. O conteúdo não é lido (nem daria: é cifrado). Passou do
    /// orçamento: nada é engolido em silêncio (uma tecla ficaria presa), o canal é encerrado nas duas pontas.
    fn forward_tunnel(&self, subscriber: &Subscriber, tunnel: Tunnel) {
        let Some(upstream) = self.upstream().filter(|u| u.relays_control) else { return };
        if !subscriber.streaming() || !subscriber.hello.supports(modes::FEATURE_RELAY_CONTROL) || tunnel.data.len() > TUNNEL_MAX_DATA {
            return;
        }
        let peer = subscriber.id.simple().to_string();
        if !subscriber.tunnel.lock().unwrap().take(tick_ms()) {
            log::warn(&format!("Servidor: controle remoto de {} encerrado: quadros demais.", subscriber.name));
            upstream.conn.send(&tunnel_closed(peer));
            subscriber.send(&tunnel_closed(String::new()));
            return;
        }
        upstream.send(&ControlMessage::Tunnel(Tunnel { peer, data: tunnel.data }));
    }

    /// Controle remoto de quem transmite para uma pessoa.
    fn route_tunnel(&self, tunnel: Tunnel) {
        let Ok(id) = Uuid::parse_str(&tunnel.peer) else { return };
        let subscriber = self.lock().subscribers.iter().find(|s| s.id == id).cloned();
        if let Some(subscriber) = subscriber
            && subscriber.streaming()
            && subscriber.hello.supports(modes::FEATURE_RELAY_CONTROL)
            && tunnel.data.len() <= TUNNEL_MAX_DATA
        {
            subscriber.send(&ControlMessage::Tunnel(Tunnel { peer: String::new(), data: tunnel.data }));
        }
    }

    fn route_result(&self, mut result: MediaCommandResult) {
        let Some((subscriber_id, original)) = self.requests.lock().unwrap().remove(&result.request_id) else { return };
        let subscriber = self.lock().subscribers.iter().find(|s| s.id == subscriber_id).cloned();
        if let Some(subscriber) = subscriber
            && subscriber.streaming()
            && subscriber.media_seek
        {
            result.request_id = original;
            subscriber.send(&ControlMessage::MediaCommandResult(result));
        }
    }

    /// Pede um keyframe a quem transmite, no máximo um a cada 250 ms por faixa (vários pedindo juntos viram um).
    fn request_keyframe(&self, track: i32, force: bool) {
        let upstream = {
            let mut state = self.lock();
            let Some(upstream) = state.upstream.clone() else { return };
            let now = tick_ms();
            let last = if track == video_track::CAMERA { &mut state.last_keyframe_camera } else { &mut state.last_keyframe_main };
            if !force && now - *last < 250 {
                return;
            }
            *last = now;
            upstream
        };
        upstream.send(&ControlMessage::KeyframeRequest(KeyframeRequest { reason: "servidor".into(), track }));
    }

    /// Pede a quem transmite o que o servidor não tem. Cada pacote é pedido uma vez por RTT, mesmo que várias pessoas
    /// peçam. `indices` vazio pede o frame inteiro.
    fn ask_upstream(&self, track: i32, frame_id: u32, indices: &[u16]) {
        let Some(upstream) = self.upstream() else { return };
        let now = tick_ms();
        let wait = (upstream.round_trip_ms() * 1.2 + 10.0).clamp(25.0, 250.0) as i64;
        let mut ask = Vec::new();
        {
            let mut state = self.lock();
            if indices.is_empty() {
                let key = (track, frame_id, -1);
                if state.asked.get(&key).is_some_and(|at| now - at < wait) {
                    return;
                }
                state.asked.insert(key, now);
            } else {
                for &index in indices {
                    let key = (track, frame_id, index as i32);
                    if state.asked.get(&key).is_some_and(|at| now - at < wait) {
                        continue;
                    }
                    state.asked.insert(key, now);
                    ask.push(index);
                }
                if ask.is_empty() {
                    return;
                }
            }
        }
        upstream.send(&ControlMessage::Nack(Nack { frame_id, missing: ask, track }));
    }

    fn prune(&self) {
        let now = tick_ms();
        let mut state = self.lock();
        if state.asked.len() >= 256 {
            state.asked.retain(|_, at| now - *at <= 2000);
        }
    }

    fn count_out(&self, payload_bytes: usize, copies: usize) {
        if copies > 0 {
            self.out.add(((payload_bytes + MediaHeader::SIZE + TAG_SIZE) * copies) as i64, now_us());
        }
    }

    /// As estatísticas que vão para quem transmite: a pior perda (entre ele e o servidor ou do servidor até alguém), o
    /// RTT dele até o servidor somado ao pior RTT até quem assiste, e o pior que alguém recebe e decodifica.
    fn stats(&self, upstream: &Upstream) -> Option<Stats> {
        let samples: Vec<Stats> =
            self.subscribers().iter().filter(|s| s.streaming()).filter_map(|s| s.last_stats.lock().unwrap().clone()).collect();
        if samples.is_empty() {
            return None;
        }
        let max = |f: fn(&Stats) -> f64| samples.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
        let min = |f: fn(&Stats) -> f64| samples.iter().map(f).fold(f64::INFINITY, f64::min);
        Some(Stats {
            loss_rate: upstream.loss_rate().max(max(|s| s.loss_rate)),
            round_trip_ms: upstream.round_trip_ms() + max(|s| s.round_trip_ms),
            received_kbps: upstream.in_kbps().min(min(|s| s.received_kbps)),
            decode_fps: min(|s| s.decode_fps),
            latency_ms: max(|s| s.latency_ms),
            jitter_ms: max(|s| s.jitter_ms),
        })
    }

    fn info(&self) -> ServerStreamInfo {
        let (config, upstream, host_name, mode, mut viewers) = {
            let state = self.lock();
            let viewers: Vec<String> = state.subscribers.iter().filter(|s| s.streaming()).map(|s| s.name.clone()).collect();
            (state.config.clone(), state.upstream.clone(), state.host_name.clone(), state.mode, viewers)
        };
        viewers.sort_by(|a, b| culture::compare_ignore_case(a, b));
        let video = if !config.video_enabled {
            "só áudio".to_string()
        } else {
            format!("{} {}x{} {} FPS", codec_label(config.codec), config.width, config.height, config.fps)
        };
        ServerStreamInfo {
            id: self.id,
            host_name,
            mode,
            online: upstream.is_some(),
            viewers: viewers.len() as i32,
            viewer_names: viewers,
            video,
            in_mbps: upstream.as_ref().map_or(0.0, |u| u.in_kbps()) / 1000.0,
            out_mbps: self.out.per_second(now_us()) as f64 * 8.0 / 1_000_000.0,
            loss_rate: upstream.as_ref().map_or(0.0, |u| u.loss_rate()),
        }
    }

    fn dispose(&self) {
        let (upstream, subscribers) = {
            let mut state = self.lock();
            (state.upstream.take(), std::mem::take(&mut state.subscribers))
        };
        if let Some(upstream) = upstream {
            upstream.conn.close_now();
        }
        for subscriber in subscribers {
            subscriber.conn.close_now();
        }
        self.signal();
    }
}

// ───────────────────────── O repasse ─────────────────────────

struct Shared {
    options: ServerOptions,
    /// O `_gate` do C#: entrada e saída de quem transmite e o fim de uma transmissão.
    gate: Mutex<()>,
    streams: Mutex<HashMap<Uuid, Arc<RelayedStream>>>,
    sources: Mutex<HashMap<SocketAddr, Arc<RelayedStream>>>,
    failures: FailureThrottle,
    handshakes: ConnectionGate,
    stopping: AtomicBool,
    media: OnceLock<Arc<UdpSocket>>,
    sender: OnceLock<MediaSender>,
    listen: Mutex<Option<SocketAddr>>,
    control_port: AtomicI32,
    media_port: AtomicI32,
    conns: Mutex<Vec<Weak<Conn>>>,
    changed: Listeners,
    handshake_timeout: Duration,
    password_timeout: Duration,
}

pub struct StreamRelay {
    shared: Arc<Shared>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl StreamRelay {
    pub fn new(options: ServerOptions, changed: Listeners) -> Self {
        Self::with_timeouts(options, changed, Duration::from_secs(20), Duration::from_secs(60))
    }

    /// Com prazos próprios para o handshake e para digitar a senha (os testes usam prazos curtos).
    pub fn with_timeouts(options: ServerOptions, changed: Listeners, handshake_timeout: Duration, password_timeout: Duration) -> Self {
        let control_port = options.control_port;
        let media_port = options.media_port;
        Self {
            shared: Arc::new(Shared {
                options,
                gate: Mutex::new(()),
                streams: Mutex::new(HashMap::new()),
                sources: Mutex::new(HashMap::new()),
                failures: FailureThrottle::default(),
                handshakes: ConnectionGate::default(),
                stopping: AtomicBool::new(false),
                media: OnceLock::new(),
                sender: OnceLock::new(),
                listen: Mutex::new(None),
                control_port: AtomicI32::new(control_port),
                media_port: AtomicI32::new(media_port),
                conns: Mutex::new(Vec::new()),
                changed,
                handshake_timeout,
                password_timeout,
            }),
            threads: Mutex::new(Vec::new()),
        }
    }

    /// A porta TCP de verdade (com a porta 0 nas opções, a que o sistema escolheu).
    pub fn control_port(&self) -> i32 {
        self.shared.control_port.load(Ordering::SeqCst)
    }

    pub fn media_port(&self) -> i32 {
        self.shared.media_port.load(Ordering::SeqCst)
    }

    /// Quantos handshakes estão em andamento (para os testes e o console).
    pub fn pending_handshakes(&self) -> usize {
        self.shared.handshakes.active()
    }

    /// Uma função que devolve a porta TCP (para a sala anunciar).
    pub fn control_port_fn(&self) -> impl Fn() -> i32 + Send + Sync + 'static {
        let shared = Arc::downgrade(&self.shared);
        move || shared.upgrade().map_or(0, |s| s.control_port.load(Ordering::SeqCst))
    }

    /// Uma função que devolve os anúncios das transmissões no ar (para a sala mandar para todo mundo).
    pub fn announcements_fn(&self) -> impl Fn() -> Vec<DiscoveryAnnouncement> + Send + Sync + 'static {
        let shared = Arc::downgrade(&self.shared);
        move || shared.upgrade().map_or_else(Vec::new, |s| announcements(&s))
    }

    pub fn announcements(&self) -> Vec<DiscoveryAnnouncement> {
        announcements(&self.shared)
    }

    pub fn streams(&self) -> Vec<ServerStreamInfo> {
        let list: Vec<Arc<RelayedStream>> = self.shared.streams.lock().unwrap().values().cloned().collect();
        let mut infos: Vec<ServerStreamInfo> = list.iter().map(|s| s.info()).collect();
        infos.sort_by(|a, b| culture::compare_ignore_case(&a.host_name, &b.host_name));
        infos
    }

    pub fn start(&self) -> io::Result<()> {
        let options = &self.shared.options;
        let bind = IpAddr::V4(options.bind_address);
        let media = Arc::new(media_socket::create_udp(bind, options.media_port as u16)?);
        media.set_read_timeout(Some(Duration::from_millis(250)))?;
        let listener = TcpListener::bind(SocketAddr::new(bind, options.control_port as u16))?;
        let listen = listener.local_addr()?;
        self.shared.control_port.store(listen.port() as i32, Ordering::SeqCst);
        self.shared.media_port.store(media.local_addr()?.port() as i32, Ordering::SeqCst);
        *self.shared.listen.lock().unwrap() = Some(listen);
        let _ = self.shared.sender.set(MediaSender::new(media.clone()));
        let _ = self.shared.media.set(media.clone());
        let mut threads = self.threads.lock().unwrap();
        let shared = self.shared.clone();
        threads.push(std::thread::Builder::new().name("ScreenFlow servidor: mídia".into()).spawn(move || receive_loop(&shared, &media))?);
        let shared = self.shared.clone();
        threads.push(std::thread::Builder::new().name("ScreenFlow servidor: conexões".into()).spawn(move || accept_loop(&shared, &listener))?);
        let shared = self.shared.clone();
        threads.push(std::thread::Builder::new().name("ScreenFlow servidor: relógio".into()).spawn(move || timer_loop(&shared))?);
        log::info(&format!("Servidor: transmissões na porta TCP {} e mídia na porta UDP {}.", self.control_port(), self.media_port()));
        Ok(())
    }

    /// Desliga: avisa quem assiste, fecha as conexões e para as threads.
    pub fn stop(&self) {
        if self.shared.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        let streams: Vec<Arc<RelayedStream>> = self.shared.streams.lock().unwrap().drain().map(|(_, s)| s).collect();
        let mut farewells = Vec::new();
        for stream in &streams {
            for subscriber in stream.subscribers() {
                subscriber.conn.send_then_close(&bye("O servidor foi desligado."));
                farewells.push(subscriber.conn.clone());
            }
        }
        // Até 300 ms para as despedidas saírem.
        let deadline = Instant::now() + Duration::from_millis(300);
        while Instant::now() < deadline && farewells.iter().any(|c| !c.is_closed()) {
            std::thread::sleep(Duration::from_millis(10));
        }
        // Acorda o accept com uma conexão a ele mesmo.
        if let Some(mut listen) = *self.shared.listen.lock().unwrap() {
            if listen.ip().is_unspecified() {
                listen.set_ip(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
            }
            let _ = TcpStream::connect_timeout(&listen, Duration::from_millis(500));
        }
        for stream in &streams {
            stream.dispose();
        }
        self.shared.sources.lock().unwrap().clear();
        for conn in self.shared.conns.lock().unwrap().drain(..) {
            if let Some(conn) = conn.upgrade() {
                conn.close_now();
            }
        }
        for thread in self.threads.lock().unwrap().drain(..) {
            let _ = thread.join();
        }
    }
}

impl Drop for StreamRelay {
    fn drop(&mut self) {
        self.stop();
    }
}

fn announcements(shared: &Shared) -> Vec<DiscoveryAnnouncement> {
    let streams: Vec<Arc<RelayedStream>> = shared.streams.lock().unwrap().values().cloned().collect();
    streams
        .iter()
        .filter_map(|s| {
            let (online, host_name, host_version, mode, camera_overlay) = {
                let state = s.lock();
                (state.upstream.is_some(), state.host_name.clone(), state.host_version.clone(), state.mode, state.camera_overlay)
            };
            online.then(|| DiscoveryAnnouncement {
                app: APP_NAME.into(),
                protocol: PROTOCOL_VERSION,
                host_name,
                address: "0.0.0.0".into(),
                control_port: shared.control_port.load(Ordering::SeqCst),
                version: host_version,
                pin_required: shared.options.has_password(),
                viewers: s.viewers(),
                mode: mode as i32,
                camera_overlay,
                stream: Some(s.id.simple().to_string()),
                via: Some(shared.options.name.clone()),
                addresses: None,
                members_only: false,
            })
        })
        .collect()
}

fn notify(shared: &Shared) {
    shared.changed.notify();
}

// ───────────────────────── Conexões TCP ─────────────────────────

fn accept_loop(shared: &Arc<Shared>, listener: &TcpListener) {
    for incoming in listener.incoming() {
        if shared.stopping.load(Ordering::SeqCst) {
            break;
        }
        let stream = match incoming {
            Ok(stream) => stream,
            Err(error) => {
                log::warn(&format!("Servidor: accept: {error}"));
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        let Ok(remote) = stream.peer_addr() else { continue };
        let remote = endpoints::normalize(remote);
        // (Segurança) Handshakes demais ao mesmo tempo (no total ou do mesmo IP): fecha na hora.
        let Some(lease) = shared.handshakes.try_enter(remote.ip()) else {
            log::debug(&format!("Servidor: conexão de {} recusada: handshakes demais ao mesmo tempo.", remote.ip()));
            continue;
        };
        let shared = shared.clone();
        let spawned = std::thread::Builder::new().name("ScreenFlow servidor: conexão".into()).spawn(move || {
            let Ok(conn) = Conn::new(stream) else { return };
            {
                let mut conns = shared.conns.lock().unwrap();
                conns.retain(|c| c.strong_count() > 0);
                conns.push(Arc::downgrade(&conn));
            }
            handle_connection(&shared, &conn, remote, lease);
            // Ninguém mais lê esta conexão: fecha escoando a entrada (senão o Windows manda RST e a recusa se perde).
            conn.close_after_pending_lingering();
        });
        if let Err(error) = spawned {
            log::warn(&format!("Servidor: conexão de {} sem thread: {error}", remote.ip()));
        }
    }
}

/// O prazo e a vaga do handshake de uma conexão (a vaga é devolvida quando a prova confere).
struct Handshake {
    lease: Lease,
}

fn handle_connection(shared: &Arc<Shared>, conn: &Arc<Conn>, remote: SocketAddr, lease: Lease) {
    let Ok(mut reader) = conn.reader() else { return };
    // (Segurança) Um prazo para o handshake inteiro, contado desde a conexão (estendido uma vez, no Challenge, para dar
    // tempo de digitar a senha).
    reader.set_deadline(Some(Instant::now() + shared.handshake_timeout));
    let pending = Handshake { lease };
    let first = match reader.read(framing::HANDSHAKE_MAXIMUM_MESSAGE_BYTES) {
        Ok(first) => first,
        Err(error) => {
            log::debug(&format!("Servidor: conexão com {} encerrada: {}", remote.ip(), describe(&error)));
            return;
        }
    };
    let result = match first {
        Received::Message(ControlMessage::Publish(publish)) => handle_publisher(shared, conn, &mut reader, remote, publish, pending),
        Received::Message(ControlMessage::Hello(hello)) => handle_subscriber(shared, conn, &mut reader, remote, hello, pending),
        _ => Ok(()),
    };
    if let Err(error) = result {
        log::debug(&format!("Servidor: conexão com {} encerrada: {}", remote.ip(), describe(&error)));
    }
}

fn describe(error: &FramingError) -> String {
    match error {
        FramingError::Io(error) => error.to_string(),
        FramingError::BadLength(length) => format!("tamanho de mensagem inválido ({length})"),
        FramingError::Json(error) => error.to_string(),
    }
}

/// O segredo ECDH e a transcrição de quem provou a senha.
type Proven = (zeroize::Zeroizing<Vec<u8>>, Vec<u8>);

/// Confere a senha do servidor (Challenge/Auth) e devolve o segredo ECDH e a transcrição, ou `None` se recusou.
fn authenticate(
    shared: &Shared,
    conn: &Conn,
    reader: &mut Reader,
    ip: &str,
    peer_public_key: &str,
    host_name: &str,
    handshake: &Handshake,
) -> Result<Option<Proven>, FramingError> {
    if shared.failures.is_throttled(ip, epoch_ms()) {
        conn.send(&rejected(Rejected::THROTTLED, "Muitas tentativas com a senha errada. Aguarde um minuto."));
        return Ok(None);
    }
    let exchange = KeyExchange::new();
    let nonce = session::create_nonce();
    conn.send(&ControlMessage::Challenge(Challenge {
        host_name: host_name.into(),
        public_key: exchange.public_key().into(),
        nonce: nonce.clone(),
        pin_required: shared.options.has_password(),
        ..Challenge::default()
    }));
    reader.set_deadline(Some(Instant::now() + shared.password_timeout)); // dá tempo de digitar a senha
    let Received::Message(ControlMessage::Auth(Auth { proof, .. })) = reader.read(framing::HANDSHAKE_MAXIMUM_MESSAGE_BYTES)? else {
        return Ok(None);
    };
    let Some(secret) = exchange.derive_shared_secret(peer_public_key) else { return Ok(None) };
    let transcript = session::transcript(peer_public_key, exchange.public_key(), &nonce);
    let password = shared.options.password.as_deref().filter(|p| !p.is_empty());
    if !session::verify_proof(&secret, password, &transcript, &proof) {
        shared.failures.register_failure(ip, epoch_ms());
        log::warn(&format!("Servidor: senha errada de {ip}."));
        conn.send(&rejected(Rejected::WRONG_PIN, "Senha do servidor incorreta."));
        return Ok(None);
    }
    shared.failures.reset(ip);
    // A senha conferiu: a vaga do limite de handshakes fica livre.
    handshake.lease.release();
    Ok(Some((secret, transcript)))
}

// ───────────────────────── Quem transmite ─────────────────────────

fn handle_publisher(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    reader: &mut Reader,
    remote: SocketAddr,
    publish: Publish,
    pending: Handshake,
) -> Result<(), FramingError> {
    let options = &shared.options;
    let ip = remote.ip().to_string();
    if publish.protocol != PROTOCOL_VERSION {
        conn.send(&rejected(
            Rejected::VERSION_MISMATCH,
            format!("Versões diferentes do ScreenFlow (servidor {DISPLAY_VERSION}, você {}). Atualize os dois.", publish.app_version),
        ));
        return Ok(());
    }
    let Some(id) = Uuid::try_parse(publish.stream_id.trim()).ok().filter(|id| !id.is_nil()) else { return Ok(()) };
    {
        let streams = shared.streams.lock().unwrap();
        if !streams.contains_key(&id) && streams.len() >= options.max_streams.max(0) as usize {
            conn.send(&rejected(Rejected::BUSY, format!("O servidor já tem {} transmissões.", options.max_streams)));
            return Ok(());
        }
        // Enquanto a transmissão existe (no ar ou esperando voltar), só o mesmo PC pode transmitir com o mesmo id.
        if let Some(current) = streams.get(&id)
            && let Some(last) = current.lock().last_address
            && last != remote.ip()
        {
            conn.send(&rejected(Rejected::BUSY, "Outro PC já está transmitindo com este id no servidor."));
            return Ok(());
        }
    }
    let host_name = clean_name(&publish.host_name, &ip);
    let Some((secret, _)) = authenticate(shared, conn, reader, &ip, &publish.public_key, &options.name, &pending)? else { return Ok(()) };
    drop(secret);
    conn.send(&ControlMessage::PublishAccepted(PublishAccepted {
        server_name: options.name.clone(),
        server_version: DISPLAY_VERSION.into(),
        features: Some(vec![modes::FEATURE_RELAY_CONTROL.into()]),
    }));

    // Agora o servidor faz o papel de quem assiste, com o que todo mundo que já espera por esta transmissão aguenta.
    let existing = shared.streams.lock().unwrap().get(&id).cloned();
    let audience = existing.map_or_else(AudienceLimits::nobody, |s| s.limits());
    let exchange = KeyExchange::new();
    let media_port = shared.media_port.load(Ordering::SeqCst);
    conn.send(&ControlMessage::Hello(Hello {
        protocol: PROTOCOL_VERSION,
        app_version: DISPLAY_VERSION.into(),
        viewer_name: options.name.clone(),
        decoders: audience.decoders.clone(),
        max_width: audience.max_width,
        max_height: audience.max_height,
        max_fps: audience.max_fps,
        udp_port: media_port,
        public_key: exchange.public_key().into(),
        features: Some(modes::viewer_features()),
        stream_id: None,
    }));
    reader.set_deadline(Some(Instant::now() + Duration::from_secs(15)));
    let challenge = match reader.read(framing::HANDSHAKE_MAXIMUM_MESSAGE_BYTES)? {
        Received::Message(ControlMessage::Rejected(refused)) => {
            log::warn(&format!("Servidor: {host_name} recusou o servidor: {}", refused.message));
            return Ok(());
        }
        Received::Message(ControlMessage::Challenge(challenge)) => challenge,
        _ => return Ok(()),
    };
    let Some(secret) = exchange.derive_shared_secret(&challenge.public_key) else { return Ok(()) };
    let transcript = session::transcript(exchange.public_key(), &challenge.public_key, &challenge.nonce);
    // Quem transmite trata o servidor como de confiança (já provou a senha): não há PIN aqui.
    conn.send(&ControlMessage::Auth(Auth { proof: session::create_proof(&secret, None, &transcript), ..Auth::default() }));
    let welcome = loop {
        match reader.read(framing::HANDSHAKE_MAXIMUM_MESSAGE_BYTES)? {
            Received::Message(ControlMessage::Rejected(refused)) => {
                log::warn(&format!("Servidor: {host_name} recusou o servidor: {}", refused.message));
                return Ok(());
            }
            Received::Message(ControlMessage::Welcome(welcome)) => break welcome,
            _ => {}
        }
    };
    reader.set_deadline(None);
    let key = session::derive_media_key(&secret, &transcript);
    drop(secret);
    let Ok(salt) = base64::engine::general_purpose::STANDARD.decode(welcome.session_salt.trim()) else { return Ok(()) };
    let Ok(cipher) = PacketCipher::new(&key[..], &salt) else { return Ok(()) };
    let Ok(port) = u16::try_from(welcome.media_port) else { return Ok(()) };
    let upstream = Arc::new(Upstream {
        conn: conn.clone(),
        address: remote.ip(),
        cipher,
        media: Mutex::new(SocketAddr::new(remote.ip(), port)),
        clock: Mutex::new(ClockSync::default()),
        farewell: Mutex::new(None),
        window: Mutex::new(LossWindow::default()),
        bytes: RateMeter::default(),
        probe_bytes: AtomicI64::new(0),
        relays_control: publish.features.iter().flatten().any(|f| f == modes::FEATURE_RELAY_CONTROL),
        probe_count: AtomicI64::new(0),
    });

    let relayed = {
        let _gate = shared.gate.lock().unwrap();
        let relayed = shared.streams.lock().unwrap().entry(id).or_insert_with(|| Arc::new(RelayedStream::new(id))).clone();
        {
            let mut state = relayed.lock();
            state.host_name = clean_name(&welcome.host_name, &host_name);
            state.host_version = text::cut_utf16(&publish.app_version, 24);
            state.mode = welcome.stream.mode;
            state.camera_overlay = welcome.stream.camera_overlay;
            state.config = welcome.stream.clone();
        }
        if let Some(previous) = relayed.attach(upstream.clone()) {
            shared.sources.lock().unwrap().remove(&previous.media());
            previous.conn.close_now();
        }
        shared.sources.lock().unwrap().insert(upstream.media(), relayed.clone());
        relayed
    };
    let stream_name = relayed.host_name();
    log::info(&format!(
        "Servidor: {stream_name} ({ip}) está transmitindo pelo servidor ({}, {}x{}).",
        welcome.stream.mode.name(),
        welcome.stream.width,
        welcome.stream.height
    ));
    upstream.send(&relayed.limits().to_message());
    relayed.request_keyframe(video_track::MAIN, true);
    relayed.request_keyframe(video_track::CAMERA, true);
    notify(shared);

    let ended = publisher_loop(shared, &relayed, &upstream, reader);

    shared.sources.lock().unwrap().remove(&upstream.media());
    {
        let _gate = shared.gate.lock().unwrap();
        let current = relayed.upstream();
        if current.is_some_and(|c| Arc::ptr_eq(&c, &upstream)) {
            // (1.5.0) Uma despedida com volta prevista deixa a transmissão esperando o host voltar, como numa queda.
            // Uma despedida final leva o texto do servidor, não o que o host mandou.
            let farewell = upstream.farewell.lock().unwrap().clone();
            if ended && !farewell.as_ref().is_some_and(Bye::can_resume) {
                end(shared, &relayed, "O host encerrou a transmissão.");
            } else {
                relayed.go_offline(farewell);
            }
        }
    }
    upstream.conn.close_now();
    log::info(&if ended {
        format!("Servidor: {stream_name} encerrou a transmissão.")
    } else {
        format!("Servidor: a conexão de {stream_name} caiu; quem assiste espera ele voltar.")
    });
    notify(shared);
    Ok(())
}

/// Lê o que quem transmite manda. Retorna `true` quando ele encerrou a transmissão (Bye).
fn publisher_loop(shared: &Arc<Shared>, relayed: &Arc<RelayedStream>, upstream: &Arc<Upstream>, reader: &mut Reader) -> bool {
    while !shared.stopping.load(Ordering::SeqCst) && !upstream.conn.is_closed() {
        let message = match reader.read(framing::MAXIMUM_MESSAGE_BYTES) {
            Ok(Received::Message(message)) => message,
            Ok(Received::Unknown(kind)) => {
                log::debug(&format!("Servidor: mensagem que esta versão não conhece de {}: {kind}", relayed.host_name()));
                continue;
            }
            Err(error) => {
                log::debug(&format!("Servidor: conexão de {} encerrada: {}", relayed.host_name(), describe(&error)));
                return false;
            }
        };
        match message {
            ControlMessage::Pong(pong) => upstream.clock.lock().unwrap().add_sample(pong.viewer_time_us, pong.host_time_us, now_us()),
            ControlMessage::StreamConfig(config) => {
                {
                    let mut state = relayed.lock();
                    state.config = config.clone();
                    state.mode = config.mode;
                    state.camera_overlay = config.camera_overlay;
                }
                relayed.signal();
                relayed.broadcast(&ControlMessage::StreamConfig(config), false);
            }
            ControlMessage::RemoteState(state) => {
                relayed.lock().remote = state.clone();
                relayed.broadcast(&ControlMessage::RemoteState(state), true);
            }
            ControlMessage::MediaState(media) => {
                let media = remote::trim(&media);
                {
                    let mut state = relayed.lock();
                    state.media_at = tick_ms();
                    state.media = media.clone();
                }
                relayed.broadcast(&ControlMessage::MediaState(media), true);
            }
            ControlMessage::AudioApps(mut apps) => {
                apps.apps.truncate(remote::MAX_APPS);
                relayed.lock().apps = apps.clone();
                relayed.broadcast(&ControlMessage::AudioApps(apps), true);
            }
            ControlMessage::MediaCommandResult(result) => relayed.route_result(result),
            ControlMessage::Tunnel(tunnel) => relayed.route_tunnel(tunnel),
            ControlMessage::BandwidthTestRequest(test) => measure_bandwidth(shared, upstream, test),
            ControlMessage::Bye(farewell) => {
                *upstream.farewell.lock().unwrap() = Some(farewell);
                return true;
            }
            _ => {}
        }
    }
    false
}

/// Quem transmite mede a banda até o servidor: conta o que chega e responde.
fn measure_bandwidth(shared: &Arc<Shared>, upstream: &Arc<Upstream>, test: BandwidthTestRequest) {
    let seconds = test.seconds.clamp(1, 10);
    upstream.probe_bytes.store(0, Ordering::SeqCst);
    upstream.probe_count.store(0, Ordering::SeqCst);
    let shared = shared.clone();
    let upstream = upstream.clone();
    let _ = std::thread::Builder::new().name("ScreenFlow servidor: teste de banda".into()).spawn(move || {
        let deadline = Instant::now() + Duration::from_millis(seconds as u64 * 1000 + 500);
        while Instant::now() < deadline {
            if shared.stopping.load(Ordering::SeqCst) || upstream.conn.is_closed() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let bytes = upstream.probe_bytes.load(Ordering::SeqCst);
        let count = upstream.probe_count.load(Ordering::SeqCst);
        let expected = test.target_mbps.max(0) as f64 * 1_000_000.0 / 8.0 * seconds as f64
            / (packetizer::DEFAULT_PAYLOAD_SIZE + MediaHeader::SIZE) as f64;
        let loss_rate = if expected <= 0.0 { 0.0 } else { (1.0 - count as f64 / expected).max(0.0) };
        upstream.send(&ControlMessage::BandwidthTestResult(BandwidthTestResult {
            received_mbps: bytes as f64 * 8.0 / 1_000_000.0 / seconds as f64,
            loss_rate,
            seconds,
        }));
    });
}

/// A transmissão acabou: sai da lista e quem assiste recebe a despedida. Chamado com o `gate` travado.
fn end(shared: &Shared, relayed: &RelayedStream, reason: &str) {
    if shared.streams.lock().unwrap().remove(&relayed.id).is_none() {
        return;
    }
    for subscriber in relayed.subscribers() {
        subscriber.conn.send_then_close(&bye(reason));
    }
    relayed.ended(reason);
}

// ───────────────────────── Quem assiste ─────────────────────────

fn handle_subscriber(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    reader: &mut Reader,
    remote: SocketAddr,
    hello: Hello,
    pending: Handshake,
) -> Result<(), FramingError> {
    let options = &shared.options;
    let ip = remote.ip().to_string();
    if hello.protocol != PROTOCOL_VERSION {
        conn.send(&rejected(
            Rejected::VERSION_MISMATCH,
            format!("Versões diferentes do ScreenFlow (servidor {DISPLAY_VERSION}, você {}). Atualize os dois.", hello.app_version),
        ));
        return Ok(());
    }
    let (relayed, several) = {
        let streams = shared.streams.lock().unwrap();
        let relayed = match hello.stream_id.as_deref() {
            Some(text) => Uuid::try_parse(text.trim()).ok().and_then(|id| streams.get(&id).cloned()),
            None if streams.len() == 1 => streams.values().next().cloned(),
            None => None,
        };
        (relayed, hello.stream_id.is_none() && streams.len() > 1)
    };
    let Some(relayed) = relayed else {
        let message = if several {
            "Este servidor tem mais de uma transmissão: escolha uma na tela Assistir (precisa do ScreenFlow 1.4.1 ou mais novo)."
        } else {
            "Essa transmissão não está mais no servidor."
        };
        // (1.5.0) "Não está aqui" tem código próprio: quem espera o host voltar continua esperando.
        conn.send(&rejected(if several { Rejected::DENIED } else { Rejected::NOT_FOUND }, message));
        return Ok(());
    };
    let (mode, host_name, count) = {
        let state = relayed.lock();
        (state.mode, state.host_name.clone(), state.subscribers.len())
    };
    if mode == StreamMode::AudioOnly && !hello.supports(modes::FEATURE_AUDIO_ONLY) {
        conn.send(&rejected(Rejected::VERSION_MISMATCH, format!("{host_name} está numa festa de música. Atualize o ScreenFlow para ouvir.")));
        return Ok(());
    }
    if count >= options.max_viewers_per_stream.max(0) as usize {
        conn.send(&rejected(
            Rejected::BUSY,
            format!("Já tem {} pessoas assistindo {host_name} pelo servidor.", options.max_viewers_per_stream),
        ));
        return Ok(());
    }
    let Some((secret, transcript)) = authenticate(shared, conn, reader, &ip, &hello.public_key, &host_name, &pending)? else { return Ok(()) };
    reader.set_deadline(None);
    let key = session::derive_media_key(&secret, &transcript);
    drop(secret);
    let mut salt = [0u8; 4];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut salt);
    let Ok(udp_port) = u16::try_from(hello.udp_port) else { return Ok(()) };
    let Ok(cipher) = PacketCipher::new(&key[..], &salt) else { return Ok(()) };
    let probe_key = PathProbeKey::new(&key[..]);
    drop(key);
    let subscriber = Arc::new(Subscriber {
        id: Uuid::new_v4(),
        name: clean_name(&hello.viewer_name, &ip),
        conn: conn.clone(),
        media_address: Mutex::new(SocketAddr::new(remote.ip(), udp_port)),
        probe_key,
        probe_sequence: AtomicU64::new(0),
        silent_reports: AtomicU32::new(0),
        cipher,
        remote: hello.supports(modes::FEATURE_REMOTE_CONTROL),
        media_seek: hello.supports(modes::FEATURE_REMOTE_CONTROL) && hello.supports(modes::FEATURE_MEDIA_SEEK),
        hello,
        packet_counter: AtomicU64::new(0),
        streaming: AtomicBool::new(false),
        left_behind: AtomicBool::new(false),
        last_stats: Mutex::new(None),
        limiter: Mutex::new(RequestLimiter::default()),
        tunnel: Mutex::default(),
        requests: Mutex::new(RequestDeduper::default()),
    });
    relayed.lock().subscribers.push(subscriber.clone());

    if wait_until_ready(shared, &relayed, &subscriber) {
        let config = relayed.lock().config.clone();
        subscriber.send(&ControlMessage::Welcome(Welcome {
            host_name: relayed.host_name(),
            session_salt: base64::engine::general_purpose::STANDARD.encode(salt),
            media_port: shared.media_port.load(Ordering::SeqCst),
            stream: config,
            features: Some({
                let mut features = modes::host_features();
                if relayed.upstream().is_some_and(|u| u.relays_control) {
                    features.push(modes::FEATURE_RELAY_CONTROL.into());
                }
                features
            }),
        }));
        subscriber.streaming.store(true, Ordering::SeqCst);
        // Quem transmite pode ter saído entre a resposta e agora: a pessoa recebe o mesmo aviso dos outros.
        if relayed.upstream().is_none() {
            relayed.left_behind(&subscriber);
        }
        relayed.audience_changed();
        relayed.send_snapshot(&subscriber);
        relayed.request_keyframe(video_track::MAIN, true);
        relayed.request_keyframe(video_track::CAMERA, true);
        log::info(&format!(
            "Servidor: {} ({ip}) assistindo {}. Total: {}. Sessão {}.",
            subscriber.name,
            relayed.host_name(),
            relayed.viewers(),
            subscriber.tag()
        ));
        notify(shared);
        subscriber_loop(shared, &relayed, &subscriber, reader);
    }

    relayed.lock().subscribers.retain(|s| s.id != subscriber.id);
    if subscriber.tunnel.lock().unwrap().used
        && let Some(upstream) = relayed.upstream()
    {
        upstream.send(&tunnel_closed(subscriber.id.simple().to_string()));
    }
    let was_streaming = subscriber.streaming.swap(false, Ordering::SeqCst);
    relayed.audience_changed();
    subscriber.conn.close_after_pending_lingering();
    if was_streaming {
        log::info(&format!("Servidor: {} parou de assistir {}.", subscriber.name, relayed.host_name()));
    }
    notify(shared);
    Ok(())
}

/// Espera a transmissão poder ir para esta pessoa: quem transmite está conectado e o codec é um que ela decodifica.
/// Enquanto quem transmite está fora (a conexão dele caiu), a pessoa vê "esperando voltar" em vez de um erro.
fn wait_until_ready(shared: &Shared, relayed: &RelayedStream, subscriber: &Subscriber) -> bool {
    let mut told = false;
    let deadline = Instant::now() + shared.options.offline_grace;
    relayed.audience_changed(); // quem transmite já passa a negociar com esta pessoa junto
    let mut codec_deadline: Option<Instant> = None;
    while !shared.stopping.load(Ordering::SeqCst) && !subscriber.conn.is_closed() {
        let (is_ended, end_reason, online, config, host_name) = {
            let state = relayed.lock();
            (state.is_ended, state.end_reason.clone(), state.upstream.is_some(), state.config.clone(), state.host_name.clone())
        };
        if is_ended {
            subscriber.send(&rejected(Rejected::DENIED, end_reason.unwrap_or_else(|| "A transmissão terminou.".into())));
            return false;
        }
        if !online {
            if Instant::now() > deadline {
                subscriber.send(&rejected(Rejected::DENIED, format!("{host_name} não voltou para o servidor.")));
                return false;
            }
            if !told {
                told = true;
                subscriber.send(&ControlMessage::PendingApproval(PendingApproval {
                    message: format!("Esperando {host_name} voltar para o servidor…"),
                }));
            }
        } else if !config.video_enabled || subscriber.hello.decoders.contains(&config.codec) {
            return true;
        } else {
            // O codec de agora não serve para esta pessoa: quem transmite troca para um que todos decodificam.
            match codec_deadline {
                None => codec_deadline = Some(Instant::now() + Duration::from_secs(6)),
                Some(limit) if Instant::now() > limit => {
                    subscriber.send(&rejected(Rejected::NO_CODEC, "Este PC não decodifica nenhum codec que quem transmite consegue gerar."));
                    return false;
                }
                Some(_) => {}
            }
        }
        relayed.wait_for_change(Duration::from_millis(500));
    }
    false
}

fn subscriber_loop(shared: &Shared, relayed: &RelayedStream, subscriber: &Subscriber, reader: &mut Reader) {
    while !shared.stopping.load(Ordering::SeqCst) && !subscriber.conn.is_closed() {
        let message = match reader.read(framing::MAXIMUM_MESSAGE_BYTES) {
            Ok(Received::Message(message)) => message,
            Ok(Received::Unknown(kind)) => {
                log::debug(&format!("Servidor: mensagem que esta versão não conhece de {}: {kind}", subscriber.name));
                continue;
            }
            Err(error) => {
                log::debug(&format!("Servidor: conexão de {} encerrada: {}", subscriber.name, describe(&error)));
                return;
            }
        };
        match message {
            ControlMessage::Ping(Ping { viewer_time_us }) => {
                // A hora do host (não a do servidor): quem assiste mede a latência de ponta a ponta.
                let now = now_us();
                let host_time_us = relayed.upstream().map_or(now, |u| u.clock.lock().unwrap().viewer_to_host_us(now));
                subscriber.send(&ControlMessage::Pong(Pong { viewer_time_us, host_time_us }));
            }
            ControlMessage::Stats(stats) => {
                watch_delivery(relayed, subscriber, &stats);
                *subscriber.last_stats.lock().unwrap() = Some(stats);
            }
            ControlMessage::Nack(nack) => serve_nack(shared, relayed, subscriber, &nack),
            ControlMessage::KeyframeRequest(request) => relayed.request_keyframe(request.track, false),
            message @ (ControlMessage::QualityRequest(_) | ControlMessage::MediaCommand(_) | ControlMessage::AudioAppsRequest(_)) => {
                relayed.forward_request(subscriber, message);
            }
            ControlMessage::Tunnel(tunnel) => relayed.forward_tunnel(subscriber, tunnel),
            ControlMessage::Bye(_) => return,
            _ => {}
        }
    }
}

/// Quem assiste diz que não chega nada e o servidor está mandando: fica no registro, com o endereço usado.
fn watch_delivery(relayed: &RelayedStream, subscriber: &Subscriber, stats: &Stats) {
    let sending = relayed.upstream().is_some_and(|u| u.in_kbps() > 100.0);
    if stats.received_kbps >= 1.0 || !sending {
        subscriber.silent_reports.store(0, Ordering::SeqCst);
        return;
    }
    if subscriber.silent_reports.fetch_add(1, Ordering::SeqCst) == 4 {
        let confirmed = subscriber.probe_sequence.load(Ordering::SeqCst) > 0;
        log::warn(&format!(
            "Servidor: {} não está recebendo a mídia (sessão {}). Mandando para {}{}.",
            subscriber.name,
            subscriber.tag(),
            subscriber.media_address(),
            if confirmed { ", endereço confirmado pelo sinal dela" } else { ", porta informada pelo app (sem sinal de caminho: ScreenFlow antigo, UDP bloqueado ou saindo por outro IP)" }
        ));
    }
}

/// O sinal de caminho de quem assiste: confere a assinatura com a chave da sessão de cada pessoa daquele IP e, se for de
/// alguém, passa a mandar a mídia para o endereço de onde ele veio. `true` se o datagrama era de alguém.
fn learn_viewer_path(shared: &Shared, from: SocketAddr, packet: &[u8], header: &MediaHeader) -> bool {
    let (head, tag) = packet.split_at(MediaHeader::SIZE);
    let streams: Vec<Arc<RelayedStream>> = shared.streams.lock().unwrap().values().cloned().collect();
    for relayed in streams {
        for subscriber in relayed.subscribers() {
            // Só do mesmo IP da conexão autenticada: ninguém aponta a mídia para o endereço de outra pessoa.
            if subscriber.media_address().ip() != from.ip() || !subscriber.probe_key.verify(head, tag) {
                continue;
            }
            let previous_number = subscriber.probe_sequence.fetch_max(header.packet_number, Ordering::SeqCst);
            if header.packet_number <= previous_number {
                return true;
            }
            let previous = std::mem::replace(&mut *subscriber.media_address.lock().unwrap(), from);
            if previous != from {
                log::info(&format!(
                    "Servidor: {} recebe a mídia em {from} (o app informou/usava a porta {}). Sessão {}.",
                    subscriber.name,
                    previous.port(),
                    subscriber.tag()
                ));
                // O que foi para o endereço errado se perdeu, inclusive o quadro-chave da entrada.
                let first = previous_number == 0;
                relayed.request_keyframe(video_track::MAIN, first);
                relayed.request_keyframe(video_track::CAMERA, first);
            }
            return true;
        }
    }
    false
}

/// Atende um NACK com o que o servidor tem (e o que a paridade recupera). O que o servidor também não tem é pedido a
/// quem transmite; quando chega, vai para todo mundo (se faltou aqui, faltou para todos).
fn serve_nack(shared: &Shared, relayed: &RelayedStream, subscriber: &Subscriber, nack: &Nack) {
    let Some(sender) = shared.sender.get() else { return };
    if !subscriber.streaming() {
        return;
    }
    let Some(cache) = relayed.cache_for(nack.track) else { return };
    let indices: Vec<u16> = nack.missing.iter().copied().take(512).collect();
    let lookup = cache.find(nack.frame_id, &indices);
    for packet in lookup.found.iter().take(512) {
        sender.send(&subscriber.cipher, &subscriber.packet_counter, &packet.header, &packet.payload, subscriber.media_address(), true);
    }
    // O quadro inteiro que o servidor nem viu, ou só os pedaços que faltaram aqui também.
    if lookup.unknown && indices.is_empty() {
        relayed.ask_upstream(nack.track, nack.frame_id, &[]);
    } else if !lookup.missing.is_empty() {
        relayed.ask_upstream(nack.track, nack.frame_id, &lookup.missing);
    }
}

// ───────────────────────── Mídia (UDP) ─────────────────────────

fn receive_loop(shared: &Arc<Shared>, socket: &UdpSocket) {
    let mut buffer = vec![0u8; 16 * 1024];
    let mut plain = vec![0u8; 16 * 1024];
    while !shared.stopping.load(Ordering::SeqCst) {
        let (length, from) = match socket.recv_from(&mut buffer) {
            Ok(received) => received,
            Err(_) => continue,
        };
        let from = endpoints::normalize(from);
        let packet = &buffer[..length];
        let Some(header) = MediaHeader::read(packet) else { continue };
        let body = length - MediaHeader::SIZE;
        if header.kind == MediaPacketType::Probe
            && body == path_probe::TAG_BYTES
            && header.payload_length as usize == path_probe::TAG_BYTES
            && header.packet_number > 0
            && learn_viewer_path(shared, from, packet, &header)
        {
            continue;
        }
        if body < TAG_SIZE || body - TAG_SIZE != header.payload_length as usize {
            continue;
        }
        let known = shared.sources.lock().unwrap().get(&from).cloned();
        let Some(relayed) = known.or_else(|| relearn(shared, from, packet, &header)) else { continue };
        let Some(upstream) = relayed.upstream() else { continue };
        let (head, sealed) = packet.split_at(MediaHeader::SIZE);
        if !upstream.cipher.try_decrypt(header.packet_number, head, sealed, &mut plain[..header.payload_length as usize]) {
            continue;
        }
        forward(shared, &relayed, &upstream, &header, &plain[..header.payload_length as usize], length);
    }
}

/// Um pacote de um endereço que o servidor não conhece pode ser de quem transmite, atrás de um NAT que trocou a porta:
/// se ele abre com a chave de alguém do mesmo IP, o servidor passa a usar o endereço novo.
fn relearn(shared: &Shared, from: SocketAddr, packet: &[u8], header: &MediaHeader) -> Option<Arc<RelayedStream>> {
    let streams: Vec<Arc<RelayedStream>> = shared.streams.lock().unwrap().values().cloned().collect();
    let mut plain = vec![0u8; header.payload_length as usize];
    for relayed in streams {
        let Some(upstream) = relayed.upstream() else { continue };
        if upstream.address != from.ip() {
            continue;
        }
        let (head, sealed) = packet.split_at(MediaHeader::SIZE);
        if !upstream.cipher.try_decrypt(header.packet_number, head, sealed, &mut plain) {
            continue;
        }
        let mut sources = shared.sources.lock().unwrap();
        sources.remove(&upstream.media());
        *upstream.media.lock().unwrap() = from;
        sources.insert(from, relayed.clone());
        drop(sources);
        log::info(&format!("Servidor: {} passou a mandar a mídia de {from}.", relayed.host_name()));
        return Some(relayed);
    }
    None
}

fn forward(shared: &Shared, relayed: &RelayedStream, upstream: &Upstream, header: &MediaHeader, payload: &[u8], wire_length: usize) {
    upstream.count(header.packet_number, wire_length);
    let (main, camera, audience) = {
        let state = relayed.lock();
        (state.main.clone(), state.camera.clone(), state.audience.clone())
    };
    match header.kind {
        MediaPacketType::Video | MediaPacketType::VideoFec | MediaPacketType::CameraVideo | MediaPacketType::CameraFec => {
            let cache = if matches!(header.kind, MediaPacketType::Video | MediaPacketType::VideoFec) { main } else { camera };
            // Repetido (uma retransmissão de algo que já chegou): quem assiste já recebeu.
            if !cache.store(header, payload) {
                return;
            }
        }
        MediaPacketType::Audio | MediaPacketType::AudioPair => {}
        MediaPacketType::Probe => {
            upstream.probe_bytes.fetch_add(wire_length as i64, Ordering::SeqCst);
            upstream.probe_count.fetch_add(1, Ordering::SeqCst);
            return;
        }
    }
    let Some(sender) = shared.sender.get() else { return };
    let retransmit = header.flags & flags::RETRANSMIT != 0;
    for subscriber in audience.iter() {
        if subscriber.streaming() {
            sender.send(&subscriber.cipher, &subscriber.packet_counter, header, payload, subscriber.media_address(), retransmit);
        }
    }
    relayed.count_out(payload.len(), audience.len());
}

// ───────────────────────── Relógio, estatísticas e limpeza ─────────────────────────

fn timer_loop(shared: &Arc<Shared>) {
    let punch = MediaHeader {
        kind: MediaPacketType::Probe,
        packet_number: 0,
        frame_id: 0,
        index: 0,
        count: 0,
        fec_group_size: 0,
        flags: 0,
        timestamp_us: 0,
        payload_length: 0,
    }
    .to_bytes();
    let mut ticks: u64 = 0;
    let mut next = Instant::now();
    while !shared.stopping.load(Ordering::SeqCst) {
        next += Duration::from_millis(250);
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            next = now;
        }
        if shared.stopping.load(Ordering::SeqCst) {
            break;
        }
        ticks += 1;
        let streams: Vec<Arc<RelayedStream>> = shared.streams.lock().unwrap().values().cloned().collect();
        for relayed in streams {
            if let Some(upstream) = relayed.upstream() {
                if ticks.is_multiple_of(2) {
                    upstream.send(&ControlMessage::Ping(Ping { viewer_time_us: now_us() }));
                }
                if ticks.is_multiple_of(4) {
                    // Mantém o firewall do caminho aberto para a mídia de quem transmite.
                    if let Some(socket) = shared.media.get() {
                        let ipv6 = socket.local_addr().is_ok_and(|a| a.is_ipv6());
                        let _ = socket.send_to(&punch, endpoints::for_socket(upstream.media(), ipv6));
                    }
                    upstream.close_window();
                    if let Some(stats) = relayed.stats(&upstream) {
                        upstream.send(&ControlMessage::Stats(stats));
                    }
                }
            } else {
                let expired = relayed.lock().offline_since.is_some_and(|since| since.elapsed() > shared.options.offline_grace);
                if expired {
                    {
                        let _gate = shared.gate.lock().unwrap();
                        if relayed.upstream().is_none() {
                            let reason = format!("{} não voltou para o servidor.", relayed.host_name());
                            end(shared, &relayed, &reason);
                        }
                    }
                    notify(shared);
                }
            }
            if ticks.is_multiple_of(8) {
                relayed.prune();
            }
        }
    }
}
