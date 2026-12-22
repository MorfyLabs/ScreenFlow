//! Servidores por rede em 127.0.0.1: tudo lacrado com a chave do servidor, quem um conhece os outros passam a chamar
//! direto (lista de quem está no servidor), os canais guardados em todos os PCs, a certidão do dono e os castigos dos
//! cargos (quem é banido deixa de ser ouvido e sai da lista), e quem não tem a chave não vê nada.

use screenflow_netroom::{NetworkRoom, RoomEvent, RoomLocalState, RoomOptions, SpaceOptions};
use screenflow_room::channels::RoomChannelKind;
use screenflow_room::private_room;
use screenflow_room::rules::SpaceGovernance;
use screenflow_room::spaces::{SpaceChannel, SpaceChannelTable};
use screenflow_security::signer::SpaceSigner;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const SECRET: [u8; 32] = [42; 32];
const C1: &str = "0123456789ab";
const C2: &str = "abcdef012345";

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64
}

struct Member {
    room: NetworkRoom,
    events: Arc<Mutex<Vec<RoomEvent>>>,
    channels: Arc<Mutex<SpaceChannelTable>>,
    governance: Arc<Mutex<SpaceGovernance>>,
    signer: SpaceSigner,
}

impl Member {
    fn open(name: &str) -> Member {
        Self::open_with(name, true)
    }

    fn open_with(name: &str, local: bool) -> Member {
        let events = Arc::new(Mutex::new(Vec::new()));
        let channels: Arc<Mutex<SpaceChannelTable>> = Arc::default();
        let tag = private_room::room_tag(&SECRET);
        let governance = Arc::new(Mutex::new(SpaceGovernance::new(&tag, None, None).unwrap()));
        let signer = SpaceSigner::create();
        let mut options = RoomOptions::new(Uuid::new_v4(), 0);
        options.broadcast_targets = Arc::new(Vec::new);
        // Em 127.0.0.1 não há rede de verdade: aqui toda rede vale como deste PC.
        options.is_local_network = Arc::new(move |_| local);
        options.signing_key = Some(signer.public_key_text());
        options.space = Some(SpaceOptions {
            channels: channels.clone(),
            tag: tag.iter().map(|b| format!("{b:02x}")).collect(),
            governance: Some(governance.clone()),
            pinned_member_key: None,
        });
        let keep = events.clone();
        options.events = Some(Arc::new(move |event| keep.lock().unwrap().push(event)));
        let room = NetworkRoom::new(options, RoomLocalState::new(name));
        room.use_space_key(&SECRET);
        room.start();
        assert!(room.is_running() && room.is_space());
        Member { room, events, channels, governance, signer }
    }

    fn sees(&self, other: &Member) -> bool {
        self.room.peers().iter().any(|p| p.id == other.room.self_id())
    }

