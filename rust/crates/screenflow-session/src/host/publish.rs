//! Transmitir pelo servidor ScreenFlow (1.4.1, `HostSession.Server.cs`). Quem transmite conecta no servidor, prova a
//! senha dele e, daí em diante, o servidor faz o papel de uma pessoa assistindo: recebe uma cópia só da tela e manda para
//! cada pessoa que assiste por ele. Para a captura, o encoder e o ABR, o servidor é como qualquer pessoa assistindo, com
//! os limites e a pior rede de quem está assistindo por ele. Se a conexão cair, tenta de novo sozinho.

use super::viewer::{serve_viewer, Peer, RemoteViewer};
use super::{lock, HostEvent, Inner, ServerLinkState, ServerPublish};
use crate::DISPLAY_VERSION;
use screenflow_net::backoff::Backoff;
use screenflow_net::conn::Conn;
use screenflow_net::sender::MediaSender;
use screenflow_protocol::control::{framing, Audience, Auth, ControlMessage, FramingError, Publish, Received, Rejected};
use screenflow_protocol::endpoints;
use screenflow_room::{log, text};
use screenflow_security::key_exchange::KeyExchange;
use screenflow_security::{session, PROTOCOL_VERSION};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);

enum Failure {
    NotFound,
    Refused,
    Unreachable,
    Dropped(String),
}

impl From<FramingError> for Failure {
    fn from(error: FramingError) -> Self {
        match error {
            FramingError::Io(error) if matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => Failure::Unreachable,
            FramingError::Io(error) => Failure::Dropped(error.to_string()),
            FramingError::BadLength(length) => Failure::Dropped(format!("tamanho de mensagem inválido ({length})")),
            FramingError::Json(error) => Failure::Dropped(error.to_string()),
        }
    }
}

