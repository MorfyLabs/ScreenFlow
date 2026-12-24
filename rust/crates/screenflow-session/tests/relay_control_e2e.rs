//! Controle remoto pelo servidor de ponta a ponta: quem transmite, o servidor e quem assiste de verdade; só o mouse, o
//! teclado e o controle de jogo do PC de quem transmite são de mentira.

mod support;

use screenflow_control::event::{GamepadState, RemoteInputEvent, RemoteInputKind};
use screenflow_control::gate::RemoteControlScope;
use screenflow_control::host::{InputInjector, RemoteControlHost, RumbleSink, VirtualPad, VirtualPadFactory};
use screenflow_media::quality::VideoCodec;
use screenflow_security::signer::SpaceSigner;
use screenflow_server::options::ServerOptions;
use screenflow_server::stream_relay::StreamRelay;
use screenflow_server::Listeners;
use screenflow_session::host::{HostEvent, HostOptions, HostSession, ServerPublish};
use screenflow_session::viewer::{ViewerEvent, ViewerHooks, ViewerOptions, ViewerSession};
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use support::{event_log, screen_target, software_h264, FakeBackend};
use uuid::Uuid;
use screenflow_control::clipboard::Clip;

const LOCALHOST: Ipv4Addr = Ipv4Addr::LOCALHOST;
const PASSWORD: &str = "senha-de-teste";

#[derive(Clone, Default)]
struct Injector(Arc<Mutex<Vec<RemoteInputEvent>>>, Arc<Mutex<Vec<Clip>>>);

impl InputInjector for Injector {
    fn inject(&self, e: &RemoteInputEvent) -> Result<(), String> {
        self.0.lock().unwrap().push(*e);
        Ok(())
    }

    fn paste(&self, _pointer: Uuid, clip: Clip) -> Result<(), String> {
        self.1.lock().unwrap().push(clip);
        Ok(())
    }
}

impl Injector {
    fn count(&self, matches: impl Fn(&RemoteInputEvent) -> bool) -> usize {
        self.0.lock().unwrap().iter().filter(|e| matches(e)).count()
    }

    fn keys(&self, down: bool) -> usize {
        self.count(|e| e.kind == RemoteInputKind::Key && e.down == down)
    }

    fn clicks(&self) -> usize {
        self.count(|e| e.kind == RemoteInputKind::MouseButton && e.down)
    }
}

struct Pad(Arc<Mutex<Vec<GamepadState>>>, Rumbles);

type Rumbles = Arc<Mutex<Vec<RumbleSink>>>;

impl VirtualPad for Pad {
    fn submit(&mut self, state: GamepadState) -> Result<(), String> {
        self.0.lock().unwrap().push(state);
        Ok(())
    }

    fn on_rumble(&mut self, rumble: RumbleSink) {
        self.1.lock().unwrap().push(rumble);
    }
}

#[derive(Clone, Default)]
struct Pads(Arc<Mutex<Vec<GamepadState>>>, Rumbles);

impl VirtualPadFactory for Pads {
    fn driver_available(&self) -> bool {
        true
    }

    fn create(&self) -> Option<Box<dyn VirtualPad>> {
        Some(Box::new(Pad(self.0.clone(), self.1.clone())))
    }
}

struct Publisher {
    session: HostSession,
    events: Arc<Mutex<Vec<HostEvent>>>,
    injector: Injector,
    pads: Pads,
}

impl Publisher {
    fn requests(&self) -> Vec<(Uuid, String, bool)> {
        let events = self.events.lock().unwrap();
        events
            .iter()
            .filter_map(|e| match e {
                HostEvent::ControlRequested(r) => Some((r.viewer_id, r.name.clone(), r.identity_verified)),
                _ => None,
            })
            .collect()
    }
}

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

