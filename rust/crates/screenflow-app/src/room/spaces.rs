//! A lista de servidores por rede (`RoomService.cs`): adicionar pela rede do Radmin, pelo convite ou criar, mudar, ligar,
//! desligar, mover e tirar.

use super::server::{Server, save};
use super::service::RoomService;
use super::space::random_key;
use screenflow_net::local_networks::{self, NetworkKind};
use screenflow_room::governance::{SpaceProfile, permission};
use screenflow_room::rules::SpaceGovernanceData;
use screenflow_room::net_time::NetTime;
use screenflow_room::spaces::{RoomSpace, SpaceInvite, SpaceKeySource, SpaceMemberDirectory, clean_space_name, keys};
use screenflow_room::{log, private_room};
use screenflow_settings::settings::SettingsStore;
use std::sync::{Arc, Mutex};
use uuid::Uuid;
use zeroize::Zeroizing;

pub const GONE: &str = "Esse servidor não está mais na lista.";
/// Quantas cores os servidores têm.
const COLORS: i32 = 6;

pub type Secret = Zeroizing<Vec<u8>>;

/// O nome, as redes e os IPs escolhidos para um servidor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Link {
    pub name: Option<String>,
    /// A placa de rede (nada: Tailscale e Radmin; "*": todas).
    pub adapter: Option<String>,
    pub peers: Vec<String>,
}

/// O que vai mudar num servidor.
#[derive(Clone, Debug, Default)]
pub struct Edit {
    pub link: Link,
    /// A chave nova (a rede e a senha foram digitadas de novo, ou o convite colado) e o nome da rede dela.
    pub secret: Option<Secret>,
    pub network_name: Option<String>,
}

/// A chave que sai do nome e da senha de uma rede. Leva um tempinho: fora da thread da tela.
pub fn network_secret(network: &str, password: &str) -> Result<Secret, String> {
    if keys::clean_network_name(Some(network)).is_empty() {
        return Err("Digite o nome da rede do Radmin.".into());
    }
    keys::from_network(Some(network), Some(password)).map(|key| Zeroizing::new(key.to_vec()))
}

/// "RADMIN", "TAILSCALE" ou "REDE LOCAL": por onde um servidor passa.
pub fn network_label(adapter: Option<&str>) -> &'static str {
    if adapter == Some(local_networks::RELAY_ONLY) {
        return "SCREENFLOW";
    }
    let Some(name) = adapter.filter(|name| *name != "*") else {
        let first = local_networks::space_adapters(None).first().map(local_networks::kind_of);
        return if first == Some(NetworkKind::Tailscale) { "TAILSCALE" } else { "RADMIN" };
    };
    let name = name.to_lowercase();
    if name.contains("tailscale") {
        "TAILSCALE"
    } else if name.contains("radmin") {
        "RADMIN"
    } else {
        "REDE LOCAL"
    }
}

impl RoomService {
    /// Entra no servidor de uma rede do Radmin (a chave já calculada por [`network_secret`]). Devolve o id dele.
    pub fn add_network_server(&mut self, store: &mut SettingsStore, network: &str, secret: Secret, link: Link) -> Result<Uuid, String> {
        let network = keys::clean_network_name(Some(network));
        let mut space = RoomSpace::new(NetTime::now());
        space.name = clean_space_name(link.name.as_deref());
        if space.name.is_empty() {
            space.name = clean_space_name(Some(&network));
        }
        space.network_name = Some(network);
        space.key_source = SpaceKeySource::Network;
        space.secret = Some(secret);
        space.governance = Some(SpaceGovernanceData::default());
        self.add_space(store, space, link)
    }

    /// Entra num servidor pelo convite.
    pub fn join_invite_server(&mut self, store: &mut SettingsStore, code: &str, link: Link) -> Result<Uuid, String> {
        let invite = SpaceInvite::parse(Some(code)).ok_or("Esse convite não é válido. Confira se copiou o código inteiro (começa com SF3- ou SF2-).")?;
        let mut space = RoomSpace::new(NetTime::now());
        space.name = clean_space_name(link.name.as_deref());
        if space.name.is_empty() {
            space.name.clone_from(&invite.name);
        }
        space.key_source = SpaceKeySource::Invite;
        space.secret = Some(Zeroizing::new(invite.secret.clone()));
        space.governance = Some(SpaceGovernanceData { expected_owner: invite.owner.as_ref().map(ToString::to_string), ..Default::default() });
        self.add_space(store, space, link)
    }

