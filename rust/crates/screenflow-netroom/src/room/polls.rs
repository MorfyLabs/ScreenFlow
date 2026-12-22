//! (1.6.0) A enquete para expulsar alguém de um servidor e (1.8.3) as enquetes de administração (porta das partes de
//! enquete de `NetworkRoom.ChatControl.cs` da 1.8.5). Os avisos vão no pacote do chat, os votos são assinados com a
//! chave dos cargos e quem abriu a enquete, quando ela passa, assina o resultado com os votos como prova e manda para
//! todos (os outros PCs conferem a prova: ninguém, nem o servidor, inventa uma expulsão). As regras estão em
//! `screenflow_room::polls`.

use super::*;
use screenflow_room::admin::{AdminAction, AdminActionSpec};
use screenflow_room::control::{self, ChatControlMessage};
use screenflow_room::governance as gov_packet;
use screenflow_room::log;
use screenflow_room::polls::{self as admin_polls, kick, AdminPoll, AdminPollBook, AdminVote};
use screenflow_room::rules::SpaceGovernance;

/// As enquetes deste servidor (ficam dentro da trava da sala).
#[derive(Default)]
pub(super) struct PollState {
    pub(super) kick: kick::KickPollBook,
    pub(super) admin: AdminPollBook,
}

impl NetworkRoom {
    /// A identidade com que este PC assina os votos das enquetes (a mesma dos cargos). Nada: não vota.
    pub fn set_poll_signer(&self, signer: Option<Arc<SpaceSigner>>) {
        *lock(&self.inner.poll_signer) = signer;
    }

    /// As enquetes de expulsão abertas agora, da mais antiga para a mais nova.
    pub fn kick_polls(&self) -> Vec<kick::KickPoll> {
        lock(&self.inner.state).polls.kick.open(now_ms()).into_iter().cloned().collect()
    }

    /// As enquetes de expulsão que este PC conhece (abertas e as que acabaram há pouco).
    pub fn all_kick_polls(&self) -> Vec<kick::KickPoll> {
        lock(&self.inner.state).polls.kick.all().into_iter().cloned().collect()
    }

    /// Uma enquete de expulsão (aberta ou não) pelo id.
    pub fn kick_poll(&self, id: Uuid) -> Option<kick::KickPoll> {
        lock(&self.inner.state).polls.kick.find(id).cloned()
    }

    /// As enquetes de administração que este PC conhece (abertas e as que acabaram há pouco).
    pub fn admin_polls(&self) -> Vec<AdminPoll> {
        lock(&self.inner.state).polls.admin.all().into_iter().cloned().collect()
    }

    /// Quantos membros cadastrados e com permissão podem votar na expulsão (contagem igual em todos os PCs).
    pub fn poll_eligible(&self, target: Uuid) -> i32 {
        self.inner.governance().map_or(0, |g| kick::eligible_voter_count(lock(g).state(), target))
    }

    /// Quantas pessoas podem votar nesta enquete de administração (conta igual em todos os PCs).
    pub fn admin_eligible(&self, spec: &AdminActionSpec) -> i32 {
        self.inner.governance().map_or(0, |g| admin_polls::eligible_voter_count(lock(g).state(), spec))
    }

    /// Abre uma enquete para expulsar `target` (e já vota "sim"). Devolve por que não deu, ou nada.
    pub fn start_kick_poll(&self, target: Uuid) -> Option<String> {
        let (Some(governance), Some(signer)) = (self.inner.governance(), lock(&self.inner.poll_signer).clone()) else {
            return Some("As enquetes só existem nos servidores.".into());
        };
        let self_id = self.self_id();
        let mut events = Events::default();
        let mut sends: Sends = Vec::new();
        {
            let mut state = lock(&self.inner.state);
            let now = now_ms();
            let (start, poll_id) = {
                let governance = lock(governance);
                let rules = governance.state();
                if !kick::can_start(rules, self_id, target) {
                    return Some("Você não pode abrir uma enquete contra esta pessoa.".into());
                }
                let eligible = kick::eligible_voter_count(rules, target);
                if eligible < kick::MIN_ELIGIBLE {
                    return Some(format!("Precisa de pelo menos {} pessoas que possam votar (sem contar quem seria expulso).", kick::MIN_ELIGIBLE));
                }
                if eligible > kick::MAX_ELIGIBLE_VOTERS {
                    return Some(format!(
                        "A enquete exige maioria comprovável e suporta até {} eleitores. Neste servidor, use a permissão Expulsar.",
                        kick::MAX_ELIGIBLE_VOTERS
                    ));
                }
                if rules.key_of(self_id) != Some(&signer.public_key()[..]) {
                    return Some("Sua chave ainda não está cadastrada nos cargos do servidor.".into());
                }
                let poll_id = Uuid::new_v4();
                let started = now;
                let signature = signer.sign(&kick::start_data(governance.tag(), poll_id, target, started, eligible, self_id)).to_vec();
                if state.polls.kick.start(rules, self_id, poll_id, target, started, eligible, now).is_none() {
                    return Some("Já existe uma enquete contra esta pessoa, ou você abriu outra há pouco (espere uns minutos).".into());
                }
                (ChatControlMessage::PollStart { poll_id, target, started, eligible, signature }, poll_id)
            };
            if let Some(data) = control::chat_control(self_id, &start) {
                push_all(&state, data, &mut sends);
            }
            events.push(RoomEvent::PollsChanged);
            self.inner.cast_kick_vote(&mut state, &signer, poll_id, true, now, &mut events, &mut sends);
        }
        self.inner.deliver_all(events, sends);
        None
    }

