//! O chat privado e os amigos por trás da tela (`DirectService.cs`): a identidade deste PC, as conversas guardadas e por
//! qual sala cada pessoa é alcançada. A criptografia, a fila e o histórico são de [`screenflow_room::direct_chat`].

use screenflow_room::control::REACTION_EMOJIS;
use super::rows::{self, Clock, Person};
use super::service::RoomService;
use crate::model::{Reaction, self, Delivery, DirectPerson, DirectRow, FriendRow, KeyBanner, Message, Model, StreamRow, Suggestion};
use screenflow_net::local_networks::{NetworkKind, classify};
use screenflow_netroom::{NetworkRoom, room::RoomDirectPacket};
use screenflow_room::blob::RoomBlobRef;
use screenflow_room::call::CallSignal;
use screenflow_room::direct::{self, DirectIdentity, DirectPayload, DirectState, FriendAction};
use screenflow_room::direct_chat::{self, DirectChat, DirectEvent, DirectReceive, DirectTransport};
use screenflow_room::direct_store::{DirectContact, DirectRecord, DirectStore, FriendState};
use screenflow_room::net_time::NetTime;
use screenflow_room::packet::{ChatImage, RoomChatMessage};
use screenflow_room::{friends, log};
use screenflow_settings::settings::SettingsStore;
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use uuid::Uuid;

const TICK: Duration = Duration::from_secs(1);
/// Quantas mensagens de uma conversa ficam na tela.
const SHOWN: usize = 300;
const PROBLEM: &str = "O chat privado não abriu neste PC. Feche e abra o ScreenFlow de novo; se continuar, veja o registro em Configurações › Sobre.";
const NOT_WORKING: &str = "O chat privado não está funcionando neste PC.";

/// As salas abertas agora, a do chat primeiro: por onde uma mensagem privada chega na pessoa.
#[derive(Clone, Default)]
pub struct Routes(Arc<Mutex<Vec<Arc<NetworkRoom>>>>);

impl Routes {
    pub fn set(&self, rooms: Vec<Arc<NetworkRoom>>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = rooms;
    }

    pub fn rooms(&self) -> Vec<Arc<NetworkRoom>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// A chave do chat privado que a pessoa anuncia numa das salas.
    pub fn key_of(&self, peer: Uuid) -> Option<String> {
        self.rooms().iter().find_map(|room| room.identity_key_of(peer))
    }

    /// Baixa um arquivo da pessoa, por uma sala em que ela está.
    pub fn fetch(&self, peer: Uuid, blob: &RoomBlobRef) {
        if let Some(room) = self.rooms().iter().find(|room| room.identity_key_of(peer).is_some()) {
            room.fetch_blob(blob, &[peer]);
        }
    }
}

impl DirectTransport for Routes {
    fn can_reach(&self, peer: Uuid, identity_key: &str) -> bool {
        self.rooms().iter().any(|room| room.identity_key_of(peer).as_deref() == Some(identity_key))
    }

    // Nunca vai para alguém com o mesmo id que anuncia outra chave.
    fn send(&mut self, peer: Uuid, identity_key: &str, packet: Vec<u8>) -> bool {
        self.rooms().iter().any(|room| room.identity_key_of(peer).as_deref() == Some(identity_key) && room.send_direct(peer, &packet))
    }
}

/// O que aconteceu e pode virar aviso.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectNews {
    Message { peer: Uuid, name: String, id: u64, preview: String },
    Request { peer: Uuid, name: String },
    Accepted { peer: Uuid, name: String },
    /// O pedido desta pessoa não espera mais resposta.
    RequestGone(Uuid),
    Call(Uuid, CallSignal),
}

pub struct DirectService {
    self_id: Uuid,
    chat: Option<DirectChat<Routes>>,
    problem: Option<&'static str>,
    routes: Routes,
    /// A conversa aberta e as mensagens dela, da mais antiga para a mais nova.
    current: Option<Uuid>,
    messages: Vec<DirectRecord>,
    /// Quem estava nas salas da última vez.
    around: HashSet<Uuid>,
    /// Quem tem um pedido esperando a sua resposta.
    incoming: HashSet<Uuid>,
    next_tick: Instant,
    changed: bool,
}

