//! (1.7.0) Pedir para falar no Palco (porta de `NetworkRoom.Stage.cs` da 1.8.5): levantar a mão e quem modera dar (ou
//! tirar) a palavra. Os avisos vão no pacote do chat (`ChatControl`), assinados com a chave de cada um; versões antigas
//! ignoram o pacote. As regras do que vale estão em `screenflow_room::stage` e em `SpaceGovernanceState::can_speak_on_stage`.
//! No Palco de um servidor com dono, a voz de quem não modera nem recebeu a palavra não toca.

use super::*;
use screenflow_room::channels::RoomChannelKind;
use screenflow_room::control::{self, ChatControlMessage};
use screenflow_room::rules::SpaceGovernanceState;
use screenflow_room::stage::{self as stage_rules, StageBook, STAGE_REPEAT_MS};
use screenflow_security::signer;

/// Um aviso do Palco fora do relógio da assinatura por mais que isto não vale (relógios um pouco fora passam).
const STAGE_MAX_SKEW_MS: i64 = 2 * 60_000;

/// As mãos e as palavras do Palco (fica dentro da trava da sala).
pub(super) struct StageState {
    pub(super) book: StageBook,
    hand_up: bool,
    hand_time: i64,
    grants_issued: HashMap<Uuid, String>,
    next_repeat: i64,
}

impl StageState {
    pub(super) fn new() -> Self {
        Self { book: StageBook::new(), hand_up: false, hand_time: 0, grants_issued: HashMap::new(), next_repeat: i64::MIN }
    }
}

impl NetworkRoom {
    /// Quem está com a mão levantada no seu canal de voz.
    pub fn stage_hands(&self) -> Vec<Uuid> {
        let state = lock(&self.inner.state);
        let mine = state.in_voice.then(|| state.voice_channel.clone());
        state.stage.book.hands(mine.as_deref(), now_ms())
    }

    /// A pessoa recebeu a palavra no seu canal de voz.
    pub fn has_stage_floor(&self, member: Uuid) -> bool {
        let state = lock(&self.inner.state);
        let mine = state.in_voice.then(|| state.voice_channel.clone());
        state.stage.book.is_granted(member, mine.as_deref(), now_ms())
    }

    /// Você está com a mão levantada.
    pub fn hand_raised(&self) -> bool {
        lock(&self.inner.state).stage.hand_up
    }

    /// O canal de voz em que você está é um Palco.
    pub fn in_stage(&self) -> bool {
        let state = lock(&self.inner.state);
        state.in_voice && stage_rules::is_stage(Some(&self.inner.voice_channel_name(&state.voice_channel)))
    }

    /// `member` é ouvido no canal de voz em que você está: fora do Palco todo mundo; no Palco de um servidor com dono,
    /// só quem modera ou recebeu a palavra.
    pub fn can_be_heard(&self, member: Uuid) -> bool {
        let state = lock(&self.inner.state);
        self.inner.stage_allows(&state, member, now_ms())
    }

    /// Você pode dar a palavra no Palco: tem a chave cadastrada e é dono ou tem um cargo que pode expulsar.
    pub fn can_give_stage_floor(&self) -> bool {
        self.inner.can_give_stage_floor()
    }

    /// Levanta ou baixa a mão no canal de voz em que você está. Devolve por que não deu, ou nada.
    pub fn set_hand(&self, raised: bool) -> Option<String> {
        let (data, targets) = {
            let mut state = lock(&self.inner.state);
            if !state.in_voice {
                return Some("Entre no canal de voz primeiro.".into());
            }
            let signer = lock(&self.inner.control_signer).clone();
            let Some(signer) = signer else {
                return Some("A identidade de assinatura ainda não está disponível.".into());
            };
            let channel = state.voice_channel.clone();
            if text::utf16_len(&channel) > channels::MAX_NAME_LENGTH {
                return Some("Este canal tem um nome grande demais.".into());
            }
            let now = now_ms();
            let stage = &mut state.stage;
            stage.hand_time = now.max(stage.hand_time + 1);
            stage.hand_up = raised;
            let time = stage.hand_time;
            stage.book.set_hand(self.self_id(), &channel, raised, time, now);
            stage.next_repeat = now + STAGE_REPEAT_MS;
            let data = self.inner.hand_packet(&channel, &signer, raised, time);
            (data, state.peers.all().map(|p| (p.id, p.end_point)).collect::<Vec<_>>())
        };
        if let Some(data) = data {
            self.inner.send_to_many(&data, &targets);
        }
        self.inner.emit(vec![RoomEvent::StageChanged]);
        None
    }

