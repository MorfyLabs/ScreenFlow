//! As conversas privadas deste PC (1.5.0). Porta de `Room/DirectChat.cs`: manda (com fila e reenvio até a outra pessoa
//! confirmar), recebe (confere quem mandou, abre, guarda e confirma) e cuida da chave de cada pessoa. A primeira chave
//! que a pessoa mostra fica guardada (como no WhatsApp e no Signal); se aparecer outra com o mesmo id, nada entra até
//! você aceitar, e o código de segurança serve para conferir com ela.
//!
//! Os avisos (mensagem nova, pessoa mudou, pedido de amizade, sinal de chamada) ficam numa fila: quem usa chama
//! [`DirectChat::take_events`] depois de cada operação, na mesma ordem em que a versão em C# dispara os eventos.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use crate::call::{CallReplayGuard, CallSignal, CallSignalVerdict};
use crate::dict::DotnetDict;
use crate::direct::{DirectUpdate, self, DirectIdentity, DirectPayload, DirectState, FriendAction};
use crate::direct_store::{DirectContact, DirectRecord, DirectStore, FriendState, KEEP};
use crate::net_time::NetTime;
use crate::packet::{RoomPacketType, MAX_TEXT_LENGTH};
use crate::room_state::RateLimiter;
use crate::text;

/// Mensagens suas esperando para ir (as mais antigas continuam guardadas e voltam para a fila ao abrir).
pub const MAX_OUTBOX: usize = 400;
/// Na volta de alguém, quantas mensagens vão por pessoa a cada [`DirectChat::tick`].
pub const SENDS_PER_TICK: usize = 6;
pub const FAST_ATTEMPTS: u32 = 8;
pub const PREVIEW_LENGTH: usize = 90;
pub const FAST_RETRY_MS: i64 = 3_000;
pub const SLOW_RETRY_MS: i64 = 30_000;
const MAX_FUTURE_MS: i64 = 60_000;
const MAX_PAST_MS: i64 = 30 * 24 * 3_600_000;
/// Quantas conversas novas, puxadas por outras pessoas, podem abrir de uma vez, e depois uma por minuto.
pub const NEW_CONVERSATION_BURST: i32 = 10;
pub const NEW_CONVERSATIONS_PER_SECOND: f64 = 1.0 / 60.0;
/// Quantos pedidos de amizade de outras pessoas podem esperar resposta.
pub const MAX_INCOMING: usize = 50;
/// Quantos pedidos seus podem esperar resposta.
pub const MAX_OUTGOING: usize = 100;

/// Por onde o chat privado chega até as pessoas: as salas e os servidores abertos neste PC.
pub trait DirectTransport {
    /// A pessoa está agora numa sala ou servidor aberto aqui, anunciando esta chave do chat privado.
    fn can_reach(&self, peer: Uuid, identity_key: &str) -> bool;
    /// Manda o pacote para a pessoa, pela sala em que ela anuncia esta chave. `false` se ela não está em nenhuma.
    fn send(&mut self, peer: Uuid, identity_key: &str, packet: Vec<u8>) -> bool;
}

/// O que aconteceu com um pacote do chat privado que chegou.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectReceive {
    /// Não era para este PC, não abriu (foi mexido ou não é da conversa) ou não tem como responder.
    Ignored,
    /// Mensagem nova: guardada e confirmada.
    Message,
    /// Mensagem que já tinha chegado (a confirmação se perdeu): só confirma de novo.
    Duplicate,
    /// A outra pessoa confirmou que recebeu uma mensagem sua.
    Delivered,
    /// A chave da pessoa não é a guardada: nada dela entra até você aceitar a chave nova.
    KeyChanged,
    /// Pacote de amizade (pedido, aceitação ou fim): guardado e confirmado.
    Friend,
    /// Sinal de chamada: vai para [`DirectEvent::CallSignal`]. Não é guardado, não conta como não lido e não é confirmado.
    Call,
}

/// Os avisos do chat privado (os eventos da versão em C#).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectEvent {
    /// Uma mensagem entrou na conversa com a pessoa, ou uma sua mudou de estado (saiu, chegou).
    MessageChanged(Uuid, Box<DirectRecord>),
    /// A pessoa mudou na lista: nome, não lidas, última mensagem ou a chave.
    ContactChanged(Uuid),
    /// Alguém pediu para ser seu amigo.
    FriendRequestReceived(Uuid),
    /// Chegou um sinal de chamada (já conferido contra repetição e validade).
    CallSignal(Uuid, CallSignal),
    /// (2.1.2) Uma mensagem foi apagada para os dois: (conversa, autor, número).
    MessageRemoved(Uuid, Uuid, u64),
    /// (2.1.2) Uma mensagem que já existia mudou (texto, reação, "lida"): não é mensagem nova.
    MessageUpdated(Uuid, Box<DirectRecord>),
    /// A amizade com a pessoa mudou por causa dela: quem era e quem passou a ser.
    FriendChangedByPeer(Uuid, FriendState, FriendState),
}

struct Outgoing {
    record: DirectRecord,
    attempts: u32,
    next: NetTime,
}

type IdSource = Box<dyn FnMut() -> u64 + Send>;
type Clock = Box<dyn FnMut() -> NetTime + Send>;

/// As conversas privadas deste PC. Use sempre da mesma thread.
pub struct DirectChat<T: DirectTransport> {
    self_id: Uuid,
    identity: DirectIdentity,
    store: DirectStore,
    transport: T,
    outbox: DotnetDict<(Uuid, u64), Outgoing>,
    seen: HashMap<Uuid, HashSet<u64>>,
    calls: CallReplayGuard,
    new_conversations: RateLimiter<bool>,
    events: Vec<DirectEvent>,
    new_id: IdSource,
    /// (2.1.2) Avisar "li" ao abrir a conversa (a versão em C# não tinha).
    read_receipts: bool,
    clock: Clock,
}

