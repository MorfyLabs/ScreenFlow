//! As chamadas (1.8.0): a máquina de estados de uma chamada (porta de `Room/CallStateMachine.cs`) e o controlador que
//! liga a máquina, os sinais e a voz (porta de `Room/CallController.cs`). Uma chamada de cada vez neste PC; nada aqui
//! lê o relógio (tudo recebe a hora). Os avisos ficam numa fila ([`CallController::take_events`]), na ordem dos eventos
//! da versão em C#, cada um com uma cópia da chamada naquele momento.

use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::call::{self, CallAction, CallSignal};
use crate::direct_chat::{DirectChat, DirectTransport};
use crate::net_time::{NetTime, TICKS_PER_SECOND};
use crate::text;

/// Quanto tempo toca (aqui e no outro PC) antes de virar "sem resposta".
pub const RING_TIMEOUT_MS: i64 = 30_000;
/// Quanto tempo a voz tem para conectar depois de atendida.
pub const CONNECT_TIMEOUT_MS: i64 = 20_000;
/// Quanto tempo a chamada espera a pessoa voltar antes de falhar.
pub const RECONNECT_TIMEOUT_MS: i64 = 15_000;
/// Quantas pessoas cabem numa sala privada (a voz é de todos para todos).
pub const MAX_ROOM_PEOPLE: usize = 8;
const INVITE_RESEND_MS: i64 = 2_000;
const MAX_INVITE_SENDS: u32 = 4;
/// Quanto depois do toque acabar um "atendi" ainda vale numa sala privada.
const LATE_ACCEPT_MS: i64 = 5_000;

const fn ticks(ms: i64) -> i64 {
    ms * (TICKS_PER_SECOND / 1000)
}

/// Os estados de uma chamada.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallState {
    Initializing,
    /// Você ligou e espera a outra pessoa receber.
    Calling,
    /// Está tocando (na outra pessoa, se você ligou; em você, se ligaram).
    Ringing,
    /// Atendida: falta a voz conectar.
    Accepted,
    Declined,
    Busy,
    NoAnswer,
    Canceled,
    /// Entrando no canal de voz da chamada.
    Connecting,
    Connected,
    /// A outra pessoa sumiu da sala; espera até [`RECONNECT_TIMEOUT_MS`].
    Reconnecting,
    Ended,
    Failed,
}