fn publisher(relay: &StreamRelay, stream_id: Uuid, key: Arc<SpaceSigner>, friend: Option<(Vec<u8>, Uuid)>) -> Publisher {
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
    options.remote_identity = friend.map(|(known, id)| -> screenflow_session::host::RemoteIdentity { Arc::new(move |key| (key == known).then(|| (id, "Bia".to_string()))) });
    let (sink, events) = event_log();
    let session = HostSession::new(options, Arc::new(FakeBackend::default()), sink, Some(key), None);
    let (injector, pads) = (Injector::default(), Pads::default());
    session.set_remote_input(Some(Arc::new(RemoteControlHost::new(Box::new(injector.clone()), Box::new(pads.clone()), None, None))));
    session.start().expect("host iniciado");
    wait_until("a transmissão no servidor", || relay.streams().iter().any(|s| s.id == stream_id && s.online));
    Publisher { session, events, injector, pads }
}

fn watch(relay: &StreamRelay, stream_id: Uuid, name: &str, key: Arc<SpaceSigner>, host_key: Option<Vec<u8>>) -> ViewerSession {
    watch_with(relay, stream_id, name, key, host_key, ViewerHooks::default())
}

fn watch_with(relay: &StreamRelay, stream_id: Uuid, name: &str, key: Arc<SpaceSigner>, host_key: Option<Vec<u8>>, hooks: ViewerHooks) -> ViewerSession {
    let mut options = ViewerOptions::new("127.0.0.1", name);
    options.control_port = i32::from(relay.control_port() as u16);
    options.decoders = vec![VideoCodec::H264];
    options.via_server = true;
    options.stream_id = Some(stream_id.simple().to_string());
    options.pin = Some(PASSWORD.into());
    options.audio_output = false;
    options.signer = Some(key);
    options.host_key = host_key;
    let session = ViewerSession::new(options, hooks);
    session.start();
    wait_until("o controle disponível", || session.control_available());
    session
}

#[test]
fn game_camera_movement_arrives_whole_and_never_jumps_the_cursor() {
    if !support::ffmpeg_ready() {
        return;
    }
    let relay = relay();
    let stream_id = Uuid::new_v4();
    let host = publisher(&relay, stream_id, Arc::new(SpaceSigner::create()), None);
    let viewer = watch(&relay, stream_id, "Ana", Arc::new(SpaceSigner::create()), None);
    viewer.request_control(RemoteControlScope::POINTER_OR_KEYS);
    wait_until("o pedido", || !host.requests().is_empty());
    let id = host.requests()[0].0;
    host.session.grant_control(id, RemoteControlScope::POINTER_OR_KEYS, None).unwrap();
    wait_until("o modo de jogo", || viewer.relative_mouse_available());

    // Um segundo de mouse mexendo, um envio a cada 4 ms: o canal não pode cair e nada pode se perder.
    for i in 0..250 {
        assert!(viewer.send_control_input(&[RemoteInputEvent::mouse_delta(3, -2)]), "envio {i}");
        std::thread::sleep(Duration::from_millis(4));
    }
    // Atirar no meio do movimento: a ordem é mantida e o ponteiro não é levado a lugar nenhum.
    viewer.send_control_input(&[RemoteInputEvent::mouse_button(0, true), RemoteInputEvent::mouse_delta(7, 7), RemoteInputEvent::mouse_button(0, false)]);
    wait_until("o tiro", || host.injector.count(|e| e.kind == RemoteInputKind::MouseButton) == 2);

    let log = host.injector.0.lock().unwrap().clone();
    let total = log.iter().filter(|e| e.kind == RemoteInputKind::MouseDelta).map(RemoteInputEvent::delta_of).fold((0i64, 0i64), |a, d| (a.0 + i64::from(d.0), a.1 + i64::from(d.1)));
    assert_eq!(total, (757, -493));
    assert!(log.iter().all(|e| e.kind != RemoteInputKind::MouseMove), "o ponteiro foi reposicionado");
    let tail: Vec<_> = log[log.len() - 3..].iter().map(|e| (e.kind, e.down)).collect();
    assert_eq!(tail, [(RemoteInputKind::MouseButton, true), (RemoteInputKind::MouseDelta, false), (RemoteInputKind::MouseButton, false)]);

    // Só teclado liberado: o mouse não anda.
    host.session.grant_control(id, RemoteControlScope::KEYBOARD, None).unwrap();
    wait_until("só teclado", || viewer.control_scope() == RemoteControlScope::KEYBOARD);
    let before = host.injector.count(|e| e.kind == RemoteInputKind::MouseDelta);
    viewer.send_control_input(&[RemoteInputEvent::mouse_delta(50, 50)]);
    settle();
    assert_eq!(host.injector.count(|e| e.kind == RemoteInputKind::MouseDelta), before);

    viewer.stop();
    host.session.stop();
}

