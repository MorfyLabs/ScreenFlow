//! A transmissão cifrada passando pelo servidor ScreenFlow, com vídeo de verdade: sem a senha não se vê nada.

mod support;

use screenflow_media::quality::VideoCodec;
use screenflow_security::frame_seal::FrameSeal;
use screenflow_server::options::ServerOptions;
use screenflow_server::stream_relay::StreamRelay;
use screenflow_server::Listeners;
use screenflow_session::host::{HostOptions, HostSession, ServerPublish};
use screenflow_session::viewer::{ViewerEvent, ViewerHooks, ViewerOptions, ViewerSession};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use support::{event_log, screen_target, software_h264, FakeBackend};
use uuid::Uuid;

const LOCALHOST: Ipv4Addr = Ipv4Addr::LOCALHOST;
const PASSWORD: &str = "senha-do-servidor";
const SECRET: &str = "senha-da-tela";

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

fn publisher(relay: &StreamRelay, stream_id: Uuid, seal: FrameSeal) -> HostSession {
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
    options.pin = Some(SECRET.into());
    options.seal = Some(seal);
    let (sink, _) = event_log();
    let host = HostSession::new(options, Arc::new(FakeBackend::default()), sink, None, None);
    host.start().expect("host iniciado");
    host
}

type Asked = Arc<Mutex<Vec<bool>>>;

/// Assiste pelo servidor: com a chave já pronta (membro) ou respondendo `answers` quando perguntam a senha.
fn watch(control_port: u16, stream_id: Uuid, seal: Option<FrameSeal>, answers: &'static [&'static str]) -> (ViewerSession, Arc<AtomicUsize>, Asked) {
    let mut options = ViewerOptions::new("127.0.0.1", "Quem assiste");
    options.control_port = i32::from(control_port);
    options.decoders = vec![VideoCodec::H264];
    options.via_server = true;
    options.stream_id = Some(stream_id.simple().to_string());
    options.pin = Some(PASSWORD.into());
    options.audio_output = false;
    options.seal = seal;
    let frames = Arc::new(AtomicUsize::new(0));
    let asked = Asked::default();
    let (counter, log) = (frames.clone(), asked.clone());
    let hooks = ViewerHooks {
        events: Some(Arc::new(move |event| {
            if matches!(event, ViewerEvent::Frame(_)) {
                counter.fetch_add(1, Ordering::SeqCst);
            }
        })),
        password_provider: Some(Arc::new(move |wrong| {
            let mut log = log.lock().unwrap();
            log.push(wrong);
            answers.get(log.len() - 1).map(|answer| (*answer).to_owned())
        })),
        ..ViewerHooks::default()
    };
    let session = ViewerSession::new(options, hooks);
    session.start();
    (session, frames, asked)
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "esperando {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_sealed_stream_through_the_server_needs_the_password() {
    let relay = relay();
    let stream_id = Uuid::new_v4();
    let host = publisher(&relay, stream_id, FrameSeal::from_password(SECRET));
    wait_until("a transmissão no servidor", || relay.streams().iter().any(|s| s.id == stream_id && s.online));
    let port = relay.control_port() as u16;

    let (member, member_frames, member_asked) = watch(port, stream_id, Some(FrameSeal::from_password(SECRET)), &[]);
    let (guest, guest_frames, guest_asked) = watch(port, stream_id, None, &["errada", SECRET]);
    let (stranger, stranger_frames, stranger_asked) = watch(port, stream_id, None, &["errada"]);
    wait_until("o vídeo de quem tem a chave", || member_frames.load(Ordering::SeqCst) > 10);
    wait_until("o vídeo de quem digitou a senha", || guest_frames.load(Ordering::SeqCst) > 10);
    wait_until("o desistente ser perguntado duas vezes", || stranger_asked.lock().unwrap().len() == 2);
    std::thread::sleep(Duration::from_secs(1));

    assert!(member_asked.lock().unwrap().is_empty());
    assert_eq!(*guest_asked.lock().unwrap(), vec![false, true]);
    assert_eq!(*stranger_asked.lock().unwrap(), vec![false, true]);
    assert_eq!(stranger_frames.load(Ordering::SeqCst), 0, "sem a senha não aparece imagem");
    for viewer in [member, guest, stranger] {
        viewer.stop();
    }
    host.stop();
    relay.stop();
}