impl CallState {
    fn is_final(self) -> bool {
        matches!(self, Self::Declined | Self::Busy | Self::NoAnswer | Self::Canceled | Self::Ended | Self::Failed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallDirection {
    Outgoing,
    Incoming,
}

/// A máquina de estados de uma chamada vista de um PC. Só transições válidas mudam o estado (devolvem `true`); o resto
/// devolve `false` e não muda nada.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallStateMachine {
    direction: CallDirection,
    state: CallState,
    started: NetTime,
    state_since: NetTime,
    connected_at: Option<NetTime>,
    ended_at: Option<NetTime>,
}

impl CallStateMachine {
    pub fn new(direction: CallDirection, now: NetTime) -> Self {
        Self { direction, state: CallState::Initializing, started: now, state_since: now, connected_at: None, ended_at: None }
    }

    pub fn direction(&self) -> CallDirection {
        self.direction
    }

    pub fn state(&self) -> CallState {
        self.state
    }

    pub fn started(&self) -> NetTime {
        self.started
    }

    /// Quando a voz conectou pela primeira vez.
    pub fn connected_at(&self) -> Option<NetTime> {
        self.connected_at
    }

    pub fn ended_at(&self) -> Option<NetTime> {
        self.ended_at
    }

    pub fn is_terminal(&self) -> bool {
        self.state.is_final()
    }

    /// A chamada está em andamento: ocupa o PC, outras chamadas recebem "ocupado".
    pub fn is_live(&self) -> bool {
        !self.is_terminal()
    }

    /// A chamada já foi atendida (a voz conectou ou está conectando).
    pub fn was_answered(&self) -> bool {
        self.connected_at.is_some() || matches!(self.state, CallState::Accepted | CallState::Connecting | CallState::Connected | CallState::Reconnecting)
    }

    /// Quanto tempo falaram, em ticks de 100 ns: de quando a voz conectou até agora (ou até acabar).
    pub fn duration_ticks(&self, now: NetTime) -> i64 {
        let Some(start) = self.connected_at else { return 0 };
        (self.ended_at.unwrap_or(now).utc_ticks - start.utc_ticks).max(0)
    }

    fn outgoing(&self) -> bool {
        self.direction == CallDirection::Outgoing
    }

    fn incoming(&self) -> bool {
        self.direction == CallDirection::Incoming
    }

    /// Quem liga: o convite saiu. Initializing → Calling.
    pub fn dial(&mut self, now: NetTime) -> bool {
        self.outgoing() && self.change(CallState::Initializing, CallState::Calling, now)
    }

    /// Quem é chamado: o convite chegou. Initializing → Ringing.
    pub fn receive(&mut self, now: NetTime) -> bool {
        self.incoming() && self.change(CallState::Initializing, CallState::Ringing, now)
    }

    /// O outro PC avisou que está tocando. Calling → Ringing.
    pub fn remote_ringing(&mut self, now: NetTime) -> bool {
        self.outgoing() && self.change(CallState::Calling, CallState::Ringing, now)
    }

    /// Você atendeu. Ringing → Accepted (só quem recebeu).
    pub fn accept(&mut self, now: NetTime) -> bool {
        self.incoming() && self.change(CallState::Ringing, CallState::Accepted, now)
    }

    /// A outra pessoa atendeu. Calling ou Ringing → Accepted (só quem ligou).
    pub fn remote_accepted(&mut self, now: NetTime) -> bool {
        self.outgoing() && (self.change(CallState::Calling, CallState::Accepted, now) || self.change(CallState::Ringing, CallState::Accepted, now))
    }

    /// Você recusou. Ringing → Declined.
    pub fn decline(&mut self, now: NetTime) -> bool {
        self.incoming() && self.change(CallState::Ringing, CallState::Declined, now)
    }

    /// A outra pessoa recusou. Calling ou Ringing → Declined.
    pub fn remote_declined(&mut self, now: NetTime) -> bool {
        self.outgoing() && (self.change(CallState::Calling, CallState::Declined, now) || self.change(CallState::Ringing, CallState::Declined, now))
    }

    /// A outra pessoa já estava em outra chamada. Calling ou Ringing → Busy.
    pub fn remote_busy(&mut self, now: NetTime) -> bool {
        self.outgoing() && (self.change(CallState::Calling, CallState::Busy, now) || self.change(CallState::Ringing, CallState::Busy, now))
    }

    /// Você desistiu antes de atenderem. Calling ou Ringing → Canceled (só quem ligou).
    pub fn cancel(&mut self, now: NetTime) -> bool {
        self.outgoing() && (self.change(CallState::Calling, CallState::Canceled, now) || self.change(CallState::Ringing, CallState::Canceled, now))
    }

    /// Quem ligou desistiu. Ringing → Canceled (só quem recebeu; vira chamada perdida).
    pub fn remote_canceled(&mut self, now: NetTime) -> bool {
        self.incoming() && self.change(CallState::Ringing, CallState::Canceled, now)
    }

    /// Quem criou a sala privada: já entra conectando, sem tocar. Initializing → Connecting.
    pub fn start_hosting(&mut self, now: NetTime) -> bool {
        self.change(CallState::Initializing, CallState::Connecting, now)
    }

    /// A voz da chamada começou a conectar. Accepted → Connecting.
    pub fn media_connecting(&mut self, now: NetTime) -> bool {
        self.change(CallState::Accepted, CallState::Connecting, now)
    }

    /// A voz conectou. Accepted, Connecting ou Reconnecting → Connected.
    pub fn media_connected(&mut self, now: NetTime) -> bool {
        if !matches!(self.state, CallState::Accepted | CallState::Connecting | CallState::Reconnecting) {
            return false;
        }
        self.connected_at.get_or_insert(now);
        self.set(CallState::Connected, now)
    }

    /// A outra pessoa sumiu do canal. Connected → Reconnecting.
    pub fn presence_lost(&mut self, now: NetTime) -> bool {
        self.change(CallState::Connected, CallState::Reconnecting, now)
    }

    /// A outra pessoa voltou. Reconnecting → Connected.
    pub fn presence_restored(&mut self, now: NetTime) -> bool {
        self.state == CallState::Reconnecting && self.media_connected(now)
    }

    /// Alguém encerrou. Qualquer estado de chamada atendida → Ended.
    pub fn end(&mut self, now: NetTime) -> bool {
        if !matches!(self.state, CallState::Accepted | CallState::Connecting | CallState::Connected | CallState::Reconnecting) {
            return false;
        }
        self.finish(CallState::Ended, now)
    }

    /// Deu errado. Qualquer estado ainda aberto → Failed.
    pub fn fail(&mut self, now: NetTime) -> bool {
        !self.is_terminal() && self.finish(CallState::Failed, now)
    }

    /// Os tempos de toque, de conexão e de volta. `true` se mudou.
    pub fn tick(&mut self, now: NetTime) -> bool {
        let waited = now.utc_ticks - self.state_since.utc_ticks;
        match self.state {
            CallState::Calling | CallState::Ringing if waited >= ticks(RING_TIMEOUT_MS) => self.finish(CallState::NoAnswer, now),
            CallState::Accepted | CallState::Connecting if waited >= ticks(CONNECT_TIMEOUT_MS) => self.finish(CallState::Failed, now),
            CallState::Reconnecting if waited >= ticks(RECONNECT_TIMEOUT_MS) => self.finish(CallState::Failed, now),
            _ => false,
        }
    }

    fn change(&mut self, from: CallState, to: CallState, now: NetTime) -> bool {
        if self.state != from {
            return false;
        }
        if to.is_final() { self.finish(to, now) } else { self.set(to, now) }
    }

    fn set(&mut self, to: CallState, now: NetTime) -> bool {
        self.state = to;
        self.state_since = now;
        true
    }

    fn finish(&mut self, to: CallState, now: NetTime) -> bool {
        self.ended_at = Some(now);
        self.set(to, now)
    }
}

// ───────────────────────── O controlador ─────────────────────────

/// Onde duas pessoas têm uma sala em comum: o servidor (por rede) ou, com `None`, a sala da rede.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CallLocation {
    pub space: Option<Uuid>,
}

impl CallLocation {
    /// O id de um servidor por rede igual nos dois PCs: um resumo da etiqueta da chave do servidor.
    pub fn space_id(tag: &str) -> Uuid {
        let hash = Sha256::digest(format!("ScreenFlow chamada servidor v1|{tag}").as_bytes());
        Uuid::from_bytes_le(hash[..16].try_into().unwrap())
    }
}

/// Por onde os sinais de chamada vão (os que chegam entram por [`CallController::on_signal`]).
pub trait CallSignaling {
    /// A pessoa é um contato que pode receber chamadas e está numa sala ou servidor em comum agora.
    fn can_call(&self, peer: Uuid) -> bool;
    /// Em que sala ou servidor a pessoa está agora (`None`: em nenhum).
    fn locate(&self, peer: Uuid) -> Option<CallLocation>;
    /// A chave de chat privado que a pessoa anuncia (guardada no primeiro contato).
    fn identity_key_of(&self, peer: Uuid) -> Option<String>;
    /// A chave de chat privado deste PC.
    fn self_key(&self) -> String;
    fn name_of(&self, peer: Uuid) -> String;
    /// Manda o sinal (efêmero: sem fila nem reenvio). `false` se a pessoa não está alcançável.
    fn send(&mut self, peer: Uuid, signal: &CallSignal) -> bool;
}

/// A sinalização de hoje: mensagens privadas efêmeras pela sala ou servidor em comum, cifradas com a chave do par.
/// Porta de `DirectCallSignaling`.
pub struct DirectCallSignaling<'a, T: DirectTransport> {
    pub chat: &'a mut DirectChat<T>,
    pub locate: &'a dyn Fn(Uuid) -> Option<CallLocation>,
}