impl DirectService {
    /// O chat privado desligado (as fotos das telas).
    pub fn off() -> Self {
        Self {
            self_id: Uuid::nil(),
            chat: None,
            problem: None,
            routes: Routes::default(),
            current: None,
            messages: Vec::new(),
            around: HashSet::new(),
            incoming: HashSet::new(),
            next_tick: Instant::now(),
            changed: false,
        }
    }

    /// Abre a identidade deste PC (criada na primeira vez) e as conversas guardadas. Antes de as salas abrirem, para elas
    /// anunciarem a chave.
    pub fn open(self_id: Uuid, data: &Path, store: &mut SettingsStore) -> Self {
        let mut service = Self { self_id, changed: true, ..Self::off() };
        match open_chat(self_id, &data.join("mensagens-diretas"), store, service.routes.clone()) {
            Ok(chat) => {
                if chat.pending_count() > 0 {
                    log::info(&format!("Chat privado: {} mensagem(ns) esperando para ir.", chat.pending_count()));
                }
                service.incoming = chat.store().all().filter(|c| c.friend == FriendState::Incoming).map(|c| c.id).collect();
                service.chat = Some(chat);
            }
            Err(error) => {
                log::warn(&format!("O chat privado não abriu: {error}"));
                service.problem = Some(PROBLEM);
            }
        }
        service
    }

    pub fn routes(&self) -> &Routes {
        &self.routes
    }

    pub fn public_key(&self) -> Option<String> {
        self.chat.as_ref().map(|chat| chat.public_key().to_owned())
    }

    /// Existe nesta sessão (as fotos das telas não têm chat privado).
    pub fn exists(&self) -> bool {
        !self.self_id.is_nil()
    }

    pub fn is_available(&self) -> bool {
        self.chat.is_some()
    }

    pub fn current(&self) -> Option<Uuid> {
        self.current
    }

    pub fn contact(&self, peer: Uuid) -> Option<&DirectContact> {
        self.chat.as_ref()?.store().find(peer)
    }

    pub fn name_of(&self, peer: Uuid) -> String {
        self.contact(peer).map(display_name).unwrap_or_else(|| "Alguém".into())
    }

    pub fn is_friend(&self, peer: Uuid) -> bool {
        self.contact(peer).is_some_and(|c| c.friend == FriendState::Friends)
    }

    /// Uma mensagem da conversa aberta.
    pub fn message(&self, author: Uuid, id: u64) -> Option<&DirectRecord> {
        self.messages.iter().find(|m| m.author == author && m.id == id)
    }

    pub fn messages(&self) -> &[DirectRecord] {
        &self.messages
    }

    pub fn safety_code(&self, peer: Uuid) -> Option<String> {
        self.chat.as_ref()?.safety_code(peer)
    }

    /// O código com a chave nova que a pessoa anuncia, para conferir antes de aceitar.
    fn changed_safety_code(&self, peer: Uuid) -> Option<String> {
        let chat = self.chat.as_ref()?;
        Some(direct::safety_code(chat.public_key(), chat.store().find(peer)?.changed_key.as_deref()?))
    }

    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    // ───────────────────────── A rede ─────────────────────────

    /// Um pacote do chat privado que chegou por esta sala.
    pub fn receive(&mut self, packet: &RoomDirectPacket, room: &NetworkRoom) {
        let Some(chat) = &mut self.chat else { return };
        let mut reply = |bytes: Vec<u8>| room.send_direct(packet.sender, &bytes);
        let result = chat.receive(packet.kind, packet.sender, &packet.sender_name, Some(&packet.identity_key), &packet.body, NetTime::now(), &mut reply);
        if result == DirectReceive::KeyChanged {
            log::info(&format!("Chat privado: {} apareceu com outra chave; nada entra até você aceitar.", packet.sender_name));
        }
    }

