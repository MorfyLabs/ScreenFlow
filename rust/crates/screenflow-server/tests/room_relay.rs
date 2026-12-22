//! A sala do servidor em funcionamento, em 127.0.0.1: o mesmo roteiro dos testes da versão em C# (`ServerTests`).

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use screenflow_protocol::discovery::DiscoveryAnnouncement;
use screenflow_room::channels::RoomChannelKind;
use screenflow_room::packet::{self, PresenceFlags, RoomChatMessage, RoomPacketType, RoomPresence};
use screenflow_room::server::{self as sp, RoomChannelOperation, RoomServerInfo};
use screenflow_server::channel_store::ChannelStore;
use screenflow_server::options::{ServerOptions, DISPLAY_VERSION};
use screenflow_server::room_relay::{self, RoomRelay, MAX_PENDING_PER_ADDRESS, MAX_WRONG_PASSWORDS_PER_MINUTE};
use screenflow_server::Listeners;
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(10);

struct Datagram {
    kind: Option<RoomPacketType>,
    sender: Uuid,
    data: Vec<u8>,
}

struct FakeRoomClient {
    id: Uuid,
    name: String,
    socket: Arc<UdpSocket>,
    server: SocketAddr,
    received: Arc<Mutex<Vec<Datagram>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<JoinHandle<()>>,
    last_probe: Instant,
}

