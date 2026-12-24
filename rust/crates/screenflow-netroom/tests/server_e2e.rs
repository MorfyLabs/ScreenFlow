//! A sala pelo servidor ScreenFlow (o servidor em Rust de verdade, em 127.0.0.1): senha que falta, senha errada e
//! certa; quem entra se vê e conversa pelo servidor; quem chega depois recebe o chat guardado no servidor; os canais
//! do servidor; as transmissões anunciadas pelo servidor; voltar para a sala direta; e o servidor que some.

use screenflow_netroom::{NetworkRoom, RoomEvent, RoomLocalState, RoomOptions, RoomServerState};
use screenflow_protocol::discovery::DiscoveryAnnouncement;
use screenflow_room::channels::RoomChannelKind;
use screenflow_room::packet::{self, RoomPacketType};
use screenflow_room::server as server_packet;
use screenflow_room::server::RoomChannelOperation;
use screenflow_server::Listeners;
use screenflow_server::options::ServerOptions;
use screenflow_server::room_relay::RoomRelay;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

struct Room {
    room: NetworkRoom,
    events: Arc<Mutex<Vec<RoomEvent>>>,
}

impl Room {
    fn open(name: &str) -> Room {
        Self::open_with(name, None)
    }

    /// Com a chave que assina as edições e exclusões deste PC.
    fn signed(name: &str) -> Room {
        let signer = Arc::new(screenflow_security::signer::SpaceSigner::create());
        let room = Self::open_with(name, Some(signer.public_key_text()));
        room.room.set_control_signer(Some(signer));
        room
    }

    fn open_with(name: &str, key: Option<String>) -> Room {
        let events = Arc::new(Mutex::new(Vec::new()));
        let mut options = RoomOptions::new(Uuid::new_v4(), 0);
        options.broadcast_targets = Arc::new(Vec::new);
        options.signing_key = key;
        let keep = events.clone();
        options.events = Some(Arc::new(move |event| keep.lock().unwrap().push(event)));
        let room = NetworkRoom::new(options, RoomLocalState::new(name));
        room.start();
        assert!(room.is_running());
        Room { room, events }
    }

    fn state(&self) -> Option<RoomServerState> {
        self.room.server_status().map(|s| s.state)
    }

    fn sees(&self, other: &Room) -> bool {
        self.room.peers().iter().any(|p| p.id == other.room.self_id())
    }

    fn messages_from(&self, author: Uuid) -> Vec<String> {
        let events = self.events.lock().unwrap();
        events.iter().filter_map(|e| if let RoomEvent::MessageReceived(m) = e && m.author_id == author { Some(m.text.clone()) } else { None }).collect()
    }

    fn count(&self, pick: impl Fn(&RoomEvent) -> bool) -> usize {
        self.events.lock().unwrap().iter().filter(|e| pick(e)).count()
    }
}