#[test]
fn losing_the_connection_tells_the_viewer_the_control_ended() {
    if !support::ffmpeg_ready() {
        return;
    }
    let relay = relay();
    let stream_id = Uuid::new_v4();
    let host = publisher(&relay, stream_id, Arc::new(SpaceSigner::create()), None);
    let scopes = Arc::new(Mutex::new(Vec::new()));
    let seen = scopes.clone();
    let hooks = ViewerHooks {
        events: Some(Arc::new(move |event| {
            if let ViewerEvent::ControlChanged(scope, _) = event {
                seen.lock().unwrap().push(scope);
            }
        })),
        ..ViewerHooks::default()
    };
    let viewer = watch_with(&relay, stream_id, "Ana", Arc::new(SpaceSigner::create()), None, hooks);
    viewer.request_control(RemoteControlScope::MOUSE);
    wait_until("o pedido", || !host.requests().is_empty());
    host.session.grant_control(host.requests()[0].0, RemoteControlScope::MOUSE, None).unwrap();
    wait_until("liberado", || !viewer.control_scope().is_none());

    relay.stop();
    wait_until("o aviso de que o controle acabou", || scopes.lock().unwrap().last() == Some(&RemoteControlScope::NONE));
    assert!(viewer.control_scope().is_none());

    viewer.stop();
    host.session.stop();
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "esperando {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn settle() {
    std::thread::sleep(Duration::from_millis(400));
}

const W: u16 = 0x57;