    /// Vota numa enquete de expulsão aberta. Devolve por que não deu, ou nada.
    pub fn vote_poll(&self, poll_id: Uuid, yes: bool) -> Option<String> {
        let self_id = self.self_id();
        let mut events = Events::default();
        let mut sends: Sends = Vec::new();
        {
            let mut state = lock(&self.inner.state);
            let now = now_ms();
            let Some(poll) = state.polls.kick.find(poll_id).filter(|p| p.is_open(now)).cloned() else {
                return Some("Esta enquete já acabou.".into());
            };
            if poll.has_voted(self_id) {
                return Some("Você já votou.".into());
            }
            let allowed = self.inner.governance().is_some_and(|g| kick::can_vote(lock(g).state(), self_id, poll.target));
            if !allowed {
                return Some("Você não pode votar nesta enquete.".into());
            }
            let Some(signer) = lock(&self.inner.poll_signer).clone() else { return Some("Não deu para registrar o voto.".into()) };
            if !self.inner.cast_kick_vote(&mut state, &signer, poll_id, yes, now, &mut events, &mut sends) {
                return Some("Não deu para registrar o voto.".into());
            }
        }
        self.inner.deliver_all(events, sends);
        None
    }

    /// Abre uma enquete de administração (e já vota "sim"). Devolve por que não deu, ou nada.
    pub fn start_admin_poll(&self, spec: AdminActionSpec, text: &str) -> Option<String> {
        let (Some(governance), Some(signer)) = (self.inner.governance(), lock(&self.inner.poll_signer).clone()) else {
            return Some("As enquetes só existem nos servidores.".into());
        };
        let self_id = self.self_id();
        let mut events = Events::default();
        let mut sends: Sends = Vec::new();
        {
            let mut state = lock(&self.inner.state);
            let now = now_ms();
            let (start, poll_id) = {
                let governance = lock(governance);
                let rules = governance.state();
                if let Some(refused) = admin_polls::can_start(rules, self_id, &spec).map(str::to_string).or_else(|| admin_polls::check_text(rules, &spec, Some(text))) {
                    return Some(refused);
                }
                if rules.key_of(self_id) != Some(&signer.public_key()[..]) {
                    return Some("Sua chave ainda não está cadastrada nos cargos do servidor.".into());
                }
                let eligible = admin_polls::eligible_voter_count(rules, &spec);
                let poll_id = Uuid::new_v4();
                let started = now;
                let tag = governance.tag();
                let start_signature = signer.sign(&admin_polls::start_data(tag, poll_id, &spec, started, eligible, self_id)).to_vec();
                let vote = AdminVote { yes: true, signature: signer.sign(&admin_polls::vote_data(tag, poll_id, &spec, started, self_id, true)).to_vec() };
                let vote_signature = vote.signature.clone();
                if let Err(problem) = state.polls.admin.start(rules, tag, self_id, poll_id, spec, started, eligible, vote, now, text) {
                    return Some(problem);
                }
                let text = if admin_polls::needs_text(spec.action) { text.trim().to_string() } else { String::new() };
                (ChatControlMessage::AdminPollStart { poll_id, spec, started, eligible, start_signature, vote_signature, text }, poll_id)
            };
            if let Some(data) = control::chat_control(self_id, &start) {
                push_all(&state, data, &mut sends);
            }
            events.push(RoomEvent::PollsChanged);
            self.inner.finish_admin_poll(&mut state, poll_id, now, &mut events, &mut sends);
        }
        self.inner.deliver_all(events, sends);
        None
    }