impl<T: DirectTransport> CallSignaling for DirectCallSignaling<'_, T> {
    fn can_call(&self, peer: Uuid) -> bool {
        self.chat.can_call(peer)
    }

    fn locate(&self, peer: Uuid) -> Option<CallLocation> {
        (self.locate)(peer)
    }

    fn identity_key_of(&self, peer: Uuid) -> Option<String> {
        self.chat.store().find(peer)?.identity_key.clone()
    }

    fn self_key(&self) -> String {
        self.chat.public_key().to_string()
    }

    fn name_of(&self, peer: Uuid) -> String {
        match self.chat.store().find(peer) {
            Some(contact) if !contact.name.is_empty() => contact.name.clone(),
            _ => "Alguém".into(),
        }
    }

    fn send(&mut self, peer: Uuid, signal: &CallSignal) -> bool {
        self.chat.send_call(peer, signal, NetTime::from_unix_ms(signal.issued_ms))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallKind {
    /// Ligação de uma pessoa para outra.
    Direct,
    /// Sala privada de voz com vários participantes convidados.
    Room,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallStartResult {
    Started,
    AlreadyInCall,
    /// A pessoa não está numa sala ou servidor em comum (ou não é um contato).
    NotReachable,
    TooManyParticipants,
    /// Só o criador da sala privada convida e remove.
    NotTheHost,
    AlreadyInvited,
}

/// Como a chamada acabou, para o histórico.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallResult {
    Completed,
    /// Tocou aqui e ninguém atendeu (ou quem ligou desistiu).
    Missed,
    Declined,
    Busy,
    /// Você ligou e ninguém atendeu.
    NoAnswer,
    Canceled,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallParticipantState {
    Invited,
    Ringing,
    Joined,
    Declined,
    Busy,
    NoAnswer,
    Left,
    Removed,
}

/// Um convidado de uma sala privada, como o criador o vê.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallParticipant {
    pub id: Uuid,
    pub name: String,
    pub invite_id: Uuid,
    pub invited_at: NetTime,
    pub state: CallParticipantState,
}

impl CallParticipant {
    pub fn is_pending(&self) -> bool {
        matches!(self.state, CallParticipantState::Invited | CallParticipantState::Ringing)
    }

    pub fn is_active(&self) -> bool {
        self.is_pending() || self.state == CallParticipantState::Joined
    }
}

/// Uma chamada deste PC: a máquina de estados, o segredo de mídia, quem convidou e quem está na lista.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallSession {
    pub kind: CallKind,
    pub id: Uuid,
    /// Quem está do outro lado: a outra pessoa, ou (numa sala privada) quem criou.
    pub peer: Uuid,
    pub peer_name: String,
    pub space: Option<Uuid>,
    pub title: Option<String>,
    /// Quem criou a sala privada (ou quem ligou numa chamada 1:1) é o dono: só ele convida e remove.
    pub is_host: bool,
    pub secret: Vec<u8>,
    pub machine: CallStateMachine,
    pub participants: Vec<CallParticipant>,
    /// Sua voz já entrou no canal da chamada.
    pub self_in_voice: bool,
    /// Foi o criador que tirou você da sala (e não que ela acabou).
    pub removed: bool,
    pub(crate) last_invite: NetTime,
    pub(crate) invite_sends: u32,
    pub(crate) pending_invite: Option<CallSignal>,
    sequence: u32,
}