    /// Alguém entrou, saiu ou mudou numa sala: as chaves e as fotos de quem você conhece, e o que esperava por quem chegou.
    pub fn rooms_changed(&mut self) {
        let Some(chat) = &mut self.chat else { return };
        let mut around = HashSet::new();
        for room in self.routes.rooms() {
            for peer in room.peers() {
                let new = !around.insert(peer.id);
                if new || chat.store().find(peer.id).is_none() {
                    continue;
                }
                if let Some(avatar) = peer.presence.avatar.as_ref().map(|a| &a.id)
                    && let Some(contact) = chat.store_mut().find_mut(peer.id)
                    && contact.avatar.as_ref() != Some(avatar)
                {
                    contact.avatar = Some(avatar.clone());
                    chat.store_mut().save_contacts();
                }
                if let Some(key) = &peer.presence.identity_key {
                    chat.notice_key(peer.id, &peer.presence.name, key);
                }
                if !self.around.contains(&peer.id) {
                    chat.peer_appeared(peer.id, NetTime::now());
                }
            }
        }
        let back = self.current.is_some_and(|peer| around.contains(&peer) && !self.around.contains(&peer));
        self.around = around;
        self.changed = true;
        if back {
            self.fetch_missing();
        }
    }

    /// Manda de novo o que ainda não foi confirmado. Devolve quando isto precisa rodar de novo.
    pub fn tick(&mut self) -> Option<Duration> {
        let chat = self.chat.as_mut()?;
        if chat.pending_count() == 0 {
            return None;
        }
        let now = Instant::now();
        if now >= self.next_tick {
            self.next_tick = now + TICK;
            chat.tick(NetTime::now());
        }
        Some(self.next_tick - now)
    }

    /// O que mudou nas conversas. `showing`: a conversa aberta está na frente de quem usa.
    pub fn poll(&mut self, showing: bool) -> Vec<DirectNews> {
        let mut news = Vec::new();
        let Some(events) = self.chat.as_mut().map(DirectChat::take_events) else { return news };
        let mut reload = false;
        for event in events {
            self.changed = true;
            match event {
                DirectEvent::MessageChanged(peer, record) => {
                    reload |= self.current == Some(peer);
                    if record.state == DirectState::Received && record.friend == FriendAction::None {
                        self.fetch(peer, &record);
                        if !(showing && self.current == Some(peer)) {
                            news.push(DirectNews::Message { peer, name: self.name_of(peer), id: record.id, preview: direct_chat::preview(&record) });
                        }
                    }
                }
                DirectEvent::ContactChanged(peer) => {
                    let waits = self.contact(peer).is_some_and(|c| c.friend == FriendState::Incoming);
                    if waits {
                        self.incoming.insert(peer);
                    } else if self.incoming.remove(&peer) {
                        news.push(DirectNews::RequestGone(peer));
                    }
                }
                DirectEvent::FriendRequestReceived(peer) => {
                    self.incoming.insert(peer);
                    news.push(DirectNews::Request { peer, name: self.name_of(peer) });
                }
                DirectEvent::FriendChangedByPeer(peer, was, now) => {
                    if was == FriendState::Outgoing && now == FriendState::Friends {
                        news.push(DirectNews::Accepted { peer, name: self.name_of(peer) });
                    }
                }
                DirectEvent::CallSignal(peer, signal) => news.push(DirectNews::Call(peer, signal)),
                DirectEvent::MessageUpdated(peer, _) => reload |= self.current == Some(peer),
                DirectEvent::MessageRemoved(peer, author, id) => {
                    if self.current == Some(peer) {
                        self.messages.retain(|m| !(m.author == author && m.id == id));
                    }
                }
            }
        }
        if reload {
            self.reload();
        }
        news
    }

    /// Baixa já o que veio na mensagem (cifrado: só a mensagem tem a chave).
    fn fetch(&self, peer: Uuid, record: &DirectRecord) {
        let image = record.image.as_ref().map(|i| RoomBlobRef { id: i.blob_id.clone(), size: i.size });
        for blob in image.into_iter().chain(record.voice.as_ref().map(|v| v.blob())).chain(record.sticker.as_ref().map(|s| s.blob())) {
            self.routes.fetch(peer, &blob);
        }
    }

