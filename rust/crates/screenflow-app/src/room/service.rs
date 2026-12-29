//! As salas deste PC por trás da tela (`RoomService.cs`): a porta dividida, a sala da rede, os servidores por rede e o que
//! eles avisam ([`super::spaces`] cuida da lista de servidores). A rede roda
//! nas threads dela; o que ela avisa entra numa fila, que só a thread da tela esvazia ([`RoomService::poll`]).

use super::direct::Routes;
use super::rows::Person;
use super::server::{Arrived, Server, peer_volume, save};
use super::public::{self, PublicServers};
use super::social::Pins;
use super::space::{RulesNews, Space};
use crate::pictures::Faces;
use screenflow_media::sticker_library::StickerLibrary;
use screenflow_protocol::control::StreamMode;
use screenflow_netroom::room::{MicrophoneOpener, RoomDirectPacket};
use screenflow_netroom::{NetworkRoom, RoomEvent, RoomHub, RoomLocalState, RoomOptions, SpaceOptions};
use screenflow_net::{local_networks, tailscale_cli};
use screenflow_room::blob::{MAX_AVATAR_BYTES, RoomBlobRef};
use screenflow_room::blob_store::RoomBlobStore;
use screenflow_room::private_room::RoomInvite;
use screenflow_room::space_store::SpaceStore;
use screenflow_room::spaces::{clean_peer, parse_ipv4};
use screenflow_room::status::UserStatus;
use screenflow_protocol::discovery::DiscoveryAnnouncement;
use screenflow_room::{call, channels, log, status, text};
use screenflow_room::spaces::SpaceMemberDirectory;
use screenflow_security::signer::SpaceSigner;
use screenflow_session::stream_audio::OutputOpener;
use screenflow_settings::settings::{AppSettings, SettingsStore};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime};
use uuid::Uuid;

/// Quem liga e desliga a transmissão várias vezes seguidas não vira uma enxurrada de avisos.
const LIVE_NOTICE_EVERY: Duration = Duration::from_secs(2 * 60);
/// De quanto em quanto tempo os servidores conferem as redes, o dono e as imagens que faltam.
const TICK_EVERY: Duration = Duration::from_secs(5);
/// A lista do Tailscale é lida a cada tantas voltas dessas (30 segundos).
const TAILSCALE_TICKS: u32 = 6;
/// Depois de a rede mudar, os servidores chamam todo mundo de novo.
const RECONNECT_AFTER: Duration = Duration::from_secs(2);
/// A lista de servidores vai para o disco no máximo uma vez a cada tanto.
const SAVE_EVERY: Duration = Duration::from_millis(800);

/// Até onde a sala vai.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Network {
    /// Não abre porta nenhuma (as fotos das telas e os testes que não falam da sala).
    #[default]
    Off,
    /// Só dentro deste PC, numa porta que o sistema escolhe e sem chamar ninguém (os testes).
    Loopback,
    /// As redes deste PC, na porta das configurações.
    Real,
}

/// Do que as salas precisam para abrir.
pub struct RoomSetup {
    pub network: Network,
    /// A versão que os outros veem.
    pub version: String,
    /// A pasta de dados do ScreenFlow.
    pub data: PathBuf,
    pub stickers: Arc<StickerLibrary>,
    /// A chave do chat privado que as salas anunciam, e por onde ele manda.
    pub identity_key: Option<String>,
    pub routes: Routes,
    /// Quem abre a caixa de som e o microfone da voz (nada: sem voz).
    pub speaker: Option<OutputOpener>,
    pub microphone: Option<MicrophoneOpener>,
    /// Pede para a janela tratar o que chegou (de qualquer thread).
    pub wake: Arc<dyn Fn() + Send + Sync>,
}

/// O que aconteceu na sala e pode virar aviso.
#[derive(Clone)]
pub enum News {
    /// Uma mensagem de outra pessoa, num canal que avisa, e o servidor dela (nada: a sala da rede).
    Message(Option<(Uuid, String)>, Box<Arrived>),
    /// Alguém começou a transmitir.
    WentLive(Box<Person>),
    /// Um pacote do chat privado, e a sala por onde ele veio (a confirmação volta por ela).
    Direct(Box<RoomDirectPacket>, Arc<NetworkRoom>),
    /// Os cargos de um servidor mudaram de um jeito que você precisa saber.
    Rules(Uuid, String, RulesNews),
    /// Alguém pediu para entrar na sua sala privada.
    Pending(String),
    /// A resposta a um pedido para entrar num servidor público (`true`: entrou).
    Public(String, bool),
    /// Uma enquete nova de outra pessoa, em que você pode votar: o servidor e a pergunta.
    Poll(Uuid, String, String),
    /// O chat não está sendo guardado na pasta: o erro.
    ArchiveFailed(String),
}

/// O que chega das outras threads.
pub(super) enum Event {
    /// Um aviso da sala com este número ([`Server::serial`]).
    Room(u64, Box<RoomEvent>),
    /// Passou mais um tempo ([`TICK_EVERY`]).
    Tick,
    /// Os PCs ligados agora na rede do Tailscale.
    Tailscale(Vec<IpAddr>),
    /// Um pacote dos servidores públicos.
    Public(Vec<u8>, SocketAddr),
    /// A pasta do chat guardado abriu (ou não), na abertura com este número.
    Archive(u64, super::archive::Opened),
    /// Uma gravação do chat guardado falhou.
    ArchiveFailed(u64, String),
}

/// O que se guarda para abrir mais salas depois.
pub(super) struct Kit {
    pub(super) network: Network,
    version: String,
    data: PathBuf,
    pub(super) stickers: Arc<StickerLibrary>,
    identity_key: Option<String>,
    speaker: Option<OutputOpener>,
    microphone: Option<MicrophoneOpener>,
}

/// A entrada num canal de voz que ainda falta fazer, fora da thread da tela: o microfone abre em `room`, e as salas de
/// `leave` são deixadas antes.
pub struct Join {
    pub room: Arc<NetworkRoom>,
    pub channel: String,
    leave: Vec<Arc<NetworkRoom>>,
}

impl Join {
    pub fn run(self) -> Result<(), String> {
        for room in &self.leave {
            room.leave_voice();
        }
        self.room.join_voice(None, Some(&self.channel))
    }
}

impl std::fmt::Debug for News {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Message(server, arrived) => write!(f, "Message({server:?}, {arrived:?})"),
            Self::WentLive(person) => write!(f, "WentLive({person:?})"),
            Self::Direct(packet, _) => write!(f, "Direct({})", packet.sender),
            Self::Rules(id, _, news) => write!(f, "Rules({id}, {news:?})"),
            Self::Pending(name) => write!(f, "Pending({name})"),
            Self::Public(text, _) => write!(f, "Public({text})"),
            Self::Poll(id, _, question) => write!(f, "Poll({id}, {question})"),
            Self::ArchiveFailed(error) => write!(f, "ArchiveFailed({error})"),
        }
    }
}

/// Uma transmissão vista nas salas.
#[derive(Clone, Debug)]
pub struct LiveStream {
    pub person: Uuid,
    /// Todos os endereços em que ela atende.
    pub addresses: Vec<IpAddr>,
    /// O acesso do servidor, se ela for só para os membros dele.
    pub access: Option<String>,
}

fn watch_addresses(peer: &screenflow_room::room_state::RoomPeer) -> Vec<IpAddr> {
    let first = peer.watch_address();
    let mut addresses = vec![first];
    addresses.extend(peer.presence.live_addresses.iter().flatten().filter(|a| **a != first));
    addresses
}

/// O que este PC está transmitindo e assistindo, para a sala.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OnAir {
    pub live: bool,
    pub mode: StreamMode,
    /// "tela e áudio".
    pub summary: String,
    pub audio: bool,
    pub camera: bool,
    pub viewers: i32,
    pub via_server: bool,
    pub pin_required: bool,
    pub address: Option<IpAddr>,
    pub addresses: Vec<IpAddr>,
    pub watching: bool,
    /// A transmissão é só para os membros deste servidor (nas outras salas ela não aparece).
    pub only_for: Option<Uuid>,
    /// A imagem pequena do que está indo, para quem está na chamada e ainda não assiste.
    pub preview: Option<RoomBlobRef>,
}

/// O que falta fazer numa sala depois de ler todos os avisos dela.
#[derive(Default)]
struct After {
    refresh: bool,
    server: bool,
    channels: bool,
    rules: bool,
    live: Vec<Uuid>,
}