impl CallSession {
    #[allow(clippy::too_many_arguments)]
    fn new(kind: CallKind, direction: CallDirection, id: Uuid, peer: Uuid, peer_name: String, space: Option<Uuid>, secret: Vec<u8>, title: Option<String>, is_host: bool, now: NetTime) -> Self {
        Self {
            kind,
            id,
            peer,
            peer_name,
            space,
            title,
            is_host,
            secret,
            machine: CallStateMachine::new(direction, now),
            participants: Vec::new(),
            self_in_voice: false,
            removed: false,
            last_invite: NetTime::MIN,
            invite_sends: 0,
            pending_invite: None,
            sequence: 0,
        }
    }

    pub fn channel(&self) -> String {
        call::channel_for(self.id)
    }

    pub fn state(&self) -> CallState {
        self.machine.state()
    }

    pub fn result(&self) -> CallResult {
        let incoming = self.machine.direction() == CallDirection::Incoming;
        match self.machine.state() {
            CallState::Ended => CallResult::Completed,
            CallState::Declined => CallResult::Declined,
            CallState::Busy => CallResult::Busy,
            CallState::NoAnswer => {
                if incoming { CallResult::Missed } else { CallResult::NoAnswer }
            }
            CallState::Canceled => {
                if incoming { CallResult::Missed } else { CallResult::Canceled }
            }
            _ => CallResult::Failed,
        }
    }

    fn next_sequence(&mut self) -> u32 {
        self.sequence = self.sequence.wrapping_add(1);
        self.sequence
    }

    fn find(&self, id: Uuid) -> Option<usize> {
        self.participants.iter().position(|p| p.id == id)
    }

    fn invite_of(&self) -> Uuid {
        self.pending_invite.as_ref().map_or(Uuid::nil(), |i| i.invite_id)
    }
}

/// Os avisos do controlador (os eventos da versão em C#).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallEventKind {
    /// Alguém está ligando e tocou aqui (ainda não atendida).
    Incoming,
    /// A chamada mudou de estado ou de participantes.
    Changed,
    /// A chamada acabou (por qualquer motivo, inclusive a que nunca atendeu).
    Finished,
    /// Hora de entrar no canal de voz da chamada (com o segredo).
    MediaJoinRequested,
    /// Hora de sair do canal de voz.
    MediaLeaveRequested,
    /// O segredo da chamada mudou (o criador trocou): a cifra da voz precisa do novo.
    SecretChanged,
}

/// Um aviso, com a chamada como estava naquele momento.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallEvent {
    pub kind: CallEventKind,
    pub session: CallSession,
}

/// O que o controlador sorteia (os testes repetem os sorteios da versão em C#).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallRandom {
    CallId,
    Secret,
    InviteId,
}

type RandomSource = Box<dyn FnMut(CallRandom) -> Vec<u8> + Send>;

fn os_random(kind: CallRandom) -> Vec<u8> {
    match kind {
        CallRandom::CallId | CallRandom::InviteId => CallSignal::new_call_id().as_bytes().to_vec(),
        CallRandom::Secret => CallSignal::new_secret(),
    }
}

/// O coração das chamadas: uma chamada de cada vez neste PC. Use sempre da mesma thread.
pub struct CallController {
    self_id: Uuid,
    /// Falso: ninguém toca aqui (quem liga recebe "ocupado").
    pub accept_incoming: bool,
    current: Option<CallSession>,
    events: Vec<CallEvent>,
    random: RandomSource,
}

impl CallController {
    pub fn new(self_id: Uuid) -> Self {
        Self { self_id, accept_incoming: true, current: None, events: Vec::new(), random: Box::new(os_random) }
    }

    /// Troca os sorteios (ids de chamada e de convite, segredos).
    pub fn with_random(mut self, random: impl FnMut(CallRandom) -> Vec<u8> + Send + 'static) -> Self {
        self.random = Box::new(random);
        self
    }

    /// A chamada em andamento.
    pub fn current(&self) -> Option<&CallSession> {
        self.current.as_ref()
    }

    /// Os avisos desde a última chamada, na ordem em que aconteceram.
    pub fn take_events(&mut self) -> Vec<CallEvent> {
        std::mem::take(&mut self.events)
    }

    fn uuid(&mut self, kind: CallRandom) -> Uuid {
        Uuid::from_slice(&(self.random)(kind)).unwrap_or_default()
    }

