//! Quem assiste, do lado de quem transmite: a conexão, o handshake (PIN, membros do servidor, assinatura do host), a
//! aprovação e as mensagens de controle (ping, estatísticas, NACK, quadro-chave, pedidos, controle remoto).

use super::{grant_message, lock, ApprovalRequest, HostEvent, Inner, RemoteRequest, ViewerInfo, ViewerState};
use crate::{tick_ms, DISPLAY_VERSION};
use screenflow_security::input_sealer::{MAX_CLIPBOARD_BYTES, MAX_PACKET_BYTES};
use screenflow_control::event::{self as input_event, RemoteInputEvent};
use screenflow_control::gate::RemoteControlScope;
use screenflow_control::requests::RemoteControlRequest;
use screenflow_net::conn::{Conn, Reader};
use screenflow_net::gate::Lease;
use screenflow_net::sender::MediaSender;
use screenflow_protocol::clock::now_us;
use screenflow_protocol::control::{
    framing, Challenge, ControlGrant, ControlInput, ControlMessage, FramingError, Hello, MediaCommandResult, Nack, PendingApproval, Pong,
    Received, Rejected, Stats, StreamMode, Welcome,
};
use screenflow_protocol::media::{packetizer, video_track, MediaChunk, MediaHeader, MediaPacketType};
use screenflow_protocol::modes;
use screenflow_protocol::remote::{self, RequestLimiter};
use screenflow_protocol::retransmit::RetransmitBudget;
use screenflow_protocol::seek::{self, RequestDeduper};
use screenflow_protocol::endpoints;
use screenflow_room::{log, text};
use screenflow_security::cipher::{PacketCipher, TAG_SIZE};
use screenflow_security::input_sealer::InputSealer;
use screenflow_security::key_exchange::KeyExchange;
use screenflow_security::{b64, host_auth, session, stream_access, PROTOCOL_VERSION};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use uuid::Uuid;

/// Prazo do handshake inteiro (Hello, Challenge, Auth e as respostas), contado desde a conexão.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
/// (1.8.0) Prazo para a resposta ao Challenge (o PIN ou a confirmação da chave do host são digitados por uma pessoa).
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(120);
/// Quantas pessoas do mesmo IP podem esperar a aprovação de quem transmite ao mesmo tempo.
pub const MAX_WAITING_APPROVAL_PER_ADDRESS: usize = 2;
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) struct RemoteViewer {
    pub id: Uuid,
    pub name: String,
    pub conn: Arc<Conn>,
    pub media_address: SocketAddr,
    /// O IP, como texto (o limite de quem espera aprovação e o registro).
    pub address: String,
    pub cipher: PacketCipher,
    salt: [u8; 4],
    hello: Mutex<Hello>,
    pub is_server: bool,
    pub is_self: bool,
    pub member: Option<Uuid>,
    pub member_key: Option<Vec<u8>>,
    /// O socket do servidor (nada: o socket de mídia da transmissão).
    pub sender: Option<Arc<MediaSender>>,
    pub audience: AtomicI32,
    pub audience_names: Mutex<Vec<String>>,
    /// Entende a paridade espalhada (1.1.1).
    pub spread_fec: bool,
    /// Tem os controles de quem assiste (1.2.0).
    pub remote: bool,
    pub supports_media_seek: bool,
    /// Entende o controle remoto do PC (1.6.0).
    pub remote_input: bool,
    /// (2.0.3) Sabe vibrar o controle dela.
    pub rumble: bool,
    input: InputSealer,
    pub limiter: Mutex<RequestLimiter>,
    pub retransmit: Mutex<RetransmitBudget>,
    pub last_retransmit_log_ms: AtomicI64,
    pub requests: Mutex<RequestDeduper>,
    pub packet_counter: AtomicU64,
    state: AtomicU8,
    last_stats: Mutex<Option<Stats>>,
    kicked: AtomicBool,
}

impl RemoteViewer {
    pub fn state(&self) -> ViewerState {
        match self.state.load(Ordering::SeqCst) {
            1 => ViewerState::WaitingApproval,
            2 => ViewerState::Streaming,
            _ => ViewerState::Authenticating,
        }
    }

    fn set_state(&self, state: ViewerState) {
        self.state.store(state as u8, Ordering::SeqCst);
    }

    pub fn hello(&self) -> Hello {
        lock(&self.hello).clone()
    }

    pub fn update_hello(&self, change: impl FnOnce(&mut Hello)) {
        change(&mut lock(&self.hello));
    }

    pub fn supports(&self, feature: &str) -> bool {
        lock(&self.hello).supports(feature)
    }

