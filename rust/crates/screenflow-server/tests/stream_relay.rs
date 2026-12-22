//! O repasse das transmissões de ponta a ponta em 127.0.0.1: alguém transmite para o servidor (fazendo o papel do app),
//! duas pessoas assistem por ele. Sem vídeo de verdade: os frames são bytes aleatórios, que o servidor não abre. Os
//! testes de ponta a ponta do C# (`ServerEndToEndTests`) também rodam contra este servidor (ver docs/MIGRACAO-RUST.md).

use std::net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use rand_core::{OsRng, RngCore};
use screenflow_net::sender::{self, MediaSender};
use screenflow_protocol::control::{
    framing, Auth, Bye, Challenge, ControlMessage, Hello, KeyframeRequest, Nack, Publish, Received, StreamConfig, StreamMode, VideoCodec,
    Welcome,
};
use screenflow_protocol::media::{flags, packetizer, MediaChunk, MediaHeader, MediaPacketType};
use screenflow_protocol::modes;
use screenflow_security::cipher::PacketCipher;
use screenflow_security::key_exchange::KeyExchange;
use screenflow_security::path_probe::{self, PathProbeKey};
use screenflow_security::{session, PROTOCOL_VERSION};
use screenflow_server::options::ServerOptions;
use screenflow_server::stream_relay::StreamRelay;
use screenflow_server::Listeners;
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(10);

