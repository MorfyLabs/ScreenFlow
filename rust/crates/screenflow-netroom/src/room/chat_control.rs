//! (1.6.0) O que o chat faz além de mandar mensagens (porta de `NetworkRoom.ChatControl.cs`): "fulano está
//! digitando/gravando", excluir mensagens (as suas; nos servidores, as dos outros com a permissão de apagar mensagens),
//! (1.7.0) reações e (1.7.2) o ping da voz. As enquetes estão em `polls.rs` e o Palco em `stage.rs`.

use super::*;
use screenflow_room::control::{self, ChatActivity, ChatControlMessage, is_valid_reaction};
use screenflow_room::governance::permission;
use screenflow_security::signer;

const DELETE_REPEAT_MS: i64 = 700;
const DELETE_REPEATS: i32 = 3;
/// (1.7.0) Uma reação vale até 5 minutos depois de assinada (relógios um pouco fora também passam).
const REACTION_MAX_AGE_MS: i64 = 5 * 60 * 1000;
const PING_INTERVAL_MS: i64 = 2000;
/// Sem resposta por este tempo, o ping da pessoa some (a conexão com ela caiu ou ela é de uma versão antiga).
const PING_STALE: Duration = Duration::from_secs(8);

/// O estado do chat além das mensagens (fica dentro da trava da sala).
pub(super) struct ChatControlState {
    pub(super) typing: TypingTracker,
    typing_sender: TypingSender,
    pub(super) reactions: ReactionBook,
    pub(super) control_limit: RateLimiter<Uuid>,
    repeats: VecDeque<(Vec<u8>, i32, i64)>,
    pings: HashMap<Uuid, (f64, Instant)>,
    /// A hora da última edição aceita de cada mensagem: um pacote velho repetido não desfaz a nova.
    edits: HashMap<(Uuid, u64), i64>,
    next_ping: i64,
}

impl ChatControlState {
    pub(super) fn new() -> Self {
        Self {
            typing: TypingTracker::new(),
            typing_sender: TypingSender::new(),
            reactions: ReactionBook::new(),
            control_limit: RateLimiter::new(30, 6.0),
            repeats: VecDeque::new(),
            pings: HashMap::new(),
            edits: HashMap::new(),
            next_ping: i64::MIN,
        }
    }
}

impl NetworkRoom {
    /// A identidade que assina as exclusões e as reações deste PC (sem ela, não dá para excluir nem reagir).
    pub fn set_control_signer(&self, signer: Option<Arc<SpaceSigner>>) {
        *lock(&self.inner.control_signer) = signer;
    }

    /// Quem está digitando ou gravando agora no canal (`None`: o padrão), sem você.
    pub fn typing(&self, channel: Option<&str>) -> Vec<(Uuid, String, ChatActivity)> {
        lock(&self.inner.state).control.typing.active(channel, now_ms(), Some(self.self_id()))
    }

    /// Avisa a sala que você está digitando ou gravando no canal (ou parou, com `ChatActivity::None`). Pode ser chamado
    /// a cada tecla: só manda quando muda e de poucos em poucos segundos.
    pub fn set_activity(&self, activity: ChatActivity, channel: Option<&str>) {
        let (data, targets) = {
            let mut state = lock(&self.inner.state);
            match self.inner.activity_packet(&mut state, activity, channel) {
                Some(found) => found,
                None => return,
            }
        };
        self.inner.send_to_many(&data, &targets);
    }

    /// A mensagem ainda está sendo entregue a alguém (dá para cancelar o envio).
    pub fn is_delivering(&self, author: Uuid, message_id: u64) -> bool {
        lock(&self.inner.state).outbox.is_pending(author, message_id)
    }

    /// `actor` pode excluir a mensagem de `author`: as suas sempre; as dos outros só com a permissão de apagar mensagens
    /// do servidor (e nunca as do dono, que só o dono apaga).
    pub fn can_delete(&self, actor: Uuid, author: Uuid) -> bool {
        self.inner.can_delete(actor, author)
    }