#[test]
fn keyboard_mouse_and_gamepad_reach_the_host_only_as_granted() {
    if !support::ffmpeg_ready() {
        return;
    }
    let relay = relay();
    let stream_id = Uuid::new_v4();
    let (host_key, friend_key, stranger_key) = (Arc::new(SpaceSigner::create()), Arc::new(SpaceSigner::create()), Arc::new(SpaceSigner::create()));
    let friend_id = Uuid::new_v4();
    let host = publisher(&relay, stream_id, host_key.clone(), Some((friend_key.public_key().to_vec(), friend_id)));
    let friend_public = friend_key.public_key().to_vec();
    let friend = watch(&relay, stream_id, "Nome que a pessoa diz", friend_key, Some(host_key.public_key().to_vec()));
    let stranger = watch(&relay, stream_id, "Desconhecido", stranger_key, None);

    // Sem liberação nada é mandado nem injetado.
    assert!(!friend.send_control_input(&[RemoteInputEvent::mouse_button(0, true)]));
    assert!(friend.request_control(RemoteControlScope::ALL));
    wait_until("o pedido chegar", || !host.requests().is_empty());
    let (id, name, verified) = host.requests()[0].clone();
    assert_eq!((name.as_str(), verified), ("Bia", true), "o nome é o que este PC conhece, não o que a pessoa diz");
    assert!(host.session.relayed_viewers().iter().any(|v| v.id == id && v.member == Some(friend_id)));
    // O pedido leva a chave conferida: é ela que o "sempre permitir" guarda.
    let asked = host.events.lock().unwrap().iter().find_map(|e| match e {
        HostEvent::ControlRequested(r) => r.key.clone(),
        _ => None,
    });
    assert_eq!(asked, Some(friend_public));

    // Só o mouse.
    host.session.grant_control(id, RemoteControlScope::MOUSE, None).unwrap();
    wait_until("o mouse liberado", || friend.control_scope() == RemoteControlScope::MOUSE);
    friend.send_control_input(&[
        RemoteInputEvent::mouse_move(30000, 30000),
        RemoteInputEvent::mouse_button(0, true),
        RemoteInputEvent::mouse_button(0, false),
        RemoteInputEvent::key(W, 0x11, true, false),
    ]);
    wait_until("o clique", || host.injector.clicks() == 1);
    settle();
    assert_eq!(host.injector.keys(true), 0, "o teclado não foi liberado");
    assert!(host.pads.0.lock().unwrap().is_empty());

    // Tudo.
    host.session.grant_control(id, RemoteControlScope::ALL, None).unwrap();
    wait_until("tudo liberado", || friend.control_scope() == RemoteControlScope::ALL);
    let pad = GamepadState { buttons: 0x1000, left_x: 20000, right_trigger: 200, ..GamepadState::NEUTRAL };
    friend.send_control_input(&[RemoteInputEvent::key(W, 0x11, true, false), RemoteInputEvent::gamepad(pad)]);
    wait_until("a tecla e o controle", || host.injector.keys(true) == 1 && host.pads.0.lock().unwrap().contains(&pad));

    // Colar: um arquivo grande atravessa o servidor inteiro, sem derrubar o canal; quem não tem o teclado não cola.
    let file: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
    let clip = Clip::Files(vec![("foto.png".into(), file)]);
    wait_until("o colar disponível", || friend.paste_available());
    assert!(!stranger.send_clipboard(&clip));
    assert!(friend.send_clipboard(&clip));
    wait_until("o arquivo chegar", || host.injector.1.lock().unwrap().as_slice() == std::slice::from_ref(&clip));

    // O jogo vibra o controle virtual: chega em quem está com o controle na mão, e só nele.
    host.pads.1.lock().unwrap()[0](200, 60);
    wait_until("a vibração", || friend.rumble() == (200, 60));
    assert_eq!(stranger.rumble(), (0, 0));
    host.pads.1.lock().unwrap()[0](0, 0);
    wait_until("parar de vibrar", || friend.rumble() == (0, 0));
    host.pads.1.lock().unwrap()[0](90, 90);
    wait_until("vibrando de novo", || friend.rumble() == (90, 90));
    host.session.revoke_control(id, true);
    wait_until("cortar para a vibração", || friend.rumble() == (0, 0) && friend.control_scope().is_none());
    host.session.grant_control(id, RemoteControlScope::ALL, None).unwrap();
    wait_until("liberado de novo", || friend.control_scope() == RemoteControlScope::ALL);
    friend.send_control_input(&[RemoteInputEvent::key(W, 0x11, true, false)]);

    // Outra pessoa não usa a liberação de quem foi liberado.
    stranger.send_control_input(&[RemoteInputEvent::mouse_button(0, true)]);
    assert!(stranger.request_control(RemoteControlScope::ALL));
    wait_until("o pedido do desconhecido", || host.requests().len() == 2);
    let (other, name, verified) = host.requests()[1].clone();
    assert!(!verified && other != id && name.starts_with("Desconhecido (código "), "{name}");
    stranger.send_control_input(&[RemoteInputEvent::mouse_button(0, true)]);
    settle();
    assert_eq!(host.injector.clicks(), 1);

    let released = host.injector.keys(false);
    // Parado com a tecla apertada, o canal continua vivo (sinal a cada segundo).
    std::thread::sleep(Duration::from_secs(6));
    assert_eq!(host.injector.keys(false), released, "soltou a tecla de quem continua lá");
    friend.send_control_input(&[RemoteInputEvent::mouse_move(20000, 20000), RemoteInputEvent::mouse_button(0, true), RemoteInputEvent::mouse_button(0, false)]);
    wait_until("o clique depois da pausa", || host.injector.clicks() == 2);

    // Saiu com a tecla apertada: o host solta.
    friend.stop();
    wait_until("a tecla solta", || host.injector.keys(false) > released);
    wait_until("sair da lista", || !host.session.relayed_viewers().iter().any(|v| v.id == id));

    stranger.stop();
    host.session.stop();
}