    fn count(&self, pick: impl Fn(&RoomEvent) -> bool) -> usize {
        self.events.lock().unwrap().iter().filter(|e| pick(e)).count()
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
fn space_members_find_each_other_share_channels_owner_and_bans() {
    let ana = Member::open("Ana");
    let bia = Member::open("Bia");
    let caio = Member::open("Caio");
    // Um canal criado na Ana antes de todos chegarem: quem chega recebe.
    let jogos = SpaceChannel { id: C1.into(), kind: RoomChannelKind::Text, name: "jogos".into(), version: now_ms(), author: ana.room.self_id(), deleted: false };
    ana.channels.lock().unwrap().merge(&jogos, now_ms());

    // A Bia conhece a Ana e o Caio; a Ana e o Caio só se conhecem pela lista que a Bia manda.
    bia.room.add_manual_peer(LOCALHOST, Some(ana.room.port()));
    wait_until("Ana e Bia", Duration::from_secs(5), || ana.sees(&bia) && bia.sees(&ana));
    bia.room.add_manual_peer(LOCALHOST, Some(caio.room.port()));
    wait_until("Ana e Caio pela lista da Bia", Duration::from_secs(8), || ana.sees(&caio) && caio.sees(&ana));
    wait_until("os canais", Duration::from_secs(5), || {
        [&bia, &caio].iter().all(|m| m.channels.lock().unwrap().name_of(RoomChannelKind::Text, Some(C1)).as_deref() == Some("jogos"))
    });
    // O aviso sai depois de a mudança já estar guardada: espera por ele.
    wait_until("o aviso de mudança", Duration::from_secs(5), || bia.count(|e| matches!(e, RoomEvent::SpaceChannelsChanged)) > 0);

    // Um canal novo publicado na hora.
    let musica = SpaceChannel { id: C2.into(), kind: RoomChannelKind::Voice, name: "música".into(), version: now_ms(), author: caio.room.self_id(), deleted: false };
    caio.channels.lock().unwrap().merge(&musica, now_ms());
    caio.room.publish_channels(&[musica]);
    wait_until("o canal publicado", Duration::from_secs(5), || ana.channels.lock().unwrap().name_of(RoomChannelKind::Voice, Some(C2)).is_some());

    // A Ana reivindica o servidor: a certidão chega a todos.
    ana.governance.lock().unwrap().claim(&ana.signer, ana.room.self_id(), now_ms()).unwrap();
    ana.room.publish_charters();
    wait_until("a certidão", Duration::from_secs(5), || {
        [&bia, &caio].iter().all(|m| m.governance.lock().unwrap().state().owner() == Some(ana.room.self_id()))
    });
    // O aviso sai depois de a mudança já estar guardada: espera por ele.
    wait_until("o aviso de mudança", Duration::from_secs(5), || caio.count(|e| matches!(e, RoomEvent::GovernanceChanged)) > 0);

    // A dona bane o Caio: os outros deixam de ouvir e tiram ele da lista.
    let ban = ana.governance.lock().unwrap().sanction(&ana.signer, ana.room.self_id(), caio.room.self_id(), None, Some("teste"), now_ms(), None).unwrap();
    ana.room.publish_governance(&[ban]);
    wait_until("o banimento", Duration::from_secs(5), || bia.room.is_excluded(caio.room.self_id()));
    ana.room.apply_exclusions();
    bia.room.apply_exclusions();
    assert!(!ana.sees(&caio) && !bia.sees(&caio));
    assert!(ana.count(|e| matches!(e, RoomEvent::PeerLeft(p) if p.id == caio.room.self_id())) >= 1);
    caio.room.send_chat("ainda aqui?", None, None, None, None, None, None);
    bia.room.send_chat("oi, Ana", None, None, None, None, None, None);
    wait_until("o chat da Bia", Duration::from_secs(5), || ana.messages_from(bia.room.self_id()) == ["oi, Ana"]);
    std::thread::sleep(Duration::from_millis(2500));
    assert!(ana.messages_from(caio.room.self_id()).is_empty() && bia.messages_from(caio.room.self_id()).is_empty());
    assert!(!ana.sees(&caio) && !bia.sees(&caio));

    // Quem não tem a chave do servidor não vê ninguém (nem é visto).
    let mut options = RoomOptions::new(Uuid::new_v4(), 0);
    options.broadcast_targets = Arc::new(Vec::new);
    let fora = NetworkRoom::new(options, RoomLocalState::new("Fora"));
    fora.start();
    fora.add_manual_peer(LOCALHOST, Some(ana.room.port()));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(fora.peers().is_empty());
    assert!(!ana.room.peers().iter().any(|p| p.id == fora.self_id()));
}

#[test]
fn addresses_outside_this_pc_networks_are_not_called() {
    let ana = Member::open_with("Ana", false);
    let bia = Member::open_with("Bia", false);
    let caio = Member::open_with("Caio", false);
    bia.room.add_manual_peer(LOCALHOST, Some(ana.room.port()));
    bia.room.add_manual_peer(LOCALHOST, Some(caio.room.port()));
    wait_until("a Bia ver os dois", Duration::from_secs(5), || bia.sees(&ana) && bia.sees(&caio) && ana.sees(&bia) && caio.sees(&bia));
    std::thread::sleep(Duration::from_secs(3));
    assert!(!ana.sees(&caio) && !caio.sees(&ana));
}