fn random_id() -> u64 {
    use rand_core::RngCore;
    let mut bytes = [0u8; 8];
    rand_core::OsRng.fill_bytes(&mut bytes);
    u64::from_le_bytes(bytes) | 1 // nunca 0
}


impl<T: DirectTransport> DirectChat<T> {
    pub fn new(self_id: Uuid, identity: DirectIdentity, store: DirectStore, transport: T) -> Result<Self, String> {
        if self_id.is_nil() {
            return Err("Id vazio.".into());
        }
        Ok(Self {
            self_id,
            identity,
            store,
            transport,
            outbox: DotnetDict::new(),
            seen: HashMap::new(),
            calls: CallReplayGuard::new(),
            new_conversations: RateLimiter::new(NEW_CONVERSATION_BURST, NEW_CONVERSATIONS_PER_SECOND),
            events: Vec::new(),
            new_id: Box::new(random_id),
            read_receipts: true,
            clock: Box::new(NetTime::now),
        })
    }

    /// Sem o aviso de "li" (os testes que comparam com a versão em C#).
    pub fn without_read_receipts(mut self) -> Self {
        self.read_receipts = false;
        self
    }

    /// Troca o sorteio dos números das mensagens (os testes repetem os da versão em C#).
    pub fn with_id_source(mut self, source: impl FnMut() -> u64 + Send + 'static) -> Self {
        self.new_id = Box::new(source);
        self
    }