    fn fetch_missing(&self) {
        let Some(peer) = self.current else { return };
        for record in self.messages.iter().filter(|m| m.author != self.self_id) {
            self.fetch(peer, record);
        }
    }

    // ───────────────────────── Conversas ─────────────────────────

    /// Abre (ou começa) a conversa com alguém. O erro diz por que não deu.
    pub fn open_with(&mut self, peer: Uuid, name: &str) -> Result<(), String> {
        let key = self.routes.key_of(peer);
        let Some(chat) = &mut self.chat else { return Err(self.problem.unwrap_or(NOT_WORKING).into()) };
        if key.is_none() && chat.store().find(peer).is_none() {
            return Err(format!(
                "{name} está numa versão antiga do ScreenFlow, sem mensagens diretas. Quando atualizar para a 1.5.0, dá para conversar."
            ));
        }
        let name = if name.is_empty() { self.name_of(peer) } else { name.to_owned() };
        let chat = self.chat.as_mut().ok_or(NOT_WORKING)?;
        chat.open(peer, &name, key.as_deref())?;
        self.show(Some(peer));
        Ok(())
    }

    /// Troca a conversa aberta (nada: nenhuma).
    pub fn show(&mut self, peer: Option<Uuid>) {
        self.changed = true;
        self.current = peer.filter(|peer| self.contact(*peer).is_some());
        self.reload();
        self.fetch_missing();
    }

    fn reload(&mut self) {
        self.messages = match (self.current, &mut self.chat) {
            (Some(peer), Some(chat)) => {
                let mut messages = chat.store_mut().load(peer, SHOWN);
                messages.retain(|m| m.friend == FriendAction::None);
                messages
            }
            _ => Vec::new(),
        };
    }

    /// A conversa aberta foi vista. Devolve de quem ela é, se tinha algo sem ler.
    pub fn mark_read(&mut self) -> Option<Uuid> {
        let peer = self.current?;
        let chat = self.chat.as_mut()?;
        let unread = chat.store().find(peer).is_some_and(|c| c.unread > 0);
        chat.mark_read(peer);
        unread.then_some(peer)
    }

    /// Manda na conversa aberta. O erro diz por que não deu.
    pub fn send(&mut self, payload: &DirectPayload) -> Result<(), String> {
        let peer = self.current.ok_or("Escolha uma conversa.")?;
        let chat = self.chat.as_mut().ok_or(self.problem.unwrap_or(NOT_WORKING))?;
        chat.send(peer, payload, NetTime::now()).map(|_| ()).ok_or_else(|| "A mensagem está vazia.".into())
    }