    /// Recebe a tela agora: está assistindo e, se for o servidor, tem alguém assistindo por ele.
    pub fn is_watching(&self) -> bool {
        self.state() == ViewerState::Streaming && (!self.is_server || self.audience.load(Ordering::SeqCst) > 0)
    }

    pub fn people(&self) -> i32 {
        if self.is_server { self.audience.load(Ordering::SeqCst) } else { 1 }
    }

    pub fn is_kicked(&self) -> bool {
        self.kicked.load(Ordering::SeqCst)
    }

    /// Manda a despedida e fecha a conexão (a leitura dela termina).
    pub fn kick(&self, farewell: ControlMessage) {
        self.kicked.store(true, Ordering::SeqCst);
        self.conn.send_then_close(&farewell);
    }

    pub fn send(&self, message: &ControlMessage) {
        self.conn.send(message);
    }

    pub fn info(&self) -> ViewerInfo {
        let stats = lock(&self.last_stats).clone().unwrap_or_default();
        ViewerInfo {
            id: self.id,
            name: self.name.clone(),
            address: self.address.clone(),
            state: self.state(),
            round_trip_ms: stats.round_trip_ms,
            loss_rate: stats.loss_rate,
            received_mbps: stats.received_kbps / 1000.0,
            latency_ms: stats.latency_ms,
            is_server: self.is_server,
            audience: self.audience.load(Ordering::SeqCst),
            audience_names: lock(&self.audience_names).clone(),
            member: self.member,
        }
    }

    fn open_input(&self, message: &ControlInput) -> Option<Vec<RemoteInputEvent>> {
        input_event::try_read(&self.open_bytes(message, MAX_PACKET_BYTES)?)
    }

    fn open_bytes(&self, message: &ControlInput, maximum: usize) -> Option<Vec<u8>> {
        let sealed = b64::decode(&message.data)?;
        if message.sequence <= 0 {
            return None;
        }
        self.input.try_open_up_to(message.sequence as u64, &sealed, maximum)
    }

    /// Manda um pacote de mídia (pelo socket do servidor, se for ele).
    pub fn send_chunk(&self, fallback: &MediaSender, chunk: &MediaChunk, retransmit: bool) {
        let sender = self.sender.as_deref().unwrap_or(fallback);
        sender.send(&self.cipher, &self.packet_counter, &chunk.header, &chunk.payload, self.media_address, retransmit);
    }
}