    /// Troca o relógio usado quando uma pessoa entra na lista (o `UtcNow` do C#).
    pub fn with_clock(mut self, clock: impl FnMut() -> NetTime + Send + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    pub fn self_id(&self) -> Uuid {
        self.self_id
    }

    pub fn store(&self) -> &DirectStore {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut DirectStore {
        &mut self.store
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Devolve o armazenamento e o transporte (ao fechar).
    pub fn into_parts(self) -> (DirectStore, T) {
        (self.store, self.transport)
    }

    /// A chave pública deste PC no chat privado (vai na presença).
    pub fn public_key(&self) -> &str {
        self.identity.public_key()
    }

    /// Mensagens suas que ainda não chegaram.
    pub fn pending_count(&self) -> usize {
        self.outbox.len()
    }

    /// Os avisos desde a última chamada, na ordem em que aconteceram.
    pub fn take_events(&mut self) -> Vec<DirectEvent> {
        std::mem::take(&mut self.events)
    }

    /// O código de segurança da conversa (20 números). `None` sem a chave da pessoa.
    pub fn safety_code(&self, peer: Uuid) -> Option<String> {
        let key = self.store.find(peer)?.identity_key.as_deref()?;
        Some(direct::safety_code(self.public_key(), key))
    }

    /// Ao abrir: as mensagens suas que não tinham chegado voltam para a fila (vão quando a pessoa aparecer).
    pub fn restore_outbox(&mut self) {
        let mut changed = false;
        let pending: Vec<Uuid> = self.store.contacts().into_iter().filter(|c| c.has_pending).map(|c| c.id).collect();
        for peer in pending {
            let waiting: Vec<DirectRecord> = self
                .store
                .load(peer, KEEP)
                .into_iter()
                .filter(|r| r.author == self.self_id && matches!(r.state, DirectState::Pending | DirectState::Sent))
                .collect();
            let skip = waiting.len().saturating_sub(50);
            for record in waiting.iter().skip(skip) {
                self.queue(peer, record.clone(), NetTime::MIN);
            }
            if !waiting.is_empty() {
                continue;
            }
            if let Some(contact) = self.store.find_mut(peer) {
                contact.has_pending = false;
            }
            changed = true;
        }
        if changed {
            self.store.save_contacts();
        }
    }

    /// Abre (ou continua) a conversa com alguém que você vê numa sala. Na primeira vez, a chave que a pessoa anuncia
    /// fica guardada.
    pub fn open(&mut self, peer: Uuid, name: &str, announced_key: Option<&str>) -> Result<&DirectContact, String> {
        if peer.is_nil() || peer == self.self_id {
            return Err("Conversa com você mesmo.".into());
        }
        self.upsert(peer, &text::clean_name(Some(name)), true);
        let contact = self.store.find_mut(peer).ok_or("Conversas demais.")?;
        contact.from_request = false;
        if let Some(key) = announced_key {
            notice(contact, key);
        }
        self.store.save_contacts();
        self.events.push(DirectEvent::ContactChanged(peer));
        self.store.find(peer).ok_or_else(|| "Conversas demais.".into())
    }

    /// A chave que alguém com quem você conversa anuncia agora. Sem chave guardada, guarda; com outra guardada, marca a
    /// troca. Também atualiza o nome.
    pub fn notice_key(&mut self, peer: Uuid, name: &str, announced_key: &str) {
        let Some(contact) = self.store.find_mut(peer) else { return };
        let mut changed = rename(contact, name);
        changed |= notice(contact, announced_key);
        if !changed {
            return;
        }
        self.store.save_contacts();
        self.events.push(DirectEvent::ContactChanged(peer));
    }

    /// A pessoa apareceu (numa sala ou servidor): as mensagens esperando por ela vão já.
    pub fn peer_appeared(&mut self, peer: Uuid, now: NetTime) {
        for ((owner, _), item) in self.outbox.iter_mut() {
            if *owner != peer {
                continue;
            }
            item.attempts = 0;
            item.next = now;
        }
    }

    /// Aceita a chave nova da pessoa (ela reinstalou o ScreenFlow ou trocou de PC, e você conferiu).
    pub fn accept_key(&mut self, peer: Uuid, now: NetTime) {
        let Some(contact) = self.store.find_mut(peer) else { return };
        let Some(next) = contact.changed_key.take() else { return };
        contact.identity_key = Some(next);
        self.store.save_contacts();
        self.peer_appeared(peer, now);
        self.events.push(DirectEvent::ContactChanged(peer));
    }

    /// Continua com a chave guardada (a nova some do aviso; se ela aparecer de novo, o aviso volta).
    pub fn keep_key(&mut self, peer: Uuid) {
        let Some(contact) = self.store.find_mut(peer) else { return };
        if contact.changed_key.take().is_none() {
            return;
        }
        self.store.save_contacts();
        self.events.push(DirectEvent::ContactChanged(peer));
    }

    pub fn mark_read(&mut self, peer: Uuid) {
        // (2.1.2) Avisa quem mandou que as mensagens foram vistas.
        if self.read_receipts
            && self.store.find(peer).is_some_and(|c| c.unread > 0)
            && let Some(last) = self.store.load(peer, usize::MAX).into_iter().rfind(|r| r.author == peer && r.friend == FriendAction::None)
        {
            self.send_update(peer, DirectUpdate::Read { id: last.id }, NetTime::now());
        }
        let Some(contact) = self.store.find_mut(peer) else { return };
        if contact.unread <= 0 {
            return;
        }
        contact.unread = 0;
        self.store.save_contacts();
        self.events.push(DirectEvent::ContactChanged(peer));
    }

    /// Apaga a conversa deste PC (as mensagens suas que não tinham chegado não vão mais).
    pub fn remove(&mut self, peer: Uuid) {
        let drop: Vec<(Uuid, u64)> =
            self.outbox.iter().filter(|(k, item)| k.0 == peer && item.record.friend == FriendAction::None).map(|(k, _)| *k).collect();
        for key in drop {
            self.outbox.remove(&key);
        }
        self.seen.remove(&peer);
        if self.store.find(peer).is_some_and(|c| c.friend != FriendState::None) {
            // Amigo (ou pedido): some só a conversa; a pessoa continua na lista de amigos.
            self.store.clear_history(peer);
            let has_pending = self.outbox.keys().any(|k| k.0 == peer);
            let contact = self.store.find_mut(peer).unwrap();
            contact.last_preview = None;
            contact.unread = 0;
            contact.has_pending = has_pending;
            self.store.save_contacts();
        } else {
            self.store.remove(peer);
        }
        self.events.push(DirectEvent::ContactChanged(peer));
    }

    /// Pede amizade a alguém que você vê numa sala. Se a pessoa já tinha pedido, vira amizade na hora. Devolve um
    /// motivo quando não deu (`None`: feito).
    pub fn request_friend(&mut self, peer: Uuid, name: &str, announced_key: Option<&str>, now: NetTime) -> Option<String> {
        if peer.is_nil() || peer == self.self_id {
            return Some("Esse é você mesmo.".into());
        }
        if announced_key.is_none() && self.store.find(peer).and_then(|c| c.identity_key.as_ref()).is_none() {
            return Some("A pessoa está numa versão antiga do ScreenFlow, sem pedidos de amizade.".into());
        }
        if self.store.find(peer).is_none() {
            if self.open(peer, name, announced_key).is_err() {
                return Some("Conversas demais.".into());
            }
        } else if let Some(key) = announced_key {
            self.notice_key(peer, name, key);
        }
        let contact = self.store.find_mut(peer)?;
        contact.from_request = false;
        match contact.friend {
            FriendState::Friends => return Some("Vocês já são amigos.".into()),
            FriendState::Outgoing => return Some("O pedido já foi enviado. Falta a pessoa aceitar.".into()),
            FriendState::Incoming => {
                self.accept_friend(peer, now);
                return None;
            }
            _ => {}
        }
        if self.store.all().filter(|c| c.friend == FriendState::Outgoing).count() >= MAX_OUTGOING {
            return Some("Você já tem muitos pedidos esperando resposta. Espere ou cancele alguns.".into());
        }
        self.store.find_mut(peer)?.friend = FriendState::Outgoing;
        self.send_friend(peer, FriendAction::Request, now);
        self.store.save_contacts();
        self.events.push(DirectEvent::ContactChanged(peer));
        None
    }

    /// Aceita o pedido de amizade de alguém.
    pub fn accept_friend(&mut self, peer: Uuid, now: NetTime) {
        let Some(contact) = self.store.find_mut(peer) else { return };
        if contact.friend != FriendState::Incoming {
            return;
        }
        contact.friend = FriendState::Friends;
        self.send_friend(peer, FriendAction::Accept, now);
        self.store.save_contacts();
        self.events.push(DirectEvent::ContactChanged(peer));
    }

    /// Recusa um pedido, cancela o seu ou desfaz a amizade (a pessoa fica sabendo e some da lista dela também).
    pub fn end_friend(&mut self, peer: Uuid, now: NetTime) {
        let Some(contact) = self.store.find_mut(peer) else { return };
        if !contact.friend.is_friend_or_pending() {
            return;
        }
        contact.friend = FriendState::None;
        self.send_friend(peer, FriendAction::Remove, now);
        self.store.save_contacts();
        self.events.push(DirectEvent::ContactChanged(peer));
    }

    /// Bloqueia os pedidos de alguém (e, se eram amigos, desfaz a amizade).
    pub fn block_friend(&mut self, peer: Uuid, now: NetTime) {
        let Some(contact) = self.store.find_mut(peer) else { return };
        if contact.friend == FriendState::Blocked {
            return;
        }
        let was = contact.friend;
        contact.friend = FriendState::Blocked;
        if was != FriendState::None {
            self.send_friend(peer, FriendAction::Remove, now);
        }
        self.store.save_contacts();
        self.events.push(DirectEvent::ContactChanged(peer));
    }

    pub fn unblock_friend(&mut self, peer: Uuid) {
        let Some(contact) = self.store.find_mut(peer) else { return };
        if contact.friend != FriendState::Blocked {
            return;
        }
        contact.friend = FriendState::None;
        self.store.save_contacts();
        self.events.push(DirectEvent::ContactChanged(peer));
    }

    /// Manda o pacote de amizade pela mesma fila das mensagens. Um pedido que ainda estava esperando para sair perde o
    /// sentido quando vem outro pacote por cima.
    fn send_friend(&mut self, peer: Uuid, action: FriendAction, now: NetTime) {
        let old: Vec<(Uuid, u64)> =
            self.outbox.iter().filter(|(k, item)| k.0 == peer && item.record.friend != FriendAction::None).map(|(k, _)| *k).collect();
        for key in old {
            if let Some(item) = self.outbox.remove(&key) {
                let delivered = DirectRecord { state: DirectState::Delivered, delivered_at: Some(now), ..item.record };
                self.store.append(peer, &delivered);
            }
        }
        let record = DirectRecord { friend: action, ..DirectRecord::new((self.new_id)(), self.self_id, now, "") };
        self.store.append(peer, &record);
        if let Some(contact) = self.store.find_mut(peer) {
            contact.has_pending = true;
        }
        let key = self.queue(peer, record, now);
        self.try_send(key, now);
    }

    /// Manda uma mensagem (vai já se a pessoa estiver numa sala; senão, quando ela aparecer). `None`: nada para mandar.
    pub fn send(&mut self, peer: Uuid, payload: &DirectPayload, now: NetTime) -> Option<DirectRecord> {
        self.store.find(peer)?;
        let file = payload.file.clone().filter(|f| f.is_valid());
        let voice = payload.voice.clone().filter(|v| v.is_valid() && v.key.as_ref().is_some_and(|k| k.len() == 32));
        let sticker = payload.sticker.clone().filter(|s| s.is_valid() && s.key.as_ref().is_some_and(|k| k.len() == 32));
        let budget = direct::text_budget(&DirectPayload { file: file.clone(), voice: voice.clone(), sticker: sticker.clone(), ..payload.clone() });
        let clean = text::clean_text(Some(&payload.text), MAX_TEXT_LENGTH);
        let text = text::trim_to_bytes(&clean, budget).to_string();
        if text.is_empty() && payload.image.is_none() && file.is_none() && voice.is_none() && sticker.is_none() {
            return None;
        }
        let record = DirectRecord {
            image: payload.image.clone(),
            file,
            voice,
            sticker,
            reply: payload.reply.clone().filter(|r| r.is_valid()),
            forwarded: payload.forwarded,
            ..DirectRecord::new((self.new_id)(), self.self_id, now, text)
        };
        self.store.append(peer, &record);
        let contact = self.store.find_mut(peer)?;
        contact.last_activity = now;
        contact.last_preview = Some(preview(&record));
        contact.has_pending = true;
        self.store.save_contacts();
        self.events.push(DirectEvent::MessageChanged(peer, Box::new(record.clone())));
        self.events.push(DirectEvent::ContactChanged(peer));
        let key = self.queue(peer, record.clone(), now);
        self.try_send(key, now);
        Some(record)
    }

    /// A cada segundo: manda de novo o que ainda não foi confirmado (rápido no começo, depois a cada 30 s).
    pub fn tick(&mut self, now: NetTime) {
        if self.outbox.is_empty() {
            return;
        }
        let mut order: Vec<((Uuid, u64), NetTime)> = self.outbox.iter().map(|(k, item)| (*k, item.record.time)).collect();
        order.sort_by_key(|(_, time)| *time);
        let mut sends: HashMap<Uuid, usize> = HashMap::new();
        for (key, _) in order {
            let Some(item) = self.outbox.get(&key) else { continue };
            if item.next > now {
                continue;
            }
            let count = sends.get(&key.0).copied().unwrap_or(0);
            if count >= SENDS_PER_TICK {
                continue;
            }
            if self.try_send(key, now) {
                sends.insert(key.0, count + 1);
            }
        }
    }

    /// Um pacote do chat privado que chegou de `sender`, com a chave que ele anuncia na sala por onde veio. `reply`
    /// manda a confirmação de volta pela mesma sala.
    #[allow(clippy::too_many_arguments)]
    pub fn receive(
        &mut self,
        kind: RoomPacketType,
        sender: Uuid,
        sender_name: &str,
        announced_key: Option<&str>,
        body: &[u8],
        now: NetTime,
        reply: &mut dyn FnMut(Vec<u8>) -> bool,
    ) -> DirectReceive {
        if sender.is_nil() || sender == self.self_id || !DirectIdentity::is_valid_public_key(announced_key) {
            return DirectReceive::Ignored;
        }
        let announced = announced_key.unwrap_or_default();
        if direct::read_recipient(body) != Some(self.self_id) {
            return DirectReceive::Ignored;
        }
        if let Some(contact) = self.store.find_mut(sender)
            && let Some(pinned) = &contact.identity_key
            && pinned != announced
        {
            // Outra chave com o mesmo id: pode ser a pessoa num PC novo, ou alguém se passando por ela. Não entra nada.
            if contact.changed_key.as_deref() != Some(announced) {
                contact.changed_key = Some(announced.to_string());
                self.store.save_contacts();
                self.events.push(DirectEvent::ContactChanged(sender));
            }
            return DirectReceive::KeyChanged;
        }
        let key = self.store.find(sender).and_then(|c| c.identity_key.clone()).unwrap_or_else(|| announced.to_string());
        let Some(pair) = self.identity.pair_key(&key, self.self_id, sender) else { return DirectReceive::Ignored };
        match kind {
            RoomPacketType::Direct => self.on_message(sender, sender_name, &key, &pair, body, now, reply),
            RoomPacketType::DirectAck => self.on_ack(sender, &pair, body, now),
            _ => DirectReceive::Ignored,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_message(
        &mut self,
        sender: Uuid,
        sender_name: &str,
        key: &str,
        pair: &[u8; 32],
        body: &[u8],
        now: NetTime,
        reply: &mut dyn FnMut(Vec<u8>) -> bool,
    ) -> DirectReceive {
        let Some((id, time_ms, payload)) = direct::open_message(pair, sender, self.self_id, body) else { return DirectReceive::Ignored };
        // Sinal de chamada: efêmero. Não é confirmado, guardado, contado como não lido nem reenviado.
        if let Some(call) = payload.call {
            return self.on_call(sender, call, now);
        }
        // Uma mudança numa mensagem: também não é confirmada nem guardada como mensagem.
        if let Some(update) = payload.update {
            return self.on_update(sender, id, update);
        }
        let known = self.store.find(sender).is_some();
        // Quem você nunca viu só pode começar pedindo amizade; aceitar ou desfazer sem pedido não faz sentido.
        if !known && !matches!(payload.friend, FriendAction::None | FriendAction::Request) {
            return DirectReceive::Ignored;
        }
        // Pedidos demais esperando resposta: o resto fica sem confirmação e nada é guardado.
        if payload.friend == FriendAction::Request
            && self.store.find(sender).map_or(FriendState::None, |c| c.friend) == FriendState::None
            && self.store.all().filter(|c| c.friend == FriendState::Incoming).count() >= MAX_INCOMING
        {
            return DirectReceive::Ignored;
        }
        if !known {
            // Alguém novo abrindo conversas demais em pouco tempo: espera (sem confirmar, então quem mandou tenta de novo).
            if !self.new_conversations.try_take(true, now.to_unix_ms()) {
                return DirectReceive::Ignored;
            }
            // Primeira mensagem desta pessoa: a chave com que ela abriu fica guardada.
            if !self.upsert(sender, &text::clean_name(Some(sender_name)), false) {
                return DirectReceive::Ignored; // conversas demais: não apaga nenhuma sua por causa de alguém novo
            }
            let contact = self.store.find_mut(sender).unwrap();
            contact.identity_key = Some(key.to_string());
            contact.from_request = payload.friend == FriendAction::Request;
        }
        if let Some(ack) = direct::direct_ack_packet(self.self_id, &direct::seal_ack(pair, self.self_id, sender, id)) {
            reply(ack);
        }
        if !self.seen(sender).insert(id) {
            return DirectReceive::Duplicate;
        }
        let mut time = NetTime::from_unix_ms(time_ms);
        if time > now.add_ms(MAX_FUTURE_MS) || time < now.add_ms(-MAX_PAST_MS) {
            time = now;
        }
        if payload.friend != FriendAction::None {
            return self.on_friend_packet(sender, sender_name, id, time, payload.friend, now);
        }
        let record = DirectRecord {
            image: payload.image,
            state: DirectState::Received,
            file: payload.file,
            voice: payload.voice,
            sticker: payload.sticker,
            reply: payload.reply,
            forwarded: payload.forwarded,
            ..DirectRecord::new(id, sender, time, payload.text)
        };
        self.store.append(sender, &record);
        let contact = self.store.find_mut(sender).unwrap();
        rename(contact, sender_name);
        if record.time >= contact.last_activity || contact.last_preview.is_none() {
            contact.last_activity = record.time;
            contact.last_preview = Some(preview(&record));
        }
        contact.unread = (contact.unread + 1).min(9999);
        self.store.save_contacts();
        self.events.push(DirectEvent::MessageChanged(sender, Box::new(record)));
        self.events.push(DirectEvent::ContactChanged(sender));
        DirectReceive::Message
    }

    fn on_update(&mut self, sender: Uuid, packet_id: u64, update: DirectUpdate) -> DirectReceive {
        if self.store.find(sender).is_none_or(|c| c.friend == FriendState::Blocked) {
            return DirectReceive::Ignored;
        }
        if !self.seen(sender).insert(packet_id) {
            return DirectReceive::Duplicate;
        }
        let records = self.store.load(sender, usize::MAX);
        match update {
            // Só o que a própria pessoa escreveu.
            DirectUpdate::Edit { id, text } => {
                if let Some(record) = records.into_iter().find(|r| r.author == sender && r.id == id) {
                    self.save_change(sender, DirectRecord { text, edited: true, ..record });
                    self.refresh_preview(sender);
                }
            }
            DirectUpdate::Delete { id } => {
                if records.iter().any(|r| r.author == sender && r.id == id) {
                    self.drop_message(sender, sender, id);
                }
            }
            DirectUpdate::React { author, id, emoji, add } => {
                if let Some(record) = records.into_iter().find(|r| r.author == author && r.id == id) {
                    self.save_change(sender, reacted(record, sender, emoji, add));
                }
            }
            // "Leu": a minha mensagem citada e as entregues antes dela.
            DirectUpdate::Read { id } => {
                let mine = self.self_id;
                let Some(until) = records.iter().find(|r| r.author == mine && r.id == id).map(|r| r.time) else { return DirectReceive::Ignored };
                for record in records.into_iter().filter(|r| r.author == mine && !r.read && r.time <= until && r.friend == FriendAction::None) {
                    // A confirmação pode ter se perdido: quem leu, recebeu.
                    self.outbox.remove(&(sender, record.id));
                    self.save_change(sender, DirectRecord { read: true, state: DirectState::Delivered, ..record });
                }
            }
        }
        DirectReceive::Message
    }

    /// Grava uma mensagem mudada e avisa a tela.
    fn save_change(&mut self, peer: Uuid, record: DirectRecord) {
        self.store.append(peer, &record);
        self.events.push(DirectEvent::MessageUpdated(peer, Box::new(record)));
    }

    /// A linha da lista de conversas volta a mostrar a última mensagem que existe.
    fn refresh_preview(&mut self, peer: Uuid) {
        let last = self.store.load(peer, usize::MAX).into_iter().rfind(|r| r.friend == FriendAction::None);
        if let Some(contact) = self.store.find_mut(peer) {
            contact.last_preview = last.as_ref().map(preview);
            self.store.save_contacts();
        }
        self.events.push(DirectEvent::ContactChanged(peer));
    }

    fn drop_message(&mut self, peer: Uuid, author: Uuid, id: u64) {
        self.store.erase(peer, author, id);
        self.events.push(DirectEvent::MessageRemoved(peer, author, id));
        self.refresh_preview(peer);
    }

    /// Manda uma mudança agora (duas vezes: o pacote pode se perder). `false`: a pessoa não está alcançável.
    fn send_update(&mut self, peer: Uuid, update: DirectUpdate, now: NetTime) -> bool {
        let Some(key) = self.store.find(peer).filter(|c| c.friend != FriendState::Blocked).and_then(|c| c.identity_key.clone()) else { return false };
        if !self.transport.can_reach(peer, &key) {
            return false;
        }
        let Some(pair) = self.identity.pair_key(&key, self.self_id, peer) else { return false };
        let payload = DirectPayload { update: Some(update), ..DirectPayload::default() };
        let body = direct::seal_message(&pair, self.self_id, peer, random_id(), now.to_unix_ms(), &payload);
        let Some(packet) = direct::direct_packet(self.self_id, &body) else { return false };
        let first = self.transport.send(peer, &key, packet.clone());
        self.transport.send(peer, &key, packet) || first
    }

    fn own_message(&mut self, peer: Uuid, id: u64) -> Option<DirectRecord> {
        let mine = self.self_id;
        self.store.load(peer, usize::MAX).into_iter().find(|r| r.author == mine && r.id == id)
    }

    /// (2.1.2) Muda o texto de uma mensagem sua. O erro diz por que não deu.
    pub fn edit_message(&mut self, peer: Uuid, id: u64, new: &str, now: NetTime) -> Result<(), &'static str> {
        let record = self.own_message(peer, id).ok_or("Esta mensagem já não está na conversa.")?;
        let clean = text::clean_text(Some(new), MAX_TEXT_LENGTH);
        let new = text::trim_to_bytes(&clean, direct::text_budget(&DirectPayload { file: record.file.clone(), voice: record.voice.clone(), sticker: record.sticker.clone(), ..DirectPayload::default() })).to_string();
        if new.is_empty() {
            return Err("A mensagem não pode ficar vazia.");
        }
        if new == record.text {
            return Ok(());
        }
        // Ainda na fila: segue já com o texto novo. Sem nunca ter saído, não há o que avisar.
        let waiting = self.outbox.get_mut(&(peer, id)).map(|item| {
            item.record.text.clone_from(&new);
            item.record.edited = true;
        });
        let never_left = waiting.is_some() && record.state == DirectState::Pending;
        if !never_left && !self.send_update(peer, DirectUpdate::Edit { id, text: new.clone() }, now) && waiting.is_none() {
            return Err("Só dá para editar quando a outra pessoa está online.");
        }
        self.save_change(peer, DirectRecord { text: new, edited: true, ..record });
        self.refresh_preview(peer);
        Ok(())
    }

    /// (2.1.2) Põe ou tira a sua reação numa mensagem da conversa.
    pub fn toggle_reaction(&mut self, peer: Uuid, author: Uuid, id: u64, emoji: u8, now: NetTime) -> Result<(), &'static str> {
        let mine = self.self_id;
        let record = self.store.load(peer, usize::MAX).into_iter().find(|r| r.author == author && r.id == id).ok_or("Esta mensagem já não está na conversa.")?;
        let add = !record.reactions.contains(&(mine, emoji));
        if !self.send_update(peer, DirectUpdate::React { author, id, emoji, add }, now) {
            return Err("Só dá para reagir quando a outra pessoa está online.");
        }
        let changed = reacted(record, mine, emoji, add);
        if let Some(item) = self.outbox.get_mut(&(peer, id)).filter(|_| author == mine) {
            item.record.reactions.clone_from(&changed.reactions);
        }
        self.save_change(peer, changed);
        Ok(())
    }

    /// (2.1.2) Apaga uma mensagem sua para os dois.
    pub fn delete_message(&mut self, peer: Uuid, id: u64, now: NetTime) -> Result<(), &'static str> {
        let record = self.own_message(peer, id).ok_or("Esta mensagem já não está na conversa.")?;
        // Se nunca saiu deste PC, basta não mandar.
        if record.state != DirectState::Pending && !self.send_update(peer, DirectUpdate::Delete { id }, now) {
            return Err("Só dá para apagar para os dois quando a outra pessoa está online.");
        }
        self.outbox.remove(&(peer, id));
        self.drop_message(peer, self.self_id, id);
        Ok(())
    }

    fn on_call(&mut self, sender: Uuid, call: CallSignal, now: NetTime) -> DirectReceive {
        if !self.allows_calls(sender) {
            return DirectReceive::Ignored;
        }
        if self.calls.check(sender, &call, now.to_unix_ms()) != CallSignalVerdict::Accepted {
            return DirectReceive::Ignored;
        }
        self.events.push(DirectEvent::CallSignal(sender, call));
        DirectReceive::Call
    }

    /// A pessoa é um contato que pode receber chamadas (amigo, ou com conversa; nunca bloqueado nem com a chave trocada).
    pub fn allows_calls(&self, peer: Uuid) -> bool {
        self.store.find(peer).is_some_and(contact_allows_calls)
    }

    /// Dá para ligar para a pessoa: é um contato que pode, e está agora numa sala ou servidor em comum.
    pub fn can_call(&self, peer: Uuid) -> bool {
        self.store.find(peer).is_some_and(|c| {
            c.identity_key.as_deref().is_some_and(|key| contact_allows_calls(c) && self.transport.can_reach(peer, key))
        })
    }

    /// Manda um sinal de chamada pelo mesmo caminho e cifra das mensagens, mas sem fila, sem guardar e sem reenviar.
    /// `false` se a pessoa não pode receber ou não está alcançável.
    pub fn send_call(&mut self, peer: Uuid, signal: &CallSignal, now: NetTime) -> bool {
        if !signal.is_well_formed() {
            return false;
        }
        let Some(contact) = self.store.find(peer) else { return false };
        let Some(key) = contact.identity_key.clone() else { return false };
        if !contact_allows_calls(contact) || !self.transport.can_reach(peer, &key) {
            return false;
        }
        let Some(pair) = self.identity.pair_key(&key, self.self_id, peer) else { return false };
        let payload = DirectPayload { call: Some(signal.clone()), ..DirectPayload::default() };
        let body = direct::seal_message(&pair, self.self_id, peer, (self.new_id)(), now.to_unix_ms(), &payload);
        match direct::direct_packet(self.self_id, &body) {
            Some(packet) => self.transport.send(peer, &key, packet),
            None => false,
        }
    }

    fn on_friend_packet(&mut self, sender: Uuid, sender_name: &str, id: u64, time: NetTime, action: FriendAction, now: NetTime) -> DirectReceive {
        let was = self.store.find(sender).map_or(FriendState::None, |c| c.friend);
        // A mensagem de amizade fica guardada (escondida) só para o ScreenFlow lembrar que já viu este número.
        let record = DirectRecord { state: DirectState::Received, friend: action, ..DirectRecord::new(id, sender, time, "") };
        self.store.append(sender, &record);
        let contact = self.store.find_mut(sender).unwrap();
        rename(contact, sender_name);
        let mut accept = false;
        match action {
            FriendAction::Request if was == FriendState::Blocked => {}
            FriendAction::Request if matches!(was, FriendState::Outgoing | FriendState::Friends) => {
                // Os dois pediram ao mesmo tempo (ou ela pediu de novo): viram amigos.
                contact.friend = FriendState::Friends;
                accept = true;
            }
            FriendAction::Request if was == FriendState::None => contact.friend = FriendState::Incoming,
            FriendAction::Accept if was == FriendState::Outgoing => contact.friend = FriendState::Friends,
            FriendAction::Remove if was.is_friend_or_pending() => contact.friend = FriendState::None,
            _ => {}
        }
        if accept {
            self.send_friend(sender, FriendAction::Accept, now);
        }
        self.store.save_contacts();
        self.events.push(DirectEvent::ContactChanged(sender));
        let now_state = self.store.find(sender).map_or(FriendState::None, |c| c.friend);
        if now_state != was {
            if now_state == FriendState::Incoming {
                self.events.push(DirectEvent::FriendRequestReceived(sender));
            }
            self.events.push(DirectEvent::FriendChangedByPeer(sender, was, now_state));
        }
        DirectReceive::Friend
    }

    fn on_ack(&mut self, sender: Uuid, pair: &[u8; 32], body: &[u8], now: NetTime) -> DirectReceive {
        if self.store.find(sender).is_none() {
            return DirectReceive::Ignored;
        }
        let Some(id) = direct::open_ack(pair, sender, self.self_id, body) else { return DirectReceive::Ignored };
        let Some(item) = self.outbox.remove(&(sender, id)) else { return DirectReceive::Duplicate };
        let delivered = DirectRecord { state: DirectState::Delivered, delivered_at: Some(now), ..item.record };
        self.store.append(sender, &delivered);
        if delivered.friend == FriendAction::None {
            self.events.push(DirectEvent::MessageChanged(sender, Box::new(delivered)));
        }
        if !self.outbox.keys().any(|k| k.0 == sender) {
            if let Some(contact) = self.store.find_mut(sender) {
                contact.has_pending = false;
            }
            self.store.save_contacts();
        }
        DirectReceive::Delivered
    }

    fn try_send(&mut self, key: (Uuid, u64), now: NetTime) -> bool {
        let peer = key.0;
        let identity_key = self.store.find(peer).and_then(|c| c.identity_key.clone());
        let Some(identity_key) = identity_key.filter(|k| self.transport.can_reach(peer, k)) else {
            // A pessoa não está em nenhuma sala agora (ou só aparece com outra chave): espera ela voltar.
            if let Some(item) = self.outbox.get_mut(&key) {
                item.next = now.add_ms(FAST_RETRY_MS);
            }
            return false;
        };
        let Some(pair) = self.identity.pair_key(&identity_key, self.self_id, peer) else {
            if let Some(item) = self.outbox.get_mut(&key) {
                item.next = now.add_ms(SLOW_RETRY_MS);
            }
            return false;
        };
        let Some(record) = self.outbox.get(&key).map(|item| item.record.clone()) else { return false };
        let payload = DirectPayload {
            text: record.text.clone(),
            image: record.image.clone(),
            file: record.file.clone(),
            voice: record.voice.clone(),
            sticker: record.sticker.clone(),
            friend: record.friend,
            call: None,
            reply: record.reply.clone(),
            forwarded: record.forwarded,
            update: None,
        };
        let body = direct::seal_message(&pair, self.self_id, peer, record.id, record.time.to_unix_ms(), &payload);
        let sent = match direct::direct_packet(self.self_id, &body) {
            Some(packet) => self.transport.send(peer, &identity_key, packet),
            None => false,
        };
        let Some(item) = self.outbox.get_mut(&key) else { return sent };
        item.attempts += 1;
        item.next = now.add_ms(if item.attempts < FAST_ATTEMPTS { FAST_RETRY_MS } else { SLOW_RETRY_MS });
        if sent && record.state == DirectState::Pending {
            item.record.state = DirectState::Sent;
            let updated = item.record.clone();
            self.store.append(peer, &updated);
            if updated.friend == FriendAction::None {
                self.events.push(DirectEvent::MessageChanged(peer, Box::new(updated)));
            }
        }
        sent
    }

    fn queue(&mut self, peer: Uuid, record: DirectRecord, next: NetTime) -> (Uuid, u64) {
        let key = (peer, record.id);
        if self.outbox.contains_key(&key) {
            return key;
        }
        if self.outbox.len() >= MAX_OUTBOX {
            // A mais antiga sai da fila (continua guardada como não enviada e volta da próxima vez que o ScreenFlow abrir).
            let oldest = self.outbox.iter().min_by_key(|(_, item)| item.record.time).map(|(k, _)| *k);
            if let Some(oldest) = oldest {
                self.outbox.remove(&oldest);
            }
        }
        self.outbox.insert(key, Outgoing { record, attempts: 0, next });
        key
    }

    fn seen(&mut self, peer: Uuid) -> &mut HashSet<u64> {
        if !self.seen.contains_key(&peer) {
            let ids = self.store.load(peer, KEEP).into_iter().filter(|r| r.author == peer).map(|r| r.id).collect();
            self.seen.insert(peer, ids);
        }
        self.seen.get_mut(&peer).unwrap()
    }

    /// A pessoa (cria se ainda não tem conversa, com a hora do relógio). `false` se não coube.
    fn upsert(&mut self, peer: Uuid, name: &str, evict: bool) -> bool {
        let now = if self.store.find(peer).is_some() { NetTime::MIN } else { (self.clock)() };
        self.store.upsert(peer, name, evict, now).is_some()
    }
}

fn contact_allows_calls(contact: &DirectContact) -> bool {
    contact.identity_key.is_some()
        && contact.changed_key.is_none()
        && contact.friend != FriendState::Blocked
        && (contact.friend == FriendState::Friends || (!contact.from_request && contact.last_preview.is_some()))
}

fn rename(contact: &mut DirectContact, name: &str) -> bool {
    let clean = text::clean_name(Some(name));
    if clean.is_empty() || clean == contact.name {
        return false;
    }
    contact.name = clean;
    true
}

fn notice(contact: &mut DirectContact, announced_key: &str) -> bool {
    if !DirectIdentity::is_valid_public_key(Some(announced_key)) {
        return false;
    }
    if contact.identity_key.is_none() {
        contact.identity_key = Some(announced_key.to_string());
        contact.changed_key = None;
        return true;
    }
    if contact.identity_key.as_deref() == Some(announced_key) || contact.changed_key.as_deref() == Some(announced_key) {
        return false;
    }
    contact.changed_key = Some(announced_key.to_string());
    true
}

/// "📷 Imagem" ou o começo do texto (para a lista de conversas e os avisos). Diferença: o C# corta em 90 unidades
/// UTF-16 mesmo no meio de um emoji; aqui o emoji cortado sai inteiro.
pub fn preview(record: &DirectRecord) -> String {
    let mut text = text::replace_line_endings(&record.text, " ");
    if text::utf16_len(&text) > PREVIEW_LENGTH {
        text = format!("{}…", text::trim_end(text::truncate(&text, PREVIEW_LENGTH)));
    }
    if let Some(sticker) = &record.sticker {
        return if sticker.name.is_empty() { "🖼️ Figurinha".into() } else { format!("🖼️ Figurinha: {}", sticker.name) };
    }
    if let Some(voice) = &record.voice {
        return if text.is_empty() { format!("🎤 Mensagem de voz ({})", voice.duration_text()) } else { format!("🎤 {text}") };
    }
    if let Some(file) = &record.file {
        return if text.is_empty() { format!("📎 {}", file.name) } else { format!("📎 {text}") };
    }
    match (&record.image, text.is_empty()) {
        (None, _) => text,
        (Some(_), true) => "📷 Imagem".into(),
        (Some(_), false) => format!("📷 {text}"),
    }
}

/// A mensagem com a reação de `who` posta ou tirada.
fn reacted(mut record: DirectRecord, who: Uuid, emoji: u8, add: bool) -> DirectRecord {
    record.reactions.retain(|one| *one != (who, emoji));
    if add {
        record.reactions.push((who, emoji));
    }
    record
}