pub struct RoomService {
    self_id: Uuid,
    /// O volume da voz é o da sessão de som no Windows.
    pub(crate) system_mixer: bool,
    /// A sala da rede: todo mundo com o ScreenFlow aberto no Radmin, no Tailscale ou na mesma rede.
    pub(super) network: Server,
    /// Os servidores por rede, na ordem da lista.
    pub(super) spaces: Vec<Server>,
    /// O servidor aberto no chat (nada: a sala da rede).
    active: Option<Uuid>,
    /// A lista de servidores no disco.
    pub(super) list: SpaceStore,
    /// Quando a lista foi para o disco pela última vez.
    saved: Option<Instant>,
    pub(super) kit: Kit,
    pub(super) archive: super::archive::Archive,
    /// O nome que cada pessoa bloqueada tinha nesta sessão.
    pub(super) blocked_names: HashMap<Uuid, String>,
    signer: Arc<SpaceSigner>,
    /// O número da última sala aberta.
    serial: u64,
    /// Enquanto existe, a volta de 5 segundos roda.
    ticking: Option<Sender<()>>,
    /// Os PCs do Tailscale que as salas chamam direto agora.
    tailscale: Vec<IpAddr>,
    /// Quando chamar todo mundo de novo (a rede mudou).
    reconnect_at: Option<Instant>,
    pub(super) public: PublicServers,
    /// Quem já apareceu pedindo para entrar na sala privada.
    pending_seen: HashSet<Uuid>,
    polls_seen: HashSet<Uuid>,
    routes: Routes,
    pub(super) hub: Option<Arc<RoomHub>>,
    pub(super) sender: Sender<Event>,
    events: Receiver<Event>,
    pub(super) wake: Arc<dyn Fn() + Send + Sync>,
    /// As fotos e imagens deste PC (a mesma pasta da versão em C#).
    pub(super) blobs: Option<Arc<RoomBlobStore>>,
    faces: Faces,
    /// A prévia de cada transmissão que veio da rede: a velha é apagada quando chega a nova.
    previews: HashMap<Uuid, String>,
    /// Alguma foto mudou ou chegou.
    pub(super) photos_changed: bool,
    muted: bool,
    deafened: bool,
    /// O status que vale agora (o escolhido, ou Ausente por inatividade) e o programa que os outros veem.
    status: UserStatus,
    activity: Option<String>,
    /// Ligando o microfone para entrar na voz desta sala.
    joining: Option<u64>,
    /// Quando o último "está ao vivo" de cada pessoa saiu.
    live_noticed: HashMap<Uuid, Instant>,
    pub(super) changed: bool,
    on_air: OnAir,
    pins: Pins,
    /// Os arquivos que não chegaram.
    failed: Vec<String>,
}

impl RoomService {
    pub fn new(setup: RoomSetup, store: &mut SettingsStore) -> Self {
        let self_id = self_id(&store.current);
        let (sender, events) = channel();
        let mut faces = Faces::open(setup.data.join("fotos.txt"));
        let expired = faces.expire(crate::pictures::today());
        let keep = store.current.avatar_id.clone().into_iter().chain(faces.iter().map(|(_, photo)| photo.to_owned())).collect();
        let pins = Pins::open(setup.data.join("pins.json"));
        let signer = open_signer(store);
        let list = SpaceStore::open(setup.data.join("servers.json"));
        let spaces: Vec<Server> = list
            .spaces()
            .iter()
            .map(|info| Server::new(self_id, &store.current, Some(Space::new(info.clone(), signer.clone(), &setup.data))))
            .collect();
        let last = store.current.last_server_id;
        let active = spaces.iter().find(|server| server.id() == last).or(spaces.first()).and_then(Server::id);
        // As fotos vencidas saem do disco (menos a sua).
        if let Ok(blobs) = RoomBlobStore::new(setup.data.join("imagens")) {
            for photo in expired.iter().filter(|id| store.current.avatar_id.as_ref() != Some(*id)) {
                blobs.delete(photo);
            }
        }
        let mut service = Self {
            self_id,
            system_mixer: false,
            network: Server::new(self_id, &store.current, None),
            spaces,
            active,
            list,
            saved: None,
            archive: Default::default(),
            blocked_names: HashMap::new(),
            signer,
            serial: 0,
            ticking: None,
            tailscale: Vec::new(),
            reconnect_at: None,
            public: PublicServers::default(),
            pending_seen: HashSet::new(),
            polls_seen: HashSet::new(),
            routes: setup.routes.clone(),
            hub: None,
            sender,
            events,
            wake: setup.wake.clone(),
            blobs: open_blobs(&setup.data.join("imagens"), keep),
            kit: Kit {
                network: setup.network,
                version: setup.version,
                data: setup.data,
                stickers: setup.stickers,
                identity_key: setup.identity_key,
                speaker: setup.speaker,
                microphone: setup.microphone,
            },
            faces,
            previews: HashMap::new(),
            photos_changed: true,
            muted: store.current.voice_muted,
            deafened: false,
            status: store.current.status,
            activity: None,
            joining: None,
            live_noticed: HashMap::new(),
            changed: true,
            on_air: OnAir::default(),
            pins,
            failed: Vec::new(),
        };
        if service.kit.network != Network::Off {
            // O id deste PC na sala precisa continuar o mesmo nas próximas vezes.
            save(store, "o id deste PC na sala");
            service.start(store);
        }
        service
    }

    fn start(&mut self, store: &mut SettingsStore) {
        let port = if self.kit.network == Network::Real { u16::try_from(store.current.discovery_port).unwrap_or_default() } else { 0 };
        let hub = RoomHub::new(port);
        hub.start();
        hub.set_public_packet_handler(Some(public::reader(self.sender.clone())));
        self.hub = Some(hub);
        self.open_network(store);
        for index in 0..self.spaces.len() {
            self.open_space(store, index);
        }
        self.publish_routes();
        self.update_archive(&store.current);
        if self.kit.network == Network::Real {
            self.start_ticking();
        }
    }

    /// A cada 5 segundos os servidores conferem o que precisam, e a cada 30 a lista do Tailscale é lida.
    fn start_ticking(&mut self) {
        let (stop, stopped) = channel::<()>();
        let (sender, wake) = (self.sender.clone(), self.wake.clone());
        let run = move || {
            for tick in 0u32.. {
                // Sem a placa do Tailscale ligada, nem abre o programa dele.
                let look = tick % TAILSCALE_TICKS == 0;
                let on = look && local_networks::space_adapters(None).iter().any(|a| local_networks::kind_of(a) == local_networks::NetworkKind::Tailscale);
                let peers = look.then(|| if on { tailscale_cli::online_peers() } else { Vec::new() });
                if peers.is_some_and(|peers| sender.send(Event::Tailscale(peers)).is_err()) || stopped.recv_timeout(TICK_EVERY) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
                if sender.send(Event::Tick).is_err() {
                    return;
                }
                wake();
            }
        };
        if std::thread::Builder::new().name("servidores".into()).spawn(run).is_ok() {
            self.ticking = Some(stop);
        }
    }

    fn open_network(&mut self, store: &mut SettingsStore) {
        let options = self.options(&store.current, None);
        let room = Arc::new(NetworkRoom::new(options, self.local(&store.current)));
        open_room(&room, &store.current, self.muted, self.system_mixer);
        room.set_created_channels(&store.current.my_channels);
        // Quem está numa sala privada nunca cai na sala aberta da rede.
        if let Some(invite) = RoomInvite::parse(store.current.private_room_code.as_deref()) {
            let settings = &store.current;
            room.use_private_room(Some(&invite), settings.private_room_approved_only, Some(guids(&settings.private_room_approved)));
        }
        room.start();
        for address in store.current.room_peers.iter().filter_map(|peer| peer.parse::<IpAddr>().ok()) {
            room.add_manual_peer(address, None);
        }
        self.network.serial = self.serial;
        self.network.attach(room, store);
    }

    /// Abre um servidor da lista (não faz nada com ele desconectado, sem a chave ou com as salas fechadas).
    pub(super) fn open_space(&mut self, store: &mut SettingsStore, index: usize) {
        if self.hub.is_none() {
            return;
        }
        let Some(space) = self.spaces[index].space.as_mut().filter(|space| space.info.connected) else { return };
        let Some(secret) = space.info.secret.clone() else { return };
        // Os cargos e o dono abrem antes da sala: ela manda a certidão para quem chega.
        space.open_governance();
        let messages = space.open_history();
        let (peers, adapter) = (space.info.manual_peers.clone(), space.info.adapter.clone());
        let members = space.members.clone();
        let options = SpaceOptions {
            channels: space.table.clone(),
            tag: space.info.tag(),
            governance: space.governance.clone(),
            pinned_member_key: Some(Arc::new(move |id| super::space::lock(&members).key_of(id))),
        };
        let options = self.options(&store.current, Some((options, adapter)));
        let room = Arc::new(NetworkRoom::new(options, self.local(&store.current)));
        open_room(&room, &store.current, self.muted, self.system_mixer);
        room.use_space_key(&secret);
        room.set_control_signer(Some(self.signer.clone()));
        room.set_poll_signer(Some(self.signer.clone()));
        room.preload(messages.iter().cloned());
        room.start();
        let direct = space_adapter_is_direct(&self.spaces[index]);
        for (address, port) in peers.iter().filter_map(|peer| split_peer(peer)).filter(|_| direct) {
            room.add_manual_peer(address, port);
        }
        let server = &mut self.spaces[index];
        server.serial = self.serial;
        server.show_history(&store.current, messages);
        server.attach(room, store);
        self.call_tailscale(index);
        self.changed = true;
    }