impl FakeRoomClient {
    fn new(port: u16, name: &str) -> Self {
        let socket = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap());
        socket.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let received = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread = {
            let (socket, received, stop) = (socket.clone(), received.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut buffer = [0u8; 4096];
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    let Ok((length, _)) = socket.recv_from(&mut buffer) else { continue };
                    let data = buffer[..length].to_vec();
                    if data.first() == Some(&b'{') {
                        received.lock().unwrap().push(Datagram { kind: None, sender: Uuid::nil(), data });
                        continue;
                    }
                    if let Some((kind, sender)) = packet::read_header(&data) {
                        received.lock().unwrap().push(Datagram { kind: Some(kind), sender, data });
                    }
                }
            })
        };
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            socket,
            server: SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            received,
            stop,
            thread: Some(thread),
            last_probe: Instant::now() - Duration::from_secs(1),
        }
    }

    fn presence(&self) -> RoomPresence {
        RoomPresence::new(self.name.clone(), DISPLAY_VERSION, PresenceFlags::CHANNELS)
    }

    fn send(&self, packet: &[u8]) {
        self.socket.send_to(packet, self.server).unwrap();
    }

    fn send_relay(&self, inner: &[u8], targets: Option<&[Uuid]>) {
        self.send(&sp::relay(self.id, inner, targets));
    }

    fn count(&self, kind: RoomPacketType) -> usize {
        self.received.lock().unwrap().iter().filter(|d| d.kind == Some(kind)).count()
    }

    fn last_info(&self) -> Option<RoomServerInfo> {
        let received = self.received.lock().unwrap();
        let last = received.iter().rev().find(|d| d.kind == Some(RoomPacketType::ServerInfo))?;
        sp::read_server_info(packet::body(&last.data))
    }

    fn probe(&mut self, password: Option<&str>) -> RoomServerInfo {
        let mut proof = None;
        if let Some(password) = password {
            let nonce = match self.last_info() {
                Some(known) => known.nonce,
                None => {
                    // Primeiro descobre o desafio, depois manda a prova.
                    self.probe_once(None, WAIT).expect("o servidor não respondeu a sondagem").nonce
                }
            };
            proof = Some(sp::server_proof(password, &nonce, self.id).to_vec());
        }
        self.probe_once(proof, WAIT).expect("o servidor não respondeu a sondagem")
    }

    /// Uma sondagem; `None` se o servidor não responder dentro do prazo.
    fn probe_once(&mut self, proof: Option<Vec<u8>>, timeout: Duration) -> Option<RoomServerInfo> {
        // O servidor responde no máximo uma sondagem a cada 150 ms por PC (menos para quem acabou de entrar), contados de
        // quando ele respondeu a anterior: a espera conta da chegada da resposta, não do envio (com o servidor atrasado
        // no CI, contar do envio fazia a sondagem seguinte cair dentro dos 150 ms e ficar sem resposta).
        let wait = (self.last_probe + Duration::from_millis(250)).saturating_duration_since(Instant::now());
        std::thread::sleep(wait);
        let before = self.count(RoomPacketType::ServerInfo);
        self.last_probe = Instant::now();
        self.send(&sp::server_probe(self.id, DISPLAY_VERSION, proof.as_deref().unwrap_or_default()));
        let deadline = Instant::now() + timeout;
        while self.count(RoomPacketType::ServerInfo) <= before {
            if Instant::now() > deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.last_probe = Instant::now();
        self.last_info()
    }

    fn wait_for(&self, matches: impl Fn(&Datagram) -> bool) -> Vec<u8> {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(found) = self.received.lock().unwrap().iter().find(|d| matches(d)) {
                return found.data.clone();
            }
            assert!(Instant::now() < deadline, "o pacote da sala não chegou");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for FakeRoomClient {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn wait_until(condition: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !condition() {
        assert!(Instant::now() < deadline, "a condição não aconteceu a tempo");
        std::thread::sleep(Duration::from_millis(50));
    }
}

struct TestServer {
    relay: RoomRelay,
    folder: std::path::PathBuf,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.relay.stop();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn server(name: &str, announcements: Vec<DiscoveryAnnouncement>) -> TestServer {
    let folder = std::env::temp_dir().join(format!("sf-room-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let mut options = ServerOptions::new("teste");
    options.name = "Servidor de teste".into();
    options.password = Some("segredo".into());
    options.room_port = 0;
    options.bind_address = Ipv4Addr::LOCALHOST;
    options.data_directory = Some(folder.clone());
    let relay = RoomRelay::new(options.normalized("teste"), Uuid::new_v4(), move || announcements.clone(), || 4242, Listeners::default());
    relay.start().unwrap();
    TestServer { relay, folder }
}

#[test]
fn room_goes_through_the_server_with_password_channels_and_history() {
    let server = server("sala", Vec::new());
    let port = server.relay.port();
    let mut ana = FakeRoomClient::new(port, "Ana");
    let mut beto = FakeRoomClient::new(port, "Beto");

    // Sem a senha, o servidor responde mas não deixa entrar.
    let info = ana.probe(None);
    assert!(info.password_required && !info.authorized);
    assert_eq!(info.control_port, 4242);
    assert_eq!(info.version, DISPLAY_VERSION);
    ana.send_relay(&packet::presence(ana.id, &ana.presence()), None);
    assert!(ana.probe(None).password_required);

    // Com a senha, entra e recebe a presença do servidor (com os canais dele).
    assert!(ana.probe(Some("segredo")).authorized);
    assert!(beto.probe(Some("segredo")).authorized);
    let server_id = server.relay.server_id();
    let presence = ana.wait_for(|d| d.kind == Some(RoomPacketType::Presence) && d.sender == server_id);
    let presence = packet::read_presence(packet::body(&presence)).unwrap();
    assert!(presence.is_server());
    assert_eq!(presence.name, "Servidor de teste");

    // A presença de um vai para o outro pelo servidor.
    ana.send_relay(&packet::presence(ana.id, &ana.presence()), None);
    beto.send_relay(&packet::presence(beto.id, &beto.presence()), None);
    beto.wait_for(|d| d.kind == Some(RoomPacketType::Presence) && d.sender == ana.id);
    ana.wait_for(|d| d.kind == Some(RoomPacketType::Presence) && d.sender == beto.id);
    wait_until(|| {
        let members = server.relay.members();
        members.len() == 2 && members.iter().all(|m| m.name == "Ana" || m.name == "Beto")
    });
    assert_eq!(server.relay.members()[0].name, "Ana");

    // Chat para uma pessoa só: chega para ela, e o servidor guarda.
    let message = RoomChatMessage::new(ana.id, "Ana", 77, room_relay::now_ms(), "oi, Beto!");
    ana.send_relay(&packet::chat(ana.id, &message), Some(&[beto.id]));
    let chat = beto.wait_for(|d| d.kind == Some(RoomPacketType::Chat) && d.sender == ana.id);
    assert_eq!(packet::read_chat(packet::body(&chat)).unwrap().text, "oi, Beto!");
    wait_until(|| server.relay.message_count() == 1);

    // Um canal criado por alguém aparece na presença do servidor para todo mundo.
    beto.send(&sp::channel_op(beto.id, RoomChannelOperation::Create, RoomChannelKind::Voice, "Valorant", None));
    ana.wait_for(|d| {
        d.kind == Some(RoomPacketType::Presence)
            && d.sender == server_id
            && packet::read_presence(packet::body(&d.data)).is_some_and(|p| p.created_channels().iter().any(|c| c.name == "Valorant"))
    });

    // Quem chega depois pede o histórico ao servidor e recebe a conversa, mesmo com quem escreveu fora.
    drop(ana);
    let mut caio = FakeRoomClient::new(port, "Caio");
    assert!(caio.probe(Some("segredo")).authorized);
    caio.send(&packet::history_request(caio.id));
    let history = caio.wait_for(|d| d.kind == Some(RoomPacketType::Chat) && d.sender == server_id);
    let old = packet::read_chat(packet::body(&history)).unwrap();
    assert!(old.history);
    assert_eq!(old.text, "oi, Beto!");
    assert_eq!(old.author_id, message.author_id);

    // O canal ficou guardado no disco do servidor.
    assert!(ChannelStore::new(Some(server.folder.join("canais.json"))).all().iter().any(|c| c.name == "Valorant"));

    // A conversa também: um servidor novo na mesma pasta já começa com ela.
    server.relay.stop();
    let mut options = ServerOptions::new("teste");
    options.data_directory = Some(server.folder.clone());
    let reopened = RoomRelay::new(options, Uuid::new_v4(), Vec::new, || 0, Listeners::default());
    assert_eq!(reopened.message_count(), 1);
}

#[test]
fn room_keeps_little_space_for_who_has_not_proved_the_password() {
    let server = server("espera", Vec::new());
    let port = server.relay.port();
    let mut strangers: Vec<FakeRoomClient> = (0..=MAX_PENDING_PER_ADDRESS).map(|i| FakeRoomClient::new(port, &format!("Estranho {i}"))).collect();
    // Do mesmo IP, sem a senha, só alguns ficam esperando: o próximo id inventado nem recebe resposta.
    for stranger in strangers.iter_mut().take(MAX_PENDING_PER_ADDRESS) {
        assert!(!stranger.probe(None).authorized);
    }
    assert!(strangers.last_mut().unwrap().probe_once(None, Duration::from_secs(1)).is_none());
    // Quem prova a senha sai da espera e abre lugar.
    assert!(strangers[0].probe(Some("segredo")).authorized);
    assert!(!strangers.last_mut().unwrap().probe(None).authorized);
}

#[test]
fn room_stops_checking_passwords_after_too_many_wrong_ones() {
    let server = server("chutes", Vec::new());
    let mut guesser = FakeRoomClient::new(server.relay.port(), "Chutador");
    assert!(guesser.probe(None).password_required);
    for i in 0..MAX_WRONG_PASSWORDS_PER_MINUTE {
        assert!(!guesser.probe(Some(&format!("chute {i}"))).authorized);
    }
    // Passou do limite: por um minuto, nem a senha certa entra por este IP.
    assert!(!guesser.probe(Some("segredo")).authorized);
    assert!(server.relay.members().is_empty());
}

#[test]
fn room_announces_the_streams_of_the_server() {
    let announcement = DiscoveryAnnouncement {
        app: "ScreenFlow".into(),
        protocol: 1,
        host_name: "PC de quem transmite".into(),
        address: "0.0.0.0".into(),
        control_port: 4242,
        version: DISPLAY_VERSION.into(),
        pin_required: true,
        viewers: 0,
        mode: 0,
        camera_overlay: false,
        stream: Some("abc".into()),
        via: Some("Servidor de teste".into()),
        ..DiscoveryAnnouncement::parse(br#"{"app":"ScreenFlow","protocol":1,"hostName":"x","address":"0.0.0.0","controlPort":1,"version":"1","pinRequired":false,"viewers":0}"#).unwrap()
    };
    let server = server("anuncio", vec![announcement.clone()]);
    let mut ana = FakeRoomClient::new(server.relay.port(), "Ana");
    let info = ana.probe(Some("segredo"));
    assert!(info.authorized);
    assert_eq!(info.streams, 1);
    let json = ana.wait_for(|d| d.kind.is_none());
    assert_eq!(DiscoveryAnnouncement::parse(&json).unwrap().stream.as_deref(), Some("abc"));
}

#[test]
fn leaving_and_relaying_to_everyone() {
    let server = server("saida", Vec::new());
    let port = server.relay.port();
    let (mut ana, mut beto, mut caio) = (FakeRoomClient::new(port, "Ana"), FakeRoomClient::new(port, "Beto"), FakeRoomClient::new(port, "Caio"));
    for client in [&mut ana, &mut beto, &mut caio] {
        assert!(client.probe(Some("segredo")).authorized);
    }
    for client in [&ana, &beto, &caio] {
        client.send_relay(&packet::presence(client.id, &client.presence()), None);
    }
    // Sem lista de destinos, vai para todo mundo menos quem mandou.
    caio.wait_for(|d| d.kind == Some(RoomPacketType::Presence) && d.sender == ana.id);
    beto.wait_for(|d| d.kind == Some(RoomPacketType::Presence) && d.sender == ana.id);
    assert!(!ana.received.lock().unwrap().iter().any(|d| d.sender == ana.id));
    wait_until(|| server.relay.members().len() == 3);
    // A saída pelo envelope avisa os outros e tira da lista.
    ana.send_relay(&packet::leave(ana.id), None);
    beto.wait_for(|d| d.kind == Some(RoomPacketType::Leave) && d.sender == ana.id);
    wait_until(|| server.relay.members().len() == 2);
    // A saída direta para o servidor também.
    beto.send(&packet::leave(beto.id));
    wait_until(|| server.relay.members().len() == 1);
}