    fn event(&mut self, kind: CallEventKind) {
        if let Some(session) = &self.current {
            self.events.push(CallEvent { kind, session: session.clone() });
        }
    }

    fn live(&self) -> bool {
        self.current.as_ref().is_some_and(|s| s.machine.is_live())
    }

    // ───────────────────────── Você começa ─────────────────────────

    /// Liga para um contato (chamada 1:1).
    pub fn dial(&mut self, signaling: &mut dyn CallSignaling, peer: Uuid, now: NetTime) -> CallStartResult {
        if self.live() {
            return CallStartResult::AlreadyInCall;
        }
        if peer == self.self_id || !signaling.can_call(peer) {
            return CallStartResult::NotReachable;
        }
        let (Some(location), Some(key)) = (signaling.locate(peer), signaling.identity_key_of(peer)) else {
            return CallStartResult::NotReachable;
        };
        let id = self.uuid(CallRandom::CallId);
        let secret = (self.random)(CallRandom::Secret);
        let mut session = CallSession::new(CallKind::Direct, CallDirection::Outgoing, id, peer, signaling.name_of(peer), location.space, secret, None, true, now);
        let mut invite = CallSignal::new(CallAction::Invite, session.id, session.next_sequence(), now.to_unix_ms());
        invite.space = location.space;
        invite.secret = Some(session.secret.clone());
        invite.audience = peer;
        invite.audience_key = Some(CallSignal::key_hash(&key).to_vec());
        session.machine.dial(now);
        session.pending_invite = Some(invite.clone());
        session.last_invite = now;
        session.invite_sends = 1;
        self.current = Some(session);
        if !signaling.send(peer, &invite) {
            self.current = None;
            return CallStartResult::NotReachable;
        }
        self.event(CallEventKind::Changed);
        CallStartResult::Started
    }

    /// Cria uma sala privada de voz (você é o criador). Convide depois com [`CallController::invite`].
    pub fn start_room(&mut self, title: Option<&str>, space: Option<Uuid>, now: NetTime) -> CallStartResult {
        if self.live() {
            return CallStartResult::AlreadyInCall;
        }
        let clean = text::clean_name(Some(title.unwrap_or_default()));
        let id = self.uuid(CallRandom::CallId);
        let secret = (self.random)(CallRandom::Secret);
        let title = (!clean.is_empty()).then(|| trim_title(&clean));
        let mut session = CallSession::new(CallKind::Room, CallDirection::Outgoing, id, self.self_id, "Você".into(), space, secret, title, true, now);
        session.machine.start_hosting(now);
        self.current = Some(session);
        self.event(CallEventKind::Changed);
        self.event(CallEventKind::MediaJoinRequested);
        CallStartResult::Started
    }

    /// Convida um amigo para a sala privada (só o criador). O convite vale só para esta pessoa e expira.
    pub fn invite(&mut self, signaling: &mut dyn CallSignaling, peer: Uuid, now: NetTime) -> CallStartResult {
        let host = self.current.as_ref().is_some_and(|s| s.kind == CallKind::Room && s.is_host && s.machine.is_live());
        if !host {
            return CallStartResult::NotTheHost;
        }
        if peer == self.self_id || !signaling.can_call(peer) {
            return CallStartResult::NotReachable;
        }
        let (Some(location), Some(key)) = (signaling.locate(peer), signaling.identity_key_of(peer)) else {
            return CallStartResult::NotReachable;
        };
        let session = self.current.as_ref().unwrap();
        if location.space != session.space {
            return CallStartResult::NotReachable;
        }
        if session.participants.iter().any(|p| p.id == peer && p.is_active()) {
            return CallStartResult::AlreadyInvited;
        }
        if session.participants.iter().filter(|p| p.is_active()).count() + 1 >= MAX_ROOM_PEOPLE {
            return CallStartResult::TooManyParticipants;
        }
        let invite_id = self.uuid(CallRandom::InviteId);
        let name = signaling.name_of(peer);
        let session = self.current.as_mut().unwrap();
        let mut invite = CallSignal::new(CallAction::InviteRoom, session.id, session.next_sequence(), now.to_unix_ms());
        invite.space = session.space;
        invite.secret = Some(session.secret.clone());
        invite.invite_id = invite_id;
        invite.audience = peer;
        invite.audience_key = Some(CallSignal::key_hash(&key).to_vec());
        invite.title = session.title.clone();
        let entry = CallParticipant { id: peer, name, invite_id, invited_at: now, state: CallParticipantState::Invited };
        // Quem foi convidado antes e já saiu (ou recusou) pode ser convidado de novo: a entrada antiga sai da lista.
        let old = session.find(peer).map(|i| session.participants.remove(i));
        session.participants.push(entry);
        if !signaling.send(peer, &invite) {
            let session = self.current.as_mut().unwrap();
            session.participants.pop();
            if let Some(old) = old {
                session.participants.push(old);
            }
            return CallStartResult::NotReachable;
        }
        self.event(CallEventKind::Changed);
        CallStartResult::Started
    }