pub(crate) fn accept_loop(inner: &Arc<Inner>, listener: &TcpListener) {
    for incoming in listener.incoming() {
        if inner.stopping.load(Ordering::SeqCst) {
            break;
        }
        let stream = match incoming {
            Ok(stream) => stream,
            Err(error) => {
                log::warn(&format!("accept: {error}"));
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        let Ok(remote) = stream.peer_addr() else { continue };
        let remote = endpoints::normalize(remote);
        // (Segurança) Handshakes demais ao mesmo tempo (no total ou do mesmo IP): a conexão fecha na hora.
        let Some(lease) = inner.handshakes.try_enter(remote.ip()) else {
            log::debug(&format!("Conexão de {} recusada: handshakes demais ao mesmo tempo.", remote.ip()));
            continue;
        };
        let inner = inner.clone();
        let spawned = std::thread::Builder::new().name("ScreenFlow host: viewer".into()).spawn(move || {
            crate::mark_session_thread();
            handle_viewer(&inner, stream, remote, lease)
        });
        if let Err(error) = spawned {
            log::warn(&format!("Conexão de {} sem thread: {error}", remote.ip()));
        }
    }
}

fn describe(error: &FramingError) -> String {
    match error {
        FramingError::Io(error) => error.to_string(),
        FramingError::BadLength(length) => format!("tamanho de mensagem inválido ({length})"),
        FramingError::Json(error) => error.to_string(),
    }
}

fn rejected(code: &str, message: impl Into<String>) -> ControlMessage {
    ControlMessage::Rejected(Rejected { code: code.into(), message: message.into() })
}

fn handle_viewer(inner: &Arc<Inner>, stream: TcpStream, remote: SocketAddr, lease: Lease) {
    let local = stream.local_addr().ok().map(endpoints::normalize);
    let Ok(conn) = Conn::new(stream) else { return };
    let ip = remote.ip().to_string();
    let result = (|| -> Result<(), FramingError> {
        let mut reader = conn.reader()?;
        // (Segurança) Um prazo só para o handshake inteiro, contado desde a conexão.
        reader.set_deadline(Some(Instant::now() + HANDSHAKE_TIMEOUT));
        if inner.failures.is_throttled(&ip, epoch_ms()) {
            conn.send(&rejected(Rejected::THROTTLED, "Muitas tentativas erradas. Aguarde um minuto."));
            return Ok(());
        }
        let Received::Message(ControlMessage::Hello(hello)) = reader.read(framing::HANDSHAKE_MAXIMUM_MESSAGE_BYTES)? else { return Ok(()) };
        let peer = Peer { conn: conn.clone(), remote, local, server_name: None, server_sender: None };
        serve_viewer(inner, &peer, &mut reader, hello, Some(lease))
    })();
    if let Err(error) = result
        && !inner.stopping.load(Ordering::SeqCst)
    {
        log::info(&format!("Conexão com {ip} encerrada: {}", describe(&error)));
    }
    // Ninguém mais lê esta conexão: fecha escoando a entrada, senão o Windows manda RST e a recusa se perde.
    conn.close_after_pending_lingering();
}

pub(super) fn epoch_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// A outra ponta: quem assiste direto, ou o servidor (1.4.1), que já provou a senha dele e assiste por todos que estão nele.
pub(crate) struct Peer {
    pub conn: Arc<Conn>,
    pub remote: SocketAddr,
    pub local: Option<SocketAddr>,
    pub server_name: Option<String>,
    pub server_sender: Option<Arc<MediaSender>>,
}

/// (1.7.2) A conexão vem deste PC e traz a chave de quem vê a própria tela (comparada em tempo constante).
fn is_self_view(inner: &Inner, peer: &Peer, hello: &Hello) -> bool {
    let same_pc = peer.remote.ip().is_loopback() || peer.local.is_some_and(|l| l.ip() == peer.remote.ip());
    if !same_pc {
        return false;
    }
    let expected = format!("{}{}", modes::SELF_VIEW_PREFIX, inner.self_view_token);
    hello.features.iter().flatten().any(|f| bool::from(f.as_bytes().ct_eq(expected.as_bytes())))
}

/// O handshake e a conversa com quem assiste. `lease`: a vaga no limite de handshakes, devolvida quando a prova confere.
pub(crate) fn serve_viewer(inner: &Arc<Inner>, peer: &Peer, reader: &mut Reader, hello: Hello, lease: Option<Lease>) -> Result<(), FramingError> {
    let options = inner.options();
    let conn = &peer.conn;
    let ip = peer.remote.ip().to_string();
    let is_server = peer.server_name.is_some();
    if hello.protocol != PROTOCOL_VERSION {
        conn.send(&rejected(
            Rejected::VERSION_MISMATCH,
            format!("Versões diferentes do ScreenFlow (host {DISPLAY_VERSION}, viewer {}). Atualize os dois.", hello.app_version),
        ));
        return Ok(());
    }
    if options.mode == StreamMode::AudioOnly && !hello.supports(modes::FEATURE_AUDIO_ONLY) {
        conn.send(&rejected(
            Rejected::VERSION_MISMATCH,
            format!("{} está numa festa de música (só áudio). Atualize o ScreenFlow para a versão {DISPLAY_VERSION} para ouvir.", options.device_name),
        ));
        return Ok(());
    }
    let is_self = !is_server && is_self_view(inner, peer, &hello);
    let viewers = inner.viewer_list();
    if !is_server && !is_self && viewers.iter().filter(|v| !v.is_server && !v.is_self).count() as i32 >= options.max_viewers {
        conn.send(&rejected(Rejected::BUSY, format!("O host já tem {} pessoas assistindo.", options.max_viewers)));
        return Ok(());
    }
    // (Segurança) Quem espera a aprovação ocupa uma vaga por até 2 min: poucas por IP.
    if !is_server
        && !is_self
        && options.approve_each_viewer
        && viewers.iter().filter(|v| v.state() == ViewerState::WaitingApproval && v.address == ip).count() >= MAX_WAITING_APPROVAL_PER_ADDRESS
    {
        conn.send(&rejected(Rejected::BUSY, "Já tem pedidos de entrada deste endereço esperando o host. Aguarde a resposta."));
        return Ok(());
    }
    drop(viewers);

    let exchange = KeyExchange::new();
    let nonce = session::create_nonce();
    // O servidor já provou a senha dele: com ele não tem PIN. (1.6.0) Só para membros: a chave do servidor entra na prova.
    let members_only = !is_server && !is_self && options.server_access.is_some();
    let pin_required = !is_server && !is_self && (options.pin.as_deref().is_some_and(|p| !p.is_empty()) || members_only);
    // (Segurança) Para quem pediu ("host-auth-v1"), o Challenge vai assinado.
    let transcript = session::transcript(&hello.public_key, exchange.public_key(), &nonce);
    let (host_key, host_signature) = match (&inner.identity, is_server) {
        (Some(identity), false) if hello.supports(host_auth::FEATURE) => {
            let (key, signature) = host_auth::sign(identity, &transcript, pin_required, members_only, &options.device_name);
            (Some(key), Some(signature))
        }
        _ => (None, None),
    };
    conn.send(&ControlMessage::Challenge(Challenge {
        host_name: options.device_name.clone(),
        public_key: exchange.public_key().into(),
        nonce,
        pin_required,
        members_only,
        host_key,
        host_signature,
    }));
    // (1.8.0) Depois do Challenge quem assiste pode estar diante de uma pessoa: o resto ganha um prazo maior. O servidor
    // não digita nada: continua o prazo do handshake dele.
    if !is_server {
        reader.set_deadline(Some(Instant::now() + AUTH_TIMEOUT));
    }
    let Received::Message(ControlMessage::Auth(auth)) = reader.read(framing::HANDSHAKE_MAXIMUM_MESSAGE_BYTES)? else { return Ok(()) };

    let Some(secret) = exchange.derive_shared_secret(&hello.public_key) else { return Ok(()) };
    let expected = if members_only {
        stream_access::proof_secret(options.pin.as_deref(), options.server_access.as_deref())
    } else if pin_required {
        options.pin.clone()
    } else {
        None
    };
    if !session::verify_proof(&secret, expected.as_deref(), &transcript, &auth.proof) {
        inner.failures.register_failure(&ip, epoch_ms());
        // Sem PIN, só a chave do servidor: quem errou não está no servidor.
        let only_server = members_only && options.pin.as_deref().is_none_or(str::is_empty);
        log::warn(&if only_server { format!("{ip} tentou assistir sem estar no servidor") } else { format!("PIN incorreto de {ip}") });
        conn.send(&if only_server {
            rejected(Rejected::DENIED, "Esta transmissão é só para quem está no servidor de quem transmite.")
        } else {
            rejected(Rejected::WRONG_PIN, "PIN incorreto.")
        });
        return Ok(());
    }
    let mut verified: Option<(Uuid, Vec<u8>)> = None;
    if members_only {
        // Quem é a pessoa: a assinatura precisa bater com a transcrição desta conexão, e os cargos dizem se ela pode.
        let refusal = match stream_access::verify_member_proof(auth.member.as_deref(), auth.member_key.as_deref(), auth.member_signature.as_deref(), &transcript) {
            None => Some("Atualize o ScreenFlow para a versão 1.6.0 ou mais nova para assistir neste servidor.".to_string()),
            Some((member, key)) => {
                let refusal = options.member_gate.as_ref().and_then(|gate| gate(member, &key));
                if refusal.is_none() {
                    verified = Some((member, key));
                }
                refusal
            }
        };
        if let Some(refusal) = refusal {
            log::warn(&format!("Viewer {ip} recusado na transmissão só para membros: {refusal}"));
            conn.send(&rejected(Rejected::DENIED, refusal));
            return Ok(());
        }
    }
    inner.failures.reset(&ip);
    // A prova conferiu: a vaga do limite de handshakes fica livre.
    if let Some(lease) = &lease {
        lease.release();
    }

    let key = session::derive_media_key(&secret, &transcript);
    drop(secret);
    let salt = crate::random_bytes::<4>();
    let Ok(cipher) = PacketCipher::new(&key[..], &salt) else { return Ok(()) };
    // (Segurança, 1.7.5) O nome aparece por cima da tela de quem transmite: sem caracteres de controle nem invisíveis.
    let name = match &peer.server_name {
        Some(server) => format!("Servidor {server}"),
        None => Some(text::clean_name(Some(&hello.viewer_name))).filter(|n| !n.is_empty()).unwrap_or_else(|| ip.clone()),
    };
    let Ok(udp_port) = u16::try_from(hello.udp_port) else { return Ok(()) };
    let remote_control = hello.supports(modes::FEATURE_REMOTE_CONTROL);
    let viewer = Arc::new(RemoteViewer {
        id: Uuid::new_v4(),
        name: name.clone(),
        conn: peer.conn.clone(),
        media_address: SocketAddr::new(peer.remote.ip(), udp_port),
        address: ip.clone(),
        cipher,
        salt,
        spread_fec: hello.supports(modes::FEATURE_SPREAD_FEC),
        remote: remote_control,
        supports_media_seek: remote_control && hello.supports(modes::FEATURE_MEDIA_SEEK),
        remote_input: hello.supports(modes::FEATURE_REMOTE_INPUT),
        rumble: hello.supports(modes::FEATURE_RUMBLE),
        input: InputSealer::new(&key[..]),
        hello: Mutex::new(hello),
        is_server,
        is_self,
        member: verified.as_ref().map(|v| v.0),
        member_key: verified.map(|v| v.1),
        sender: peer.server_sender.clone(),
        audience: AtomicI32::new(0),
        audience_names: Mutex::new(Vec::new()),
        limiter: Mutex::new(RequestLimiter::default()),
        retransmit: Mutex::new(RetransmitBudget::default()),
        last_retransmit_log_ms: AtomicI64::new(0),
        requests: Mutex::new(RequestDeduper::default()),
        packet_counter: AtomicU64::new(0),
        state: AtomicU8::new(ViewerState::Authenticating as u8),
        last_stats: Mutex::new(None),
        kicked: AtomicBool::new(false),
    });
    drop(key);
    reader.set_deadline(None);
    lock(&inner.viewers).insert(viewer.id, viewer.clone());
    inner.emit(HostEvent::ViewersChanged);
    let result = run_viewer(inner, &viewer, reader, &peer.server_name);
    // Saiu (ou foi recusado): solta tudo o que era dele. O que ainda está na fila do ritmo de envio não vai mais.
    viewer.kicked.store(true, Ordering::SeqCst);
    if lock(&inner.viewers).remove(&viewer.id).is_some() {
        if let Some(control) = inner.remote_input() {
            control.forget(viewer.id);
        }
        inner.links.remove(viewer.id);
        inner.emit(HostEvent::ViewersChanged);
        if viewer.state() == ViewerState::Streaming && !is_server && !inner.stopping.load(Ordering::SeqCst) {
            inner.status(format!("{} saiu.", viewer.name));
        }
        inner.renegotiate(None);
        inner.update_audio_pause();
        inner.update_pacing();
    }
    result
}

fn run_viewer(inner: &Arc<Inner>, viewer: &Arc<RemoteViewer>, reader: &mut Reader, server_name: &Option<String>) -> Result<(), FramingError> {
    let options = inner.options();
    let is_server = viewer.is_server;
    if options.approve_each_viewer && !is_server && !viewer.is_self {
        viewer.set_state(ViewerState::WaitingApproval);
        inner.emit(HostEvent::ViewersChanged);
        viewer.send(&ControlMessage::PendingApproval(PendingApproval { message: "Aguardando o host aprovar a sua entrada.".into() }));
        if !wait_approval(inner, viewer) {
            viewer.conn.send_then_close(&rejected(Rejected::DENIED, "O host recusou a conexão."));
            return Ok(());
        }
    }

    // Codec comum a todos que estão assistindo (inclui este).
    if !inner.renegotiate(Some(viewer)) {
        viewer.conn.send_then_close(&rejected(Rejected::NO_CODEC, "Este PC não decodifica nenhum codec que o host consegue gerar."));
        return Ok(());
    }

    // A mídia para o servidor sai pelo socket próprio dele (a porta que vai no Welcome é a desse socket).
    let server_port = viewer.sender.as_ref().and_then(|_| lock(&inner.server).socket.as_ref().and_then(|s| s.local_addr().ok())).map(|a| a.port());
    let media_port = server_port.unwrap_or(lock(&inner.ports).0);
    viewer.send(&ControlMessage::Welcome(Welcome {
        host_name: options.device_name.clone(),
        session_salt: b64::encode(salt_of(viewer)),
        media_port: media_port as i32,
        stream: inner.current_config("conexão"),
        features: Some(modes::host_features()),
    }));
    viewer.set_state(ViewerState::Streaming);
    send_remote_snapshot(inner, viewer);
    inner.request_keyframes();
    inner.emit(HostEvent::ViewersChanged);
    if let Some(server) = server_name {
        log::info(&format!("Transmitindo pelo servidor {server} ({}).", viewer.address));
    } else if viewer.is_self {
        log::info("Quem transmite está vendo a própria tela.");
    } else {
        log::info(&format!("Viewer {} ({}) conectado. Total: {}", viewer.name, viewer.address, lock(&inner.viewers).len()));
        inner.status(if options.mode == StreamMode::AudioOnly { format!("{} entrou na festa.", viewer.name) } else { format!("{} começou a assistir.", viewer.name) });
    }
    inner.update_audio_pause();
    inner.update_pacing();
    control_loop(inner, viewer, reader)
}

fn salt_of(viewer: &RemoteViewer) -> [u8; 4] {
    viewer.salt
}

fn wait_approval(inner: &Inner, viewer: &RemoteViewer) -> bool {
    let Some(handler) = inner.approval.read().unwrap_or_else(|e| e.into_inner()).clone() else { return false };
    let (answer, receive) = std::sync::mpsc::channel();
    handler(ApprovalRequest { id: viewer.id, name: viewer.name.clone(), address: viewer.address.clone() }, answer);
    let deadline = Instant::now() + APPROVAL_TIMEOUT;
    loop {
        if inner.stopping.load(Ordering::SeqCst) || viewer.conn.is_closed() || viewer.is_kicked() {
            return false;
        }
        match receive.recv_timeout(Duration::from_millis(250)) {
            Ok(approved) => return approved,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return false,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if Instant::now() >= deadline => return false,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Quem acabou de entrar recebe o estado atual dos controles.
fn send_remote_snapshot(inner: &Inner, viewer: &RemoteViewer) {
    if !viewer.remote {
        return;
    }
    let published = lock(&inner.published);
    viewer.send(&ControlMessage::RemoteState(published.remote.clone()));
    // A posição andou desde que a música foi publicada: quem entra recebe a de agora.
    let mut media = published.media.clone();
    if media.playing {
        let elapsed = (tick_ms() - published.media_at_ms) as f64 / 1000.0;
        media.position_seconds = remote::position_at(&media, elapsed);
    }
    viewer.send(&ControlMessage::MediaState(media));
    viewer.send(&ControlMessage::AudioApps(published.apps.clone()));
}

fn control_loop(inner: &Arc<Inner>, viewer: &Arc<RemoteViewer>, reader: &mut Reader) -> Result<(), FramingError> {
    while !inner.stopping.load(Ordering::SeqCst) && !viewer.is_kicked() {
        let message = match reader.read(framing::MAXIMUM_MESSAGE_BYTES)? {
            Received::Message(message) => message,
            Received::Unknown(kind) => {
                log::debug(&format!("Mensagem de tipo desconhecido de {}: {kind}", viewer.name));
                continue;
            }
        };
        let gate_open = viewer.remote_input && !viewer.is_server && !viewer.is_self;
        match message {
            ControlMessage::Ping(ping) => viewer.send(&ControlMessage::Pong(Pong { viewer_time_us: ping.viewer_time_us, host_time_us: now_us() })),
            ControlMessage::Stats(stats) => {
                *lock(&viewer.last_stats) = Some(stats.clone());
                // Quem vê a própria tela não passa pela rede: não conta no pior caso.
                if !viewer.is_self {
                    inner.links.report(viewer.id, stats, Duration::from_micros(now_us() as u64));
                }
            }
            ControlMessage::Nack(nack) => handle_nack(inner, viewer, &nack),
            ControlMessage::KeyframeRequest(request) => {
                if request.track == video_track::CAMERA {
                    inner.camera_keyframe_requested.store(true, Ordering::SeqCst);
                    inner.camera_wake.set();
                } else {
                    inner.keyframe_requested.store(true, Ordering::SeqCst);
                    inner.wake.set();
                }
            }
            ControlMessage::BandwidthTestResult(result) => {
                log::info(&format!("Teste de banda até {}: {:.1} Mbps, perda {:.1}%", viewer.name, result.received_mbps, result.loss_rate * 100.0));
                inner.emit(HostEvent::BandwidthMeasured { name: viewer.name.clone(), mbps: result.received_mbps });
            }
            message @ (ControlMessage::QualityRequest(_) | ControlMessage::MediaCommand(_) | ControlMessage::AudioAppsRequest(_)) => {
                handle_remote_request(inner, viewer, message)
            }
            ControlMessage::ControlInput(input) if gate_open => handle_control_input(inner, viewer, &input),
            ControlMessage::ControlClipboard(input) if gate_open => {
                if let Some(control) = inner.remote_input()
                    && !control.scope_of(viewer.id).is_none()
                    && let Some(chunk) = viewer.open_bytes(&input, MAX_CLIPBOARD_BYTES)
                {
                    control.clipboard(viewer.id, &chunk, tick_ms(), viewer.member);
                }
            }
            ControlMessage::ControlRequest(ask) if gate_open && viewer.state() == ViewerState::Streaming => {
                let Some(control) = inner.remote_input() else { continue };
                if !lock(&viewer.limiter).try_take(tick_ms()) {
                    continue;
                }
                if control.may_request(viewer.member) {
                    inner.emit(HostEvent::ControlRequested(RemoteControlRequest {
                        viewer_id: viewer.id,
                        name: viewer.name.clone(),
                        scopes: RemoteControlScope(ask.requested_scope() as u8),
                        at: epoch_ms(),
                        address: Some(viewer.address.clone()),
                        identity_verified: viewer.member.is_some(),
                        key: viewer.member_key.clone(),
                    }));
                } else {
                    // (1.6.3) Antes o pedido sumia em silêncio e quem pediu ficava esperando para sempre.
                    viewer.send(&grant_message(RemoteControlScope::NONE, Some(ControlGrant::NOTE_NOT_ALLOWED)));
                }
            }
            ControlMessage::Audience(audience) if viewer.is_server => super::publish::on_server_audience(inner, viewer, &audience),
            ControlMessage::Tunnel(tunnel) if viewer.is_server => super::relayed::on_tunnel(inner, &viewer.conn, tunnel),
            ControlMessage::Bye(bye) => {
                if viewer.is_server {
                    log::info(&format!("O servidor encerrou a conexão: {}", bye.reason));
                }
                return Ok(());
            }
            _ => {}
        }
    }
    Ok(())
}

fn handle_nack(inner: &Inner, viewer: &RemoteViewer, nack: &Nack) {
    // Sem índices: quem assiste não recebeu nada do quadro e pede ele inteiro (1.1.1).
    let missing: Vec<u16> = nack.missing.iter().copied().take(512).collect();
    let cache = if nack.track == video_track::CAMERA { &inner.camera_retransmit } else { &inner.retransmit };
    let mut resend = lock(cache).lookup(nack.frame_id, &missing);
    resend.truncate(512);
    if !resend.is_empty() {
        throttle_retransmission(inner, viewer, resend);
    }
}

/// Passa a retransmissão pelo orçamento de quem pediu (25% do bitrate): o que estoura é descartado, então quem manda NACK
/// sem parar não tira a banda dos outros nem do vídeo novo.
fn throttle_retransmission(inner: &Inner, viewer: &RemoteViewer, resend: Vec<MediaChunk>) {
    let options = inner.options();
    let video = if modes::has_video(options.mode) { lock(&inner.config).target.bitrate_kbps } else { 0 };
    let camera = if inner.has_camera_overlay() { inner.camera_kbps.load(Ordering::SeqCst) } else { 0 };
    let stream_kbps = video + camera;
    let now = Duration::from_micros(now_us() as u64);
    let total = resend.len();
    let allowed: Vec<MediaChunk> = {
        let mut budget = lock(&viewer.retransmit);
        let mut allowed = Vec::with_capacity(total);
        let mut cut = false;
        // Cada pacote paga o seu tamanho; o que não cabe no saldo é descartado (e contado no orçamento).
        for chunk in resend {
            let bytes = (chunk.payload.len() + MediaHeader::SIZE + TAG_SIZE) as i32;
            if budget.try_take(bytes, now, stream_kbps) {
                allowed.push(chunk);
            } else {
                cut = true;
            }
        }
        if cut && tick_ms() - viewer.last_retransmit_log_ms.load(Ordering::SeqCst) > 5000 {
            viewer.last_retransmit_log_ms.store(tick_ms(), Ordering::SeqCst);
            log::warn(&format!("{} pediu mais retransmissão que o orçamento ({} pacotes descartados até agora).", viewer.name, budget.dropped_packets));
        }
        allowed
    };
    let pacer = lock(&inner.pacer).clone();
    if !allowed.is_empty()
        && let Some(pacer) = pacer
        && let Some(viewer) = inner.viewer(viewer.id)
    {
        pacer.enqueue_retransmission(&viewer, allowed);
    }
}

fn handle_control_input(inner: &Inner, viewer: &RemoteViewer, message: &ControlInput) {
    // Sem liberação, o pacote nem é aberto. A chave da sessão garante que veio de quem passou pela senha.
    let Some(control) = inner.remote_input() else { return };
    if control.scope_of(viewer.id).is_none() {
        return;
    }
    let Some(events) = viewer.open_input(message) else {
        log::debug(&format!("Entrada de {} recusada (selo ou ordem).", viewer.name));
        return;
    };
    control.apply(viewer.id, &events, tick_ms(), viewer.member);
    // (Segurança) A pessoa perdeu a permissão do cargo no meio do controle: ela fica sabendo.
    if control.scope_of(viewer.id).is_none() {
        viewer.send(&grant_message(RemoteControlScope::NONE, None));
    }
}

/// Confere um pedido de quem assiste contra o que foi oferecido e passa adiante.
fn handle_remote_request(inner: &Inner, viewer: &RemoteViewer, message: ControlMessage) {
    if !viewer.remote {
        return;
    }
    // O servidor já limita os pedidos de cada pessoa que assiste por ele.
    if !viewer.is_server && !lock(&viewer.limiter).try_take(tick_ms()) {
        log::debug(&format!("Pedido de {} ignorado: pedidos demais seguidos.", viewer.name));
        return;
    }
    if let ControlMessage::MediaCommand(command) = &message
        && !lock(&viewer.requests).is_new(command.request_id)
    {
        log::debug(&format!("Pedido repetido de {} ignorado ({} #{}).", viewer.name, command.command, command.request_id));
        return;
    }
    let (state, media) = {
        let published = lock(&inner.published);
        (published.remote.clone(), published.media.clone())
    };
    let ok = match &message {
        ControlMessage::QualityRequest(quality) => inner.has_video() && remote::accepts_quality(&state, quality),
        ControlMessage::MediaCommand(command) => remote::accepts_command(&state, &media, command),
        ControlMessage::AudioAppsRequest(apps) => remote::accepts_apps(&state, apps),
        _ => false,
    };
    if !ok {
        log::info(&format!("Pedido de {} recusado: {}.", viewer.name, request_name(&message)));
        if let ControlMessage::MediaCommand(refused) = &message {
            let outcome = if seek::same_session(&media, refused) { seek::OUTCOME_UNAVAILABLE } else { seek::OUTCOME_STALE };
            if refused.request_id != 0 && viewer.state() == ViewerState::Streaming && viewer.supports_media_seek {
                viewer.send(&ControlMessage::MediaCommandResult(MediaCommandResult {
                    request_id: refused.request_id,
                    command: refused.command.clone(),
                    outcome: outcome.into(),
                    position_seconds: 0.0,
                }));
            }
        }
        return;
    }
    let from = match &message {
        ControlMessage::QualityRequest(quality) => quality.from.clone(),
        ControlMessage::MediaCommand(command) => command.from.clone(),
        ControlMessage::AudioAppsRequest(apps) => apps.from.clone(),
        _ => None,
    };
    let person = text::clean_name(from.as_deref());
    let who = if viewer.is_server && !person.is_empty() { person } else { viewer.name.clone() };
    inner.emit(HostEvent::RemoteRequested(RemoteRequest { viewer_id: viewer.id, viewer_name: who, message }));
}

/// O nome do tipo da mensagem, como o C# registra (`GetType().Name`).
fn request_name(message: &ControlMessage) -> &'static str {
    match message {
        ControlMessage::QualityRequest(_) => "QualityRequestMessage",
        ControlMessage::MediaCommand(_) => "MediaCommandMessage",
        ControlMessage::AudioAppsRequest(_) => "AudioAppsRequestMessage",
        _ => "ControlMessage",
    }
}

/// Manda tráfego de teste para uma pessoa e pede o resultado.
pub(crate) fn run_bandwidth_test(inner: &Arc<Inner>, id: Uuid, seconds: i32, target_mbps: i32) {
    let Some(viewer) = inner.viewer(id) else { return };
    let Some(sender) = inner.sender_for(&viewer) else { return };
    // (Revisão 1.8.0) O teste satura o link de propósito: enquanto ele roda (e um pouco depois), o controle adaptativo
    // não decide nada, senão um teste derrubaria a qualidade de todos.
    inner.adaptive_paused_until_ms.store(tick_ms() + (seconds as i64 + 3) * 1000, Ordering::SeqCst);
    viewer.send(&ControlMessage::BandwidthTestRequest(screenflow_protocol::control::BandwidthTestRequest { seconds, target_mbps }));
    let inner = inner.clone();
    super::spawn("ScreenFlow host: teste de banda", move || {
        let payload: Vec<u8> = (0..packetizer::DEFAULT_PAYLOAD_SIZE).map(|_| crate::random_bytes::<1>()[0]).collect();
        let bytes_per_ms = target_mbps as f64 * 1_000_000.0 / 8.0 / 1000.0;
        let started = Instant::now();
        let mut sent = 0.0;
        let mut index: u32 = 0;
        while started.elapsed().as_secs_f64() < seconds as f64 && !viewer.is_kicked() && !viewer.conn.is_closed() && !inner.stopping.load(Ordering::SeqCst) {
            while sent < started.elapsed().as_secs_f64() * 1000.0 * bytes_per_ms {
                let header = MediaHeader {
                    kind: MediaPacketType::Probe,
                    packet_number: 0,
                    frame_id: index,
                    index: 0,
                    count: 1,
                    fec_group_size: 0,
                    flags: 0,
                    timestamp_us: 0,
                    payload_length: 0,
                };
                index = index.wrapping_add(1);
                sender.send(&viewer.cipher, &viewer.packet_counter, &header, &payload, viewer.media_address, false);
                sent += (payload.len() + MediaHeader::SIZE) as f64;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    });
}