    /// O Tailscale não repassa broadcast: chama direto os PCs dele, se a rede do servidor inclui o Tailscale.
    fn call_tailscale(&self, index: usize) {
        let server = &self.spaces[index];
        let Some((room, space)) = server.room().zip(server.space()) else { return };
        if uses_tailscale(space.info.adapter.as_deref()) {
            for address in &self.tailscale {
                room.add_manual_peer(*address, None);
            }
        }
    }

    /// Chegou a lista nova dos PCs do Tailscale. Quem saiu dela deixa de ser chamado, menos quem foi digitado.
    fn tailscale_changed(&mut self, settings: &AppSettings, peers: Vec<IpAddr>) {
        let gone: Vec<IpAddr> = self.tailscale.iter().filter(|a| !peers.contains(a)).copied().collect();
        self.tailscale = peers;
        for address in gone {
            for server in self.servers() {
                let typed = match server.space() {
                    Some(space) => space.info.manual_peers.iter().any(|peer| split_peer(peer).is_some_and(|(a, _)| a == address)),
                    None => settings.room_peers.iter().any(|peer| peer.parse() == Ok(address)),
                };
                if let Some(room) = server.room().filter(|_| !typed) {
                    room.remove_manual_peer(address);
                }
            }
        }
        // Pelo servidor ScreenFlow não precisa.
        if let Some(room) = self.network.room().filter(|room| !room.via_server()) {
            for address in &self.tailscale {
                room.add_manual_peer(*address, None);
            }
        }
        for index in 0..self.spaces.len() {
            self.call_tailscale(index);
        }
    }

    /// A sala da rede passou a ir pelo servidor (não precisa chamar os PCs do Tailscale) ou voltou a ir direto.
    pub(super) fn tailscale_through_server(&self, settings: &AppSettings, on: bool) {
        let Some(room) = self.network.room() else { return };
        for address in &self.tailscale {
            if !on {
                room.add_manual_peer(*address, None);
            } else if !settings.room_peers.iter().any(|peer| peer.parse() == Ok(*address)) {
                room.remove_manual_peer(*address);
            }
        }
    }

    /// Alguém que está numa das salas agora (a aberta no chat primeiro).
    pub fn person(&self, id: Uuid) -> Option<&Person> {
        let mut found = self.servers().filter_map(|server| server.person(id));
        let first = found.next()?;
        // Quem está em dois servidores só aparece ao vivo naquele por onde transmite: esse vale mais.
        Some(if first.live { first } else { found.find(|person| person.live).unwrap_or(first) })
    }

    /// As salas por onde o chat privado manda: a do chat primeiro.
    pub(super) fn publish_routes(&self) {
        self.routes.set(self.servers().filter_map(|server| server.room().cloned()).collect());
    }

    /// Todas as salas, a aberta no chat primeiro.
    pub fn servers(&self) -> impl Iterator<Item = &Server> {
        let active = self.active;
        let all = || std::iter::once(&self.network).chain(&self.spaces);
        all().filter(move |server| server.id() == active).chain(all().filter(move |server| server.id() != active))
    }

    fn servers_mut(&mut self) -> impl Iterator<Item = &mut Server> {
        std::iter::once(&mut self.network).chain(&mut self.spaces)
    }

    /// Os servidores por rede, na ordem da lista.
    pub fn spaces(&self) -> &[Server] {
        &self.spaces
    }

    /// Os servidores com a chave aberta: dá para transmitir só para quem está neles.
    pub fn scopes(&self) -> impl Iterator<Item = &Server> {
        self.spaces.iter().filter(|server| server.space().is_some_and(|space| space.info.secret.is_some()))
    }

    pub fn server(&self, id: Option<Uuid>) -> Option<&Server> {
        self.servers().find(|server| server.id() == id)
    }

    /// Para mexer num servidor. Conta como mudança: a tela é preenchida de novo.
    pub fn server_mut(&mut self, id: Option<Uuid>) -> Option<&mut Server> {
        self.changed = true;
        self.servers_mut().find(|server| server.id() == id)
    }

    /// (2.0.3) De quem é cada chave, pelo que os servidores guardaram (a fixada da primeira vez, nunca uma trocada). Serve
    /// ao controle remoto pelo servidor de transmissões: quem transmite reconhece quem pede, e quem assiste, quem transmite.
    pub fn known_people(&self) -> KnownPeople {
        KnownPeople(self.servers().filter_map(|server| server.space.as_ref().map(|space| space.members.clone())).collect())
    }

    /// A chave com que este PC assina (a dos servidores e a da identidade de quem transmite).
    pub fn signer(&self) -> Arc<SpaceSigner> {
        self.signer.clone()
    }

    pub(super) fn new_space(&self, settings: &AppSettings, info: screenflow_room::spaces::RoomSpace) -> Server {
        Server::new(self.self_id, settings, Some(Space::new(info, self.signer.clone(), &self.kit.data)))
    }

    /// Mostra um servidor no chat (nada: a sala da rede).
    pub fn show_server(&mut self, store: &mut SettingsStore, id: Option<Uuid>, front: bool) {
        if self.active == id || self.server(id).is_none() {
            return;
        }
        self.active = id;
        if store.current.last_server_id != id {
            store.current.last_server_id = id;
            save(store, "o servidor aberto");
        }
        if front {
            self.active_mut().mark_read();
        }
        self.publish_routes();
        self.changed = true;
    }

    /// Como uma sala abre. Cada abertura tem um número novo, que vai junto de tudo o que ela avisa.
    fn options(&mut self, settings: &AppSettings, space: Option<(SpaceOptions, Option<String>)>) -> RoomOptions {
        self.serial += 1;
        let serial = self.serial;
        let kit = &self.kit;
        let port = if kit.network == Network::Real { u16::try_from(settings.discovery_port).unwrap_or_default() } else { 0 };
        let mut options = RoomOptions::new(self.self_id, port);
        options.hub = self.hub.clone();
        options.version = kit.version.clone();
        options.identity_key = kit.identity_key.clone();
        options.signing_key = Some(self.signer.public_key_text());
        options.voice_output = kit.speaker.clone();
        options.microphone = kit.microphone.clone();
        if let Some((space, adapter)) = space {
            options.space = Some(space);
            options.relay_only = adapter.as_deref() == Some(local_networks::RELAY_ONLY);
            options.broadcast_targets = Arc::new(move || local_networks::space_broadcasts(adapter.as_deref()));
        }
        if kit.network == Network::Loopback {
            options.broadcast_targets = Arc::new(Vec::new);
            options.is_local_network = Arc::new(|_| true);
        }
        let (blobs, stickers) = (self.blobs.clone(), kit.stickers.clone());
        // Uma figurinha que já está na biblioteca não é baixada de novo (o arquivo é o mesmo, conferido pelo hash).
        options.has_blob = Some(Arc::new(move |id| blobs.as_ref().is_some_and(|b| b.has(id)) || stickers.has(id)));
        // Quem pede um arquivo que este PC tem (a sua foto, uma imagem do chat) recebe daqui.
        let blobs = self.blobs.clone();
        options.blob_source = Some(Arc::new(move |id| blobs.as_ref()?.get(id).map(|data| data.to_vec())));
        let (blobs, sender, wake) = (self.blobs.clone(), self.sender.clone(), self.wake.clone());
        options.events = Some(Arc::new(move |event| {
            // O arquivo vai para o disco já aqui, na thread da rede; a tela só fica sabendo qual chegou.
            let event = match event {
                RoomEvent::BlobReceived(id, data) => {
                    if let Some(blobs) = &blobs {
                        blobs.save(&id, data);
                    }
                    RoomEvent::BlobReceived(id, Vec::new())
                }
                other => other,
            };
            if sender.send(Event::Room(serial, Box::new(event))).is_ok() {
                wake();
            }
        }));
        options
    }