    /// Atende a chamada que está tocando.
    pub fn accept(&mut self, signaling: &mut dyn CallSignaling, now: NetTime) -> bool {
        let Some(session) = self.current.as_mut() else { return false };
        if session.machine.direction() != CallDirection::Incoming || !session.machine.accept(now) {
            return false;
        }
        let (peer, invite) = (session.peer, session.invite_of());
        emit(signaling, self.self_id, session, peer, CallAction::Accept, now, true, invite);
        session.machine.media_connecting(now);
        self.event(CallEventKind::Changed);
        self.event(CallEventKind::MediaJoinRequested);
        true
    }

    /// Recusa a chamada que está tocando.
    pub fn decline(&mut self, signaling: &mut dyn CallSignaling, now: NetTime) -> bool {
        let Some(session) = self.current.as_mut() else { return false };
        if session.machine.direction() != CallDirection::Incoming || !session.machine.decline(now) {
            return false;
        }
        let (peer, invite) = (session.peer, session.invite_of());
        emit(signaling, self.self_id, session, peer, CallAction::Decline, now, true, invite);
        self.finish();
        true
    }

    /// Desliga: desiste de uma chamada que ainda toca, encerra a que está falando, ou (na sala privada) sai ou, sendo o
    /// criador, encerra para todos.
    pub fn hangup(&mut self, signaling: &mut dyn CallSignaling, now: NetTime) -> bool {
        let self_id = self.self_id;
        let Some(session) = self.current.as_mut() else { return false };
        if session.machine.is_terminal() {
            return false;
        }
        if session.kind == CallKind::Room && session.is_host {
            if !session.machine.end(now) {
                return false;
            }
            let people: Vec<(Uuid, bool)> = session.participants.iter().filter(|p| p.is_active()).map(|p| (p.id, p.is_pending())).collect();
            for (person, pending) in people {
                emit(signaling, self_id, session, person, if pending { CallAction::Cancel } else { CallAction::End }, now, true, Uuid::nil());
            }
            self.finish();
            return true;
        }
        let peer = session.peer;
        if session.machine.cancel(now) {
            emit(signaling, self_id, session, peer, CallAction::Cancel, now, true, Uuid::nil());
        } else if session.machine.decline(now) {
            let invite = session.invite_of();
            emit(signaling, self_id, session, peer, CallAction::Decline, now, true, invite);
        } else if session.machine.end(now) {
            let action = if session.kind == CallKind::Room { CallAction::Leave } else { CallAction::End };
            emit(signaling, self_id, session, peer, action, now, true, Uuid::nil());
        } else if !session.machine.fail(now) {
            return false;
        }
        self.finish();
        true
    }

    /// Tira alguém da sala privada (só o criador): ele recebe "removido", e o criador troca o segredo e manda o novo só
    /// aos que ficam.
    pub fn remove(&mut self, signaling: &mut dyn CallSignaling, peer: Uuid, now: NetTime) -> bool {
        let self_id = self.self_id;
        let Some(session) = self.current.as_mut() else { return false };
        if session.kind != CallKind::Room || !session.is_host || !session.machine.is_live() {
            return false;
        }
        let Some(index) = session.find(peer).filter(|&i| session.participants[i].is_active()) else { return false };
        session.participants[index].state = CallParticipantState::Removed;
        emit(signaling, self_id, session, peer, CallAction::Remove, now, true, Uuid::nil());
        self.rotate(signaling, now);
        self.event(CallEventKind::Changed);
        true
    }

    /// Troca o segredo da sala (o criador) e manda o novo a quem ficou. Já é feito ao remover alguém.
    pub fn rotate(&mut self, signaling: &mut dyn CallSignaling, now: NetTime) {
        let self_id = self.self_id;
        let Some(session) = self.current.as_ref() else { return };
        if !session.is_host || session.kind != CallKind::Room {
            return;
        }
        let secret = (self.random)(CallRandom::Secret);
        let session = self.current.as_mut().unwrap();
        session.secret = secret;
        let people: Vec<Uuid> = session.participants.iter().filter(|p| p.is_active()).map(|p| p.id).collect();
        for person in people {
            emit(signaling, self_id, session, person, CallAction::Rekey, now, false, Uuid::nil());
        }
        self.event(CallEventKind::SecretChanged);
    }

    // ───────────────────────── Voz e tempo ─────────────────────────

    /// Sua voz entrou no canal da chamada.
    pub fn media_joined(&mut self, now: NetTime) {
        if !self.live() {
            return;
        }
        self.current.as_mut().unwrap().self_in_voice = true;
        self.evaluate(None, now);
    }