    /// Cria um servidor com uma chave só dele. Quem cria é o dono.
    pub fn create_invite_server(&mut self, store: &mut SettingsStore, link: Link) -> Result<Uuid, String> {
        let invite = SpaceInvite::create(link.name.as_deref());
        let mut space = RoomSpace::new(NetTime::now());
        space.name.clone_from(&invite.name);
        space.key_source = SpaceKeySource::Invite;
        space.secret = Some(Zeroizing::new(invite.secret.clone()));
        space.governance = Some(SpaceGovernanceData::default());
        let id = self.add_space(store, space, link)?;
        if let Some(server) = self.server_mut(Some(id))
            && let Err(problem) = server.claim()
        {
            log::warn(&format!("O servidor criado ficou sem dono: {problem}"));
        }
        Ok(id)
    }

    fn add_space(&mut self, store: &mut SettingsStore, mut space: RoomSpace, link: Link) -> Result<Uuid, String> {
        if self.hub.is_none() {
            return Err("A sala ainda não abriu.".into());
        }
        space.adapter = link.adapter;
        space.manual_peers = link.peers;
        space.history_key = Some(random_key());
        space.color = (self.spaces.len() as i32 + 1) % COLORS;
        space.connected = true;
        let id = space.id;
        self.list.add(space)?;
        self.save_list();
        let info = self.list.find(id).cloned().ok_or(GONE)?;
        let server = self.new_space(&store.current, info);
        self.spaces.push(server);
        self.open_space(store, self.spaces.len() - 1);
        self.publish_routes();
        self.show_server(store, Some(id), false);
        self.changed = true;
        Ok(id)
    }

    pub(super) fn save_list(&mut self) {
        if !self.list.save() {
            log::warn("A lista de servidores não foi guardada neste PC.");
        }
    }

    fn index_of(&self, id: Uuid) -> Option<usize> {
        self.spaces.iter().position(|server| server.id() == Some(id))
    }

    /// O servidor deste convite, se ele já está na lista.
    pub fn server_by_secret(&self, secret: &[u8]) -> Option<&Server> {
        let tag = private_room::room_tag(secret);
        self.spaces.iter().find(|server| {
            server.space().and_then(|space| space.info.secret.as_ref()).is_some_and(|secret| private_room::room_tag(secret) == tag)
        })
    }

    /// Muda o nome do servidor para todo mundo dele.
    pub fn rename_server(&mut self, id: Option<Uuid>, name: &str) -> Result<(), String> {
        let blobs = self.blobs.clone();
        let server = self.server_mut(id).ok_or(GONE)?;
        let Some(space) = server.space() else { return Err("A sala da rede não muda de nome.".into()) };
        if !server.can(permission::MANAGE_SERVER) {
            return Err("Só o dono do servidor, ou quem tem o cargo certo, muda o nome.".into());
        }
        if !space.rules.has_owner() {
            return Err("Este servidor ainda não tem dono. Reivindique-o em Cargos para mudar o nome.".into());
        }
        let clean = clean_space_name(Some(name));
        if clean.is_empty() {
            return Err("Digite um nome para o servidor.".into());
        }
        let color = space.rules.profile.as_ref().map_or(space.info.color, |profile: &SpaceProfile| profile.color);
        if clean == server.title() {
            return Ok(());
        }
        server.set_profile(blobs.as_deref(), &clean, None, color)
    }

    /// Esta mudança leva o servidor para outra rede (a conversa e os canais guardados aqui são apagados).
    pub fn changes_network(&self, id: Uuid, secret: &[u8]) -> bool {
        let current = self.list.find(id).and_then(|space| space.secret.as_ref());
        current.is_some_and(|current| private_room::room_tag(current) != private_room::room_tag(secret))
    }