    /// Dá (ou tira) a palavra de `speaker` no Palco. Devolve por que não deu, ou nada.
    pub fn grant_floor(&self, speaker: Uuid, allowed: bool) -> Option<String> {
        let (data, targets) = {
            let mut state = lock(&self.inner.state);
            if !state.in_voice {
                return Some("Entre no canal de voz primeiro.".into());
            }
            let signer = lock(&self.inner.control_signer).clone();
            let Some(signer) = signer.filter(|_| self.inner.can_give_stage_floor()) else {
                return Some("Só o dono ou quem pode expulsar neste servidor dá a palavra.".into());
            };
            let channel = state.voice_channel.clone();
            if text::utf16_len(&channel) > channels::MAX_NAME_LENGTH {
                return Some("Este canal tem um nome grande demais.".into());
            }
            let now = now_ms();
            if allowed {
                state.stage.grants_issued.insert(speaker, channel.clone());
            } else {
                state.stage.grants_issued.remove(&speaker);
            }
            let time = now.max(state.stage.book.last_grant_stamp(speaker) + 1);
            let data = self.inner.grant_packet(&mut state, &channel, &signer, speaker, allowed, time, now);
            (data, state.peers.all().map(|p| (p.id, p.end_point)).collect::<Vec<_>>())
        };
        if let Some(data) = data {
            self.inner.send_to_many(&data, &targets);
        }
        self.inner.emit(vec![RoomEvent::StageChanged]);
        None
    }
}

impl Inner {
    /// O nome que aparece do canal de voz (nos servidores, o da tabela de canais).
    pub(super) fn voice_channel_name(&self, channel: &str) -> String {
        match &self.options.space {
            Some(space) => lock(&space.channels).name_of(RoomChannelKind::Voice, Some(channel)).unwrap_or_else(|| channels::default_voice().name),
            None => channel.to_string(),
        }
    }

    /// (1.7.0) No Palco de um servidor com dono, só toca a voz de quem modera ou recebeu a palavra.
    pub(super) fn stage_allows(&self, state: &State, sender: Uuid, now: i64) -> bool {
        if !state.in_voice || !stage_rules::is_stage(Some(&self.voice_channel_name(&state.voice_channel))) {
            return true;
        }
        let can_speak = match self.governance() {
            Some(governance) => SpaceGovernanceState::can_speak_on_stage(Some(lock(governance).state()), sender),
            None => true,
        };
        can_speak || state.stage.book.is_granted(sender, Some(&state.voice_channel), now)
    }

    pub(super) fn can_give_stage_floor(&self) -> bool {
        let Some(governance) = self.governance() else { return false };
        let Some(signer) = lock(&self.control_signer).clone() else { return false };
        let governance = lock(governance);
        let rules = governance.state();
        SpaceGovernanceState::can_speak_on_stage(Some(rules), self.self_id()) && rules.key_of(self.self_id()) == Some(&signer.public_key()[..])
    }

    /// A chave de quem mandou confere com a fixada (nos servidores) e com a do aviso; nada se não confere.
    pub(super) fn sender_key(&self, sender: Uuid, peer: &RoomPeer) -> Option<Vec<u8>> {
        let key = signer::decode_public_key(peer.presence.signing_key.as_deref())?;
        if self.governance().is_some() {
            // Sem o cadastro ligado, nada vale (como na 1.8.5 sem `KnownMemberKey`); sem chave fixada para a pessoa, vale a
            // que ela anuncia (como o `SigningKeyOf` da 1.8.5).
            let pinned = self.options.space.as_ref().and_then(|s| s.pinned_member_key.as_ref())?;
            if pinned(sender).is_some_and(|pinned| pinned != key) {
                return None;
            }
        }
        Some(key)
    }

    fn hand_packet(&self, channel: &str, signer: &SpaceSigner, raised: bool, time: i64) -> Option<Vec<u8>> {
        let signature = signer.sign(&control::stage_hand_statement(self.self_id(), channel, raised, time)).to_vec();
        control::chat_control(self.self_id(), &ChatControlMessage::StageHand { channel: channel.to_string(), raised, time, signature })
    }