    /// A voz não abriu: a chamada falha e a outra pessoa é avisada.
    pub fn media_failed(&mut self, signaling: &mut dyn CallSignaling, now: NetTime) {
        if !self.live() {
            return;
        }
        let session = self.current.as_mut().unwrap();
        session.machine.fail(now);
        if session.kind == CallKind::Direct || !session.is_host {
            let action = if session.kind == CallKind::Room { CallAction::Leave } else { CallAction::End };
            let peer = session.peer;
            emit(signaling, self.self_id, session, peer, action, now, true, Uuid::nil());
        }
        self.finish();
    }

    /// Quem está agora no canal da chamada (além de você).
    pub fn voice_members(&mut self, others: &std::collections::HashSet<Uuid>, now: NetTime) {
        if !self.live() {
            return;
        }
        self.evaluate(Some(others), now);
    }

    fn evaluate(&mut self, others: Option<&std::collections::HashSet<Uuid>>, now: NetTime) {
        let session = self.current.as_mut().unwrap();
        // Quem precisa estar no canal para a chamada contar como conectada: a outra pessoa (1:1), alguém (convidado de
        // sala) ou ninguém (o criador da sala já está conectado sozinho).
        let present = if session.kind == CallKind::Direct {
            others.is_some_and(|o| o.contains(&session.peer))
        } else {
            session.is_host || others.is_some_and(|o| !o.is_empty())
        };
        let state = session.machine.state();
        let mut changed = false;
        if session.self_in_voice && present && matches!(state, CallState::Accepted | CallState::Connecting | CallState::Reconnecting) {
            changed = session.machine.media_connected(now);
        } else if others.is_some() && !present && state == CallState::Connected {
            changed = session.machine.presence_lost(now);
        }
        if changed {
            self.event(CallEventKind::Changed);
        }
    }

    /// A cada segundo: tempos de toque, de conexão e de volta, e o reenvio do convite.
    pub fn tick(&mut self, signaling: &mut dyn CallSignaling, now: NetTime) {
        let self_id = self.self_id;
        let Some(session) = self.current.as_mut() else { return };
        if session.machine.is_terminal() {
            return;
        }
        if let Some(invite) = session.pending_invite.clone()
            && session.machine.state() == CallState::Calling
            && session.invite_sends < MAX_INVITE_SENDS
            && now.utc_ticks - session.last_invite.utc_ticks >= ticks(INVITE_RESEND_MS)
        {
            session.last_invite = now;
            session.invite_sends += 1;
            signaling.send(session.peer, &invite);
        }
        if session.kind == CallKind::Room && session.is_host {
            let late: Vec<usize> = (0..session.participants.len())
                .filter(|&i| {
                    let p = &session.participants[i];
                    p.is_pending() && now.utc_ticks - p.invited_at.utc_ticks >= ticks(RING_TIMEOUT_MS)
                })
                .collect();
            for &i in &late {
                session.participants[i].state = CallParticipantState::NoAnswer;
                let person = session.participants[i].id;
                emit(signaling, self_id, session, person, CallAction::Cancel, now, false, Uuid::nil());
            }
            if !late.is_empty() {
                self.event(CallEventKind::Changed);
            }
        }
        let session = self.current.as_mut().unwrap();
        if !session.machine.tick(now) {
            return;
        }
        let peer = session.peer;
        if session.machine.state() == CallState::Failed {
            let action = if session.kind == CallKind::Room { CallAction::Leave } else { CallAction::End };
            emit(signaling, self_id, session, peer, action, now, false, Uuid::nil());
        } else if session.machine.state() == CallState::NoAnswer && session.machine.direction() == CallDirection::Outgoing {
            emit(signaling, self_id, session, peer, CallAction::Cancel, now, false, Uuid::nil());
        }
        self.finish();
    }

    // ───────────────────────── Chegou um sinal ─────────────────────────

    /// Um sinal de `peer` (já conferido contra repetição e validade pela camada de baixo).
    pub fn on_signal(&mut self, signaling: &mut dyn CallSignaling, peer: Uuid, signal: &CallSignal, now: NetTime) {
        if signal.is_invite() {
            self.on_invite(signaling, peer, signal, now);
            return;
        }
        let Some(session) = &self.current else { return };
        if session.id != signal.call_id || session.machine.is_terminal() {
            return;
        }
        if session.is_host {
            self.on_host_signal(peer, signal, now);
        } else {
            self.on_guest_signal(peer, signal, now);
        }
    }

    fn on_invite(&mut self, signaling: &mut dyn CallSignaling, peer: Uuid, invite: &CallSignal, now: NetTime) {
        // Só vale se for para este PC (id e chave de chat privado).
        if !invite.is_for(self.self_id, &signaling.self_key()) {
            return;
        }
        if self.current.as_ref().is_some_and(|c| c.id == invite.call_id) {
            return;
        }
        if self.live() || !self.accept_incoming {
            // Já em outra chamada (ou sem receber chamadas): ocupado, sem tocar.
            let mut busy = CallSignal::new(CallAction::Busy, invite.call_id, 1, now.to_unix_ms());
            busy.invite_id = invite.invite_id;
            signaling.send(peer, &busy);
            return;
        }
        let room = invite.action == CallAction::InviteRoom;
        let mut session = CallSession::new(
            if room { CallKind::Room } else { CallKind::Direct },
            CallDirection::Incoming,
            invite.call_id,
            peer,
            signaling.name_of(peer),
            invite.space,
            invite.secret.clone().unwrap_or_default(),
            invite.title.clone(),
            false,
            now,
        );
        session.machine.receive(now);
        session.pending_invite = Some(invite.clone());
        emit(signaling, self.self_id, &mut session, peer, CallAction::Ringing, now, false, invite.invite_id);
        self.current = Some(session);
        self.event(CallEventKind::Changed);
        self.event(CallEventKind::Incoming);
    }