    /// Vota numa enquete de administração aberta. Devolve por que não deu, ou nada.
    pub fn vote_admin_poll(&self, poll_id: Uuid, yes: bool) -> Option<String> {
        let self_id = self.self_id();
        let mut events = Events::default();
        let mut sends: Sends = Vec::new();
        {
            let mut state = lock(&self.inner.state);
            let now = now_ms();
            let Some(poll) = state.polls.admin.find(poll_id).filter(|p| p.is_open(now)).cloned() else {
                return Some("Esta enquete já acabou.".into());
            };
            if poll.has_voted(self_id) {
                return Some("Você já votou.".into());
            }
            let signer = lock(&self.inner.poll_signer).clone();
            let (Some(governance), Some(signer)) = (self.inner.governance(), signer) else {
                return Some("Você não pode votar nesta enquete.".into());
            };
            let vote = {
                let governance = lock(governance);
                if !admin_polls::can_vote(governance.state(), self_id, &poll.spec) {
                    return Some("Você não pode votar nesta enquete.".into());
                }
                let vote = admin_polls::sign_vote(&signer, governance.tag(), &poll, self_id, yes);
                if !state.polls.admin.vote(governance.state(), governance.tag(), poll_id, self_id, poll.started, vote.clone(), now) {
                    return Some("Não deu para registrar o voto.".into());
                }
                vote
            };
            let message = ChatControlMessage::AdminPollVote { poll_id, started: poll.started, yes, signature: vote.signature };
            if let Some(data) = control::chat_control(self_id, &message) {
                push_all(&state, data, &mut sends);
            }
            events.push(RoomEvent::PollsChanged);
            self.inner.finish_admin_poll(&mut state, poll_id, now, &mut events, &mut sends);
        }
        self.inner.deliver_all(events, sends);
        None
    }
}

/// Manda o pacote para todo mundo da sala.
fn push_all(state: &State, data: Vec<u8>, sends: &mut Sends) {
    for peer in state.peers.all() {
        sends.push((data.clone(), peer.id, peer.end_point));
    }
}

impl Inner {
    /// Manda o que juntou com a trava presa e avisa a tela (depois de soltar a trava).
    fn deliver_all(&self, events: Events, sends: Sends) {
        for (data, id, end_point) in sends {
            self.send_to(&data, id, end_point);
        }
        self.finish(events);
    }

    #[allow(clippy::too_many_arguments)]
    fn cast_kick_vote(
        &self, state: &mut State, signer: &SpaceSigner, poll_id: Uuid, yes: bool, now: i64, events: &mut Events, sends: &mut Sends,
    ) -> bool {
        let Some(governance) = self.governance() else { return false };
        let Some(poll) = state.polls.kick.find(poll_id).cloned() else { return false };
        let self_id = self.self_id();
        let vote = {
            let governance = lock(governance);
            let vote = kick::sign_vote(signer, governance.tag(), &poll, self_id, yes);
            if !state.polls.kick.vote(governance.state(), governance.tag(), poll_id, self_id, poll.started, yes, &vote.key, &vote.signature, now) {
                return false;
            }
            vote
        };
        let message = ChatControlMessage::PollVote { poll_id, target: poll.target, started: poll.started, yes, key: vote.key, signature: vote.signature };
        if let Some(data) = control::chat_control(self_id, &message) {
            push_all(state, data, sends);
        }
        events.push(RoomEvent::PollsChanged);
        self.finish_kick_poll(state, poll_id, now, events, sends);
        true
    }

    /// Se a enquete é sua e já passou, assina a expulsão com os votos como prova e manda para todos.
    fn finish_kick_poll(&self, state: &mut State, poll_id: Uuid, now: i64, events: &mut Events, sends: &mut Sends) {
        let Some(poll) = state.polls.kick.find(poll_id).cloned() else { return };
        if poll.initiator != self.self_id() || poll.resolved || !poll.passed() {
            return;
        }
        let (Some(governance), Some(signer)) = (self.governance(), lock(&self.poll_signer).clone()) else { return };
        let entry = {
            let mut governance = lock(governance);
            let Some(entry) = kick::build_entry(governance.tag(), &signer, &poll, now) else { return };
            if governance.merge(vec![entry.clone()], now) == 0 {
                log::warn("Enquete de expulsão: os cargos não aceitaram a expulsão.");
                return;
            }
            entry
        };
        for data in gov_packet::entry_batch(self.self_id(), &[entry]) {
            push_all(state, data, sends);
        }
        state.polls.kick.resolve(poll_id);
        events.push(RoomEvent::GovernanceChanged);
        events.push(RoomEvent::PollsChanged);
        log::info(&format!("Enquete de expulsão: {} saiu do servidor por {} votos.", poll.target.simple(), poll.yes()));
    }