    /// O que este PC mostra para a sala.
    fn local(&self, settings: &AppSettings) -> RoomLocalState {
        let mut local = RoomLocalState::new(settings.device_name.clone());
        self.write_profile(settings, &mut local);
        local
    }

    /// O nome, a foto e o status vêm sempre das configurações.
    fn write_profile(&self, settings: &AppSettings, local: &mut RoomLocalState) {
        local.name = settings.device_name.clone();
        local.avatar = settings.avatar_id.as_ref().and_then(|id| {
            let size = self.blobs.as_ref()?.size_of(id).filter(|size| *size <= MAX_AVATAR_BYTES)?;
            Some(RoomBlobRef { id: id.clone(), size })
        });
        local.status = self.status;
        local.activity = self.activity.clone();
        let on_air = &self.on_air;
        local.live = on_air.live;
        local.live_mode = on_air.mode;
        local.live_audio = on_air.audio;
        local.live_camera = on_air.camera;
        local.live_via_server = on_air.via_server;
        local.viewers = on_air.viewers;
        local.pin_required = on_air.pin_required;
        local.live_address = on_air.address;
        local.live_addresses.clone_from(&on_air.addresses);
        local.watching = on_air.watching;
        local.live_preview.clone_from(&on_air.preview);
        local.control_port = settings.control_port;
        local.custom_status = Some(status::clean_custom(settings.custom_status.as_deref())).filter(|text| !text.is_empty());
    }

    /// O que você está transmitindo e assistindo, para a sala inteira ver.
    pub fn set_on_air(&mut self, settings: &AppSettings, on_air: OnAir) {
        if self.on_air == on_air {
            return;
        }
        self.on_air = on_air;
        self.announce(settings);
        self.changed = true;
    }

    pub fn on_air(&self) -> &OnAir {
        &self.on_air
    }

    /// Avisa que saiu e fecha as salas e a porta.
    pub fn stop(&mut self, settings: &AppSettings) {
        self.ticking = None;
        if let Some(hub) = &self.hub {
            hub.set_public_packet_handler(None);
        }
        self.save_spaces();
        self.close_archive();
        for server in self.servers_mut() {
            server.stop(settings);
        }
        self.publish_routes();
        if let Some(hub) = self.hub.take() {
            hub.dispose();
        }
        self.changed = true;
    }

    // ───────────────────────── O que a tela mostra ─────────────────────────

    pub fn self_id(&self) -> Uuid {
        self.self_id
    }

    /// O servidor aberto no chat.
    pub fn active(&self) -> &Server {
        self.server(self.active).unwrap_or(&self.network)
    }

    /// O servidor em que você está na voz (ou entrando nela).
    pub fn voice_server(&self) -> Option<&Server> {
        self.servers().find(|server| server.in_voice() || self.joining == Some(server.serial))
    }

    /// O servidor da chamada na tela: o da voz ou, fora dela, o aberto.
    pub fn call_server(&self) -> &Server {
        self.voice_server().unwrap_or_else(|| self.active())
    }

    /// Para mudar os canais do servidor aberto. Conta como mudança: a tela é preenchida de novo.
    pub fn active_mut(&mut self) -> &mut Server {
        self.changed = true;
        let active = self.active;
        self.spaces.iter_mut().find(|server| server.id() == active).unwrap_or(&mut self.network)
    }

    /// As transmissões anunciadas nas redes deste PC.
    pub fn hosts(&self) -> Vec<DiscoveryAnnouncement> {
        let mut hosts: Vec<DiscoveryAnnouncement> = Vec::new();
        for host in self.servers().filter_map(|server| server.room()).flat_map(|room| room.hosts()) {
            if !hosts.iter().any(|h| h.key() == host.announcement.key()) {
                hosts.push(host.announcement);
            }
        }
        hosts.sort_by(|a, b| super::rows::by_name(&a.host_name, &b.host_name));
        hosts
    }

    /// De quem é a transmissão neste endereço (a que é só para membros primeiro: ela precisa do acesso do servidor).
    pub fn live_stream_at(&self, host: &str) -> Option<LiveStream> {
        let address: IpAddr = host.parse().ok()?;
        let found = |members: bool| {
            self.servers().filter_map(|server| server.room().map(|room| (server, room))).find_map(|(server, room)| {
                room.peers().into_iter().filter(|peer| peer.presence.live()).find_map(|peer| {
                    let only_members = server.is_space() && peer.presence.members_only();
                    let addresses = watch_addresses(&peer);
                    (only_members == members && addresses.contains(&address)).then(|| LiveStream {
                        person: peer.id,
                        addresses,
                        access: only_members.then(|| server.stream_access(peer.id)).flatten(),
                    })
                })
            })
        };
        found(true).or_else(|| found(false))
    }

    /// O acesso do servidor de quem transmite só para membros (a chave que abre os quadros).
    pub fn live_access(&self, person: Uuid) -> Option<String> {
        self.servers().filter(|server| server.is_space()).find_map(|server| {
            let only_members = server.room()?.peers().iter().any(|peer| peer.id == person && peer.presence.live() && peer.presence.members_only());
            only_members.then(|| server.stream_access(person)).flatten()
        })
    }

    /// A porta em que as salas estão (nada com a rede desligada).
    pub fn port(&self) -> Option<u16> {
        self.hub.as_ref().map(|hub| hub.port())
    }

