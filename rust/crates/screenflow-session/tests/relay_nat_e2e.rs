//! Transmitir e assistir pelo servidor ScreenFlow, com o host, o servidor e quem assiste de verdade, e quem assiste atrás
//! de um NAT que troca a porta do UDP. O NAT é imitado por um intermediário no canal de controle que troca, no Hello, a
//! porta que quem assiste informa: para o servidor é o mesmo que o roteador mandar a mídia sair por outra porta.

mod support;

use screenflow_media::quality::VideoCodec;
use screenflow_protocol::control::{framing, ControlMessage, Received};
use screenflow_server::options::ServerOptions;
use screenflow_server::stream_relay::StreamRelay;
use screenflow_server::Listeners;
use screenflow_session::host::{HostOptions, HostSession, ServerPublish};
use screenflow_session::viewer::{VideoStall, ViewerEvent, ViewerHooks, ViewerOptions, ViewerSession};
use std::net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use support::{event_log, screen_target, software_h264, FakeBackend};
use uuid::Uuid;

const LOCALHOST: Ipv4Addr = Ipv4Addr::LOCALHOST;
const PASSWORD: &str = "senha-de-teste";

fn relay() -> StreamRelay {
    let mut options = ServerOptions::new("teste");
    options.name = "Servidor de teste".into();
    options.bind_address = LOCALHOST;
    options.control_port = 0;
    options.media_port = 0;
    options.password = Some(PASSWORD.into());
    let relay = StreamRelay::new(options, Listeners::default());
    relay.start().expect("servidor iniciado");
    relay
}

fn publisher(relay: &StreamRelay, stream_id: Uuid) -> HostSession {
    let mut options = HostOptions::new("PC de quem transmite", LOCALHOST.into(), screen_target(320, 192), vec![software_h264()]);
    options.broadcast_address = LOCALHOST.into();
    options.media_port = 0;
    options.control_port = 0;
    options.discovery_port = 0;
    options.fps = 30;
    options.bitrate_kbps = 2000;
    options.preferred_codec = Some(VideoCodec::H264);
    options.audio_enabled = false;
    options.server = Some(ServerPublish { host: "127.0.0.1".into(), port: relay.control_port() as u16, password: Some(PASSWORD.into()), stream_id });
    let (sink, _) = event_log();
    let host = HostSession::new(options, Arc::new(FakeBackend::default()), sink, None, None);
    host.start().expect("host iniciado");
    host
}

/// O intermediário: troca a porta UDP do Hello por `declared` e repassa o resto. Com `dead_media`, troca também a porta
/// de mídia do Welcome, e nada do que sai de quem assiste chega no servidor (UDP bloqueado). Devolve a porta TCP dele.
fn nat(relay_port: u16, declared: u16, dead_media: Option<u16>) -> u16 {
    let listener = TcpListener::bind((LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for viewer in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut viewer = viewer;
                let mut server = TcpStream::connect((LOCALHOST, relay_port)).unwrap();
                let Ok(Received::Message(ControlMessage::Hello(mut hello))) = framing::read(&mut viewer, framing::HANDSHAKE_MAXIMUM_MESSAGE_BYTES) else {
                    return;
                };
                hello.udp_port = i32::from(declared);
                framing::write(&mut server, &ControlMessage::Hello(hello)).unwrap();
                let (mut from_server, mut to_viewer) = (server.try_clone().unwrap(), viewer.try_clone().unwrap());
                std::thread::spawn(move || {
                    while let Some(media_port) = dead_media {
                        let Ok(Received::Message(mut message)) = framing::read(&mut from_server, framing::MAXIMUM_MESSAGE_BYTES) else { break };
                        let welcome = matches!(message, ControlMessage::Welcome(_));
                        if let ControlMessage::Welcome(welcome) = &mut message {
                            welcome.media_port = i32::from(media_port);
                        }
                        if framing::write(&mut to_viewer, &message).is_err() || welcome {
                            break;
                        }
                    }
                    let _ = std::io::copy(&mut from_server, &mut to_viewer);
                    let _ = to_viewer.shutdown(std::net::Shutdown::Both);
                });
                let _ = std::io::copy(&mut viewer, &mut server);
                let _ = server.shutdown(std::net::Shutdown::Both);
            });
        }
    });
    port
}