fn wait_until(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !done() {
        assert!(Instant::now() < deadline, "esperando {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct Server {
    relay: RoomRelay,
    folder: std::path::PathBuf,
}

impl Server {
    fn start(name: &str, password: Option<&str>, announcements: Vec<DiscoveryAnnouncement>) -> Server {
        let folder = std::env::temp_dir().join(format!("sf-netroom-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let mut options = ServerOptions::new("teste");
        options.name = "Servidor de teste".into();
        options.password = password.map(str::to_string);
        options.room_port = 0;
        options.bind_address = Ipv4Addr::LOCALHOST;
        options.data_directory = Some(folder.clone());
        let relay = RoomRelay::new(options.normalized("teste"), Uuid::new_v4(), move || announcements.clone(), || 4242, Listeners::default());
        relay.start().unwrap();
        Server { relay, folder }
    }

    fn address(&self) -> SocketAddr {
        SocketAddr::new(LOCALHOST, self.relay.port())
    }
}

/// Alguém no servidor por um socket cru: entra com a senha, anuncia a presença e guarda o que chega.
struct FakeMember {
    id: Uuid,
    received: Arc<Mutex<Vec<(RoomPacketType, Uuid)>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl FakeMember {
    fn join(server: &Server, password: &str) -> FakeMember {
        let id = Uuid::new_v4();
        let socket = std::net::UdpSocket::bind((LOCALHOST, 0)).unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let to = server.address();
        let mut buffer = [0u8; 4096];
        let mut info = |proof: &[u8]| loop {
            socket.send_to(&server_packet::server_probe(id, "1.8.5", proof), to).unwrap();
            std::thread::sleep(Duration::from_millis(200));
            while let Ok((length, _)) = socket.recv_from(&mut buffer) {
                if let Some((RoomPacketType::ServerInfo, _)) = packet::read_header(&buffer[..length])
                    && let Some(info) = server_packet::read_server_info(packet::body(&buffer[..length]))
                {
                    return info;
                }
            }
        };
        let nonce = info(&[]).nonce;
        assert!(info(&server_packet::server_proof(password, &nonce, id)).authorized);
        let presence = packet::presence(id, &packet::RoomPresence::new("Dani", "1.8.5", packet::PresenceFlags::CHANNELS));
        let received: Arc<Mutex<Vec<(RoomPacketType, Uuid)>>> = Arc::default();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (keep, halt) = (received.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            let mut last = Instant::now() - Duration::from_secs(5);
            while !halt.load(std::sync::atomic::Ordering::SeqCst) {
                if last.elapsed() > Duration::from_secs(1) {
                    last = Instant::now();
                    let _ = socket.send_to(&server_packet::relay(id, &presence, None), to);
                }
                if let Ok((length, _)) = socket.recv_from(&mut buffer)
                    && let Some(header) = packet::read_header(&buffer[..length])
                {
                    keep.lock().unwrap().push(header);
                }
            }
        });
        FakeMember { id, received, stop }
    }

    fn got(&self, pick: impl Fn(RoomPacketType, Uuid) -> bool) -> usize {
        self.received.lock().unwrap().iter().filter(|(kind, sender)| pick(*kind, *sender)).count()
    }
}

impl Drop for FakeMember {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.relay.stop();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn room_through_the_server_with_password_chat_history_and_channels() {
    let server = Server::start("sala", Some("segredo"), Vec::new());
    let ana = Room::open("Ana");
    let bia = Room::open("Bia");
    // Fora do servidor, a sala direta: Ana e Bia se veem pelo IP.
    ana.room.add_manual_peer(LOCALHOST, Some(bia.room.port()));
    wait_until("a sala direta", Duration::from_secs(5), || ana.sees(&bia) && bia.sees(&ana));
    assert!(!ana.room.via_server() && ana.room.server_status().is_none());

    // Sem senha: o servidor pede. Senha errada: para depois de 3 provas. Quem estava na sala direta some da lista.
    ana.room.use_server(Some(server.address()), None);
    assert!(ana.room.via_server());
    assert!(ana.room.peers().is_empty() && ana.room.peer_addresses().is_empty());
    assert_eq!(ana.count(|e| matches!(e, RoomEvent::PeerLeft(p) if p.id == bia.room.self_id())), 1);
    wait_until("o pedido de senha", Duration::from_secs(5), || ana.state() == Some(RoomServerState::NeedsPassword));
    assert!(ana.room.server_status().unwrap().text.contains("pede senha"));
    ana.room.use_server(Some(server.address()), Some("errada"));
    wait_until("a senha errada", Duration::from_secs(8), || ana.state() == Some(RoomServerState::WrongPassword));
    // Senha errada para nas 3 provas: se continuasse, o servidor bloquearia este IP (e a senha certa não entraria mais).
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(ana.state(), Some(RoomServerState::WrongPassword));
    assert!(!ana.room.change_server_channel(RoomChannelOperation::Create, RoomChannelKind::Text, "jogos", None));

    // Com a senha certa as duas entram e se veem pelo servidor.
    ana.room.use_server(Some(server.address()), Some("segredo"));
    bia.room.use_server(Some(server.address()), Some("segredo"));
    wait_until("a entrada", Duration::from_secs(5), || {
        ana.state() == Some(RoomServerState::Connected) && bia.state() == Some(RoomServerState::Connected)
    });
    let status = ana.room.server_status().unwrap();
    assert_eq!(status.name.as_deref(), Some("Servidor de teste"));
    assert_eq!(status.address, "127.0.0.1");
    wait_until("se verem pelo servidor", Duration::from_secs(5), || ana.sees(&bia) && bia.sees(&ana));
    // Pelo servidor, o endereço de cada um é o do servidor e não é mostrado.
    assert_eq!(ana.room.peers()[0].end_point, server.address());
    assert_eq!(ana.room.address_of(bia.room.self_id()), None);
    wait_until("o número de pessoas", Duration::from_secs(12), || ana.room.server_status().unwrap().members == 2);
    assert!(ana.room.server_status().unwrap().text.contains("2 pessoas"));

    // Chat pelo servidor, com confirmação: nada fica esperando.
    ana.room.send_chat("oi pelo servidor", None, None, None, None, None, None);
    bia.room.send_chat("oi, Ana", None, None, None, None, None, None);
    wait_until("o chat", Duration::from_secs(5), || {
        bia.messages_from(ana.room.self_id()) == ["oi pelo servidor"] && ana.messages_from(bia.room.self_id()) == ["oi, Ana"]
    });
    wait_until("as confirmações", Duration::from_secs(5), || ana.room.awaiting_ack() == 0 && bia.room.awaiting_ack() == 0);
    // O chat privado também passa pelo servidor (com o id de quem recebe).
    let mut direct = Vec::new();
    packet::write_header(&mut direct, RoomPacketType::Direct, ana.room.self_id());
    direct.extend_from_slice(&[0u8; 40]);
    assert!(ana.room.send_direct(bia.room.self_id(), &direct));

    // Um membro falso no servidor: o pacote para a Bia vai só para ela; o para ele chega. E quem não é o servidor não é
    // ouvido pela sala que está no servidor.
    let dani = FakeMember::join(&server, "segredo");
    wait_until("o Dani na sala", Duration::from_secs(5), || ana.room.peers().iter().any(|p| p.id == dani.id));
    assert!(ana.room.send_direct(bia.room.self_id(), &direct));
    assert!(ana.room.send_direct(dani.id, &direct));
    wait_until("o pacote para o Dani", Duration::from_secs(3), || dani.got(|kind, sender| kind == RoomPacketType::Direct && sender == ana.room.self_id()) == 1);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(dani.got(|kind, sender| kind == RoomPacketType::Direct && sender == ana.room.self_id()), 1);
    let intruso = std::net::UdpSocket::bind((LOCALHOST, 0)).unwrap();
    let estranho = Uuid::new_v4();
    let presence = packet::presence(estranho, &packet::RoomPresence::new("Estranho", "1.8.5", packet::PresenceFlags::CHANNELS));
    for _ in 0..3 {
        intruso.send_to(&presence, (LOCALHOST, ana.room.port())).unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!ana.room.peers().iter().any(|p| p.id == estranho));

    // Os canais são do servidor: quem cria, todo mundo vê.
    assert!(ana.room.change_server_channel(RoomChannelOperation::Create, RoomChannelKind::Text, "jogos", None));
    wait_until("o canal novo", Duration::from_secs(5), || bia.room.server_channels().iter().any(|c| c.name == "jogos"));
    assert!(bia.count(|e| matches!(e, RoomEvent::ServerChanged)) > 0);

    // Quem chega depois recebe o chat guardado no servidor (e não pede histórico a ninguém da sala).
    let carla = Room::open("Carla");
    carla.room.use_server(Some(server.address()), Some("segredo"));
    wait_until("o chat guardado", Duration::from_secs(5), || {
        carla.messages_from(ana.room.self_id()) == ["oi pelo servidor"] && carla.messages_from(bia.room.self_id()) == ["oi, Ana"]
    });
    wait_until("a Carla na sala", Duration::from_secs(5), || ana.sees(&carla) && carla.sees(&bia));

    // De volta à sala direta: o servidor some, quem estava nele some da lista, e o resto do servidor fica de lado.
    carla.room.use_server(None, None);
    assert!(!carla.room.via_server());
    assert!(carla.room.peers().is_empty());
    wait_until("a Carla sair do servidor", Duration::from_secs(5), || !ana.sees(&carla));
}

#[test]
fn server_streams_show_at_the_server_address_and_a_silent_server_is_noticed() {
    let announcement = DiscoveryAnnouncement {
        host_name: "PC de quem transmite".into(),
        stream: Some("abc".into()),
        via: Some("Servidor de teste".into()),
        ..DiscoveryAnnouncement::parse(br#"{"app":"ScreenFlow","protocol":1,"hostName":"x","address":"0.0.0.0","controlPort":4242,"version":"1.8.5","pinRequired":true,"viewers":0}"#).unwrap()
    };
    let server = Server::start("transmissao", None, vec![announcement]);
    let ana = Room::open("Ana");
    ana.room.use_server(Some(server.address()), None);
    wait_until("a entrada sem senha", Duration::from_secs(5), || ana.state() == Some(RoomServerState::Connected));
    wait_until("a transmissão", Duration::from_secs(5), || !ana.room.hosts().is_empty());
    let hosts = ana.room.hosts();
    assert_eq!(hosts[0].announcement.address, "127.0.0.1");
    assert_eq!(hosts[0].announcement.stream.as_deref(), Some("abc"));
    assert_eq!(ana.room.server_status().unwrap().streams, 1);

    // O servidor para: depois de 8 s sem nada, a sala avisa que ele não responde.
    server.relay.stop();
    wait_until("o servidor calado", Duration::from_secs(12), || ana.state() == Some(RoomServerState::NoAnswer));
    assert!(ana.room.server_status().unwrap().text.contains("parou de responder"));
}

#[test]
fn an_edit_through_the_server_reaches_whoever_arrives_later() {
    let server = Server::start("sala", Some("segredo"), Vec::new());
    let ana = Room::signed("Ana");
    let bia = Room::signed("Bia");
    for room in [&ana, &bia] {
        room.room.use_server(Some(server.address()), Some("segredo"));
    }
    wait_until("se verem", Duration::from_secs(8), || ana.sees(&bia) && bia.sees(&ana));
    let message = ana.room.send_chat("oi", None, None, None, None, None, None).unwrap();
    wait_until("a mensagem", Duration::from_secs(5), || bia.messages_from(ana.room.self_id()) == ["oi"]);
    assert!(ana.room.edit_message(message.message_id, "olá").is_none());
    wait_until("a edição", Duration::from_secs(5), || bia.room.messages().iter().any(|m| m.text == "olá" && m.edited));
    let carla = Room::open("Carla");
    carla.room.use_server(Some(server.address()), Some("segredo"));
    wait_until("o texto novo guardado", Duration::from_secs(8), || carla.messages_from(ana.room.self_id()) == ["olá"]);
}