    /// Algo que aparece na tela mudou desde a última vez que isto foi perguntado.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Trata o que a rede avisou. `front`: o chat está aberto na frente de quem usa.
    pub fn poll(&mut self, store: &mut SettingsStore, front: bool) -> Vec<News> {
        let mut news = Vec::new();
        let mut after: HashMap<u64, After> = HashMap::new();
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Room(serial, event) => self.room_event(store, front, serial, *event, &mut after, &mut news),
                Event::Tick => {
                    for server in &mut self.spaces {
                        self.changed |= server.space_tick();
                        if let Some(blobs) = &self.blobs {
                            server.fetch_images(blobs);
                        }
                    }
                    self.public_tick(&mut news);
                }
                Event::Public(data, from) => self.public_packet(store, &data, from, &mut news),
                Event::Tailscale(peers) => self.tailscale_changed(&store.current, peers),
                Event::Archive(turn, opened) => self.archive_opened(&store.current, turn, opened),
                Event::ArchiveFailed(turn, error) => {
                    if self.archive_failed(turn, &error) {
                        news.push(News::ArchiveFailed(error));
                    }
                }
            }
        }
        for (serial, after) in after {
            let blobs = self.blobs.clone();
            let live = after.live.clone();
            let Some(server) = self.by_serial(serial) else { continue };
            if after.server {
                server.server_changed(&store.current);
                // Fora do servidor a sala da rede volta a chamar os PCs do Tailscale.
                if serial == self.network.serial {
                    let via = self.network.via_server();
                    self.tailscale_through_server(&store.current, via);
                }
            }
            let Some(server) = self.by_serial(serial) else { continue };
            if after.channels {
                server.space_channels_changed(store);
            } else if after.refresh {
                server.refresh(&store.current);
            }
            if after.rules {
                let found = server.governance_changed();
                if let Some(blobs) = &blobs {
                    server.fetch_images(blobs);
                }
                server.refresh(&store.current);
                let (id, name) = (server.id().unwrap_or_default(), server.title().to_owned());
                news.extend(found.into_iter().map(|item| News::Rules(id, name.clone(), item)));
                self.photos_changed = true;
            }
            self.look_at_photos(serial);
            self.live_news(serial, live, &mut news);
        }
        let now = Instant::now();
        if self.reconnect_at.is_some_and(|at| now >= at) {
            self.reconnect_at = None;
            for room in self.spaces.iter().filter_map(|server| server.room()) {
                room.reconnect();
            }
        }
        if self.saved.is_none_or(|at| now - at >= SAVE_EVERY) {
            self.save_spaces();
        }
        news
    }

    fn by_serial(&mut self, serial: u64) -> Option<&mut Server> {
        self.servers_mut().find(|server| server.serial == serial && server.room.is_some())
    }

    fn room_event(&mut self, store: &mut SettingsStore, front: bool, serial: u64, event: RoomEvent, after: &mut HashMap<u64, After>, news: &mut Vec<News>) {
        let active = self.active;
        // O que é da sala da rede vai também para o chat guardado.
        if serial == self.network.serial && self.network.room.is_some() {
            match &event {
                RoomEvent::MessageReceived(message) => self.archive_message(message),
                RoomEvent::MessageDeleted(author, id) => self.archive_deletion(*author, *id),
                RoomEvent::MessageEdited(message) => self.archive_edit(message),
                RoomEvent::BlobReceived(id, _) => self.archive_blob(id),
                _ => {}
            }
        }
        // De uma sala que já fechou: não conta mais.
        let Some(server) = self.by_serial(serial) else { return };
        let after = after.entry(serial).or_default();
        match event {
            RoomEvent::PeersChanged
            | RoomEvent::PeerJoined(_)
            | RoomEvent::PeerLeft(_)
            | RoomEvent::PeerJoinedVoice(_)
            | RoomEvent::PeerLeftVoice(_)
            | RoomEvent::VoiceChanged
            | RoomEvent::StageChanged => after.refresh = true,
            RoomEvent::PeerWentLive(peer) => {
                after.refresh = true;
                after.live.push(peer.id);
            }
            RoomEvent::ServerChanged => after.server = true,
            RoomEvent::SpaceChannelsChanged => after.channels = true,
            RoomEvent::GovernanceChanged => after.rules = true,
            RoomEvent::MessageReceived(message) => {
                let front = front && server.id() == active;
                let from = server.id().map(|id| (id, server.title().to_owned()));
                news.extend(server.receive(&store.current, message, front).map(|arrived| News::Message(from, Box::new(arrived))));
            }
            RoomEvent::MessageDeleted(author, id) => server.remove_message(author, id),
            RoomEvent::MessageEdited(message) => server.replace_message(&message),
            RoomEvent::DirectReceived(packet) => news.extend(server.room().cloned().map(|room| News::Direct(Box::new(packet), room))),
            RoomEvent::BlobReceived(..) => self.photos_changed = true,
            RoomEvent::KeyChanged(invite) => {
                store.current.private_room_code = Some(invite.to_code());
                save(store, "a chave nova da sala privada");
            }
            RoomEvent::PendingChanged => {
                let pending = server.room().map(|room| room.pending()).unwrap_or_default();
                self.pending_seen.retain(|id| pending.contains_key(id));
                for (id, name) in pending {
                    if self.pending_seen.insert(id) {
                        news.push(News::Pending(name));
                    }
                }
            }
            RoomEvent::PollsChanged => {
                let (me, now) = (server.self_id, screenflow_room::net_time::NetTime::now().to_unix_ms());
                let polls = server.room().map(|room| room.admin_polls()).unwrap_or_default();
                let ask = |poll: &screenflow_room::polls::AdminPoll| {
                    let card = super::polls::admin_card(server, poll, me, now);
                    (card.can_vote && poll.initiator != me).then(|| News::Poll(poll.id, server.title().to_owned(), card.title))
                };
                let asked: Vec<_> = polls.iter().map(|poll| (poll.id, ask(poll))).collect();
                for (id, ask) in asked {
                    if self.polls_seen.insert(id) {
                        news.extend(ask);
                    }
                }
            }
            // As telas leem direto da sala o que falta: reações, quem está digitando e as transmissões por perto.
            RoomEvent::ReactionsChanged(..) | RoomEvent::TypingChanged | RoomEvent::HostsChanged => {}
            RoomEvent::BlobFailed(id) => self.failed.push(id),
        }
        self.changed = true;
    }

    /// Quem começou a transmitir (sem repetir a mesma pessoa vista em duas salas).
    fn live_news(&mut self, serial: u64, live: Vec<Uuid>, news: &mut Vec<News>) {
        let now = Instant::now();
        for id in live {
            // Só avisa de quem transmite dentro de um servidor em que você está.
            if self.live_access(id).is_none() {
                continue;
            }
            let recent = self.live_noticed.get(&id).is_some_and(|last| now - *last < LIVE_NOTICE_EVERY);
            let person = self.by_serial(serial).and_then(|server| server.person(id)).filter(|p| p.live && !recent).cloned();
            if let Some(person) = person {
                self.live_noticed.insert(id, now);
                news.push(News::WentLive(Box::new(person)));
            }
        }
    }

    /// Guarda no disco os servidores em que algo mudou.
    pub(super) fn save_spaces(&mut self) {
        let mut any = false;
        for space in self.spaces.iter_mut().filter_map(|server| server.space.as_mut()).filter(|space| space.is_dirty()) {
            let info = space.export();
            if let Some(slot) = self.list.find_mut(info.id) {
                *slot = info;
                any = true;
            }
        }
        if any {
            self.saved = Some(Instant::now());
            if !self.list.save() {
                log::warn("A lista de servidores não foi guardada neste PC.");
            }
        }
    }

    // ───────────────────────── Fotos ─────────────────────────

    /// Lembra a foto de cada pessoa da sala e baixa as que faltam (da própria pessoa; depois, de quem tiver).
    fn look_at_photos(&mut self, serial: u64) {
        let Some(room) = self.by_serial(serial).and_then(|server| server.room().cloned()) else { return };
        let Some(blobs) = &self.blobs else { return };
        let peers = room.peers();
        let (mut changed, mut seen) = (false, false);
        for peer in &peers {
            let preview = peer.presence.live_preview.as_ref().filter(|_| peer.presence.live()).map(|p| p.id.as_str());
            let known = self.previews.get(&peer.id).map(String::as_str);
            if known != preview {
                if let Some(old) = self.previews.remove(&peer.id) {
                    blobs.delete(&old);
                }
                // Um arquivo que já estava aqui (uma foto, uma imagem do chat) não é da prévia: não é apagado depois.
                if let Some(preview) = preview.filter(|id| !blobs.has(id)) {
                    self.previews.insert(peer.id, preview.to_owned());
                }
            }
            let photo = peer.presence.avatar.as_ref();
            changed |= self.faces.remember(peer.id, photo.map(|p| p.id.as_str()));
            seen |= self.faces.saw(peer.id, crate::pictures::today());
            if let Some(photo) = photo.filter(|p| !blobs.has(&p.id)) {
                let sources: Vec<Uuid> = std::iter::once(peer.id).chain(peers.iter().map(|p| p.id).filter(|id| *id != peer.id)).collect();
                room.fetch_blob(photo, &sources);
            }
        }
        if changed || seen {
            self.faces.save();
        }
        if changed {
            self.photos_changed = true;
        }
    }

    /// O arquivo da foto de alguém, mesmo fora da sala.
    pub fn photo_of(&self, person: Uuid) -> Option<String> {
        self.faces.iter().find(|(id, _)| *id == person).map(|(_, photo)| photo.to_owned())
    }

    /// A foto de cada pessoa (e a sua), se algo mudou desde a última vez.
    pub fn take_photos(&mut self, settings: &AppSettings) -> Option<Vec<(Option<Uuid>, String)>> {
        std::mem::take(&mut self.photos_changed).then(|| {
            let others = self.faces.iter().map(|(id, photo)| (Some(id), photo.to_owned()));
            let mine = settings.avatar_id.iter().flat_map(|photo| [(None, photo.clone()), (Some(self.self_id), photo.clone())]);
            // A foto de cada servidor entra pelo id dele.
            let servers = self.spaces.iter().filter_map(|server| {
                let icon = server.rules()?.profile.as_ref()?.icon.as_ref()?;
                Some((server.id(), icon.id.clone()))
            });
            others.filter(|(id, _)| *id != Some(self.self_id)).chain(mine).chain(servers).collect()
        })
    }

    /// Um arquivo da pasta das imagens (uma foto, uma imagem do chat).
    pub fn pins(&self) -> &Pins {
        &self.pins
    }

    /// Fixa ou solta uma mensagem, só para você. Devolve se ficou fixada.
    pub fn toggle_pin(&mut self, author: Uuid, id: u64) -> bool {
        self.changed = true;
        self.pins.toggle(author, id)
    }

    /// Os arquivos que não chegaram desde a última vez.
    pub fn take_failed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.failed)
    }

    pub fn blobs(&self) -> Option<Arc<RoomBlobStore>> {
        self.blobs.clone()
    }

    pub fn blob(&self, id: &str) -> Option<Arc<Vec<u8>>> {
        self.blobs.as_ref()?.get(id)
    }

    /// Troca a sua foto (nada: tira) e avisa as salas.
    pub fn set_photo(&mut self, store: &mut SettingsStore, photo: Option<Vec<u8>>) -> Result<(), String> {
        let id = match photo {
            Some(data) => {
                Some(self.blobs.as_ref().and_then(|blobs| blobs.put(data)).ok_or("Não deu para guardar a foto neste PC.")?)
            }
            None => None,
        };
        store.current.avatar_id = id;
        save(store, "a sua foto");
        self.photos_changed = true;
        self.announce(&store.current);
        self.changed = true;
        Ok(())
    }

    // ───────────────────────── Presença ─────────────────────────

    /// O status que vale agora.
    pub fn status(&self) -> UserStatus {
        self.status
    }

    /// O status e a atividade mudaram: as salas ficam sabendo na hora.
    pub fn set_presence(&mut self, settings: &AppSettings, status: UserStatus, activity: Option<String>) {
        if self.status == status && self.activity == activity {
            return;
        }
        self.status = status;
        self.activity = activity;
        self.announce(settings);
        self.changed = true;
    }

    /// Anuncia o que mudou no seu perfil.
    fn announce(&self, settings: &AppSettings) {
        for server in self.servers() {
            let Some(room) = server.room() else { continue };
            let before = room.local();
            let mut local = before.clone();
            self.write_profile(settings, &mut local);
            if let Some(only) = self.on_air.only_for {
                // Só para membros: nas outras salas, você não está ao vivo.
                if server.id() == Some(only) { local.members_only = true } else { hide_live(&mut local) }
            } else {
                local.members_only = false;
            }
            if local != before {
                room.update_local(local);
            }
        }
    }

    // ───────────────────────── Voz ─────────────────────────

    pub fn in_voice(&self) -> bool {
        self.servers().any(Server::in_voice)
    }

    /// Ligando o microfone para entrar na voz.
    pub fn joining(&self) -> bool {
        self.joining.is_some()
    }

    /// O nome do canal de voz em que você está, como ele aparece.
    pub fn voice_name(&self) -> Option<String> {
        let server = self.voice_server()?;
        let channel = server.voice_channel()?;
        Some(if call::is_call_channel(Some(&channel)) { "chamada privada".into() } else { server.voice_name(&channel) })
    }

    /// O programa que os outros veem você usando.
    pub fn activity(&self) -> Option<&str> {
        self.activity.as_deref()
    }

    /// Bloqueia (ou desbloqueia) alguém só para você: nada dessa pessoa chega mais.
    pub fn set_blocked(&mut self, store: &mut SettingsStore, id: Uuid, blocked: bool) {
        if let Some(person) = self.person(id) {
            let name = person.name.clone();
            self.blocked_names.insert(id, name);
        }
        let key = id.simple().to_string();
        let list = &mut store.current.blocked_peers;
        list.retain(|peer| *peer != key);
        if blocked {
            list.push(key);
        }
        save(store, "quem está bloqueado");
        for room in self.servers().filter_map(|server| server.room()) {
            room.set_blocked(id, blocked);
        }
        self.changed = true;
    }

    /// O canal de voz em que você está.
    pub fn voice_channel(&self) -> Option<String> {
        self.voice_server()?.voice_channel()
    }

    /// A linha da voz na dica do ícone perto do relógio.
    pub fn voice_line(&self) -> String {
        let name = self.voice_name().unwrap_or_default();
        let others = self.call_server().voice_channels().iter().find(|row| row.current).map_or(0, |row| row.members.len().saturating_sub(1));
        let who = match others {
            0 => " (só você)".to_owned(),
            1 => ", com 1 pessoa".into(),
            n => format!(", com {n} pessoas"),
        };
        let sound = if self.deafened {
            " · sem som"
        } else if self.muted {
            " · mudo"
        } else {
            ""
        };
        format!("Na voz: {name}{who}{sound}")
    }

    /// Prepara a entrada num canal de voz de um servidor (nada: a sala da rede): guarda o canal e devolve o que falta fazer
    /// fora da thread da tela ([`Self::joined`] diz como acabou). Já na voz dele, só troca de canal.
    pub fn join(&mut self, store: &mut SettingsStore, id: Option<Uuid>, channel: &str) -> Result<Option<Join>, String> {
        let clean = channels::clean_name(channels::RoomChannelKind::Voice, Some(channel));
        let name = if clean.is_empty() { channels::DEFAULT_VOICE_NAME.to_owned() } else { clean };
        let Some(server) = self.server_mut(id) else { return Err("Esse servidor não está mais na lista.".into()) };
        // O canal de uma chamada privada não vira "o último canal de voz".
        if !call::is_call_channel(Some(&name)) {
            let last = (!channels::is_default_voice(Some(&name))).then(|| name.clone());
            if server.is_space() {
                server.remember_voice(last);
            } else if store.current.last_voice_channel != last {
                store.current.last_voice_channel = last;
                save(store, "o último canal de voz");
            }
        }
        let serial = server.serial;
        let Some(room) = server.room().filter(|room| room.is_running()).cloned() else {
            return Err(server.error().unwrap_or_else(|| "A sala está desligada.".into()));
        };
        if room.in_voice() {
            room.move_voice(Some(&name));
            return Ok(None);
        }
        if self.joining.is_some() {
            return Ok(None);
        }
        self.joining = Some(serial);
        let leave = self.servers().filter_map(|server| server.room()).filter(|other| other.in_voice()).cloned().collect();
        Ok(Some(Join { room, channel: name, leave }))
    }

    /// A entrada na voz acabou (bem ou mal).
    /// Sai e volta para o mesmo canal: é assim que o microfone escolhido agora entra no lugar do outro.
    pub fn rejoin(&mut self) -> Option<Join> {
        if self.joining.is_some() {
            return None;
        }
        let server = self.servers().find(|server| server.in_voice())?;
        let (serial, room, channel) = (server.serial, server.room()?.clone(), server.voice_channel()?);
        self.joining = Some(serial);
        Some(Join { leave: vec![room.clone()], room, channel })
    }

    pub fn joined(&mut self) {
        self.joining = None;
        self.changed = true;
    }

    /// A sala em que você está na voz.
    pub fn voice_room(&self) -> Option<Arc<NetworkRoom>> {
        self.servers().filter_map(|server| server.room()).find(|room| room.in_voice()).cloned()
    }

    /// Quem está falando agora no seu canal. Devolve se mudou.
    pub fn update_speaking(&mut self) -> bool {
        let changed = self.servers_mut().filter(|server| server.in_voice()).fold(false, |changed, server| server.update_speaking() | changed);
        self.changed |= changed;
        changed
    }

    /// O volume de alguém só para você (0 = silenciada, 1 = normal, até 2). Vale na hora e nas próximas vezes.
    pub fn set_peer_volume(&mut self, store: &mut SettingsStore, id: Uuid, volume: f64) {
        let volume = (volume.clamp(0.0, 2.0) * 100.0).round() / 100.0;
        let key = id.simple().to_string();
        let volumes = &mut store.current.peer_volumes;
        volumes.retain(|(peer, _)| *peer != key);
        if (volume - 1.0).abs() > 0.001 {
            volumes.push((key, volume));
        }
        save(store, "o volume da pessoa");
        for server in self.servers_mut() {
            if let Some(room) = server.room() {
                room.set_peer_volume(id, volume as f32);
            }
            server.refresh(&store.current);
        }
        self.changed = true;
    }

    /// Os volumes do mixer mudaram.
    pub fn mixer_changed(&self, settings: &AppSettings) {
        for room in self.servers().filter_map(|server| server.room()) {
            mixer_gains(room, settings, self.system_mixer);
        }
    }

    pub fn deafened(&self) -> bool {
        self.deafened
    }

    /// O botão do microfone mostra cortado também com o fone cortado.
    /// Algo que a tela mostra mudou: ela é preenchida de novo.
    pub fn touch(&mut self) {
        self.changed = true;
    }

    pub fn microphone_off(&self) -> bool {
        self.muted || self.deafened
    }

    /// Liga ou desliga o microfone. Ligar com o fone cortado religa os dois.
    pub fn set_muted(&mut self, store: &mut SettingsStore, muted: bool) {
        self.muted = muted;
        self.deafened &= muted;
        store.current.voice_muted = muted;
        save(store, "o microfone");
        self.apply_voice_state(store);
    }

    /// Corta o som de todo mundo (e o seu microfone). Religar volta o microfone como estava.
    pub fn set_deafened(&mut self, store: &mut SettingsStore, deafened: bool) {
        self.deafened = deafened;
        self.apply_voice_state(store);
    }

    /// O botão do microfone: com o som cortado, religa o som (e o microfone volta como estava).
    pub fn toggle_microphone(&mut self, store: &mut SettingsStore) {
        if self.deafened { self.set_deafened(store, false) } else { self.set_muted(store, !self.muted) }
    }

    fn apply_voice_state(&mut self, store: &SettingsStore) {
        let (muted, deafened) = (self.muted, self.deafened);
        for server in self.servers_mut() {
            if let Some(room) = server.room() {
                room.set_voice_state(muted, deafened);
            }
            server.refresh(&store.current);
        }
        self.changed = true;
    }

    // ───────────────────────── Configurações ─────────────────────────

    /// As configurações foram gravadas: o nome, a foto, o status, a voz e os canais valem na hora.
    pub fn settings_saved(&mut self, settings: &AppSettings) {
        for room in self.servers().filter_map(|server| server.room()) {
            voice_settings(room, settings, self.system_mixer);
        }
        if let Some(room) = self.network.room() {
            room.set_created_channels(&settings.my_channels);
        }
        self.update_archive(settings);
        self.announce(settings);
        for server in self.servers_mut() {
            server.refresh(settings);
        }
        self.changed = true;
    }

    /// As redes deste PC mudaram: as salas se anunciam de novo na hora.
    pub fn network_changed(&mut self) {
        if let Some(room) = self.network.room() {
            room.announce_now();
        }
        self.reconnect_at = Some(Instant::now() + RECONNECT_AFTER);
        self.changed = true;
    }

    /// Chama um PC pelo IP (uma rede que não repassa os anúncios) no servidor aberto.
    pub fn add_peer(&mut self, store: &mut SettingsStore, address: &str) -> Result<(), String> {
        const BAD: &str = "Digite um IP válido, por exemplo 26.12.34.56.";
        let server = self.active_mut();
        if let Some(space) = &mut server.space {
            let clean = clean_peer(Some(address)).ok_or(BAD)?;
            let (address, port) = split_peer(&clean).ok_or(BAD)?;
            if !space.info.manual_peers.contains(&clean) {
                space.info.manual_peers.insert(0, clean);
                space.info.manual_peers.truncate(screenflow_room::spaces::MAX_MANUAL_PEERS);
                space.mark_dirty();
            }
            if let Some(room) = server.room() {
                room.add_manual_peer(address, port);
            }
            return Ok(());
        }
        let address: IpAddr = text::trim(address).parse().map_err(|_| BAD.to_owned())?;
        let typed = address.to_string();
        if !store.current.room_peers.contains(&typed) {
            store.current.room_peers.insert(0, typed);
            save(store, "o PC adicionado pelo IP");
        }
        if let Some(room) = self.network.room() {
            room.add_manual_peer(address, None);
        }
        Ok(())
    }
}

