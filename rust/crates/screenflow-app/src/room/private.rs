//! A sala privada da rede e o servidor ScreenFlow por onde ela vai (`RoomServer.cs`): só valem para a sala da rede.

use super::server::save;
use super::service::RoomService;
use screenflow_netroom::RoomServerStatus;
use screenflow_room::log;
use screenflow_room::private_room::{RoomInvite, fingerprint};
use screenflow_settings::settings::{AppSettings, SettingsStore};
use std::net::SocketAddr;
use uuid::Uuid;

/// A sala privada como as Configurações mostram.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrivateRoomView {
    pub on: bool,
    pub owner: bool,
    pub code: String,
    pub fingerprint: String,
    pub approved_only: bool,
    pub pending: Vec<(Uuid, String)>,
    /// Quem está na sala (o nome já diz se falta aprovar).
    pub members: Vec<(Uuid, String)>,
    pub blocked: Vec<(Uuid, String)>,
}

impl RoomService {
    fn invite(settings: &AppSettings) -> Option<RoomInvite> {
        RoomInvite::parse(settings.private_room_code.as_deref())
    }

    /// Este PC criou a sala privada: aprova, remove e troca a chave.
    pub fn owns_private_room(&self, settings: &AppSettings) -> bool {
        Self::invite(settings).is_some_and(|invite| invite.owner == self.self_id())
    }

    pub fn private_room_view(&self, settings: &AppSettings) -> PrivateRoomView {
        let invite = Self::invite(settings);
        let owner = self.owns_private_room(settings);
        let room = self.network.room();
        let mut pending: Vec<(Uuid, String)> = room.filter(|_| owner).map(|room| room.pending().into_iter().collect()).unwrap_or_default();
        pending.sort_by(|a, b| a.1.cmp(&b.1));
        let approved = |id: Uuid| settings.private_room_approved.contains(&id.simple().to_string());
        let members = self.network.people().iter().filter(|person| owner && person.id != self.self_id() && !pending.iter().any(|(id, _)| *id == person.id));
        let named = |id: Uuid| self.blocked_names.get(&id).cloned().unwrap_or_else(|| "Pessoa bloqueada".into());
        PrivateRoomView {
            on: invite.is_some(),
            owner,
            code: settings.private_room_code.clone().unwrap_or_default(),
            fingerprint: invite
                .map(|invite| room.and_then(|room| room.keys().fingerprint()).unwrap_or_else(|| fingerprint(&invite.secret, invite.epoch)))
                .unwrap_or_default(),
            approved_only: settings.private_room_approved_only,
            members: members
                .map(|person| {
                    let waiting = settings.private_room_approved_only && !approved(person.id);
                    (person.id, if waiting { format!("{} (sem aprovação)", person.name) } else { person.name.clone() })
                })
                .collect(),
            pending,
            blocked: super::service::guids(&settings.blocked_peers).into_iter().map(|id| (id, named(id))).collect(),
        }
    }

    fn use_invite(&mut self, store: &mut SettingsStore, invite: Option<&RoomInvite>, approved_only: bool, roster: Option<Vec<Uuid>>) {
        store.current.private_room_code = invite.map(RoomInvite::to_code);
        store.current.private_room_approved_only = approved_only;
        store.current.private_room_approved.clear();
        save(store, "a sala privada");
        if let Some(room) = self.network.room() {
            room.use_private_room(invite, approved_only, roster);
        }
        self.changed = true;
    }

    /// Cria uma sala privada com este PC de dono e entra nela. Devolve o código do convite.
    pub fn create_private_room(&mut self, store: &mut SettingsStore, approved_only: bool) -> String {
        let invite = RoomInvite::create(self.self_id());
        self.use_invite(store, Some(&invite), approved_only, Some(Vec::new()));
        log::info("Sala privada criada.");
        invite.to_code()
    }

    /// Entra numa sala privada pelo convite. Falso se o código não é válido.
    pub fn join_private_room(&mut self, store: &mut SettingsStore, code: &str) -> bool {
        let Some(invite) = RoomInvite::parse(Some(code)) else { return false };
        self.use_invite(store, Some(&invite), false, None);
        log::info("Entrou numa sala privada pelo convite.");
        true
    }

    /// Volta para a sala aberta da rede.
    pub fn leave_private_room(&mut self, store: &mut SettingsStore) {
        self.use_invite(store, None, false, None);
    }

    fn set_roster(&mut self, store: &mut SettingsStore) {
        save(store, "a sala privada");
        if let Some(room) = self.network.room() {
            room.set_roster(store.current.private_room_approved_only, super::service::guids(&store.current.private_room_approved));
        }
        self.changed = true;
    }

    /// O dono liga ou desliga "só quem eu aprovar".
    pub fn set_private_approved_only(&mut self, store: &mut SettingsStore, on: bool) {
        if self.owns_private_room(&store.current) {
            store.current.private_room_approved_only = on;
            self.set_roster(store);
        }
    }

    /// O dono aprova quem tem o convite.
    pub fn approve_private_member(&mut self, store: &mut SettingsStore, id: Uuid) {
        let key = id.simple().to_string();
        if self.owns_private_room(&store.current) && !store.current.private_room_approved.contains(&key) {
            store.current.private_room_approved.push(key);
            self.set_roster(store);
        }
    }

    /// O dono remove alguém: a chave troca para quem está na sala agora, menos para essa pessoa, que fica bloqueada aqui.
    pub fn remove_private_member(&mut self, store: &mut SettingsStore, id: Uuid) -> bool {
        if !self.owns_private_room(&store.current) || id == self.self_id() || self.network.room().is_none() {
            return false;
        }
        let key = id.simple().to_string();
        store.current.private_room_approved.retain(|approved| *approved != key);
        self.set_roster(store);
        if !self.rotate(store, &[id]) {
            return false;
        }
        self.set_blocked(store, id, true);
        true
    }

    /// O dono troca a chave sem tirar ninguém: o convite antigo deixa de valer.
    pub fn rotate_private_key(&mut self, store: &mut SettingsStore) -> bool {
        self.owns_private_room(&store.current) && self.rotate(store, &[])
    }

    fn rotate(&mut self, store: &mut SettingsStore, without: &[Uuid]) -> bool {
        let Some(invite) = self.network.room().and_then(|room| room.rotate_key(without)) else { return false };
        store.current.private_room_code = Some(invite.to_code());
        save(store, "a chave nova da sala privada");
        self.changed = true;
        true
    }

    // ───────────────────────── Servidor ScreenFlow ─────────────────────────

    /// A sala da rede passa a ir pelo servidor neste endereço (nada: volta a ir direto de um PC para o outro).
    pub fn use_server(&mut self, settings: &AppSettings, server: Option<SocketAddr>, password: Option<&str>) {
        let Some(room) = self.network.room().cloned() else { return };
        let was = room.via_server();
        room.use_server(server, password);
        if was != room.via_server() {
            self.network.server_changed(settings);
            self.tailscale_through_server(settings, room.via_server());
        }
        self.changed = true;
    }

    /// Como está a sala da rede no servidor (nada: vai direto).
    pub fn server_status(&self) -> Option<RoomServerStatus> {
        self.network.room()?.server_status()
    }
}