    /// Exclui a mensagem para todo mundo. Devolve por que não deu, ou nada.
    pub fn delete_message(&self, author: Uuid, message_id: u64) -> Option<String> {
        let self_id = self.self_id();
        if !self.inner.can_delete(self_id, author) {
            return Some("Você não pode excluir esta mensagem.".into());
        }
        let Some(signer) = lock(&self.inner.control_signer).clone() else {
            return Some("A identidade de assinatura ainda não está disponível.".into());
        };
        let (data, targets) = {
            let mut state = lock(&self.inner.state);
            let pending = state.outbox.is_pending(author, message_id);
            let removed = state.history.remove(author, message_id).is_some();
            if !removed && !pending {
                return Some("Esta mensagem já não está no histórico.".into());
            }
            state.outbox.cancel(author, message_id);
            state.control.reactions.forget(author, message_id);
            let signature = signer.sign(&control::delete_statement(self_id, author, message_id)).to_vec();
            let Some(data) = control::chat_control(self_id, &ChatControlMessage::Delete { author, message_id, signature }) else {
                return Some("Não deu para montar o aviso de exclusão.".into());
            };
            // O pacote pode se perder (UDP): repete mais algumas vezes.
            state.control.repeats.push_back((data.clone(), DELETE_REPEATS - 1, now_ms() + DELETE_REPEAT_MS));
            (data, state.peers.all().map(|p| (p.id, p.end_point)).collect::<Vec<_>>())
        };
        self.inner.send_to_many(&data, &targets);
        self.inner.emit(vec![RoomEvent::MessageDeleted(author, message_id)]);
        None
    }

    /// (2.1.2) Muda o texto de uma mensagem sua. Devolve por que não deu, ou nada.
    pub fn edit_message(&self, message_id: u64, new: &str) -> Option<String> {
        let clean = text::clean_text(Some(new), packet::MAX_TEXT_LENGTH);
        let new = text::trim_to_bytes(&clean, packet::MAX_TEXT_BYTES);
        if new.is_empty() {
            return Some("A mensagem não pode ficar vazia.".into());
        }
        let Some(signer) = lock(&self.inner.control_signer).clone() else {
            return Some("A identidade de assinatura ainda não está disponível.".into());
        };
        let self_id = self.self_id();
        let (data, targets, message) = {
            let mut state = lock(&self.inner.state);
            match state.history.all().iter().find(|m| m.author_id == self_id && m.message_id == message_id) {
                None => return Some("Esta mensagem já não está no histórico.".to_string()),
                Some(old) if old.text == new => return None,
                Some(_) => {}
            }
            let time = now_ms().max(state.control.edits.get(&(self_id, message_id)).map_or(i64::MIN, |last| last + 1));
            let signature = signer.sign(&control::edit_statement(self_id, message_id, time, new)).to_vec();
            let Some(data) = control::chat_control(self_id, &ChatControlMessage::Edit { message_id, time, text: new.to_string(), signature }) else {
                return Some("A mensagem ficou grande demais.".into());
            };
            let message = state.history.edit(self_id, message_id, new)?;
            state.control.edits.insert((self_id, message_id), time);
            // Como a exclusão: o pacote pode se perder, repete mais algumas vezes.
            state.control.repeats.push_back((data.clone(), DELETE_REPEATS - 1, now_ms() + DELETE_REPEAT_MS));
            (data, state.peers.all().map(|p| (p.id, p.end_point)).collect::<Vec<_>>(), message)
        };
        self.inner.send_to_many(&data, &targets);
        self.inner.emit(vec![RoomEvent::MessageEdited(message)]);
        None
    }

    /// As reações à mensagem: (emoji, quantas pessoas, se você reagiu).
    pub fn reactions_for(&self, author: Uuid, message_id: u64) -> Vec<(i32, usize, bool)> {
        lock(&self.inner.state).control.reactions.for_message(author, message_id, self.self_id())
    }

    /// Reage à mensagem com o emoji de número `emoji`, ou tira a reação se já era sua. Devolve por que não deu, ou nada.
    pub fn toggle_reaction(&self, author: Uuid, message_id: u64, emoji: i32) -> Option<String> {
        if !is_valid_reaction(emoji) {
            return Some("Esta reação não existe.".into());
        }
        let Some(signer) = lock(&self.inner.control_signer).clone() else {
            return Some("A identidade de assinatura ainda não está disponível.".into());
        };
        let self_id = self.self_id();
        let (data, targets) = {
            let mut state = lock(&self.inner.state);
            if !state.history.contains(author, message_id) {
                return Some("Esta mensagem já não está no histórico.".into());
            }
            let add = !state.control.reactions.has(author, message_id, emoji, self_id);
            // A hora vai assinada e sempre cresce: quem recebe ignora um pacote igual ou mais velho (repetido por alguém).
            let time = now_ms().max(state.control.reactions.last_stamp(author, message_id, emoji, self_id).saturating_add(1));
            if !state.control.reactions.set(author, message_id, emoji, self_id, add, Some(time)) {
                return Some("Esta mensagem já tem reações demais deste tipo.".into());
            }
            let emoji = emoji as u8;
            let signature = signer.sign(&control::reaction_statement(self_id, author, message_id, emoji, add, time)).to_vec();
            let Some(data) = control::chat_control(self_id, &ChatControlMessage::Reaction { author, message_id, emoji, add, time, signature }) else {
                return Some("Não deu para montar a reação.".into());
            };
            (data, state.peers.all().map(|p| (p.id, p.end_point)).collect::<Vec<_>>())
        };
        self.inner.send_to_many(&data, &targets);
        self.inner.emit(vec![RoomEvent::ReactionsChanged(author, message_id)]);
        None
    }