fn wait_until(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !condition() {
        assert!(Instant::now() < deadline, "não aconteceu: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn read(stream: &mut TcpStream) -> ControlMessage {
    match framing::read(stream, framing::MAXIMUM_MESSAGE_BYTES).expect("mensagem") {
        Received::Message(message) => message,
        Received::Unknown(kind) => panic!("tipo desconhecido {kind}"),
    }
}

/// As mensagens que chegam por uma conexão, lidas numa thread.
#[derive(Clone, Default)]
struct Inbox {
    messages: Arc<Mutex<Vec<ControlMessage>>>,
    closed: Arc<Mutex<bool>>,
}

impl Inbox {
    fn listen(&self, mut stream: TcpStream) {
        let inbox = self.clone();
        std::thread::spawn(move || {
            while let Ok(received) = framing::read(&mut stream, framing::MAXIMUM_MESSAGE_BYTES) {
                if let Received::Message(message) = received {
                    inbox.messages.lock().unwrap().push(message);
                }
            }
            *inbox.closed.lock().unwrap() = true;
        });
    }

    fn wait_for<T>(&self, what: &str, pick: impl Fn(&ControlMessage) -> Option<T>) -> T {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(found) = self.messages.lock().unwrap().iter().find_map(&pick) {
                return found;
            }
            assert!(Instant::now() < deadline, "não chegou: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn count(&self, pick: impl Fn(&ControlMessage) -> bool) -> usize {
        self.messages.lock().unwrap().iter().filter(|m| pick(m)).count()
    }

    fn wait_for_close(&self) {
        wait_until("a conexão fechar", || *self.closed.lock().unwrap());
    }
}

struct FakePublisher {
    stream: TcpStream,
    inbox: Inbox,
    sender: MediaSender,
    cipher: PacketCipher,
    counter: AtomicU64,
    server_media: SocketAddr,
    server_hello: Hello,
}

impl FakePublisher {
    fn connect(port: i32, stream_id: Uuid, password: &str) -> Self {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port as u16)).unwrap();
        stream.set_nodelay(true).unwrap();
        let publisher_key = KeyExchange::new();
        framing::write(&mut stream, &ControlMessage::Publish(Publish {
            protocol: PROTOCOL_VERSION,
            app_version: "1.8.5".into(),
            host_name: "PC de quem transmite".into(),
            stream_id: stream_id.simple().to_string(),
            public_key: publisher_key.public_key().into(),
            mode: StreamMode::Screen,
            ..Publish::default()
        }))
        .unwrap();
        let ControlMessage::Challenge(challenge) = read(&mut stream) else { panic!("sem challenge") };
        assert!(challenge.pin_required);
        let secret = publisher_key.derive_shared_secret(&challenge.public_key).unwrap();
        let transcript = session::transcript(publisher_key.public_key(), &challenge.public_key, &challenge.nonce);
        framing::write(&mut stream, &ControlMessage::Auth(Auth { proof: session::create_proof(&secret, Some(password), &transcript), ..Auth::default() }))
            .unwrap();
        let ControlMessage::PublishAccepted(_) = read(&mut stream) else { panic!("transmissão recusada") };

        // Agora o servidor é quem assiste: o handshake do host, sem PIN.
        let ControlMessage::Hello(hello) = read(&mut stream) else { panic!("sem hello") };
        let host_key = KeyExchange::new();
        let nonce = session::create_nonce();
        framing::write(&mut stream, &ControlMessage::Challenge(Challenge {
            host_name: "PC de quem transmite".into(),
            public_key: host_key.public_key().into(),
            nonce: nonce.clone(),
            ..Challenge::default()
        }))
        .unwrap();
        let ControlMessage::Auth(auth) = read(&mut stream) else { panic!("sem auth") };
        let secret = host_key.derive_shared_secret(&hello.public_key).unwrap();
        let transcript = session::transcript(&hello.public_key, host_key.public_key(), &nonce);
        assert!(session::verify_proof(&secret, None, &transcript, &auth.proof));
        let key = session::derive_media_key(&secret, &transcript);
        let mut salt = [0u8; 4];
        OsRng.fill_bytes(&mut salt);
        let udp = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap());
        framing::write(&mut stream, &ControlMessage::Welcome(Welcome {
            host_name: "PC de quem transmite".into(),
            session_salt: base64::engine::general_purpose::STANDARD.encode(salt),
            media_port: udp.local_addr().unwrap().port() as i32,
            stream: StreamConfig { codec: VideoCodec::H264, width: 1280, height: 720, fps: 60, bitrate_kbps: 8000, ..StreamConfig::default() },
            features: Some(modes::host_features()),
        }))
        .unwrap();
        let inbox = Inbox::default();
        inbox.listen(stream.try_clone().unwrap());
        Self {
            stream,
            inbox,
            sender: MediaSender::new(udp),
            cipher: PacketCipher::new(&key[..], &salt).unwrap(),
            counter: AtomicU64::new(0),
            server_media: SocketAddr::from((Ipv4Addr::LOCALHOST, hello.udp_port as u16)),
            server_hello: hello,
        }
    }

    fn send(&mut self, message: &ControlMessage) {
        framing::write(&mut self.stream, message).unwrap();
    }

    fn send_media(&self, chunk: &MediaChunk, retransmit: bool) {
        self.sender.send(&self.cipher, &self.counter, &chunk.header, &chunk.payload, self.server_media, retransmit);
    }

    fn drop_connection(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// Os pacotes de mídia que chegaram, já abertos.
type Packets = Arc<Mutex<Vec<(MediaHeader, Vec<u8>)>>>;

struct FakeViewer {
    stream: TcpStream,
    inbox: Inbox,
    packets: Packets,
    saw_pending: bool,
    /// O socket por onde esta pessoa "sai de verdade" atrás de um NAT (quando é diferente do que ela informou).
    outside: UdpSocket,
    probe_key: PathProbeKey,
    server_media: SocketAddr,
}

impl FakeViewer {
    fn connect(port: i32, stream_id: Uuid, password: &str, name: &str) -> Result<Self, String> {
        Self::connect_from(port, stream_id, password, name, false)
    }

    /// `behind_nat`: informa no Hello uma porta e recebe por outra, como atrás de um roteador que troca a porta.
    fn connect_from(port: i32, stream_id: Uuid, password: &str, name: &str, behind_nat: bool) -> Result<Self, String> {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port as u16)).unwrap();
        stream.set_nodelay(true).unwrap();
        let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let key = KeyExchange::new();
        framing::write(&mut stream, &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            app_version: "1.8.5".into(),
            viewer_name: name.into(),
            decoders: vec![VideoCodec::H264],
            max_width: 1280,
            max_height: 720,
            max_fps: 60,
            udp_port: if behind_nat { 9 } else { udp.local_addr().unwrap().port() as i32 },
            public_key: key.public_key().into(),
            features: Some(modes::viewer_features()),
            stream_id: Some(stream_id.simple().to_string()),
        }))
        .unwrap();
        let challenge = match read(&mut stream) {
            ControlMessage::Challenge(challenge) => challenge,
            ControlMessage::Rejected(rejected) => return Err(rejected.message),
            other => panic!("inesperado: {other:?}"),
        };
        let secret = key.derive_shared_secret(&challenge.public_key).unwrap();
        let transcript = session::transcript(key.public_key(), &challenge.public_key, &challenge.nonce);
        framing::write(&mut stream, &ControlMessage::Auth(Auth { proof: session::create_proof(&secret, Some(password), &transcript), ..Auth::default() }))
            .unwrap();
        let mut saw_pending = false;
        let welcome = loop {
            match read(&mut stream) {
                ControlMessage::Welcome(welcome) => break welcome,
                ControlMessage::PendingApproval(_) => saw_pending = true,
                ControlMessage::Rejected(rejected) => return Err(rejected.message),
                _ => {}
            }
        };
        let media_key = session::derive_media_key(&secret, &transcript);
        let salt = base64::engine::general_purpose::STANDARD.decode(&welcome.session_salt).unwrap();
        let cipher = PacketCipher::new(&media_key[..], &salt).unwrap();
        let probe_key = PathProbeKey::new(&media_key[..]);
        let server_media = SocketAddr::from((Ipv4Addr::LOCALHOST, welcome.media_port as u16));
        let outside = udp.try_clone().unwrap();
        let packets: Packets = Arc::default();
        let received = packets.clone();
        udp.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 16 * 1024];
            let mut plain = [0u8; 16 * 1024];
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(60) {
                let Ok((length, _)) = udp.recv_from(&mut buffer) else { continue };
                if let Some((header, size)) = sender::open(&cipher, &buffer[..length], &mut plain) {
                    received.lock().unwrap().push((header, plain[..size].to_vec()));
                }
            }
        });
        let inbox = Inbox::default();
        inbox.listen(stream.try_clone().unwrap());
        Ok(Self { stream, inbox, packets, saw_pending, outside, probe_key, server_media })
    }

    fn send(&mut self, message: &ControlMessage) {
        framing::write(&mut self.stream, message).unwrap();
    }

    /// O sinal de caminho número `number`, mandado por `socket`.
    fn probe_from(&self, socket: &UdpSocket, number: u64) {
        let header = MediaHeader {
            kind: MediaPacketType::Probe,
            packet_number: number,
            frame_id: 0,
            index: 0,
            count: 0,
            fec_group_size: 0,
            flags: flags::NONE,
            timestamp_us: 0,
            payload_length: path_probe::TAG_BYTES as u16,
        }
        .to_bytes();
        let mut probe = header.to_vec();
        probe.extend_from_slice(&self.probe_key.sign(&header));
        socket.send_to(&probe, self.server_media).unwrap();
    }

    fn probe(&self, number: u64) {
        self.probe_from(&self.outside, number);
    }

    fn audio_frames(&self) -> Vec<u32> {
        self.packets.lock().unwrap().iter().filter(|(h, _)| h.kind == MediaPacketType::Audio).map(|(h, _)| h.frame_id).collect()
    }

    fn wait_for_packets(&self, what: &str, count: usize, matches: impl Fn(&MediaHeader) -> bool) -> Vec<(MediaHeader, Vec<u8>)> {
        let deadline = Instant::now() + WAIT;
        loop {
            let found: Vec<_> = self.packets.lock().unwrap().iter().filter(|(h, _)| matches(h)).cloned().collect();
            if found.len() >= count {
                return found;
            }
            assert!(Instant::now() < deadline, "não chegaram os pacotes: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn relay() -> StreamRelay {
    let mut options = ServerOptions::new("teste");
    options.name = "Servidor de teste".into();
    options.bind_address = Ipv4Addr::LOCALHOST;
    options.control_port = 0;
    options.media_port = 0;
    options.password = Some("segredo".into());
    options.offline_grace = Duration::from_secs(20);
    let relay = StreamRelay::new(options, Listeners::default());
    relay.start().unwrap();
    relay
}

/// Conecta quem transmite e espera o servidor pôr a transmissão no ar: ele faz isso depois de ler o Welcome, que quem
/// transmite acabou de mandar quando `connect` volta.
fn publish(relay: &StreamRelay, port: i32, stream_id: Uuid) -> FakePublisher {
    let publisher = FakePublisher::connect(port, stream_id, "segredo");
    wait_until("a transmissão entrar no ar", || relay.streams().iter().any(|s| s.id == stream_id && s.online));
    publisher
}

#[test]
fn screen_goes_through_the_server_to_every_viewer() {
    let relay = relay();
    let port = relay.control_port();
    let stream_id = Uuid::new_v4();
    let mut publisher = publish(&relay, port, stream_id);
    assert_eq!(publisher.server_hello.udp_port, relay.media_port());
    assert!(publisher.server_hello.supports(modes::FEATURE_SPREAD_FEC));
    assert!(relay.announcements().iter().any(|a| a.stream.as_deref() == Some(stream_id.simple().to_string().as_str())));

    // Senha errada não entra.
    let refused = FakeViewer::connect(port, stream_id, "errada", "Intruso").err().unwrap();
    assert!(refused.contains("Senha"), "{refused}");

    let mut ana = FakeViewer::connect(port, stream_id, "segredo", "Ana").unwrap();
    let mut beto = FakeViewer::connect(port, stream_id, "segredo", "Beto").unwrap();

    // Quem transmite fica sabendo de quem assiste e do codec que todos decodificam.
    let audience = publisher.inbox.wait_for("a plateia", |m| match m {
        ControlMessage::Audience(a) if a.viewers == 2 => Some(a.clone()),
        _ => None,
    });
    let mut names = audience.names.clone();
    names.sort();
    assert_eq!(names, ["Ana", "Beto"]);
    assert_eq!(audience.decoders, [VideoCodec::H264]);
    assert_eq!(audience.max_width, 1280);
    publisher.inbox.wait_for("um keyframe", |m| matches!(m, ControlMessage::KeyframeRequest(KeyframeRequest { .. })).then_some(()));

    // Um frame com um pacote perdido entre quem transmite e o servidor (e sem a paridade daquele grupo).
    let mut frame = vec![0u8; packetizer::DEFAULT_PAYLOAD_SIZE * 6 + 10];
    OsRng.fill_bytes(&mut frame);
    let chunks = packetizer::packetize(MediaPacketType::Video, 7, &frame, 99, true, packetizer::DEFAULT_PAYLOAD_SIZE, 4, true).unwrap();
    let lost = chunks.iter().find(|c| c.header.kind == MediaPacketType::Video && c.header.index == 2).unwrap().clone();
    let parity_of_lost = chunks
        .iter()
        .find(|c| c.header.kind == MediaPacketType::VideoFec && packetizer::group_members(c.header.index as usize, 7, 4, true).contains(&2))
        .unwrap()
        .clone();
    for chunk in chunks.iter().filter(|c| **c != lost && **c != parity_of_lost) {
        publisher.send_media(chunk, false);
    }
    let audio = MediaChunk {
        header: MediaHeader { kind: MediaPacketType::Audio, packet_number: 0, frame_id: 1, index: 0, count: 1, fec_group_size: 0, flags: 0, timestamp_us: 5, payload_length: 3 },
        payload: vec![1, 2, 3],
    };
    publisher.send_media(&audio, false);

    let ana_got = ana.wait_for_packets("o frame (Ana)", 6, |h| h.kind == MediaPacketType::Video && h.frame_id == 7);
    assert!(ana_got.iter().all(|(h, _)| h.index != 2));
    ana.wait_for_packets("o áudio", 1, |h| h.kind == MediaPacketType::Audio);
    beto.wait_for_packets("o frame (Beto)", 6, |h| h.kind == MediaPacketType::Video && h.frame_id == 7);

    // Ana pede um pacote que o servidor tem: vem do servidor, sem incomodar quem transmite.
    ana.send(&ControlMessage::Nack(Nack { frame_id: 7, missing: vec![1], track: 0 }));
    let resent = ana.wait_for_packets("o reenvio", 1, |h| h.frame_id == 7 && h.index == 1 && h.flags & flags::RETRANSMIT != 0);
    let original = chunks.iter().find(|c| c.header.kind == MediaPacketType::Video && c.header.index == 1).unwrap();
    assert_eq!(resent[0].1, original.payload);

    // O que o servidor também não tem é pedido a quem transmite uma vez só, e a retransmissão vai para todo mundo.
    ana.send(&ControlMessage::Nack(Nack { frame_id: 7, missing: vec![2], track: 0 }));
    beto.send(&ControlMessage::Nack(Nack { frame_id: 7, missing: vec![2], track: 0 }));
    let nack = publisher.inbox.wait_for("o NACK", |m| match m {
        ControlMessage::Nack(n) if n.frame_id == 7 => Some(n.clone()),
        _ => None,
    });
    assert_eq!(nack.missing, [2]);
    publisher.send_media(&lost, true);
    let fixed = ana.wait_for_packets("o pacote perdido (Ana)", 1, |h| h.frame_id == 7 && h.index == 2);
    assert_eq!(fixed[0].1, lost.payload);
    beto.wait_for_packets("o pacote perdido (Beto)", 1, |h| h.frame_id == 7 && h.index == 2);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(publisher.inbox.count(|m| matches!(m, ControlMessage::Nack(n) if n.frame_id == 7)), 1);

    let info = relay.streams();
    assert_eq!(info.len(), 1);
    assert_eq!(info[0].viewers, 2);
    assert_eq!(info[0].viewer_names, ["Ana", "Beto"]);
    assert!(info[0].online);
    assert_eq!(info[0].video, "H.264 1280x720 60 FPS");

    // Beto sai: quem transmite fica sabendo. Depois quem transmite encerra: Ana recebe a despedida.
    beto.send(&ControlMessage::Bye(Bye { reason: "saindo".into(), ..Bye::default() }));
    publisher.inbox.wait_for("a plateia sem Beto", |m| matches!(m, ControlMessage::Audience(a) if a.viewers == 1).then_some(()));
    publisher.send(&ControlMessage::Bye(Bye { reason: "fim".into(), ..Bye::default() }));
    let bye = ana.inbox.wait_for("a despedida", |m| match m {
        ControlMessage::Bye(b) => Some(b.clone()),
        _ => None,
    });
    assert!(bye.reason.contains("encerrou"), "{}", bye.reason);
    assert!(!bye.can_resume());
    wait_until("a transmissão sair", || relay.streams().is_empty());
    assert!(relay.announcements().is_empty());
}

#[test]
fn viewers_wait_when_the_publisher_drops_and_come_back_with_it() {
    let relay = relay();
    let port = relay.control_port();
    let stream_id = Uuid::new_v4();
    let publisher = publish(&relay, port, stream_id);
    let viewer = FakeViewer::connect(port, stream_id, "segredo", "Ana").unwrap();
    // A conexão de quem transmite cai (sem despedida): quem assiste é desconectado para reconectar.
    publisher.drop_connection();
    viewer.inbox.wait_for_close();
    wait_until("a transmissão esperar", || matches!(relay.streams().as_slice(), [s] if !s.online));
    assert!(relay.announcements().is_empty());

    // Quem reconecta enquanto quem transmite está fora fica esperando, sem erro, e entra quando ele volta.
    let waiting = std::thread::spawn(move || FakeViewer::connect(port, stream_id, "segredo", "Ana").unwrap());
    std::thread::sleep(Duration::from_millis(500));
    assert!(!waiting.is_finished());
    let back = FakePublisher::connect(port, stream_id, "segredo");
    let again = waiting.join().unwrap();
    assert!(again.saw_pending);
    back.inbox.wait_for("a plateia", |m| matches!(m, ControlMessage::Audience(a) if a.viewers == 1).then_some(()));
    assert_eq!(relay.streams().len(), 1);
}

#[test]
fn viewers_follow_the_publisher_when_it_switches_modes() {
    let relay = relay();
    let port = relay.control_port();
    let stream_id = Uuid::new_v4();
    let mut publisher = publish(&relay, port, stream_id);
    let viewer = FakeViewer::connect(port, stream_id, "segredo", "Ana").unwrap();
    publisher.send(&ControlMessage::Bye(Bye {
        reason: "Trocando de modo.".into(),
        code: Some(Bye::SWITCHING.into()),
        resume_seconds: Bye::SWITCH_RESUME_SECONDS,
        next_mode: Some(StreamMode::AudioOnly),
    }));
    let bye = viewer.inbox.wait_for("a despedida", |m| match m {
        ControlMessage::Bye(b) => Some(b.clone()),
        _ => None,
    });
    assert!(bye.can_resume());
    assert_eq!(bye.next_mode, Some(StreamMode::AudioOnly));
    viewer.inbox.wait_for_close();
    publisher.drop_connection();
    wait_until("a transmissão esperar", || matches!(relay.streams().as_slice(), [s] if !s.online));
}

#[test]
fn missing_streams_and_old_versions_are_refused() {
    let mut options = ServerOptions::new("teste");
    options.bind_address = Ipv4Addr::LOCALHOST;
    options.control_port = 0;
    options.media_port = 0;
    options.max_streams = 1;
    let relay = StreamRelay::new(options.normalized("teste"), Listeners::default());
    relay.start().unwrap();
    let port = relay.control_port();
    let missing = FakeViewer::connect(port, Uuid::new_v4(), "", "Ana").err().unwrap();
    assert!(missing.contains("não está mais no servidor"), "{missing}");

    let mut first = TcpStream::connect((Ipv4Addr::LOCALHOST, port as u16)).unwrap();
    let key = KeyExchange::new();
    let publish = |id: Uuid| {
        ControlMessage::Publish(Publish {
            protocol: PROTOCOL_VERSION,
            stream_id: id.simple().to_string(),
            public_key: key.public_key().into(),
            ..Publish::default()
        })
    };
    framing::write(&mut first, &publish(Uuid::new_v4())).unwrap();
    let ControlMessage::Challenge(challenge) = read(&mut first) else { panic!() };
    assert!(!challenge.pin_required);
    // Sem senha, a prova é a do segredo ECDH sem PIN.
    let secret = key.derive_shared_secret(&challenge.public_key).unwrap();
    let transcript = session::transcript(key.public_key(), &challenge.public_key, &challenge.nonce);
    framing::write(&mut first, &ControlMessage::Auth(Auth { proof: session::create_proof(&secret, None, &transcript), ..Auth::default() })).unwrap();
    assert!(matches!(read(&mut first), ControlMessage::PublishAccepted(_)));
    assert!(matches!(read(&mut first), ControlMessage::Hello(_)));
    // A transmissão só entra na lista depois do Welcome; antes disso, outra ainda cabe. Versão errada é recusada.
    let mut second = TcpStream::connect((Ipv4Addr::LOCALHOST, port as u16)).unwrap();
    framing::write(&mut second, &ControlMessage::Publish(Publish { protocol: 99, app_version: "9.9".into(), ..Publish::default() })).unwrap();
    let ControlMessage::Rejected(rejected) = read(&mut second) else { panic!() };
    assert_eq!(rejected.code, "version");
    assert!(rejected.message.contains("você 9.9"));
}

#[test]
fn path_probe_moves_the_media_to_where_the_viewer_really_is() {
    let relay = relay();
    let port = relay.control_port();
    let stream_id = Uuid::new_v4();
    let publisher = publish(&relay, port, stream_id);
    let audio = |number: u32| MediaChunk {
        header: MediaHeader { kind: MediaPacketType::Audio, packet_number: 0, frame_id: number, index: 0, count: 1, fec_group_size: 0, flags: 0, timestamp_us: 5, payload_length: 3 },
        payload: vec![1, 2, 3],
    };
    // Manda áudio até `done`: cada pacote com um número, para saber o que chegou depois de quê.
    let mut next = 0u32;
    let mut send_until = |what: &str, done: &dyn Fn(u32) -> bool| {
        let deadline = Instant::now() + WAIT;
        loop {
            next += 1;
            publisher.send_media(&audio(next), false);
            std::thread::sleep(Duration::from_millis(20));
            if done(next) {
                return next;
            }
            assert!(Instant::now() < deadline, "não aconteceu: {what}");
        }
    };

    // Duas pessoas no mesmo IP, as duas informando uma porta que não é a delas.
    let ana = FakeViewer::connect_from(port, stream_id, "segredo", "Ana", true).unwrap();
    let beto = FakeViewer::connect_from(port, stream_id, "segredo", "Beto", true).unwrap();
    send_until("a transmissão repassar", &|n| n >= 5);
    assert!(ana.audio_frames().is_empty() && beto.audio_frames().is_empty(), "sem sinal, a mídia vai para a porta informada");

    let keyframes = publisher.inbox.count(|m| matches!(m, ControlMessage::KeyframeRequest(_)));
    ana.probe(1);
    beto.probe(1);
    send_until("chegar nas duas", &|_| !ana.audio_frames().is_empty() && !beto.audio_frames().is_empty());
    wait_until("um quadro-chave novo", || publisher.inbox.count(|m| matches!(m, ControlMessage::KeyframeRequest(_))) > keyframes);

    // Sinal repetido (gravado na rede) ou assinado com a chave de outra pessoa não move nada.
    let thief = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    thief.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    ana.probe_from(&thief, 1);
    let mut forged = [0u8; MediaHeader::SIZE + path_probe::TAG_BYTES];
    forged[..MediaHeader::SIZE].copy_from_slice(
        &MediaHeader { kind: MediaPacketType::Probe, packet_number: 99, frame_id: 0, index: 0, count: 0, fec_group_size: 0, flags: 0, timestamp_us: 0, payload_length: path_probe::TAG_BYTES as u16 }.to_bytes(),
    );
    thief.send_to(&forged, ana.server_media).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let before = ana.audio_frames().len();
    send_until("Ana continuar recebendo", &|_| ana.audio_frames().len() > before + 3);
    assert!(thief.recv_from(&mut [0u8; 2048]).is_err(), "o endereço não mudou");

    // A porta mudou no meio (o roteador renovou o mapeamento): o sinal seguinte leva a mídia junto.
    let moved = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    moved.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
    ana.probe_from(&moved, 2);
    send_until("a mídia ir para a porta nova", &|_| moved.recv_from(&mut [0u8; 2048]).is_ok());
}