    /// Guarda as mudanças de um servidor e abre de novo o que precisar.
    pub fn edit_server(&mut self, store: &mut SettingsStore, id: Uuid, edit: Edit) -> Result<(), String> {
        let index = self.index_of(id).ok_or(GONE)?;
        if let Some(secret) = &edit.secret {
            if secret.len() != private_room::SECRET_BYTES {
                return Err("Chave inválida.".into());
            }
            if let Some(same) = self.server_by_secret(secret).filter(|server| server.id() != Some(id)) {
                return Err(format!("Você já tem esse servidor (\"{}\").", same.title()));
            }
        }
        // O nome vale para todo mundo: só muda por quem pode, e assinado.
        let name = clean_space_name(edit.link.name.as_deref());
        let server = &self.spaces[index];
        if !name.is_empty() && name != server.title() && server.can_rename() {
            self.rename_server(Some(id), &name)?;
        }
        let other = edit.secret.as_ref().is_some_and(|secret| self.changes_network(id, secret));
        let server = &mut self.spaces[index];
        let space = server.space.as_mut().ok_or(GONE)?;
        let moved = space.info.adapter != edit.link.adapter || space.info.manual_peers != edit.link.peers;
        let same_key = space.info.secret.is_some() && edit.secret.as_ref().is_none_or(|secret| Some(secret) == space.info.secret.as_ref());
        space.info.adapter = edit.link.adapter;
        space.info.manual_peers = edit.link.peers;
        if let Some(network) = edit.network_name.filter(|_| edit.secret.is_some()) {
            space.info.network_name = Some(network);
            space.info.key_source = SpaceKeySource::Network;
        }
        space.mark_dirty();
        let without_key = space.info.secret.is_none() && edit.secret.is_none();
        if (same_key && !moved) || (same_key && !space.info.connected) || without_key {
            self.save_spaces();
            self.changed = true;
            return Ok(());
        }
        // Daqui em diante a sala abre de novo (quem chama é que volta para a voz, se você estava nela).
        let mut info = space.export();
        if other {
            space.delete_history();
            info.channels.clear();
            info.last_text_channel = None;
            info.last_voice_channel = None;
            info.members = SpaceMemberDirectory::new(&[]).export();
            info.history_key = Some(random_key());
            info.governance = Some(SpaceGovernanceData::default());
            info.public_listing = false;
        }
        if let Some(secret) = edit.secret {
            info.secret = Some(secret);
            info.connected = true;
        }
        self.reopen(store, index, info);
        Ok(())
    }

    /// Fecha a sala de um servidor e abre outra no lugar com estes dados.
    fn reopen(&mut self, store: &mut SettingsStore, index: usize, info: RoomSpace) {
        let (id, connected) = (info.id, info.connected);
        if let Some(slot) = self.list.find_mut(id) {
            slot.clone_from(&info);
        }
        self.save_list();
        let fresh = self.new_space(&store.current, info);
        let mut old = std::mem::replace(&mut self.spaces[index], fresh);
        close(&mut old, store);
        if connected {
            self.open_space(store, index);
        }
        self.publish_routes();
        self.photos_changed = true;
        self.changed = true;
    }

    /// Liga ou desliga um servidor sem tirar da lista.
    pub fn set_server_connected(&mut self, store: &mut SettingsStore, id: Uuid, connected: bool) {
        let Some(index) = self.index_of(id) else { return };
        let Some(space) = self.spaces[index].space.as_mut().filter(|space| space.info.connected != connected) else { return };
        let mut info = space.export();
        info.connected = connected;
        let kept = self.spaces[index].kept_messages();
        self.reopen(store, index, info);
        if !connected {
            // A conversa guardada continua à vista com ele desligado.
            self.spaces[index].show_history(&store.current, kept);
            self.spaces[index].ensure_text(store);
        }
    }

    /// Tira um servidor da lista e apaga a conversa dele deste PC.
    pub fn remove_server(&mut self, store: &mut SettingsStore, id: Uuid) {
        let Some(index) = self.index_of(id) else { return };
        if self.active().id() == Some(id) {
            let next = self.spaces.iter().map(Server::id).find(|other| *other != Some(id)).flatten();
            self.show_server(store, next, false);
        }
        let mut old = self.spaces.remove(index);
        close(&mut old, store);
        if let Some(space) = &mut old.space {
            space.delete_history();
        }
        self.list.remove(id);
        self.save_list();
        if store.current.last_server_id == Some(id) {
            store.current.last_server_id = None;
            save(store, "o servidor aberto");
        }
        self.publish_routes();
        self.photos_changed = true;
        self.changed = true;
    }

    /// Sobe (-1) ou desce (1) um servidor na lista.
    pub fn move_server(&mut self, id: Uuid, by: i32) {
        let Some(index) = self.index_of(id) else { return };
        let to = (index as i32 + by).clamp(0, self.spaces.len() as i32 - 1);
        let server = self.spaces.remove(index);
        self.spaces.insert(to as usize, server);
        self.list.move_to(id, to);
        self.save_list();
        self.changed = true;
    }

    /// Os seus servidores que aparecem em "Descobrir servidores".
    pub fn public_spaces(&self) -> impl Iterator<Item = (&Server, &RoomSpace)> {
        self.spaces.iter().filter(|server| server.is_public()).filter_map(|server| Some((server, &server.space()?.info)))
    }
}

/// Avisa que saiu e fecha a sala fora da thread da tela (fechar espera as threads dela).
fn close(server: &mut Server, store: &SettingsStore) {
    let slot = Arc::new(Mutex::new(server.detach(&store.current)));
    let run = move || drop(slot.lock().map(|mut room| room.take().map(|room| room.stop())));
    if std::thread::Builder::new().name("fechar o servidor".into()).spawn(run).is_err() {
        log::warn("A sala do servidor não fechou na hora.");
    }
}