    /// (2.1.2) Muda o texto de uma mensagem sua na conversa aberta.
    pub fn edit(&mut self, id: u64, text: &str) -> Result<(), &'static str> {
        let peer = self.current.ok_or("Escolha uma conversa.")?;
        let chat = self.chat.as_mut().ok_or(self.problem.unwrap_or(NOT_WORKING))?;
        chat.edit_message(peer, id, text, NetTime::now())
    }

    /// (2.1.2) Põe ou tira a sua reação.
    pub fn react(&mut self, author: Uuid, id: u64, emoji: i32) -> Result<(), &'static str> {
        let peer = self.current.ok_or("Escolha uma conversa.")?;
        let emoji = u8::try_from(emoji).ok().filter(|e| usize::from(*e) < REACTION_EMOJIS.len()).ok_or("Nas conversas privadas só os emojis padrão.")?;
        let chat = self.chat.as_mut().ok_or(self.problem.unwrap_or(NOT_WORKING))?;
        chat.toggle_reaction(peer, author, id, emoji, NetTime::now())
    }

    /// (2.1.2) Apaga uma mensagem sua para os dois.
    pub fn delete(&mut self, id: u64) -> Result<(), &'static str> {
        let peer = self.current.ok_or("Escolha uma conversa.")?;
        let chat = self.chat.as_mut().ok_or(self.problem.unwrap_or(NOT_WORKING))?;
        chat.delete_message(peer, id, NetTime::now())
    }

    /// Encaminhar: manda para alguém sem abrir a conversa.
    pub fn send_to(&mut self, peer: Uuid, payload: &DirectPayload) -> Result<(), String> {
        let chat = self.chat.as_mut().ok_or(self.problem.unwrap_or(NOT_WORKING))?;
        chat.send(peer, payload, NetTime::now()).map(|_| ()).ok_or_else(|| "a conversa não existe mais.".into())
    }

    /// Para quem dá para encaminhar: fora quem só pediu amizade, quem você bloqueou e quem está com a chave trocada.
    pub fn forward_contacts(&self) -> Vec<(Uuid, String)> {
        let contacts = self.chat.as_ref().map(|chat| chat.store().contacts()).unwrap_or_default();
        contacts
            .iter()
            .filter(|c| !is_request_only(c) && c.friend != FriendState::Blocked && c.changed_key.is_none())
            .map(|c| (c.id, display_name(c)))
            .collect()
    }

    pub fn accept_key(&mut self) {
        if let (Some(peer), Some(chat)) = (self.current, &mut self.chat) {
            chat.accept_key(peer, NetTime::now());
        }
    }

    pub fn keep_key(&mut self) {
        if let (Some(peer), Some(chat)) = (self.current, &mut self.chat) {
            chat.keep_key(peer);
        }
    }

    pub fn remove(&mut self, peer: Uuid) {
        if self.current == Some(peer) {
            self.show(None);
        }
        if let Some(chat) = &mut self.chat {
            chat.remove(peer);
        }
    }

    // ───────────────────────── Amigos ─────────────────────────

    /// Pede amizade. O erro diz por que não deu.
    pub fn request_friend(&mut self, peer: Uuid, name: &str) -> Result<(), String> {
        let key = self.routes.key_of(peer);
        let chat = self.chat.as_mut().ok_or(self.problem.unwrap_or(NOT_WORKING))?;
        chat.request_friend(peer, name, key.as_deref(), NetTime::now()).map_or(Ok(()), Err)
    }

    /// Aceita, desfaz (ou recusa), bloqueia ou libera alguém.
    pub fn change_friend(&mut self, peer: Uuid, change: FriendChange) {
        let Some(chat) = &mut self.chat else { return };
        let now = NetTime::now();
        match change {
            FriendChange::Accept => chat.accept_friend(peer, now),
            FriendChange::End => chat.end_friend(peer, now),
            FriendChange::Block => chat.block_friend(peer, now),
            FriendChange::Unblock => chat.unblock_friend(peer),
        }
    }

    // ───────────────────────── Chamadas ─────────────────────────

    pub fn chat(&self) -> Option<&DirectChat<Routes>> {
        self.chat.as_ref()
    }

    pub fn chat_mut(&mut self) -> Option<&mut DirectChat<Routes>> {
        self.chat.as_mut()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendChange {
    Accept,
    /// Recusa um pedido, cancela o seu ou desfaz a amizade.
    End,
    Block,
    Unblock,
}

fn open_chat(self_id: Uuid, folder: &Path, store: &mut SettingsStore, routes: Routes) -> Result<DirectChat<Routes>, String> {
    let settings = &mut store.current;
    let mut save = false;
    let identity = match settings.direct_identity_key.as_deref().and_then(DirectIdentity::import) {
        Some(identity) => identity,
        None => {
            if settings.direct_identity_key.is_some() {
                log::warn("A chave do chat privado guardada não abriu: este PC passa a ter uma chave nova.");
            }
            let identity = DirectIdentity::create();
            settings.direct_identity_key = Some(identity.export().to_vec());
            save = true;
            identity
        }
    };
    let key = match settings.direct_history_key.clone().filter(|key| key.len() == 32) {
        Some(key) => key,
        None => {
            // As conversas guardadas foram cifradas com uma chave que não abre mais (outro PC ou outra conta do Windows):
            // ficam de lado numa pasta, sem misturar com as novas.
            set_aside(folder);
            let mut key = vec![0u8; 32];
            rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut key);
            settings.direct_history_key = Some(key.clone());
            save = true;
            key
        }
    };
    if save {
        store.save().map_err(|error| format!("a chave não foi guardada: {error}"))?;
    }
    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let mut chat = DirectChat::new(self_id, identity, DirectStore::new(folder, &key)?, routes)?;
    chat.restore_outbox();
    Ok(chat)
}