    /// O tempo de ida e volta até a pessoa (ms, suavizado), medido enquanto você está numa voz; nada sem medida recente.
    pub fn ping_to(&self, peer: Uuid) -> Option<f64> {
        lock(&self.inner.state).control.pings.get(&peer).filter(|(_, at)| at.elapsed() < PING_STALE).map(|(ms, _)| *ms)
    }
}

impl Inner {
    pub(super) fn can_delete(&self, actor: Uuid, author: Uuid) -> bool {
        if actor == author {
            return true;
        }
        // Sem os cargos de um servidor, ninguém apaga a mensagem de outra pessoa.
        let Some(governance) = self.governance() else { return false };
        let governance = lock(governance);
        let rules = governance.state();
        rules.can(actor, permission::MANAGE_MESSAGES) && (!rules.is_owner(author) || rules.is_owner(actor))
    }

    /// A marca do ping: o tempo desde que a sala foi criada (só este PC lê; quem responde devolve igual).
    fn ping_stamp(&self) -> i64 {
        self.clock.elapsed().as_nanos() as i64
    }

    pub(super) fn activity_packet(&self, state: &mut State, activity: ChatActivity, channel: Option<&str>) -> Option<(Vec<u8>, Vec<Dest>)> {
        let now = now_ms();
        // Ao parar, avisa no canal em que estava (o aviso antigo some sozinho se este se perder).
        let target = if activity == ChatActivity::None { state.control.typing_sender.last_channel().map(str::to_string) } else { channel.map(str::to_string) };
        if !state.control.typing_sender.should_send(activity, channel, now) {
            return None;
        }
        let data = control::chat_control(self.self_id(), &ChatControlMessage::Typing { activity, channel: target.clone() })?;
        let default_text = channels::is_default_text(target.as_deref());
        let targets = state.peers.all().filter(|p| default_text || p.presence.supports_channels()).map(|p| (p.id, p.end_point)).collect();
        Some((data, targets))
    }

