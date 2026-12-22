//! As salas deste PC por trás da tela (`RoomService.cs`): a porta dividida, a sala da rede e o que ela avisa. A rede roda
//! nas threads dela; o que ela avisa entra numa fila, que só a thread da tela esvazia ([`RoomService::poll`]).

use super::direct::Routes;
use super::rows::Person;
use super::server::{Arrived, Server, peer_volume, save};
use crate::pictures::Faces;
use screenflow_media::sticker_library::StickerLibrary;
use screenflow_protocol::control::StreamMode;
use screenflow_netroom::room::{MicrophoneOpener, RoomDirectPacket};
use screenflow_netroom::{NetworkRoom, RoomEvent, RoomHub, RoomLocalState, RoomOptions};
use screenflow_room::blob::{MAX_AVATAR_BYTES, RoomBlobRef};
use screenflow_room::blob_store::RoomBlobStore;
use screenflow_room::private_room::RoomInvite;
use screenflow_room::status::UserStatus;
use screenflow_protocol::discovery::DiscoveryAnnouncement;
use screenflow_room::{call, channels, log, status, text};
use screenflow_session::stream_audio::OutputOpener;
use screenflow_settings::settings::{AppSettings, SettingsStore};
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime};
use uuid::Uuid;

/// Quem liga e desliga a transmissão várias vezes seguidas não vira uma enxurrada de avisos.
const LIVE_NOTICE_EVERY: Duration = Duration::from_secs(2 * 60);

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
    /// Uma mensagem de outra pessoa, num canal que avisa.
    Message(Box<Arrived>),
    /// Alguém começou a transmitir.
    WentLive(Box<Person>),
    /// Um pacote do chat privado, e a sala por onde ele veio (a confirmação volta por ela).
    Direct(Box<RoomDirectPacket>, Arc<NetworkRoom>),
}

impl std::fmt::Debug for News {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Message(arrived) => write!(f, "Message({arrived:?})"),
            Self::WentLive(person) => write!(f, "WentLive({person:?})"),
            Self::Direct(packet, _) => write!(f, "Direct({})", packet.sender),
        }
    }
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
}

pub struct RoomService {
    self_id: Uuid,
    /// A sala da rede: todo mundo com o ScreenFlow aberto no Radmin, no Tailscale ou na mesma rede.
    open: Server,
    routes: Routes,
    hub: Option<Arc<RoomHub>>,
    sender: Sender<RoomEvent>,
    events: Receiver<RoomEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// As fotos e imagens deste PC (a mesma pasta da versão em C#).
    blobs: Option<Arc<RoomBlobStore>>,
    faces: Faces,
    /// Alguma foto mudou ou chegou.
    photos_changed: bool,
    muted: bool,
    deafened: bool,
    /// O status que vale agora (o escolhido, ou Ausente por inatividade) e o programa que os outros veem.
    status: UserStatus,
    activity: Option<String>,
    /// Ligando o microfone para entrar na voz.
    joining: bool,
    /// Quando o último "está ao vivo" de cada pessoa saiu.
    live_noticed: HashMap<Uuid, Instant>,
    changed: bool,
    on_air: OnAir,
}

impl RoomService {
    pub fn new(setup: RoomSetup, store: &mut SettingsStore) -> Self {
        let self_id = self_id(&store.current);
        let (sender, events) = channel();
        let faces = Faces::open(setup.data.join("fotos.txt"));
        let keep = store.current.avatar_id.clone().into_iter().chain(faces.iter().map(|(_, photo)| photo.to_owned())).collect();
        let mut service = Self {
            self_id,
            open: Server::new(self_id, &store.current),
            routes: setup.routes.clone(),
            hub: None,
            sender,
            events,
            wake: setup.wake.clone(),
            blobs: open_blobs(&setup.data.join("imagens"), keep),
            faces,
            photos_changed: true,
            muted: store.current.voice_muted,
            deafened: false,
            status: store.current.status,
            activity: None,
            joining: false,
            live_noticed: HashMap::new(),
            changed: true,
            on_air: OnAir::default(),
        };
        if setup.network != Network::Off {
            // O id deste PC na sala precisa continuar o mesmo nas próximas vezes.
            save(store, "o id deste PC na sala");
            service.start(&setup, store);
        }
        service
    }