fn set_aside(folder: &Path) {
    if !folder.is_dir() || std::fs::read_dir(folder).is_ok_and(|mut files| files.next().is_none()) {
        return;
    }
    let mut aside = folder.as_os_str().to_owned();
    aside.push(format!("-sem-chave-{}", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    match std::fs::rename(folder, &aside) {
        Ok(()) => log::warn(&format!("As conversas privadas guardadas não abrem mais neste PC: ficaram em {}.", Path::new(&aside).display())),
        Err(error) => log::warn(&format!("As conversas privadas antigas não foram postas de lado: {error}")),
    }
}

fn display_name(contact: &DirectContact) -> String {
    if contact.name.trim().is_empty() { "Alguém".into() } else { contact.name.clone() }
}

/// A pessoa só pediu amizade: não é conversa até alguém escrever.
fn is_request_only(contact: &DirectContact) -> bool {
    contact.from_request && contact.last_preview.is_none() && contact.friend != FriendState::Friends
}

/// "RADMIN", "TAILSCALE", "REDE LOCAL" ou vazio.
pub fn network_of(address: IpAddr) -> &'static str {
    match classify(None, None, address) {
        NetworkKind::Radmin => "RADMIN",
        NetworkKind::Tailscale => "TAILSCALE",
        NetworkKind::Local => "REDE LOCAL",
        _ => "",
    }
}

fn label_of(person: &Person) -> String {
    person.watch.filter(|_| person.live && !person.via_server).map(|(address, _)| network_of(address)).unwrap_or_default().into()
}

// ───────────────────────── Para as telas ─────────────────────────

/// Alguém numa das suas salas agora, e onde ("Amigos do CS"; a sala da rede: "sala da rede").
struct Seen<'a> {
    person: &'a Person,
    place: String,
    in_network_room: bool,
}

fn everyone(rooms: &RoomService) -> HashMap<Uuid, Seen<'_>> {
    let mut all = HashMap::new();
    for server in rooms.servers() {
        for person in server.people() {
            all.entry(person.id).or_insert_with(|| Seen {
                person,
                place: server.name().map_or_else(|| "sala da rede".into(), str::to_owned),
                in_network_room: server.name().is_none(),
            });
        }
    }
    all
}