/// Tira a transmissão do que uma sala vê.
fn hide_live(local: &mut RoomLocalState) {
    local.live = false;
    local.live_audio = false;
    local.live_camera = false;
    local.live_via_server = false;
    local.viewers = 0;
    local.pin_required = false;
    local.live_address = None;
    local.live_addresses.clear();
    local.live_preview = None;
    local.members_only = false;
}

fn space_adapter_is_direct(server: &Server) -> bool {
    server.space().is_none_or(|space| space.info.adapter.as_deref() != Some(local_networks::RELAY_ONLY))
}

/// A rede de um servidor inclui o Tailscale: a automática, todas ou a placa dele.
fn uses_tailscale(adapter: Option<&str>) -> bool {
    matches!(adapter, None | Some("*"))
        || local_networks::space_adapters(adapter).iter().any(|a| local_networks::kind_of(a) == local_networks::NetworkKind::Tailscale)
}

/// "26.1.2.3" ou "26.1.2.3:47802".
fn split_peer(peer: &str) -> Option<(IpAddr, Option<u16>)> {
    let clean = clean_peer(Some(peer))?;
    match clean.rsplit_once(':') {
        Some((address, port)) => Some((parse_ipv4(address)?.into(), port.parse().ok())),
        None => Some((parse_ipv4(&clean)?.into(), None)),
    }
}