    fn start(&mut self, setup: &RoomSetup, store: &mut SettingsStore) {
        let port = if setup.network == Network::Real { u16::try_from(store.current.discovery_port).unwrap_or_default() } else { 0 };
        let hub = RoomHub::new(port);
        hub.start();
        let mut options = self.options(setup, port);
        options.hub = Some(hub.clone());
        self.hub = Some(hub);
        let room = Arc::new(NetworkRoom::new(options, self.local(&store.current)));
        open_room(&room, &store.current, self.muted);
        room.start();
        for address in store.current.room_peers.iter().filter_map(|peer| peer.parse::<IpAddr>().ok()) {
            room.add_manual_peer(address, None);
        }
        self.open.attach(room, store);
        self.publish_routes();
    }

    /// Alguém que está numa das salas agora.
    pub fn person(&self, id: Uuid) -> Option<&Person> {
        self.servers().find_map(|server| server.people().iter().find(|p| p.id == id))
    }

    /// As salas por onde o chat privado manda: a do chat primeiro.
    fn publish_routes(&self) {
        self.routes.set(self.servers().filter_map(|server| server.room().cloned()).collect());
    }

    /// Todas as salas, a aberta no chat primeiro.
    pub fn servers(&self) -> impl Iterator<Item = &Server> {
        std::iter::once(&self.open)
    }