/// Passa para a janela as conversas, a conversa aberta e o Início.
pub fn fill(service: &DirectService, rooms: &RoomService, me: &str, clock: &Clock, model: &mut Model) {
    let around = everyone(rooms);
    let contacts = service.chat.as_ref().map(|chat| chat.store().contacts()).unwrap_or_default();
    model.direct_unread = service.chat.as_ref().map_or(0, |chat| chat.store().unread().max(0) as u32);
    model.direct_empty = service.problem.unwrap_or_default().into();
    model.direct = contacts
        .iter()
        .filter(|contact| !is_request_only(contact))
        .map(|contact| DirectRow {
            id: contact.id.to_string(),
            name: display_name(contact),
            palette: rows::palette(contact.id),
            online: around.contains_key(&contact.id),
            status_text: status_text(contact, around.get(&contact.id)),
            unread: contact.unread.max(0) as u32,
            selected: service.current == Some(contact.id),
            key_changed: contact.changed_key.is_some(),
            preview: contact.last_preview.clone().unwrap_or_else(|| "Nenhuma mensagem ainda".into()),
        })
        .collect();

    let friends = &mut model.home.friends;
    friends.clear();
    for contact in contacts.iter().filter(|c| c.friend != FriendState::None) {
        friends.push(friend_row(contact, around.get(&contact.id), rooms, &contacts, &around));
    }
    let mut streams: Vec<StreamRow> = around
        .values()
        .filter(|seen| seen.person.live && seen.person.id != service.self_id)
        .map(|Seen { person, .. }| StreamRow {
            id: person.id.to_string(),
            name: person.name.clone(),
            palette: rows::palette(person.id),
            detail: person.status_text.clone(),
            action_text: person.action_text().into(),
            network_label: label_of(person),
            is_friend: service.is_friend(person.id),
        })
        .collect();
    streams.sort_by(|a, b| b.is_friend.cmp(&a.is_friend).then_with(|| rows::by_name(&a.name, &b.name)));
    model.home.streams = streams;
    let known = |id: Uuid| contacts.iter().any(|c| c.id == id && c.friend != FriendState::None);
    let mut suggestions: Vec<Suggestion> = around
        .values()
        .filter(|seen| service.is_available() && seen.person.can_message && seen.person.id != service.self_id && !known(seen.person.id))
        .map(|Seen { person, .. }| Suggestion {
            id: person.id.to_string(),
            name: person.name.clone(),
            palette: rows::palette(person.id),
            status_text: person.status_text.clone(),
        })
        .collect();
    suggestions.sort_by(|a, b| rows::by_name(&a.name, &b.name));
    model.home.suggestions = suggestions;

    let chat = &mut model.direct_chat;
    let open = service.current.and_then(|peer| contacts.iter().find(|c| c.id == peer));
    let Some(contact) = open else {
        chat.direct = None;
        chat.key.clear();
        chat.messages.clear();
        return;
    };
    let name = display_name(contact);
    let seen = around.get(&contact.id);
    chat.title.clone_from(&name);
    chat.show_messages(format!("dm/{}", contact.id.simple()), message_rows(&service.messages, service.self_id, me, &name, clock));
    chat.banner = contact.changed_key.as_ref().map(|_| KeyBanner {
        title: format!("A chave de {name} mudou"),
        text: "Acontece quando a pessoa reinstala o ScreenFlow ou usa outro PC, mas também pode ser alguém se passando por ela. Nada do que chega com a chave nova aparece até você aceitar.".to_owned()
            + &service.changed_safety_code(contact.id).map(|code| format!(" Antes, confira com a pessoa por voz se o código novo é {code}.")).unwrap_or_default(),
    });
    chat.direct = Some(DirectPerson {
        id: contact.id.to_string(),
        palette: rows::palette(contact.id),
        online: seen.is_some(),
        status_text: status_text(contact, seen),
        has_key: contact.identity_key.is_some(),
        safety_code: service.safety_code(contact.id).unwrap_or_default(),
        name,
    });
}

fn status_text(contact: &DirectContact, seen: Option<&Seen>) -> String {
    match seen {
        _ if contact.identity_key.is_none() => "Esperando a pessoa aparecer com o ScreenFlow 1.5.0".into(),
        None => "Offline · a mensagem vai quando ela aparecer".into(),
        Some(seen) if seen.in_network_room => "Online na sala da rede".into(),
        Some(seen) => format!("Online em {}", seen.place),
    }
}