fn watch(control_port: u16, stream_id: Uuid, name: &str) -> (ViewerSession, Arc<AtomicUsize>) {
    let mut options = ViewerOptions::new("127.0.0.1", name);
    options.control_port = i32::from(control_port);
    options.decoders = vec![VideoCodec::H264];
    options.via_server = true;
    options.stream_id = Some(stream_id.simple().to_string());
    options.pin = Some(PASSWORD.into());
    options.audio_output = false;
    let frames = Arc::new(AtomicUsize::new(0));
    let counter = frames.clone();
    let hooks = ViewerHooks {
        events: Some(Arc::new(move |event| {
            if matches!(event, ViewerEvent::Frame(_)) {
                counter.fetch_add(1, Ordering::SeqCst);
            }
        })),
        ..ViewerHooks::default()
    };
    let session = ViewerSession::new(options, hooks);
    session.start();
    (session, frames)
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "esperando {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn viewer_behind_a_nat_that_changes_the_udp_port_still_gets_the_video() {
    if !support::ffmpeg_ready() {
        return;
    }
    let relay = relay();
    let stream_id = Uuid::new_v4();
    let host = publisher(&relay, stream_id);
    wait_until("a transmissão no servidor", || relay.streams().iter().any(|s| s.id == stream_id && s.online));

    // Sem NAT no meio: o vídeo chega (o caminho pelo servidor funciona).
    let (direct, direct_frames) = watch(relay.control_port() as u16, stream_id, "Sem NAT");
    wait_until("vídeo sem NAT", || direct_frames.load(Ordering::SeqCst) >= 5);

    // Duas pessoas atrás de um NAT que muda a porta (mesmo IP público): o que elas informam não é por onde saem.
    let decoy = UdpSocket::bind((LOCALHOST, 0)).unwrap();
    let port = nat(relay.control_port() as u16, decoy.local_addr().unwrap().port(), None);
    let (first, first_frames) = watch(port, stream_id, "Atrás de NAT");
    let (second, second_frames) = watch(port, stream_id, "Atrás do mesmo NAT");
    wait_until("vídeo atrás do NAT", || first_frames.load(Ordering::SeqCst) >= 5 && second_frames.load(Ordering::SeqCst) >= 5);

    // Quem já assistia continua recebendo.
    let before = direct_frames.load(Ordering::SeqCst);
    wait_until("o primeiro segue vendo", || direct_frames.load(Ordering::SeqCst) >= before + 5);

    // "Tentar de novo" (e qualquer reconexão): a sessão nova volta a receber.
    let before = first_frames.load(Ordering::SeqCst);
    first.reconnect();
    wait_until("vídeo depois de reconectar", || first_frames.load(Ordering::SeqCst) >= before + 40);

    first.stop();
    second.stop();
    direct.stop();
    host.stop();
}

#[test]
fn blocked_udp_is_reported_instead_of_a_black_screen() {
    if !support::ffmpeg_ready() {
        return;
    }
    let relay = relay();
    let stream_id = Uuid::new_v4();
    let host = publisher(&relay, stream_id);
    wait_until("a transmissão no servidor", || relay.streams().iter().any(|s| s.id == stream_id && s.online));
    let (decoy, dead) = (UdpSocket::bind((LOCALHOST, 0)).unwrap(), UdpSocket::bind((LOCALHOST, 0)).unwrap());
    let port = nat(relay.control_port() as u16, decoy.local_addr().unwrap().port(), Some(dead.local_addr().unwrap().port()));

    let mut options = ViewerOptions::new("127.0.0.1", "Sem UDP");
    options.control_port = i32::from(port);
    options.decoders = vec![VideoCodec::H264];
    options.via_server = true;
    options.stream_id = Some(stream_id.simple().to_string());
    options.pin = Some(PASSWORD.into());
    options.audio_output = false;
    let stall = Arc::new(Mutex::new(None));
    let seen = stall.clone();
    let hooks = ViewerHooks {
        events: Some(Arc::new(move |event| {
            if let ViewerEvent::VideoStall(Some(found)) = event {
                *seen.lock().unwrap() = Some(found);
            }
        })),
        ..ViewerHooks::default()
    };
    let viewer = ViewerSession::new(options, hooks);
    viewer.start();
    wait_until("o aviso de que nada chega", || *stall.lock().unwrap() == Some(VideoStall::NoPackets));
    viewer.stop();
    host.stop();
}