#[test]
fn cutting_and_panic_key_stop_the_control_and_a_new_request_works() {
    if !support::ffmpeg_ready() {
        return;
    }
    let relay = relay();
    let stream_id = Uuid::new_v4();
    let (host_key, viewer_key) = (Arc::new(SpaceSigner::create()), Arc::new(SpaceSigner::create()));
    let host = publisher(&relay, stream_id, host_key.clone(), None);
    let viewer = watch(&relay, stream_id, "Ana", viewer_key, Some(host_key.public_key().to_vec()));
    viewer.request_control(RemoteControlScope::POINTER_OR_KEYS);
    wait_until("o pedido", || !host.requests().is_empty());
    let id = host.requests()[0].0;
    host.session.grant_control(id, RemoteControlScope::POINTER_OR_KEYS, None).unwrap();
    wait_until("liberado", || !viewer.control_scope().is_none());
    viewer.send_control_input(&[RemoteInputEvent::key(W, 0x11, true, false)]);
    wait_until("a tecla", || host.injector.keys(true) == 1);

    host.session.revoke_all_control();
    wait_until("cortado", || viewer.control_scope().is_none());
    wait_until("a tecla solta", || host.injector.keys(false) == 1);
    assert!(!viewer.send_control_input(&[RemoteInputEvent::key(W, 0x11, true, false)]));

    host.session.grant_control(id, RemoteControlScope::MOUSE, None).unwrap();
    wait_until("liberado de novo", || viewer.control_scope() == RemoteControlScope::MOUSE);

    // Quem transmite com outra chave não é aceito por quem já conhece a verdadeira.
    let impostor = watch(&relay, stream_id, "Eva", Arc::new(SpaceSigner::create()), Some(SpaceSigner::create().public_key().to_vec()));
    impostor.request_control(RemoteControlScope::ALL);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(host.requests().len(), 1, "o canal nem abriu");

    viewer.stop();
    impostor.stop();
    host.session.stop();
}

/// O colar pela conexão direta, sem servidor: os pedaços são bem maiores que um pacote de teclas.
#[test]
fn a_paste_crosses_a_direct_connection() {
    if !support::ffmpeg_ready() {
        return;
    }
    let mut options = HostOptions::new("PC de quem transmite", LOCALHOST.into(), screen_target(320, 192), vec![software_h264()]);
    options.broadcast_address = LOCALHOST.into();
    options.media_port = 0;
    options.control_port = 0;
    options.discovery_port = 0;
    options.fps = 30;
    options.bitrate_kbps = 2000;
    options.preferred_codec = Some(VideoCodec::H264);
    options.audio_enabled = false;
    let (sink, events) = event_log();
    let host = HostSession::new(options, Arc::new(FakeBackend::default()), sink, Some(Arc::new(SpaceSigner::create())), None);
    let (injector, pads) = (Injector::default(), Pads::default());
    host.set_remote_input(Some(Arc::new(RemoteControlHost::new(Box::new(injector.clone()), Box::new(pads), None, None))));
    host.start().expect("host iniciado");

    let mut options = ViewerOptions::new("127.0.0.1", "Ana");
    options.control_port = i32::from(host.listening_addresses()[0].port());
    options.decoders = vec![VideoCodec::H264];
    options.audio_output = false;
    options.signer = Some(Arc::new(SpaceSigner::create()));
    let viewer = ViewerSession::new(options, ViewerHooks::default());
    viewer.start();
    wait_until("o controle disponível", || viewer.control_available());
    viewer.request_control(RemoteControlScope::POINTER_OR_KEYS);
    let asked = || {
        events.lock().unwrap().iter().find_map(|e| match e {
            HostEvent::ControlRequested(r) => Some(r.viewer_id),
            _ => None,
        })
    };
    wait_until("o pedido", || asked().is_some());
    host.grant_control(asked().unwrap(), RemoteControlScope::POINTER_OR_KEYS, None).unwrap();
    wait_until("o colar disponível", || viewer.paste_available());

    let clip = Clip::Text("colado de outro PC ".repeat(5000));
    assert!(viewer.send_clipboard(&clip));
    // As teclas continuam valendo depois: o colar não atrapalha a numeração.
    assert!(viewer.send_control_input(&[RemoteInputEvent::key(0x57, 0x11, true, false)]));
    wait_until("o texto chegar", || injector.1.lock().unwrap().as_slice() == std::slice::from_ref(&clip) && injector.keys(true) == 1);

    viewer.stop();
    host.stop();
}