fn friend_row(contact: &DirectContact, seen: Option<&Seen>, rooms: &RoomService, contacts: &[&DirectContact], around: &HashMap<Uuid, Seen>) -> FriendRow {
    let name = display_name(contact);
    let person = seen.map(|s| s.person);
    let mates = rooms.servers().flat_map(|server| server.voice_channels()).find(|channel| channel.members.iter().any(|m| m.id == contact.id));
    FriendRow {
        id: contact.id.to_string(),
        palette: rows::palette(contact.id),
        state: match contact.friend {
            FriendState::Incoming => model::FriendState::Incoming,
            FriendState::Outgoing => model::FriendState::Outgoing,
            FriendState::Blocked => model::FriendState::Blocked,
            _ => model::FriendState::Friend,
        },
        online: seen.is_some(),
        activity: seen
            .map(|s| if s.person.status_text.is_empty() || s.person.status_text == "Online" { format!("Online · {}", s.place) } else { s.person.status_text.clone() })
            .unwrap_or_default(),
        doing: person.is_some_and(|p| p.activity.as_ref().is_some_and(|a| !a.is_empty())),
        live: person.is_some_and(|p| p.live),
        party: person.is_some_and(|p| p.live && p.party),
        in_voice: person.is_some_and(|p| p.in_voice),
        action_text: person.map(|p| p.action_text().into()).unwrap_or_default(),
        network_label: person.map(label_of).unwrap_or_default(),
        name_warning: if contact.friend == FriendState::Incoming { look_alike(contact, &name, contacts, around).into() } else { String::new() },
        voice_mates: mates.map(|channel| channel.members.iter().take(8).map(|m| (m.name.clone(), rows::palette(m.id))).collect()).unwrap_or_default(),
        name,
    }
}

/// O pedido usa o nome de outra pessoa que você já conhece: pode ser alguém se passando por ela.
fn look_alike(contact: &DirectContact, name: &str, contacts: &[&DirectContact], around: &HashMap<Uuid, Seen>) -> &'static str {
    for other in contacts.iter().filter(|o| o.id != contact.id && friends::look_alike(Some(&o.name), Some(name))) {
        if other.friend == FriendState::Friends {
            return "Mesmo nome de um amigo seu, mas é outra pessoa (outra chave).";
        }
        if other.last_preview.is_some() || other.friend == FriendState::Outgoing {
            return "Mesmo nome de alguém com quem você conversa, mas é outra pessoa (outra chave).";
        }
    }
    if around.values().any(|seen| seen.person.id != contact.id && friends::look_alike(Some(&seen.person.name), Some(name))) {
        return "Mesmo nome de outra pessoa que está nas suas salas agora.";
    }
    ""
}

/// Uma mensagem privada como as dos canais, para as telas tratarem as duas do mesmo jeito.
pub fn as_room_message(record: &DirectRecord, author: &str) -> RoomChatMessage {
    let mut message = RoomChatMessage::new(record.author, author, record.id, record.time.to_unix_ms(), record.text.clone());
    message.image = record.image.as_ref().map(|i| ChatImage { id: i.blob_id.clone(), size: i.size, width: i.width, height: i.height });
    message.file.clone_from(&record.file);
    message.voice.clone_from(&record.voice);
    message.sticker.clone_from(&record.sticker);
    message.reply.clone_from(&record.reply);
    message.forwarded = record.forwarded;
    message
}

fn message_rows(records: &[DirectRecord], self_id: Uuid, me: &str, other: &str, clock: &Clock) -> Vec<Message> {
    let messages: Vec<RoomChatMessage> = records.iter().map(|r| as_room_message(r, if r.author == self_id { me } else { other })).collect();
    let mut rows = rows::message_rows(&messages, self_id, me, clock);
    let last_mine = records.iter().rposition(|r| r.author == self_id);
    for (index, (row, record)) in rows.iter_mut().zip(records).enumerate() {
        row.mentions_me = false;
        // "Entregue" só na sua última mensagem; as que esperam mostram sempre.
        row.edited = record.edited;
        row.can_react = true;
        row.reactions = REACTION_EMOJIS
            .iter()
            .zip(0u8..)
            .filter_map(|(emoji, index)| {
                let who: Vec<Uuid> = record.reactions.iter().filter(|r| r.1 == index).map(|r| r.0).collect();
                (!who.is_empty()).then(|| Reaction { index: i32::from(index), text: (*emoji).to_owned(), blob: None, count: who.len(), mine: who.contains(&self_id) })
            })
            .collect();
        row.delivery = match record.state {
            DirectState::Delivered if last_mine == Some(index) && record.read => Some(Delivery::Read),
            DirectState::Pending => Some(Delivery::Pending),
            DirectState::Sent => Some(Delivery::Sent),
            DirectState::Delivered if last_mine == Some(index) => Some(Delivery::Delivered),
            _ => None,
        };
    }
    rows
}