/// A chave de assinatura guardada, ou uma nova (guardada na hora).
/// Os membros dos servidores deste PC, para achar a chave de uma pessoa ou a pessoa de uma chave.
#[derive(Clone)]
pub struct KnownPeople(Vec<Arc<std::sync::Mutex<SpaceMemberDirectory>>>);

impl KnownPeople {
    /// A pessoa dona desta chave. Nada se ninguém tiver, ou se mais de uma tiver.
    pub fn owner(&self, key: &[u8]) -> Option<(Uuid, String)> {
        let mut found: Option<(Uuid, String)> = None;
        for members in &self.0 {
            for member in super::space::lock(members).all() {
                if member.key_changed || screenflow_security::signer::decode_public_key(member.signing_key.as_deref()).as_deref() != Some(key) {
                    continue;
                }
                if found.as_ref().is_some_and(|(id, _)| *id != member.id) {
                    return None;
                }
                found = Some((member.id, member.name));
            }
        }
        found
    }

    /// A chave desta pessoa.
    pub fn key_of(&self, person: Uuid) -> Option<Vec<u8>> {
        self.0.iter().find_map(|members| super::space::lock(members).key_of(person))
    }
}

fn open_signer(store: &mut SettingsStore) -> Arc<SpaceSigner> {
    let saved = store.current.signing_key.as_deref();
    let signer = saved.and_then(SpaceSigner::import).unwrap_or_else(|| {
        if saved.is_some() {
            log::warn("A chave de assinatura dos servidores guardada não abriu: este PC passa a ter uma nova.");
        }
        SpaceSigner::create()
    });
    let exported = signer.export().to_vec();
    if store.current.signing_key.as_ref() != Some(&exported) {
        store.current.signing_key = Some(exported);
        save(store, "a chave de assinatura");
    }
    Arc::new(signer)
}

/// O id deste PC nas salas. As configurações abertas sempre têm um (`AppSettings::normalize`).
pub fn self_id(settings: &AppSettings) -> Uuid {
    settings.instance_id.as_deref().and_then(text::parse_guid_n).unwrap_or_else(Uuid::new_v4)
}

/// Abre a pasta das fotos e imagens e tira dela, numa thread, o que é velho e de ninguém.
fn open_blobs(folder: &std::path::Path, keep: Vec<String>) -> Option<Arc<RoomBlobStore>> {
    let blobs = match RoomBlobStore::new(folder) {
        Ok(blobs) => Arc::new(blobs),
        Err(error) => {
            log::warn(&format!("A pasta das fotos e imagens não abriu: {error}"));
            return None;
        }
    };
    let trimmed = blobs.clone();
    let _ = std::thread::Builder::new().name("imagens-limpeza".into()).spawn(move || trimmed.trim(keep.iter().map(String::as_str), SystemTime::now()));
    Some(blobs)
}

/// O que toda sala precisa saber antes de abrir.
fn open_room(room: &NetworkRoom, settings: &AppSettings, muted: bool, system_mixer: bool) {
    voice_settings(room, settings, system_mixer);
    // O volume de cada pessoa que você ajustou continua o mesmo nas próximas vezes.
    for id in settings.peer_volumes.iter().filter_map(|(key, _)| text::parse_guid_n(key)) {
        room.set_peer_volume(id, peer_volume(settings, id) as f32);
    }
    room.set_muted(muted);
    for id in guids(&settings.blocked_peers) {
        room.set_blocked(id, true);
    }
}

fn voice_settings(room: &NetworkRoom, settings: &AppSettings, system_mixer: bool) {
    room.set_microphone(settings.microphone_id.as_deref());
    room.set_speaker(settings.speaker_id.as_deref());
    room.set_push_to_talk(settings.push_to_talk);
    room.set_sensitivity(settings.voice_sensitivity);
    room.set_mic_gain_db(settings.mic_gain_db);
    room.set_auto_gain(settings.voice_auto_gain);
    room.set_noise_suppression(settings.voice_noise_suppression);
    room.set_leveler(settings.voice_leveler);
    room.set_sounds_enabled(settings.voice_sounds);
    mixer_gains(room, settings, system_mixer);
}

/// O volume da voz no mixer (e o dos sons do app, que a voz também toca).
fn mixer_gains(room: &NetworkRoom, settings: &AppSettings, system_mixer: bool) {
    // Com o Windows cuidando do volume da sessão da voz, a voz vai inteira (os sons de entrar e sair seguem a linha deles).
    let voip = if system_mixer { 1.0 } else { settings.mixer.voip_gain() };
    room.set_bus_gains(voip, settings.mixer.app_sounds_gain());
}

pub(super) fn guids(keys: &[String]) -> Vec<Uuid> {
    keys.iter().filter_map(|key| text::parse_guid_n(key)).collect()
}

#[cfg(test)]
mod tests {
    use super::super::testing::{Pc, meet, until};
    use super::*;
    use crate::model::Connection;
    use screenflow_room::channels::RoomChannelKind;
    use std::sync::atomic::Ordering;