    /// Se a enquete de administração é sua e passou, assina o resultado (com os votos como prova) e manda para todos.
    pub(super) fn finish_admin_poll(&self, state: &mut State, poll_id: Uuid, now: i64, events: &mut Events, sends: &mut Sends) {
        let Some(poll) = state.polls.admin.find(poll_id).cloned() else { return };
        if poll.initiator != self.self_id() || poll.resolved || !poll.passed() {
            return;
        }
        let (Some(governance), Some(signer)) = (self.governance(), lock(&self.poll_signer).clone()) else { return };
        let packets = {
            let mut governance = lock(governance);
            match admin_result(&mut governance, &signer, self.self_id(), &poll, now) {
                Ok(packets) => packets,
                Err(problem) => {
                    let what = if poll.spec.action == AdminAction::TransferOwner { "Enquete de troca de dono" } else { "Enquete de administração" };
                    log::warn(&format!("{what}: não valeu ({problem})."));
                    return;
                }
            }
        };
        for data in packets {
            push_all(state, data, sends);
        }
        state.polls.admin.resolve(poll_id);
        events.push(RoomEvent::GovernanceChanged);
        events.push(RoomEvent::PollsChanged);
        log::info(&format!("Enquete de administração ({:?}) passou: {} de {} pontos.", poll.spec.action, poll.yes_points(), poll.total_points()));
    }

    /// No fim do prazo, fecha o empate que o dono ganhou e as enquetes que não deram certo na hora.
    pub(super) fn admin_poll_tick(&self, state: &mut State, now: i64, events: &mut Events, sends: &mut Sends) {
        let self_id = self.self_id();
        let due: Vec<Uuid> = state.polls.admin.all().into_iter().filter(|p| !p.resolved && p.initiator == self_id && p.passed()).map(|p| p.id).collect();
        for id in due {
            self.finish_admin_poll(state, id, now, events, sends);
        }
    }

    /// Os avisos de enquete que chegaram (só nos servidores com cargos).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_poll_message(&self, state: &mut State, sender: Uuid, message: ChatControlMessage, now: i64, events: &mut Events, sends: &mut Sends) {
        let Some(governance) = self.governance() else { return };
        match message {
            ChatControlMessage::AdminPollStart { poll_id, spec, started, eligible, start_signature, vote_signature, text } => {
                let started_ok = {
                    let governance = lock(governance);
                    let (tag, rules) = (governance.tag(), governance.state());
                    if !admin_polls::verify_start(tag, rules, sender, poll_id, &spec, started, eligible, &start_signature, &text) {
                        return;
                    }
                    let vote = AdminVote { yes: true, signature: vote_signature };
                    state.polls.admin.start(rules, tag, sender, poll_id, spec, started, eligible, vote, now, &text).is_ok()
                };
                if started_ok {
                    events.push(RoomEvent::PollsChanged);
                }
            }
            ChatControlMessage::AdminPollVote { poll_id, started, yes, signature } => {
                let counted = {
                    let governance = lock(governance);
                    let vote = AdminVote { yes, signature };
                    state.polls.admin.vote(governance.state(), governance.tag(), poll_id, sender, started, vote, now)
                };
                if counted {
                    events.push(RoomEvent::PollsChanged);
                    self.finish_admin_poll(state, poll_id, now, events, sends);
                }
            }
            ChatControlMessage::PollStart { poll_id, target, started, eligible, signature } => {
                let started_ok = {
                    let governance = lock(governance);
                    let (tag, rules) = (governance.tag(), governance.state());
                    kick::verify_start(tag, rules, sender, poll_id, target, started, eligible, &signature)
                        && state.polls.kick.start(rules, sender, poll_id, target, started, eligible, now).is_some()
                };
                if started_ok {
                    events.push(RoomEvent::PollsChanged);
                }
            }
            ChatControlMessage::PollVote { poll_id, started, yes, key, signature, .. } => {
                let counted = {
                    let governance = lock(governance);
                    state.polls.kick.vote(governance.state(), governance.tag(), poll_id, sender, started, yes, &key, &signature, now)
                };
                if counted {
                    events.push(RoomEvent::PollsChanged);
                    self.finish_kick_poll(state, poll_id, now, events, sends);
                }
            }
            _ => {}
        }
    }
}

/// Assina o resultado da enquete de administração que passou: os pacotes para mandar a todos.
fn admin_result(governance: &mut SpaceGovernance, signer: &SpaceSigner, me: Uuid, poll: &AdminPoll, now: i64) -> Result<Vec<Vec<u8>>, String> {
    if poll.spec.action == AdminAction::TransferOwner {
        governance.transfer_by_poll(signer, me, poll, now)?;
        let chain = governance.charters();
        let mut packets = vec![gov_packet::charter_chain(me, chain)];
        packets.extend(gov_packet::charter_steps(me, chain));
        Ok(packets)
    } else {
        let entry = governance.apply_poll(signer, me, poll, now)?;
        Ok(gov_packet::entry_batch(me, &[entry]))
    }
}
