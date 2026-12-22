//! A porta dividida (`RoomHub`) em 127.0.0.1: a sala da rede e uma sala lacrada na mesma porta. O lacrado vai só para a
//! sala com a mesma etiqueta, o resto para a sala da rede, os pacotes de servidor público para quem escuta, e uma porta
//! que não abre deixa as salas desligadas com o motivo.

use screenflow_netroom::{NetworkRoom, RoomEvent, RoomHub, RoomLocalState, RoomOptions};
use screenflow_room::packet::{self, PresenceFlags, RoomPresence};
use screenflow_room::private_room::RoomInvite;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

struct Room {
    room: NetworkRoom,
    events: Arc<Mutex<Vec<RoomEvent>>>,
}

impl Room {
    fn open(name: &str, hub: Option<&Arc<RoomHub>>, invite: Option<&RoomInvite>) -> Room {
        Self::open_as(name, hub, invite, false)
    }

    fn open_as(name: &str, hub: Option<&Arc<RoomHub>>, invite: Option<&RoomInvite>, space: bool) -> Room {
        let events = Arc::new(Mutex::new(Vec::new()));
        let mut options = RoomOptions::new(Uuid::new_v4(), 0);
        options.broadcast_targets = Arc::new(Vec::new);
        options.hub = hub.cloned();
        if space {
            options.space = Some(screenflow_netroom::SpaceOptions {
                channels: Arc::default(),
                tag: "0000000000000000".into(),
                governance: None,
                pinned_member_key: None,
            });
        }
        let keep = events.clone();
        options.events = Some(Arc::new(move |event| keep.lock().unwrap().push(event)));
        let room = NetworkRoom::new(options, RoomLocalState::new(name));
        if invite.is_some() {
            room.use_private_room(invite, false, None);
        }
        room.start();
        assert!(room.is_running(), "{:?}", room.error());
        Room { room, events }
    }

    fn sees(&self, other: &Room) -> bool {
        self.room.peers().iter().any(|p| p.id == other.room.self_id())
    }

    fn messages_from(&self, author: Uuid) -> Vec<String> {
        let events = self.events.lock().unwrap();
        events.iter().filter_map(|e| if let RoomEvent::MessageReceived(m) = e && m.author_id == author { Some(m.text.clone()) } else { None }).collect()
    }
}