    #[test]
    fn two_pcs_see_each_other_and_talk_in_geral() {
        let (mut ana, mut bia) = (Pc::open("Ana", |_| {}), Pc::open("Bia", |s| s.status = status::UserStatus::Idle));
        assert_eq!(ana.service.active().connection(), Connection::Searching);
        meet(&mut ana, &mut bia);
        assert_eq!((ana.names(), bia.names()), (vec!["Bia"], vec!["Ana"]));
        assert_eq!(ana.service.active().people()[0].status_text, "Ausente");
        assert_eq!(ana.service.active().connection(), Connection::Online);
        assert_eq!(ana.service.active().online_count(), 2);
        assert!(ana.wakes.load(Ordering::SeqCst) > 0, "a janela é chamada quando algo chega");

        // A sua mensagem aparece na hora; a do outro lado chega e conta como não lida se o chat não está na frente.
        bia.front = false;
        ana.server().send("  oi, bia  ", None, None).unwrap();
        ana.poll();
        assert_eq!(ana.texts(), ["oi, bia"]);
        until("a mensagem chegar", &mut ana, &mut bia, |_, b| !b.texts().is_empty());
        assert_eq!((bia.texts(), bia.service.active().unread()), (vec!["oi, bia"], 1));
        let Some(News::Message(None, arrived)) = bia.news.last() else { panic!("{:?}", bia.news) };
        assert_eq!((arrived.channel.as_str(), arrived.mentions_me, arrived.showing), ("geral", false, false));
        bia.server().mark_read();
        assert_eq!(bia.service.active().unread(), 0);
        // A minha não vira aviso para mim, nem um texto vazio sai.
        assert!(ana.news.is_empty());
        assert_eq!(ana.server().send("   ", None, None), Err("A mensagem não foi enviada.".into()));

        // Quem sai some da lista, e a conversa fica.
        ana.service.stop(&ana.store.current.clone());
        until("a Ana sair", &mut ana, &mut bia, |_, b| b.names().is_empty());
        assert_eq!(bia.texts(), ["oi, bia"]);
        assert_eq!(ana.service.active().connection(), Connection::Failed);
        assert_eq!(ana.server().send("oi", None, None), Err("A sala da rede ainda não abriu.".into()));
    }

    #[test]
    fn a_channel_goes_to_everyone_and_its_talk_follows_the_new_name() {
        let (mut ana, mut bia) = (Pc::open("Ana", |_| {}), Pc::open("Bia", |_| {}));
        meet(&mut ana, &mut bia);
        ana.service.network.create_channel(&mut ana.store, RoomChannelKind::Text, "Jogos de Hoje", true).unwrap();
        assert_eq!(ana.channels(), ["geral", "jogos-de-hoje"]);
        assert_eq!(ana.service.active().current().channel.name, "jogos-de-hoje");
        assert_eq!(ana.saved().last_text_channel.as_deref(), Some("jogos-de-hoje"));
        until("o canal aparecer para a Bia", &mut ana, &mut bia, |_, b| b.channels().len() == 2);
        assert_eq!(bia.service.active().text_channels().nth(1).unwrap().source, super::super::rows::ChannelSource::Owner("Ana".into()));

        ana.server().send("alguém joga?", None, None).unwrap();
        until("a mensagem no canal", &mut ana, &mut bia, |_, b| b.service.active().unread() == 1);
        assert!(bia.texts().is_empty(), "o #geral da Bia continua vazio");

        // O canal da Bia continua sendo dela; só quem criou muda o nome.
        let channel = bia.service.active().text_channels().nth(1).unwrap().channel.clone();
        assert_eq!(bia.service.network.rename_channel(&mut bia.store, &channel, "outro"), Err("Só quem criou o canal pode mudar o nome dele.".into()));
        assert_eq!(ana.service.network.rename_channel(&mut ana.store, &channel, "GERAL"), Err("Já existe um canal com esse nome.".into()));
        ana.service.network.rename_channel(&mut ana.store, &channel, "noite de jogos").unwrap();
        assert_eq!(ana.texts(), ["alguém joga?"], "a conversa vai junto");
        assert_eq!(ana.saved().last_text_channel.as_deref(), Some("noite-de-jogos"));
        until("o nome novo", &mut ana, &mut bia, |_, b| b.channels() == ["geral", "noite-de-jogos"]);
        assert_eq!(bia.service.active().unread(), 1, "a não lida também");
        bia.service.network.select_text(&mut bia.store, Some("noite-de-jogos"), true);
        assert_eq!((bia.texts(), bia.service.active().unread()), (vec!["alguém joga?"], 0));

        // Apagar um canal com conversa: some da lista de quem criou só quando ela sair da tela.
        let channel = ana.service.active().current().channel.clone();
        ana.service.network.delete_channel(&mut ana.store, &channel, true).unwrap();
        assert!(ana.saved().my_channels.is_empty());
        assert_eq!(ana.channels(), ["geral", "noite-de-jogos"]);
    }

    #[test]
    fn muted_channels_stay_quiet_and_mentions_get_through() {
        let (mut ana, mut bia) = (Pc::open("Ana", |_| {}), Pc::open("Bia", |_| {}));
        meet(&mut ana, &mut bia);
        bia.front = false;
        let say = |ana: &mut Pc, bia: &mut Pc, text: &str| {
            let before = bia.texts().len();
            ana.server().send(text, None, None).unwrap();
            until("a mensagem", ana, bia, |_, b| b.texts().len() == before + 1);
            (bia.service.active().unread(), bia.news.len())
        };
        use screenflow_room::presence::ChannelNotifyMode;
        assert_eq!(say(&mut ana, &mut bia, "um"), (1, 1));
        bia.service.network.set_channel_notify(&mut bia.store, "geral", ChannelNotifyMode::Muted);
        assert_eq!(bia.service.active().unread(), 0, "silenciar tira a bolinha");
        assert_eq!(say(&mut ana, &mut bia, "@Bia dois"), (0, 1));
        bia.service.network.set_channel_notify(&mut bia.store, "geral", ChannelNotifyMode::MentionsOnly);
        assert_eq!(say(&mut ana, &mut bia, "três"), (0, 1));
        assert_eq!(say(&mut ana, &mut bia, "@bia quatro"), (1, 2));
        assert_eq!(bia.saved().channel_notifications.len(), 1);
        bia.service.network.set_channel_notify(&mut bia.store, "geral", ChannelNotifyMode::All);
        assert!(bia.saved().channel_notifications.is_empty());
    }

    #[test]
    fn a_private_room_never_talks_to_the_open_one() {
        let invite = RoomInvite::create(Uuid::new_v4()).to_code();
        let private = |name| {
            let code = invite.clone();
            Pc::open(name, move |s| s.private_room_code = Some(code))
        };
        let (mut ana, mut bia, mut carol) = (private("Ana"), private("Bia"), Pc::open("Carol", |_| {}));
        ana.call(&carol.service);
        meet(&mut ana, &mut bia);
        ana.server().send("só entre nós", None, None).unwrap();
        until("a mensagem na sala privada", &mut ana, &mut bia, |_, b| b.texts() == ["só entre nós"]);
        carol.poll();
        assert!(carol.names().is_empty() && carol.texts().is_empty());
    }

    #[test]
    fn name_status_and_microphone_reach_the_others_and_stay_for_next_time() {
        let (mut ana, mut bia) = (Pc::open("Ana", |_| {}), Pc::open("Bia", |_| {}));
        meet(&mut ana, &mut bia);
        ana.store.current.device_name = "Ana Clara".into();
        ana.store.current.custom_status = Some(" no trabalho ".into());
        ana.store.save().unwrap();
        ana.service.settings_saved(&ana.store.current);
        until("o nome novo", &mut ana, &mut bia, |_, b| b.names() == ["Ana Clara"]);
        assert_eq!(bia.service.active().people()[0].status_text, "no trabalho");

        // Cortar o som corta o microfone na tela sem mudar a escolha guardada; ligar o microfone religa os dois.
        assert!(!ana.service.microphone_off());
        ana.service.set_deafened(&mut ana.store, true);
        assert!(ana.service.microphone_off() && ana.service.deafened() && !ana.saved().voice_muted);
        ana.service.set_muted(&mut ana.store, false);
        assert!(!ana.service.microphone_off() && !ana.service.deafened());
        ana.service.set_muted(&mut ana.store, true);
        assert!(ana.saved().voice_muted);

        // O id deste PC é o mesmo quando abre de novo, e a escolha do microfone também.
        let (id, folder) = (ana.service.self_id(), ana.folder.clone());
        ana.service.stop(&ana.store.current.clone());
        let again = SettingsStore::open(&folder.join("settings.json"));
        let mut again = Pc::start(folder, again);
        assert_eq!(again.service.self_id(), id);
        assert!(again.service.microphone_off());
        assert_eq!(again.service.add_peer(&mut again.store, "não é ip"), Err("Digite um IP válido, por exemplo 26.12.34.56.".into()));
        again.service.add_peer(&mut again.store, " 26.12.34.56 ").unwrap();
        assert_eq!(again.saved().room_peers, ["26.12.34.56"]);
    }
}