pub(crate) fn publish_loop(inner: &Arc<Inner>) {
    let Some(server) = inner.options().server.clone() else { return };
    {
        let inner = inner.clone();
        super::spawn("ScreenFlow host: controle pelo servidor", move || super::relayed::watch(&inner));
    }
    let mut backoff = Backoff::new(Some(Duration::from_secs(1)), Some(Duration::from_secs(20)), None);
    while !inner.stopping.load(Ordering::SeqCst) {
        let status = if backoff.attempt() == 0 { format!("Conectando ao servidor {}…", server.host) } else { format!("Tentando de novo o servidor {}…", server.host) };
        inner.set_server_state(ServerLinkState::Connecting, status);
        let outcome = publish_once(inner, &server, &mut backoff);
        close_server_socket(inner);
        super::relayed::clear(inner);
        let stop = match outcome {
            Ok(stop) => stop,
            Err(_) if inner.stopping.load(Ordering::SeqCst) => return,
            Err(failure) => {
                let status = match failure {
                    Failure::Refused => format!("O servidor {} não respondeu (o programa do servidor está aberto?). Tentando de novo…", server.host),
                    Failure::NotFound => format!("Não achei o servidor {}. Confira o endereço em Configurações › Servidor.", server.host),
                    Failure::Unreachable => format!("Não deu para alcançar o servidor {} (Tailscale ou Radmin ligado?). Tentando de novo…", server.host),
                    Failure::Dropped(reason) => {
                        log::info(&format!("Servidor: {reason}"));
                        "A conexão com o servidor caiu. Tentando de novo…".into()
                    }
                };
                inner.set_server_state(ServerLinkState::Connecting, status);
                false
            }
        };
        if stop {
            return;
        }
        let delay = backoff.next_delay();
        let deadline = Instant::now() + delay;
        while Instant::now() < deadline {
            if inner.stopping.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn resolve(host: &str, port: u16) -> Option<SocketAddr> {
    if let Ok(address) = host.parse::<IpAddr>() {
        return Some(SocketAddr::new(address, port));
    }
    // O cliente do C# é só IPv4 (AddressFamily.InterNetwork).
    (host, port).to_socket_addrs().ok()?.find(SocketAddr::is_ipv4)
}

fn read(conn: &Conn, reader: &mut screenflow_net::conn::Reader) -> Result<ControlMessage, Failure> {
    let _ = conn;
    match reader.read(framing::HANDSHAKE_MAXIMUM_MESSAGE_BYTES)? {
        Received::Message(message) => Ok(message),
        Received::Unknown(kind) => Err(Failure::Dropped(format!("Resposta inesperada do servidor ({kind})."))),
    }
}

/// Uma conexão com o servidor, até cair. Verdadeiro: não adianta tentar de novo (senha errada, versão diferente).
fn publish_once(inner: &Arc<Inner>, server: &ServerPublish, backoff: &mut Backoff) -> Result<bool, Failure> {
    let address = resolve(&server.host, server.port).ok_or(Failure::NotFound)?;
    let stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).map_err(|error| match error.kind() {
        ErrorKind::ConnectionRefused => Failure::Refused,
        _ => Failure::Unreachable,
    })?;
    let _ = stream.set_nodelay(true);
    let local = stream.local_addr().ok().map(endpoints::normalize);
    let remote = endpoints::normalize(stream.peer_addr().map_err(|e| Failure::Dropped(e.to_string()))?);
    let conn = Conn::new(stream).map_err(|e| Failure::Dropped(e.to_string()))?;
    lock(&inner.server).conn = Some(conn.clone());
    // A parada pode ter chegado antes da conexão ficar guardada: ela não esperaria o handshake.
    if inner.stopping.load(Ordering::SeqCst) {
        conn.close_now();
        return Ok(true);
    }
    let result = (|| {
        let mut reader = conn.reader().map_err(|e| Failure::Dropped(e.to_string()))?;
        let options = inner.options();
        let exchange = KeyExchange::new();
        conn.send(&ControlMessage::Publish(Publish {
            protocol: PROTOCOL_VERSION,
            app_version: DISPLAY_VERSION.into(),
            host_name: options.device_name.clone(),
            stream_id: server.stream_id.simple().to_string(),
            public_key: exchange.public_key().into(),
            mode: options.mode,
            camera_overlay: inner.has_camera_overlay(),
            audio_enabled: inner.audio_enabled(),
            features: Some(vec![screenflow_protocol::modes::FEATURE_RELAY_CONTROL.into()]),
        }));
        reader.set_deadline(Some(Instant::now() + HANDSHAKE_TIMEOUT));
        let challenge = match read(&conn, &mut reader)? {
            ControlMessage::Rejected(early) => return Ok(refused(inner, &early)),
            ControlMessage::Challenge(challenge) => challenge,
            _ => return Err(Failure::Dropped("Resposta inesperada do servidor.".into())),
        };
        let password = server.password.as_deref().filter(|p| !p.is_empty());
        if challenge.pin_required && password.is_none() {
            inner.set_server_state(
                ServerLinkState::NeedsPassword,
                format!("O servidor {} pede senha: coloque a senha em Configurações › Servidor.", challenge.host_name),
            );
            return Ok(true);
        }
        let secret = exchange.derive_shared_secret(&challenge.public_key).ok_or_else(|| Failure::Dropped("Chave do servidor inválida.".into()))?;
        let transcript = session::transcript(exchange.public_key(), &challenge.public_key, &challenge.nonce);
        let proof = session::create_proof(&secret, if challenge.pin_required { password } else { None }, &transcript);
        drop(secret);
        conn.send(&ControlMessage::Auth(Auth { proof, ..Auth::default() }));

        let accepted = match read(&conn, &mut reader)? {
            ControlMessage::Rejected(rejected) => return Ok(refused(inner, &rejected)),
            ControlMessage::PublishAccepted(accepted) => accepted,
            _ => return Err(Failure::Dropped("Resposta inesperada do servidor.".into())),
        };
        let ControlMessage::Hello(hello) = read(&conn, &mut reader)? else {
            return Err(Failure::Dropped("O servidor não seguiu o combinado.".into()));
        };

        // A mídia para o servidor sai de um socket próprio, sem endereço fixo: o sistema escolhe a rede que chega nele.
        let socket = Arc::new(
            screenflow_net::media_socket::create_udp(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0).map_err(|e| Failure::Dropped(e.to_string()))?,
        );
        let sender = Arc::new(MediaSender::new(socket.clone()));
        {
            let mut link = lock(&inner.server);
            link.socket = Some(socket.clone());
            link.sender = Some(sender.clone());
        }
        {
            let inner = inner.clone();
            let socket = socket.clone();
            super::spawn("ScreenFlow host: dreno do servidor", move || drain_server_socket(&inner, &socket));
        }

        backoff.reset();
        let clean = text::clean_name(Some(&accepted.server_name));
        let name = if clean.is_empty() { server.host.clone() } else { clean };
        lock(&inner.server).name = Some(name.clone());
        inner.set_server_state(ServerLinkState::Live, format!("No servidor {name}: quem está nele já pode assistir."));
        let peer = Peer { conn: conn.clone(), remote, local, server_name: Some(name), server_sender: Some(sender) };
        let served = serve_viewer(inner, &peer, &mut reader, hello, None);
        if !inner.stopping.load(Ordering::SeqCst) {
            inner.set_server_state(ServerLinkState::Connecting, "A conexão com o servidor caiu. Tentando de novo…".into());
        }
        served.map(|()| false).map_err(Failure::from)
    })();
    conn.close_now();
    result
}

/// O servidor recusou: senha errada e versão diferente param de tentar; servidor cheio tenta de novo.
fn refused(inner: &Inner, rejected: &Rejected) -> bool {
    log::warn(&format!("Servidor recusou a transmissão: {} {}", rejected.code, rejected.message));
    match rejected.code.as_str() {
        Rejected::WRONG_PIN => {
            inner.set_server_state(ServerLinkState::NeedsPassword, "Senha do servidor incorreta. Confira em Configurações › Servidor.".into());
            true
        }
        Rejected::VERSION_MISMATCH => {
            inner.set_server_state(ServerLinkState::Refused, rejected.message.clone());
            true
        }
        _ => {
            inner.set_server_state(ServerLinkState::Connecting, format!("{} Tentando de novo…", rejected.message));
            false
        }
    }
}

/// Quem assiste pelo servidor mudou: o codec, a resolução e o FPS acompanham o que todos lá aguentam.
pub(crate) fn on_server_audience(inner: &Inner, server: &RemoteViewer, audience: &Audience) {
    let before = server.audience.swap(audience.viewers.clamp(0, 10_000), Ordering::SeqCst);
    let now = server.audience.load(Ordering::SeqCst);
    *lock(&server.audience_names) =
        audience.names.iter().map(|n| text::clean_name(Some(n))).filter(|n| !n.is_empty()).take(64).collect();
    server.update_hello(|hello| {
        let mut decoders = Vec::new();
        for codec in &audience.decoders {
            if !decoders.contains(codec) {
                decoders.push(*codec);
            }
        }
        if !decoders.is_empty() {
            hello.decoders = decoders;
        }
        hello.max_width = audience.max_width.clamp(320, 7680);
        hello.max_height = audience.max_height.clamp(240, 4320);
        hello.max_fps = audience.max_fps.clamp(1, 480);
    });
    if !inner.renegotiate(None) {
        log::warn("Servidor: ninguém em comum entre os codecs de quem assiste pelo servidor e os deste PC.");
    }
    if now > 0 && before == 0 {
        inner.keyframe_requested.store(true, Ordering::SeqCst);
        inner.camera_keyframe_requested.store(true, Ordering::SeqCst);
    }
    inner.wake.set();
    inner.camera_wake.set();
    inner.update_audio_pause();
    inner.update_pacing();
    if now != before {
        let name = lock(&inner.server).name.clone().unwrap_or_default();
        let status = match now {
            0 => format!("No servidor {name}: ninguém assistindo por lá ainda."),
            1 => format!("No servidor {name}: 1 pessoa assistindo ({}).", lock(&server.audience_names).join(", ")),
            n => format!("No servidor {name}: {n} pessoas assistindo."),
        };
        inner.set_server_state(ServerLinkState::Live, status);
    }
    inner.emit(HostEvent::ViewersChanged);
}

/// Lê (e descarta) os pacotes que abrem o caminho, que o servidor manda para o socket da mídia.
fn drain_server_socket(inner: &Inner, socket: &UdpSocket) {
    let _ = socket.set_read_timeout(Some(Duration::from_millis(250)));
    let mut buffer = [0u8; 2048];
    while !inner.stopping.load(Ordering::SeqCst) {
        // O socket saiu da conexão (caiu ou a sessão parou): termina.
        if !lock(&inner.server).socket.as_ref().is_some_and(|s| std::ptr::eq(s.as_ref(), socket)) {
            return;
        }
        let _ = socket.recv_from(&mut buffer);
    }
}

fn close_server_socket(inner: &Inner) {
    let mut link = lock(&inner.server);
    link.sender = None;
    link.socket = None;
    link.conn = None;
}

/// Acorda quem espera no socket (o dreno termina sozinho em até 250 ms).
pub(crate) fn wake_socket(socket: &UdpSocket) {
    if let Ok(local) = socket.local_addr() {
        let target = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), local.port());
        let _ = socket.send_to(&[0], target);
    }
}