    fn options(&self, setup: &RoomSetup, port: u16) -> RoomOptions {
        let mut options = RoomOptions::new(self.self_id, port);
        options.version = setup.version.clone();
        options.identity_key = setup.identity_key.clone();
        options.voice_output = setup.speaker.clone();
        options.microphone = setup.microphone.clone();
        if setup.network == Network::Loopback {
            options.broadcast_targets = Arc::new(Vec::new);
            options.is_local_network = Arc::new(|_| true);
        }
        let (blobs, stickers) = (self.blobs.clone(), setup.stickers.clone());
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
            if sender.send(event).is_ok() {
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
        self.open.stop(settings);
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
        &self.open
    }

    /// Para mudar os canais do servidor aberto. Conta como mudança: a tela é preenchida de novo.
    pub fn active_mut(&mut self) -> &mut Server {
        self.changed = true;
        &mut self.open
    }

    /// As transmissões anunciadas nas redes deste PC.
    pub fn hosts(&self) -> Vec<DiscoveryAnnouncement> {
        self.open.room().map(|room| room.hosts().into_iter().map(|host| host.announcement).collect()).unwrap_or_default()
    }

    /// De quem é a transmissão neste endereço, e os outros endereços em que ela atende.
    pub fn live_stream_at(&self, host: &str) -> Option<(Uuid, Vec<IpAddr>)> {
        let address: IpAddr = host.parse().ok()?;
        self.open.room()?.peers().into_iter().filter(|peer| peer.presence.live()).find_map(|peer| {
            let first = peer.watch_address();
            let mut addresses = vec![first];
            addresses.extend(peer.presence.live_addresses.iter().flatten().filter(|a| **a != first));
            addresses.contains(&address).then_some((peer.id, addresses))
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
        let (mut refresh, mut server) = (false, false);
        let mut live: Vec<Uuid> = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            self.changed = true;
            match event {
                RoomEvent::PeersChanged
                | RoomEvent::PeerJoined(_)
                | RoomEvent::PeerLeft(_)
                | RoomEvent::PeerJoinedVoice(_)
                | RoomEvent::PeerLeftVoice(_)
                | RoomEvent::VoiceChanged => refresh = true,
                RoomEvent::PeerWentLive(peer) => {
                    refresh = true;
                    live.push(peer.id);
                }
                RoomEvent::ServerChanged => server = true,
                RoomEvent::MessageReceived(message) => news.extend(self.open.receive(&store.current, message, front).map(|arrived| News::Message(Box::new(arrived)))),
                RoomEvent::MessageDeleted(author, id) => self.open.remove_message(author, id),
                RoomEvent::DirectReceived(packet) => news.extend(self.open.room().cloned().map(|room| News::Direct(Box::new(packet), room))),
                RoomEvent::BlobReceived(..) => self.photos_changed = true,
                RoomEvent::KeyChanged(invite) => {
                    store.current.private_room_code = Some(invite.to_code());
                    save(store, "a chave nova da sala privada");
                }
                // O que ainda não tem tela nesta versão (enquetes, Palco, transmissões por perto…).
                _ => {}
            }
        }
        if server {
            self.open.server_changed(&store.current);
        } else if refresh {
            self.open.refresh(&store.current);
            self.look_at_photos();
        }
        let now = Instant::now();
        for id in live {
            let recent = self.live_noticed.get(&id).is_some_and(|last| now - *last < LIVE_NOTICE_EVERY);
            if let Some(person) = self.open.people().iter().find(|p| p.id == id && p.live && !recent) {
                self.live_noticed.insert(id, now);
                news.push(News::WentLive(Box::new(person.clone())));
            }
        }
        news
    }

    // ───────────────────────── Fotos ─────────────────────────

    /// Lembra a foto de cada pessoa da sala e baixa as que faltam (da própria pessoa; depois, de quem tiver).
    fn look_at_photos(&mut self) {
        let (Some(room), Some(blobs)) = (self.open.room(), &self.blobs) else { return };
        let peers = room.peers();
        let mut changed = false;
        for peer in &peers {
            let photo = peer.presence.avatar.as_ref();
            changed |= self.faces.remember(peer.id, photo.map(|p| p.id.as_str()));
            if let Some(photo) = photo.filter(|p| !blobs.has(&p.id)) {
                let sources: Vec<Uuid> = std::iter::once(peer.id).chain(peers.iter().map(|p| p.id).filter(|id| *id != peer.id)).collect();
                room.fetch_blob(photo, &sources);
            }
        }
        if changed {
            self.faces.save();
            self.photos_changed = true;
        }
    }

    /// A foto de cada pessoa (e a sua), se algo mudou desde a última vez.
    pub fn take_photos(&mut self, settings: &AppSettings) -> Option<Vec<(Option<Uuid>, String)>> {
        std::mem::take(&mut self.photos_changed).then(|| {
            let others = self.faces.iter().map(|(id, photo)| (Some(id), photo.to_owned()));
            let mine = settings.avatar_id.iter().flat_map(|photo| [(None, photo.clone()), (Some(self.self_id), photo.clone())]);
            others.filter(|(id, _)| *id != Some(self.self_id)).chain(mine).collect()
        })
    }

    /// Um arquivo da pasta das imagens (uma foto, uma imagem do chat).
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
        if let Some(room) = self.open.room() {
            let before = room.local();
            let mut local = before.clone();
            self.write_profile(settings, &mut local);
            if local != before {
                room.update_local(local);
            }
        }
    }

    // ───────────────────────── Voz ─────────────────────────

    pub fn in_voice(&self) -> bool {
        self.open.in_voice()
    }

    /// Ligando o microfone para entrar na voz.
    pub fn joining(&self) -> bool {
        self.joining
    }

    /// O nome do canal de voz em que você está, como ele aparece.
    pub fn voice_name(&self) -> Option<String> {
        let channel = self.open.voice_channel()?;
        Some(if call::is_call_channel(Some(&channel)) { "chamada privada".into() } else { channel })
    }

    /// O programa que os outros veem você usando.
    pub fn activity(&self) -> Option<&str> {
        self.activity.as_deref()
    }

    /// Bloqueia (ou desbloqueia) alguém só para você: nada dessa pessoa chega mais.
    pub fn set_blocked(&mut self, store: &mut SettingsStore, id: Uuid, blocked: bool) {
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
        self.open.voice_channel()
    }

    /// A linha da voz na dica do ícone perto do relógio.
    pub fn voice_line(&self) -> String {
        let channel = self.open.voice_channel().unwrap_or_default();
        let others = self.open.voice_channels().iter().find(|row| row.current).map_or(0, |row| row.members.len().saturating_sub(1));
        let name = if call::is_call_channel(Some(&channel)) { "chamada privada" } else { &channel };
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

    /// Prepara a entrada num canal de voz: guarda o canal e devolve a sala em que o microfone vai abrir, fora da thread da
    /// tela ([`Self::joined`] diz como acabou). Já na voz, só troca de canal.
    pub fn join(&mut self, store: &mut SettingsStore, channel: &str) -> Result<Option<(Arc<NetworkRoom>, String)>, String> {
        let clean = channels::clean_name(channels::RoomChannelKind::Voice, Some(channel));
        let name = if clean.is_empty() { channels::DEFAULT_VOICE_NAME.to_owned() } else { clean };
        // O canal de uma chamada privada não vira "o último canal de voz".
        if !call::is_call_channel(Some(&name)) {
            let last = (!channels::is_default_voice(Some(&name))).then(|| name.clone());
            if store.current.last_voice_channel != last {
                store.current.last_voice_channel = last;
                save(store, "o último canal de voz");
            }
        }
        let Some(room) = self.open.room().filter(|room| room.is_running()).cloned() else {
            return Err(self.open.error().unwrap_or_else(|| "A sala está desligada.".into()));
        };
        self.changed = true;
        if room.in_voice() {
            room.move_voice(Some(&name));
            return Ok(None);
        }
        if std::mem::replace(&mut self.joining, true) {
            return Ok(None);
        }
        Ok(Some((room, name)))
    }

    /// A entrada na voz acabou (bem ou mal).
    pub fn joined(&mut self) {
        self.joining = false;
        self.changed = true;
    }

    /// A sala em que você está na voz.
    pub fn voice_room(&self) -> Option<Arc<NetworkRoom>> {
        self.open.room().filter(|room| room.in_voice()).cloned()
    }

    /// Quem está falando agora no seu canal. Devolve se mudou.
    pub fn update_speaking(&mut self) -> bool {
        let changed = self.open.update_speaking();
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
        if let Some(room) = self.open.room() {
            room.set_peer_volume(id, volume as f32);
        }
        self.open.refresh(&store.current);
        self.changed = true;
    }

    /// Os volumes do mixer mudaram.
    pub fn mixer_changed(&self, settings: &AppSettings) {
        if let Some(room) = self.open.room() {
            mixer_gains(room, settings);
        }
    }

    pub fn deafened(&self) -> bool {
        self.deafened
    }

    /// O botão do microfone mostra cortado também com o fone cortado.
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
        if let Some(room) = self.open.room() {
            room.set_voice_state(self.muted, self.deafened);
        }
        self.open.refresh(&store.current);
        self.changed = true;
    }

    // ───────────────────────── Configurações ─────────────────────────

    /// As configurações foram gravadas: o nome, a foto, o status, a voz e os canais valem na hora.
    pub fn settings_saved(&mut self, settings: &AppSettings) {
        if let Some(room) = self.open.room().cloned() {
            voice_settings(&room, settings);
            room.set_created_channels(&settings.my_channels);
        }
        self.announce(settings);
        self.open.refresh(settings);
        self.changed = true;
    }

    /// As redes deste PC mudaram: as salas se anunciam de novo na hora.
    pub fn network_changed(&mut self) {
        if let Some(room) = self.open.room() {
            room.announce_now();
        }
        self.changed = true;
    }

    /// Chama um PC pelo IP (uma rede que não repassa os anúncios).
    pub fn add_peer(&mut self, store: &mut SettingsStore, address: &str) -> Result<(), String> {
        let address: IpAddr = text::trim(address).parse().map_err(|_| "Digite um IP válido, por exemplo 26.12.34.56.".to_owned())?;
        let typed = address.to_string();
        if !store.current.room_peers.contains(&typed) {
            store.current.room_peers.insert(0, typed);
            save(store, "o PC adicionado pelo IP");
        }
        if let Some(room) = self.open.room() {
            room.add_manual_peer(address, None);
        }
        Ok(())
    }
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

/// O que a sala da rede precisa saber antes de abrir.
fn open_room(room: &NetworkRoom, settings: &AppSettings, muted: bool) {
    voice_settings(room, settings);
    room.set_created_channels(&settings.my_channels);
    // O volume de cada pessoa que você ajustou continua o mesmo nas próximas vezes.
    for id in settings.peer_volumes.iter().filter_map(|(key, _)| text::parse_guid_n(key)) {
        room.set_peer_volume(id, peer_volume(settings, id) as f32);
    }
    room.set_muted(muted);
    for id in guids(&settings.blocked_peers) {
        room.set_blocked(id, true);
    }
    // Quem está numa sala privada nunca cai na sala aberta da rede.
    if let Some(invite) = RoomInvite::parse(settings.private_room_code.as_deref()) {
        room.use_private_room(Some(&invite), settings.private_room_approved_only, Some(guids(&settings.private_room_approved)));
    }
}

fn voice_settings(room: &NetworkRoom, settings: &AppSettings) {
    room.set_microphone(settings.microphone_id.as_deref());
    room.set_speaker(settings.speaker_id.as_deref());
    room.set_push_to_talk(settings.push_to_talk);
    room.set_sensitivity(settings.voice_sensitivity);
    room.set_mic_gain_db(settings.mic_gain_db);
    room.set_auto_gain(settings.voice_auto_gain);
    room.set_noise_suppression(settings.voice_noise_suppression);
    room.set_leveler(settings.voice_leveler);
    room.set_sounds_enabled(settings.voice_sounds);
    mixer_gains(room, settings);
}

/// O volume da voz no mixer (e o dos sons do app, que a voz também toca).
fn mixer_gains(room: &NetworkRoom, settings: &AppSettings) {
    room.set_bus_gains(settings.mixer.voip_gain(), settings.mixer.app_sounds_gain());
}

fn guids(keys: &[String]) -> Vec<Uuid> {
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
        let Some(News::Message(arrived)) = bia.news.last() else { panic!("{:?}", bia.news) };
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
        ana.service.open.create_channel(&mut ana.store, RoomChannelKind::Text, "Jogos de Hoje", true).unwrap();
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
        assert_eq!(bia.service.open.rename_channel(&mut bia.store, &channel, "outro"), Err("Só quem criou o canal pode mudar o nome dele.".into()));
        assert_eq!(ana.service.open.rename_channel(&mut ana.store, &channel, "GERAL"), Err("Já existe um canal com esse nome.".into()));
        ana.service.open.rename_channel(&mut ana.store, &channel, "noite de jogos").unwrap();
        assert_eq!(ana.texts(), ["alguém joga?"], "a conversa vai junto");
        assert_eq!(ana.saved().last_text_channel.as_deref(), Some("noite-de-jogos"));
        until("o nome novo", &mut ana, &mut bia, |_, b| b.channels() == ["geral", "noite-de-jogos"]);
        assert_eq!(bia.service.active().unread(), 1, "a não lida também");
        bia.service.open.select_text(&mut bia.store, Some("noite-de-jogos"), true);
        assert_eq!((bia.texts(), bia.service.active().unread()), (vec!["alguém joga?"], 0));

        // Apagar um canal com conversa: some da lista de quem criou só quando ela sair da tela.
        let channel = ana.service.active().current().channel.clone();
        ana.service.open.delete_channel(&mut ana.store, &channel, true).unwrap();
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
        bia.service.open.set_channel_notify(&mut bia.store, "geral", ChannelNotifyMode::Muted);
        assert_eq!(bia.service.active().unread(), 0, "silenciar tira a bolinha");
        assert_eq!(say(&mut ana, &mut bia, "@Bia dois"), (0, 1));
        bia.service.open.set_channel_notify(&mut bia.store, "geral", ChannelNotifyMode::MentionsOnly);
        assert_eq!(say(&mut ana, &mut bia, "três"), (0, 1));
        assert_eq!(say(&mut ana, &mut bia, "@bia quatro"), (1, 2));
        assert_eq!(bia.saved().channel_notifications.len(), 1);
        bia.service.open.set_channel_notify(&mut bia.store, "geral", ChannelNotifyMode::All);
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