fn wait_until(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !done() {
        assert!(Instant::now() < deadline, "esperando {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn shared_port_routes_sealed_packets_to_their_room_and_the_rest_to_the_network_room() {
    let hub = RoomHub::new(0);
    hub.start();
    assert!(hub.is_running() && hub.port() != 0, "{:?}", hub.error());
    type Received = Vec<(Vec<u8>, SocketAddr)>;
    let public: Arc<Mutex<Received>> = Arc::default();
    let keep = public.clone();
    hub.set_public_packet_handler(Some(Arc::new(move |data, from| keep.lock().unwrap().push((data, from)))));

    // Na porta do hub: a sala da rede (aberta, a que recebe o resto) e um servidor lacrado, preso depois dela.
    let owner = Uuid::new_v4();
    let invite = RoomInvite::create(owner);
    let rede = Room::open("Rede", Some(&hub), None);
    let lacrada = Room::open_as("Lacrada", Some(&hub), Some(&invite), true);
    assert_eq!(lacrada.room.port(), hub.port());
    assert_eq!(rede.room.port(), hub.port());

    // Fora do hub, cada uma na sua porta: alguém com o mesmo convite e alguém na sala aberta.
    let socia = Room::open("Sócia", None, Some(&invite));
    let aberta = Room::open("Aberta", None, None);
    socia.room.add_manual_peer(LOCALHOST, Some(hub.port()));
    aberta.room.add_manual_peer(LOCALHOST, Some(hub.port()));
    wait_until("as duas conversas", Duration::from_secs(5), || {
        lacrada.sees(&socia) && socia.sees(&lacrada) && rede.sees(&aberta) && aberta.sees(&rede)
    });
    socia.room.send_chat("lacrada", None, None, None, None, None, None);
    aberta.room.send_chat("aberta", None, None, None, None, None, None);
    wait_until("as mensagens", Duration::from_secs(5), || {
        lacrada.messages_from(socia.room.self_id()).len() == 1 && rede.messages_from(aberta.room.self_id()).len() == 1
    });
    // As respostas saem pela porta do hub: quem está fora vê a sala do hub e recebe a confirmação.
    lacrada.room.send_chat("de volta", None, None, None, None, None, None);
    wait_until("a resposta lacrada", Duration::from_secs(5), || socia.messages_from(lacrada.room.self_id()).len() == 1);
    std::thread::sleep(Duration::from_millis(1200));
    // Nada cruza: a sala da rede não vê a sócia e a lacrada não vê a sala aberta.
    assert!(!rede.sees(&socia) && rede.messages_from(socia.room.self_id()).is_empty());
    assert!(!lacrada.sees(&aberta) && lacrada.messages_from(aberta.room.self_id()).is_empty());
    assert!(socia.room.awaiting_ack() == 0 && aberta.room.awaiting_ack() == 0);

    // (1.7.0) Os pacotes de servidor público vão para quem escuta, inteiros, e não para as salas.
    let socket = UdpSocket::bind((LOCALHOST, 0)).unwrap();
    let mut ad = packet::presence(Uuid::new_v4(), &RoomPresence::new("Anúncio", "1.8.5", PresenceFlags::CHANNELS));
    ad[3] = 21;
    socket.send_to(&ad, (LOCALHOST, hub.port())).unwrap();
    wait_until("o anúncio público", Duration::from_secs(3), || !public.lock().unwrap().is_empty());
    {
        let got = public.lock().unwrap();
        assert_eq!(got[0].0, ad);
        assert_eq!(got[0].1, socket.local_addr().unwrap());
    }
    assert_eq!(rede.room.peers().len(), 1);

    // (1.7.0) O pacote aberto do anúncio sai pela sala da rede, para quem ela já viu.
    rede.room.add_manual_peer(LOCALHOST, Some(socket.local_addr().unwrap().port()));
    socket.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    let open = b"SR\x01\x15 anuncio aberto";
    hub.broadcast_open(open);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut buffer = [0u8; 2048];
    loop {
        assert!(Instant::now() < deadline, "esperando o pacote aberto");
        if let Ok((length, from)) = socket.recv_from(&mut buffer)
            && &buffer[..length] == open
        {
            assert_eq!(from.port(), hub.port());
            break;
        }
    }

    // A sala que fecha sai do hub: o que era dela vai para a sala da rede (que ignora o lacrado).
    lacrada.room.stop();
    assert!(!lacrada.room.is_running());
    lacrada.room.send_chat("depois de fechar", None, None, None, None, None, None);
    assert!(rede.room.is_running());
    socia.room.send_chat("ninguém", None, None, None, None, None, None);
    std::thread::sleep(Duration::from_millis(600));
    assert!(rede.messages_from(socia.room.self_id()).is_empty());
    assert_eq!(socia.messages_from(lacrada.room.self_id()), ["de volta"]);

    // Fechar o hub desliga as salas presas a ele.
    hub.dispose();
    assert!(!rede.room.is_running());
}

#[test]
fn a_port_that_does_not_open_leaves_the_rooms_off_with_the_reason() {
    let first = RoomHub::new(0);
    first.start();
    assert!(first.is_running());
    let second = RoomHub::new(first.port());
    second.start();
    assert!(!second.is_running());
    let reason = second.error().expect("o motivo");
    assert!(reason.contains("em uso"), "{reason}");
    let mut options = RoomOptions::new(Uuid::new_v4(), 0);
    options.broadcast_targets = Arc::new(Vec::new);
    options.hub = Some(second.clone());
    let room = NetworkRoom::new(options, RoomLocalState::new("Sem porta"));
    room.start();
    assert!(!room.is_running());
    assert_eq!(room.error(), Some(reason));
}