    #[allow(clippy::too_many_arguments)]
    fn grant_packet(
        &self, state: &mut State, channel: &str, signer: &SpaceSigner, speaker: Uuid, allowed: bool, time: i64, now: i64,
    ) -> Option<Vec<u8>> {
        state.stage.book.set_grant(speaker, channel, allowed, time, now);
        let signature = signer.sign(&control::stage_grant_statement(self.self_id(), speaker, channel, allowed, time)).to_vec();
        control::chat_control(self.self_id(), &ChatControlMessage::StageGrant { speaker, channel: channel.to_string(), allowed, time, signature })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_stage_hand(
        &self, state: &mut State, sender: Uuid, peer: &RoomPeer, channel: &str, raised: bool, time: i64, signature: &[u8], now: i64,
        events: &mut Events,
    ) {
        // Só interessa para quem está neste canal de voz.
        if !state.in_voice || state.voice_channel != channel || (now - time).abs() > STAGE_MAX_SKEW_MS {
            return;
        }
        let Some(key) = self.sender_key(sender, peer) else { return };
        if !signer::verify(&key, &control::stage_hand_statement(sender, channel, raised, time), signature) {
            return;
        }
        if state.stage.book.set_hand(sender, channel, raised, time, now) {
            events.push(RoomEvent::StageChanged);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_stage_grant(
        &self, state: &mut State, sender: Uuid, peer: &RoomPeer, speaker: Uuid, channel: &str, allowed: bool, time: i64,
        signature: &[u8], now: i64, events: &mut Events,
    ) {
        if !state.in_voice || state.voice_channel != channel {
            return;
        }
        // Sem dono não há quem dê a palavra (e todo mundo já fala).
        let Some(governance) = self.governance() else { return };
        if (now - time).abs() > STAGE_MAX_SKEW_MS {
            return;
        }
        let Some(key) = self.sender_key(sender, peer) else { return };
        // Quem deu precisa ser o dono ou ter o cargo, e a chave do aviso é a cadastrada nos cargos (como numa exclusão).
        {
            let governance = lock(governance);
            let rules = governance.state();
            if !SpaceGovernanceState::can_speak_on_stage(Some(rules), sender) || rules.key_of(sender) != Some(&key[..]) {
                return;
            }
        }
        if !signer::verify(&key, &control::stage_grant_statement(sender, speaker, channel, allowed, time), signature) {
            return;
        }
        if state.stage.book.set_grant(speaker, channel, allowed, time, now) {
            events.push(RoomEvent::StageChanged);
        }
    }

    /// A cada 100 ms: repete a sua mão e as palavras que você deu, e tira o que venceu.
    pub(super) fn stage_tick(&self, state: &mut State, now: i64, events: &mut Events, sends: &mut Sends) {
        if state.stage.book.expire(now) {
            events.push(RoomEvent::StageChanged);
        }
        if !state.in_voice {
            let had = state.stage.hand_up || !state.stage.grants_issued.is_empty();
            state.stage.hand_up = false;
            state.stage.grants_issued.clear();
            if had {
                state.stage.book.clear();
                events.push(RoomEvent::StageChanged);
            }
            return;
        }
        let channel = state.voice_channel.clone();
        if state.stage.hand_up && !state.stage.book.has_hand(self.self_id(), Some(&channel), now) {
            // Recebeu a palavra (a mão baixa sozinha) ou venceu.
            state.stage.hand_up = false;
            events.push(RoomEvent::StageChanged);
        }
        if now < state.stage.next_repeat {
            return;
        }
        state.stage.next_repeat = now + STAGE_REPEAT_MS;
        // Horas assinadas fora da janela de tempo já seriam recusadas: pode esquecê-las (a memória não enche).
        state.stage.book.forget_stamps_before(now - STAGE_MAX_SKEW_MS - STAGE_REPEAT_MS);
        let Some(signer) = lock(&self.control_signer).clone() else { return };
        let peers: Vec<Dest> = state.peers.all().map(|p| (p.id, p.end_point)).collect();
        let mut push = |data: Option<Vec<u8>>| {
            if let Some(data) = data {
                for (id, end_point) in &peers {
                    sends.push((data.clone(), *id, *end_point));
                }
            }
        };
        if state.stage.hand_up {
            state.stage.hand_time = now.max(state.stage.hand_time + 1);
            let time = state.stage.hand_time;
            state.stage.book.set_hand(self.self_id(), &channel, true, time, now);
            push(self.hand_packet(&channel, &signer, true, time));
        }
        if !self.can_give_stage_floor() {
            return;
        }
        let issued: Vec<(Uuid, String)> = state.stage.grants_issued.iter().map(|(id, c)| (*id, c.clone())).collect();
        for (speaker, grant_channel) in issued {
            // Só repete enquanto a pessoa continua no canal em que a palavra foi dada.
            let present = state.peers.find(speaker).is_some_and(|p| p.presence.in_voice_channel(Some(&channel)));
            if grant_channel != channel || !present {
                state.stage.grants_issued.remove(&speaker);
                continue;
            }
            let time = now.max(state.stage.book.last_grant_stamp(speaker) + 1);
            push(self.grant_packet(state, &channel, &signer, speaker, true, time, now));
        }
    }
}