    /// Mandou uma mensagem: o aviso de "digitando" acabou.
    pub(super) fn stopped_typing(&self, state: &mut State) -> Option<(Vec<u8>, Vec<Dest>)> {
        if state.control.typing_sender.last() == ChatActivity::None {
            return None;
        }
        self.activity_packet(state, ChatActivity::None, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_chat_control(
        &self, state: &mut State, sender: Uuid, body: &[u8], from: SocketAddr, now: i64, events: &mut Events,
        sends: &mut Sends,
    ) {
        let Some(peer) = state.peers.touch(sender, from, now).cloned() else { return };
        if !state.control.control_limit.try_take(sender, now) {
            return;
        }
        let Some(message) = control::read_chat_control(body) else { return };
        match message {
            ChatControlMessage::Typing { activity, channel } => {
                if state.control.typing.update(sender, &peer.presence.name, activity, channel.as_deref(), now) {
                    events.push(RoomEvent::TypingChanged);
                }
            }
            ChatControlMessage::Edit { message_id, time, text: new, signature } => {
                // Só o próprio autor edita: a chave é a de quem mandou o aviso.
                let Some(public_key) = self.sender_key(sender, &peer) else { return };
                if (now - time).abs() > REACTION_MAX_AGE_MS
                    || state.control.edits.get(&(sender, message_id)).is_some_and(|last| *last >= time)
                    || !signer::verify(&public_key, &control::edit_statement(sender, message_id, time, &new), &signature)
                {
                    return;
                }
                let clean = text::clean_text(Some(&new), packet::MAX_TEXT_LENGTH);
                if clean.is_empty() || !state.history.contains(sender, message_id) {
                    return;
                }
                if state.control.edits.len() > 2000 {
                    state.control.edits.clear();
                }
                state.control.edits.insert((sender, message_id), time);
                if let Some(message) = state.history.edit(sender, message_id, &clean) {
                    events.push(RoomEvent::MessageEdited(message));
                }
            }
            ChatControlMessage::Delete { author, message_id, signature } => {
                let Some(public_key) = signer::decode_public_key(peer.presence.signing_key.as_deref()) else { return };
                if self.governance().is_some() {
                    // Nos servidores: a chave fixada do membro, e para apagar a de outro, a cadastrada nos cargos.
                    if self.sender_key(sender, &peer).is_none() {
                        return;
                    }
                    let registered = self.governance().is_some_and(|g| lock(g).state().key_of(sender) == Some(&public_key[..]));
                    if sender != author && !registered {
                        return;
                    }
                }
                if !signer::verify(&public_key, &control::delete_statement(sender, author, message_id), &signature) || !self.can_delete(sender, author) {
                    return;
                }
                state.history.remove(author, message_id);
                state.outbox.cancel(author, message_id);
                events.push(RoomEvent::MessageDeleted(author, message_id));
            }
            ChatControlMessage::Reaction { author, message_id, emoji, add, time, signature } => {
                // (1.7.0) Assinada por quem reagiu (com a chave fixada do membro, nos servidores), recente e numa mensagem que existe.
                let Some(public_key) = self.sender_key(sender, &peer) else { return };
                if (now - time).abs() > REACTION_MAX_AGE_MS || !state.history.contains(author, message_id) {
                    return;
                }
                if !signer::verify(&public_key, &control::reaction_statement(sender, author, message_id, emoji, add, time), &signature) {
                    return;
                }
                if state.control.reactions.set(author, message_id, emoji as i32, sender, add, Some(time)) {
                    events.push(RoomEvent::ReactionsChanged(author, message_id));
                }
            }
            ChatControlMessage::Ping { reply: false, stamp } => {
                // Devolve a mesma marca, só para quem perguntou (o limite de avisos por pessoa já segura quem abusar).
                if let Some(data) = control::chat_control(self.self_id(), &ChatControlMessage::Ping { reply: true, stamp }) {
                    sends.push((data, peer.id, peer.end_point));
                }
            }
            ChatControlMessage::Ping { reply: true, stamp } => {
                let elapsed = self.ping_stamp() - stamp;
                // Só vale uma marca que este PC mandou há pouco (uma resposta velha, repetida ou inventada fica de fora).
                if elapsed < 0 || elapsed as u128 > PING_STALE.as_nanos() {
                    return;
                }
                let ms = elapsed as f64 / 1_000_000.0;
                let smoothed = match state.control.pings.get(&peer.id) {
                    Some((old, at)) if at.elapsed() < PING_STALE => old * 0.6 + ms * 0.4,
                    _ => ms,
                };
                state.control.pings.insert(peer.id, (smoothed, Instant::now()));
            }
            ChatControlMessage::StageHand { channel, raised, time, signature } => {
                self.on_stage_hand(state, sender, &peer, &channel, raised, time, &signature, now, events);
            }
            ChatControlMessage::StageGrant { speaker, channel, allowed, time, signature } => {
                self.on_stage_grant(state, sender, &peer, speaker, &channel, allowed, time, &signature, now, events);
            }
            poll => self.on_poll_message(state, sender, poll, now, events, sends),
        }
    }

    /// A cada 100 ms: repete as exclusões, tira os avisos de "digitando" vencidos, cuida do Palco, na voz mede o ping e
    /// fecha as enquetes de administração que passaram.
    pub(super) fn chat_control_tick(&self, state: &mut State, now: i64, events: &mut Events, sends: &mut Sends) {
        let due = state.control.repeats.len();
        for _ in 0..due {
            let Some((data, left, at)) = state.control.repeats.pop_front() else { break };
            if now < at {
                state.control.repeats.push_back((data, left, at));
                continue;
            }
            for peer in state.peers.all() {
                sends.push((data.clone(), peer.id, peer.end_point));
            }
            if left > 1 {
                state.control.repeats.push_back((data, left - 1, now + DELETE_REPEAT_MS));
            }
        }
        if state.control.typing.expire(now) {
            events.push(RoomEvent::TypingChanged);
        }
        self.stage_tick(state, now, events, sends);
        // Na voz: pergunta o ping a quem está numa voz desta sala, a cada 2 s.
        if now >= state.control.next_ping {
            state.control.next_ping = now + PING_INTERVAL_MS;
            if state.in_voice {
                let targets: Vec<(Uuid, SocketAddr)> = state.peers.all().filter(|p| p.presence.in_any_voice()).map(|p| (p.id, p.end_point)).collect();
                if !targets.is_empty()
                    && let Some(data) = control::chat_control(self.self_id(), &ChatControlMessage::Ping { reply: false, stamp: self.ping_stamp() })
                {
                    for (id, target) in targets {
                        sends.push((data.clone(), id, target));
                    }
                }
            }
        }
        self.admin_poll_tick(state, now, events, sends);
    }
}