    fn on_guest_signal(&mut self, peer: Uuid, signal: &CallSignal, now: NetTime) {
        let session = self.current.as_mut().unwrap();
        if peer != session.peer {
            return;
        }
        let machine = &mut session.machine;
        let finished = match signal.action {
            CallAction::Cancel => machine.remote_canceled(now),
            CallAction::End => machine.end(now),
            CallAction::Remove => {
                let removed = machine.end(now) || machine.remote_canceled(now);
                session.removed |= removed;
                removed
            }
            CallAction::Rekey if signal.secret.is_some() && machine.state() != CallState::Initializing => {
                session.secret = signal.secret.clone().unwrap();
                self.event(CallEventKind::SecretChanged);
                self.event(CallEventKind::Changed);
                false
            }
            _ => false,
        };
        if finished {
            self.finish();
        }
    }

    fn on_host_signal(&mut self, peer: Uuid, signal: &CallSignal, now: NetTime) {
        let session = self.current.as_mut().unwrap();
        if session.kind == CallKind::Direct {
            if peer != session.peer {
                return;
            }
            let machine = &mut session.machine;
            match signal.action {
                CallAction::Ringing => {
                    if machine.remote_ringing(now) {
                        self.event(CallEventKind::Changed);
                    }
                }
                CallAction::Accept => {
                    if machine.remote_accepted(now) {
                        machine.media_connecting(now);
                        self.event(CallEventKind::Changed);
                        self.event(CallEventKind::MediaJoinRequested);
                    }
                }
                CallAction::Decline | CallAction::Busy | CallAction::End | CallAction::Leave => {
                    let finished = match signal.action {
                        CallAction::Decline => machine.remote_declined(now),
                        CallAction::Busy => machine.remote_busy(now),
                        _ => machine.end(now),
                    };
                    if finished {
                        self.finish();
                    }
                }
                _ => {}
            }
            return;
        }
        // Sala privada: só quem foi convidado responde, e cada convite vale uma vez só.
        let Some(index) = session.find(peer) else { return };
        let person = &mut session.participants[index];
        if signal.action != CallAction::Leave && signal.invite_id != person.invite_id {
            return;
        }
        let in_time = now.utc_ticks - person.invited_at.utc_ticks <= ticks(RING_TIMEOUT_MS + LATE_ACCEPT_MS);
        person.state = match signal.action {
            CallAction::Ringing if person.state == CallParticipantState::Invited => CallParticipantState::Ringing,
            CallAction::Accept if person.is_pending() && in_time => CallParticipantState::Joined,
            CallAction::Decline if person.is_pending() => CallParticipantState::Declined,
            CallAction::Busy if person.is_pending() => CallParticipantState::Busy,
            CallAction::Leave if person.is_active() => CallParticipantState::Left,
            _ => return,
        };
        self.event(CallEventKind::Changed);
    }

    fn finish(&mut self) {
        self.event(CallEventKind::MediaLeaveRequested);
        self.event(CallEventKind::Changed);
        self.event(CallEventKind::Finished);
        self.current = None;
    }
}

/// O título da sala cabe em [`call::MAX_TITLE_BYTES`] bytes. Diferença: o C# tira uma unidade UTF-16 de cada vez (e pode
/// deixar meio emoji); aqui sai a letra inteira.
fn trim_title(title: &str) -> String {
    let mut title = title.to_string();
    while title.len() > call::MAX_TITLE_BYTES {
        title.pop();
    }
    title
}

/// Manda um sinal. Os de resposta e de fim vão duas vezes (números diferentes) por segurança contra perda de um pacote.
#[allow(clippy::too_many_arguments)]
fn emit(signaling: &mut dyn CallSignaling, self_id: Uuid, session: &mut CallSession, peer: Uuid, action: CallAction, now: NetTime, twice: bool, invite_id: Uuid) {
    if peer == self_id {
        return;
    }
    for _ in 0..if twice { 2 } else { 1 } {
        let id = if !invite_id.is_nil() { invite_id } else { session.find(peer).map_or(Uuid::nil(), |i| session.participants[i].invite_id) };
        let mut signal = CallSignal::new(action, session.id, session.next_sequence(), now.to_unix_ms());
        signal.invite_id = id;
        signal.secret = (action == CallAction::Rekey).then(|| session.secret.clone());
        signaling.send(peer, &signal);
    }
}
