//! O servidor ScreenFlow primeiro: os servidores criados falam por ele (lacrados com a chave de cada um) quando a sala da
//! rede está nele, e a sala volta a ir direto quando ele não responde.

use screenflow_netroom::{NetworkRoom, RoomEvent, RoomHub, RoomLocalState, RoomOptions, RoomServerState, SpaceOptions};
use screenflow_server::Listeners;
use screenflow_server::options::ServerOptions;
use screenflow_server::room_relay::RoomRelay;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// Um PC: a sala da rede e um servidor criado, na mesma porta, com o mesmo id.
struct Pc {
    network: NetworkRoom,
    space: NetworkRoom,
    events: Arc<Mutex<Vec<RoomEvent>>>,
}

impl Pc {
    fn open(name: &str) -> Pc {
        Pc::with(name, false)
    }

    /// `relay_only`: o servidor criado marcado como "só o servidor ScreenFlow".
    fn with(name: &str, relay_only: bool) -> Pc {
        let hub = RoomHub::new(0);
        hub.start();
        let id = Uuid::new_v4();
        let events = Arc::new(Mutex::new(Vec::new()));
        let options = |events: Option<Arc<Mutex<Vec<RoomEvent>>>>| {
            let mut options = RoomOptions::new(id, 0);
            options.broadcast_targets = Arc::new(Vec::new);
            options.hub = Some(hub.clone());
            options.events = events.map(|keep| Arc::new(move |event| keep.lock().unwrap().push(event)) as _);
            options
        };
        let network = NetworkRoom::new(options(None), RoomLocalState::new(name));
        network.start();
        let mut inside = options(Some(events.clone()));
        inside.relay_only = relay_only;
        inside.space = Some(SpaceOptions { channels: Arc::default(), tag: "0123456789abcdef".into(), governance: None, pinned_member_key: None });
        let space = NetworkRoom::new(inside, RoomLocalState::new(name));
        space.use_space_key(&[7u8; 32]);
        space.start();
        assert!(network.is_running() && space.is_running());
        Pc { network, space, events }
    }

    fn heard(&self, author: &Pc) -> Vec<String> {
        let id = author.space.self_id();
        let events = self.events.lock().unwrap();
        events.iter().filter_map(|e| if let RoomEvent::MessageReceived(m) = e && m.author_id == id { Some(m.text.clone()) } else { None }).collect()
    }
}

fn sees(room: &NetworkRoom, other: &NetworkRoom) -> bool {
    room.peers().iter().any(|p| p.id == other.self_id())
}

fn wait_until(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !done() {
        assert!(Instant::now() < deadline, "esperando {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn server() -> RoomRelay {
    let mut options = ServerOptions::new("teste");
    options.room_port = 0;
    options.bind_address = Ipv4Addr::LOCALHOST;
    let relay = RoomRelay::new(options.normalized("teste"), Uuid::new_v4(), Vec::new, || 4242, Listeners::default());
    relay.start().unwrap();
    relay
}

#[test]
fn created_servers_talk_through_the_screenflow_server() {
    let relay = server();
    let address = SocketAddr::new(LOCALHOST, relay.port());
    let (ana, bia) = (Pc::open("Ana"), Pc::open("Bia"));
    ana.network.use_server(Some(address), None);
    bia.network.use_server(Some(address), None);
    // Nenhum dos dois sabe o endereço do outro: só o servidor liga os dois.
    wait_until("o servidor criado pelo ScreenFlow", Duration::from_secs(10), || sees(&ana.space, &bia.space) && sees(&bia.space, &ana.space));
    assert!(ana.space.relayed() && ana.space.relayed_peers() == 1);
    ana.space.send_chat("pela nuvem", None, None, None, None, None, None);
    wait_until("a mensagem", Duration::from_secs(5), || bia.heard(&ana) == ["pela nuvem"]);
    // O relay não vira endereço de ninguém.
    assert!(ana.space.address_of(bia.space.self_id()).is_none() && ana.space.peer_addresses().is_empty());
    // Ninguém vira pessoa a mais na sala da rede.
    assert_eq!(ana.network.peers().len(), 1);

    // Sai do servidor: o servidor criado deixa de ter caminho até a outra pessoa.
    ana.network.use_server(None, None);
    bia.network.use_server(None, None);
    wait_until("a saída", Duration::from_secs(22), || !sees(&ana.space, &bia.space) && !ana.space.relayed());
}

/// (2.2.3) Marcado como "só pelo servidor", ele descartava tudo o que chegava: ninguém aparecia online.
#[test]
fn a_server_only_room_sees_everyone() {
    let relay = server();
    let address = SocketAddr::new(LOCALHOST, relay.port());
    let (ana, bia) = (Pc::with("Ana", true), Pc::with("Bia", true));
    ana.network.use_server(Some(address), None);
    bia.network.use_server(Some(address), None);
    wait_until("cada um aparecer para o outro", Duration::from_secs(10), || sees(&ana.space, &bia.space) && sees(&bia.space, &ana.space));
    ana.space.send_chat("só pela nuvem", None, None, None, None, None, None);
    wait_until("a mensagem", Duration::from_secs(5), || bia.heard(&ana) == ["só pela nuvem"]);
}

#[test]
fn a_server_that_does_not_answer_leaves_the_room_direct_until_it_comes_back() {
    let (ana, bia) = (Pc::open("Ana"), Pc::open("Bia"));
    // Uma porta sem ninguém.
    let dead = SocketAddr::new(LOCALHOST, std::net::UdpSocket::bind((LOCALHOST, 0)).unwrap().local_addr().unwrap().port());
    ana.network.add_manual_peer(LOCALHOST, Some(bia.network.port()));
    ana.network.use_server(Some(dead), None);
    bia.network.use_server(Some(dead), None);
    assert!(ana.network.via_server());
    wait_until("a sala direta", Duration::from_secs(15), || sees(&ana.network, &bia.network) && sees(&bia.network, &ana.network));
    assert!(!ana.network.via_server());
    let status = ana.network.server_status().unwrap();
    assert!(status.state != RoomServerState::Connected, "{status:?}");
    assert!(status.text.contains("vai direto"), "{}", status.text);

    // Um servidor de verdade: os dois passam para ele.
    let relay = server();
    let address = SocketAddr::new(LOCALHOST, relay.port());
    ana.network.use_server(Some(address), None);
    bia.network.use_server(Some(address), None);
    wait_until("o servidor", Duration::from_secs(10), || {
        ana.network.server_status().is_some_and(|s| s.state == RoomServerState::Connected) && sees(&ana.network, &bia.network)
    });
    assert!(ana.network.via_server());
}
