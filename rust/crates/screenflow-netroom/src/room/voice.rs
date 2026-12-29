//! A voz da sala (a parte "Voz" de `NetworkRoom.cs`): entrar num canal de voz com o microfone, trocar de canal sem
//! desligar, sair (com o som de saída), mudo e ensurdecer, volume de cada pessoa, os sons de quem entra e sai do seu
//! canal e (1.8.0) os quadros cifrados com o segredo da chamada. As enquetes que silenciam alguém ainda não foram
//! portadas (dependem dos cargos dos servidores por rede).

use super::*;
use screenflow_media::voice_mix::VoiceCue;
use screenflow_room::call::{channel_for, is_call_channel};
use screenflow_room::call_media::CallMediaCipher;
use screenflow_session::voice_engine::{VoiceEngine, VoiceInput};
use std::sync::Weak;

/// Abre o microfone escolhido (nada: o padrão do sistema).
pub type MicrophoneOpener = Arc<dyn Fn(Option<&str>) -> Result<Box<dyn VoiceInput>, String> + Send + Sync>;
/// (1.7.0) Quem pode ser ouvido no seu canal de voz (a regra do Palco). Chamado na thread da rede: tem de ser rápido.
pub type SpeakerAllowed = Arc<dyn Fn(Uuid) -> bool + Send + Sync>;

/// O que a voz faz depois que a trava da sala é solta.
pub(super) enum VoiceAction {
    Receive(Uuid, u32, Vec<u8>, Vec<u8>),
    Remove(Uuid),
    Cue(VoiceCue),
}

/// Os ajustes da voz (valem na próxima vez que entrar, e na hora se já estiver na voz).
pub(super) struct VoiceSettings {
    volume: f32,
    sensitivity: f64,
    mic_gain_db: f64,
    auto_gain: bool,
    noise_suppression: bool,
    leveler: bool,
    push_to_talk: bool,
    sounds: bool,
    microphone_id: Option<String>,
    speaker_id: Option<String>,
    voip_gain: f32,
    app_gain: f32,
    peer_volumes: HashMap<Uuid, f32>,
    call_ciphers: HashMap<String, Arc<CallMediaCipher>>,
    speaker_allowed: Option<SpeakerAllowed>,
}

impl VoiceSettings {
    pub(super) fn new() -> Self {
        Self {
            volume: 1.0,
            sensitivity: 0.6,
            mic_gain_db: 0.0,
            auto_gain: true,
            noise_suppression: false,
            leveler: true,
            push_to_talk: false,
            sounds: true,
            microphone_id: None,
            speaker_id: None,
            voip_gain: 1.0,
            app_gain: 1.0,
            peer_volumes: HashMap::new(),
            call_ciphers: HashMap::new(),
            speaker_allowed: None,
        }
    }
}

/// O canal de uma chamada é comparado sem maiúsculas (como o `OrdinalIgnoreCase` do C#).
fn call_key(channel: &str) -> String {
    channel.to_ascii_uppercase()
}

fn clean_voice_channel(channel: Option<&str>) -> String {
    let clean = channels::clean_name(RoomChannelKind::Voice, channel);
    if !clean.is_empty() && !channels::is_default_voice(Some(&clean)) { clean } else { channels::default_voice().name }
}

impl NetworkRoom {
    /// A voz deste PC agora (nada fora da voz).
    pub fn voice(&self) -> Option<Arc<VoiceEngine>> {
        lock(&self.inner.voice).clone()
    }

    /// Entra na voz da rede, no canal `channel` (nada é a "Geral"), com o microfone (ou outra fonte, no autoteste). Já
    /// na voz, só troca de canal. Devolve o erro se o microfone ou o Opus não abrirem.
    pub fn join_voice(&self, input: Option<Box<dyn VoiceInput>>, channel: Option<&str>) -> Result<(), String> {
        // (1.8.3) Tirada da chamada por enquete: não entra até acabar o prazo.
        if self.inner.is_voice_banned(self.self_id()) {
            return Ok(());
        }
        let name = clean_voice_channel(channel);
        if self.inner.stopped() {
            return Ok(());
        }
        if lock(&self.inner.voice).is_some() {
            drop(input);
            self.move_voice(Some(&name));
            return Ok(());
        }
        let (engine, sounds) = {
            let mut slot = lock(&self.inner.voice);
            if slot.is_some() || self.inner.stopped() {
                return Ok(());
            }
            let settings = lock(&self.inner.voice_settings);
            let input = match input {
                Some(input) => input,
                None => match &self.inner.options.microphone {
                    Some(open) => open(settings.microphone_id.as_deref())?,
                    None => return Err("Nenhum microfone disponível.".into()),
                },
            };
            let (muted, deafened) = {
                let state = lock(&self.inner.state);
                (state.muted, state.deafened)
            };
            let engine = VoiceEngine::new(
                input,
                settings.volume,
                settings.sensitivity,
                self.inner.options.voice_output.as_ref(),
                settings.speaker_id.as_deref(),
                settings.voip_gain,
                settings.app_gain,
            )?;
            engine.set_muted(muted);
            engine.set_deafened(deafened);
            engine.set_mic_gain_db(settings.mic_gain_db);
            engine.set_auto_gain(settings.auto_gain);
            engine.set_noise_suppression(settings.noise_suppression);
            engine.set_leveler(settings.leveler);
            engine.set_push_to_talk(settings.push_to_talk);
            for (peer, volume) in &settings.peer_volumes {
                engine.set_peer_volume(*peer, *volume);
            }
            let weak: Weak<Inner> = Arc::downgrade(&self.inner);
            engine.on_frame_encoded(Arc::new(move |sequence, level, current, previous| {
                if let Some(inner) = weak.upgrade() {
                    inner.send_voice(sequence, level, current, previous);
                }
            }));
            {
                let mut state = lock(&self.inner.state);
                state.voice_channel = name.clone();
                state.in_voice = true;
            }
            engine.start();
            let engine = Arc::new(engine);
            *slot = Some(engine.clone());
            (engine, settings.sounds)
        };
        if sounds {
            engine.play(VoiceCue::Join);
        }
        log::info(&format!("Entrou na voz da rede, canal {name} ({}).", engine.input_description()));
        self.inner.announce_soon.store(true, Ordering::SeqCst);
        self.inner.emit(vec![RoomEvent::VoiceChanged, RoomEvent::PeersChanged]);
        Ok(())
    }

    /// Troca de canal de voz sem desligar o microfone (como clicar em outro canal no Discord).
    pub fn move_voice(&self, channel: Option<&str>) {
        let name = clean_voice_channel(channel);
        let peers: Vec<Uuid> = {
            let mut state = lock(&self.inner.state);
            if channels::same_name(Some(&name), Some(&state.voice_channel)) {
                return;
            }
            state.voice_channel = name.clone();
            state.peers.all().map(|p| p.id).collect()
        };
        if let Some(voice) = self.voice() {
            // Quem ficou no canal antigo para de tocar aqui; quem está no novo começa no próximo quadro.
            for peer in peers {
                voice.remove_peer(peer);
            }
            self.inner.play_cue(VoiceCue::Join);
            log::info(&format!("Voz da rede: mudou para o canal {name}."));
        }
        self.inner.announce_soon.store(true, Ordering::SeqCst);
        self.inner.emit(vec![RoomEvent::VoiceChanged, RoomEvent::PeersChanged]);
    }

    /// Sai da voz: o som de saída toca e o microfone fecha logo depois.
    pub fn leave_voice(&self) {
        self.inner.leave_voice();
    }

    pub fn set_muted(&self, muted: bool) {
        let deafened = self.deafened();
        self.set_voice_state(muted, deafened);
    }

    /// Ensurdecer: não ouve ninguém e também fica mudo (como no Discord).
    pub fn set_deafened(&self, deafened: bool) {
        let muted = self.muted();
        self.set_voice_state(muted, deafened);
    }

    /// Muda o mudo e o ensurdecer de uma vez, com um som só.
    pub fn set_voice_state(&self, muted: bool, deafened: bool) {
        self.inner.set_voice_state(muted, deafened);
    }

    /// Volume de uma pessoa só, para você (0 = silenciada; 1 = normal; até 2). Vale também depois de sair e voltar.
    pub fn set_peer_volume(&self, peer: Uuid, volume: f32) {
        let volume = volume.clamp(0.0, 2.0);
        {
            let mut settings = lock(&self.inner.voice_settings);
            if (volume - 1.0).abs() < 0.001 {
                settings.peer_volumes.remove(&peer);
            } else {
                settings.peer_volumes.insert(peer, volume);
            }
        }
        if let Some(voice) = self.voice() {
            voice.set_peer_volume(peer, volume);
        }
    }

    pub fn peer_volume(&self, peer: Uuid) -> f32 {
        lock(&self.inner.voice_settings).peer_volumes.get(&peer).copied().unwrap_or(1.0)
    }

    pub fn volume(&self) -> f32 {
        lock(&self.inner.voice_settings).volume
    }

    pub fn set_volume(&self, value: f32) {
        lock(&self.inner.voice_settings).volume = value;
        if let Some(voice) = self.voice() {
            voice.set_volume(value);
        }
    }

    pub fn sensitivity(&self) -> f64 {
        lock(&self.inner.voice_settings).sensitivity
    }

    pub fn set_sensitivity(&self, value: f64) {
        lock(&self.inner.voice_settings).sensitivity = value;
        if let Some(voice) = self.voice() {
            voice.set_sensitivity(value);
        }
    }

    /// (1.5.0) Volume do microfone em dB (−12 a +24). Vale na hora, inclusive com a voz ligada.
    pub fn mic_gain_db(&self) -> f64 {
        lock(&self.inner.voice_settings).mic_gain_db
    }

    pub fn set_mic_gain_db(&self, value: f64) {
        lock(&self.inner.voice_settings).mic_gain_db = value;
        if let Some(voice) = self.voice() {
            voice.set_mic_gain_db(value);
        }
    }

    /// (1.5.0) Ajuste automático do volume do microfone.
    pub fn auto_gain(&self) -> bool {
        lock(&self.inner.voice_settings).auto_gain
    }

    pub fn set_auto_gain(&self, value: bool) {
        lock(&self.inner.voice_settings).auto_gain = value;
        if let Some(voice) = self.voice() {
            voice.set_auto_gain(value);
        }
    }

    /// (1.7.0) Cancelamento de ruído do microfone (RNNoise).
    pub fn noise_suppression(&self) -> bool {
        lock(&self.inner.voice_settings).noise_suppression
    }

    pub fn set_noise_suppression(&self, value: bool) {
        lock(&self.inner.voice_settings).noise_suppression = value;
        if let Some(voice) = self.voice() {
            voice.set_noise_suppression(value);
        }
    }

    /// (1.5.0) Iguala o volume de quem chega baixo com o dos outros.
    pub fn leveler(&self) -> bool {
        lock(&self.inner.voice_settings).leveler
    }

    pub fn set_leveler(&self, value: bool) {
        lock(&self.inner.voice_settings).leveler = value;
        if let Some(voice) = self.voice() {
            voice.set_leveler(value);
        }
    }

    /// Apertar para falar (1.4.0): ligado, a voz só vai enquanto [`Self::set_talk_key`] diz que a tecla está apertada.
    pub fn push_to_talk(&self) -> bool {
        lock(&self.inner.voice_settings).push_to_talk
    }

    pub fn set_push_to_talk(&self, value: bool) {
        lock(&self.inner.voice_settings).push_to_talk = value;
        if let Some(voice) = self.voice() {
            voice.set_push_to_talk(value);
        }
    }

    /// A tecla de apertar para falar está (ou não) apertada agora.
    pub fn set_talk_key(&self, held: bool) {
        if let Some(voice) = self.voice() {
            voice.set_push_to_talk_held(held);
        }
    }

    /// Sons de entrar, sair e mudo na voz (como no Discord).
    pub fn sounds_enabled(&self) -> bool {
        lock(&self.inner.voice_settings).sounds
    }

    pub fn set_sounds_enabled(&self, value: bool) {
        lock(&self.inner.voice_settings).sounds = value;
    }

    /// Microfone escolhido nas configurações (nada = o padrão do sistema). Vale na próxima vez que entrar na voz.
    pub fn set_microphone(&self, id: Option<&str>) {
        lock(&self.inner.voice_settings).microphone_id = id.map(str::to_string);
    }

    /// Saída de som da voz (nada = a padrão do sistema). Na hora, se estiver na voz.
    pub fn set_speaker(&self, id: Option<&str>) {
        lock(&self.inner.voice_settings).speaker_id = id.map(str::to_string);
        if let Some(voice) = self.voice() {
            voice.set_speaker(id);
        }
    }

    /// Os volumes "VOIP" e "Sons do aplicativo" do mixer mudaram.
    pub fn set_bus_gains(&self, voip_gain: f32, app_gain: f32) {
        {
            let mut settings = lock(&self.inner.voice_settings);
            settings.voip_gain = voip_gain;
            settings.app_gain = app_gain;
        }
        if let Some(voice) = self.voice() {
            voice.set_bus_gains(voip_gain, app_gain);
        }
    }

    /// (1.7.0) Quem pode ser ouvido no seu canal de voz (nada: todo mundo).
    pub fn set_voice_speaker_allowed(&self, allowed: Option<SpeakerAllowed>) {
        lock(&self.inner.voice_settings).speaker_allowed = allowed;
    }

    /// (1.8.0) Registra (ou troca) o segredo do áudio da chamada. Enquanto a voz está no canal da chamada, cada quadro
    /// vai cifrado com ele, e quadros que não abrem com ele não tocam. `false` se o segredo não tem 32 bytes.
    pub fn set_call_key(&self, call_id: Uuid, secret: &[u8]) -> bool {
        let Some(cipher) = CallMediaCipher::new(secret, call_id, self.self_id()) else { return false };
        lock(&self.inner.voice_settings).call_ciphers.insert(call_key(&channel_for(call_id)), Arc::new(cipher));
        true
    }

    /// (1.8.0) Esquece o segredo da chamada (ela acabou).
    pub fn clear_call_key(&self, call_id: Uuid) {
        lock(&self.inner.voice_settings).call_ciphers.remove(&call_key(&channel_for(call_id)));
    }
}

impl Inner {
    pub(super) fn play_cue(&self, cue: VoiceCue) {
        if !lock(&self.voice_settings).sounds {
            return;
        }
        let voice = lock(&self.voice).clone();
        if let Some(voice) = voice {
            voice.play(cue);
        }
    }

    /// Faz o que a voz pediu durante o pacote (fora da trava da sala).
    pub(super) fn run_voice(&self, actions: Vec<VoiceAction>) {
        if actions.is_empty() {
            return;
        }
        let Some(voice) = lock(&self.voice).clone() else { return };
        let sounds = lock(&self.voice_settings).sounds;
        for action in actions {
            match action {
                VoiceAction::Receive(peer, sequence, current, previous) => voice.receive(peer, sequence, &current, &previous),
                VoiceAction::Remove(peer) => voice.remove_peer(peer),
                VoiceAction::Cue(cue) => {
                    if sounds {
                        voice.play(cue);
                    }
                }
            }
        }
    }

    pub(super) fn leave_voice(&self) {
        let engine = lock(&self.voice).take();
        lock(&self.state).in_voice = false;
        let Some(engine) = engine else { return };
        engine.set_muted(true);
        if lock(&self.voice_settings).sounds {
            engine.play(VoiceCue::Leave);
        }
        self.announce_soon.store(true, Ordering::SeqCst);
        self.emit(vec![RoomEvent::VoiceChanged, RoomEvent::PeersChanged]);
        // Deixa o som de saída tocar antes de fechar.
        let _ = std::thread::Builder::new().name("ScreenFlow saída da voz".into()).spawn(move || {
            std::thread::sleep(Duration::from_millis(350));
            drop(engine);
            log::info("Saiu da voz da rede.");
        });
    }

    /// Muda o mudo e o ensurdecer de uma vez, com um som só.
    pub(super) fn set_voice_state(&self, muted: bool, deafened: bool) {
        // (1.8.3) Microfone silenciado ou ensurdecida por enquete: não dá para voltar até acabar o prazo.
        let muted = muted || self.is_voice_muted(self.self_id());
        let deafened = deafened || self.is_deafened_by_poll(self.self_id());
        {
            let mut state = lock(&self.state);
            if state.muted == muted && state.deafened == deafened {
                return;
            }
            state.muted = muted;
            state.deafened = deafened;
        }
        let voice = lock(&self.voice).clone();
        if let Some(voice) = voice {
            voice.set_deafened(deafened);
            voice.set_muted(muted || deafened);
            self.play_cue(if muted || deafened { VoiceCue::Mute } else { VoiceCue::Unmute });
        }
        self.announce_soon.store(true, Ordering::SeqCst);
        self.emit(vec![RoomEvent::VoiceChanged, RoomEvent::PeersChanged]);
    }

    /// Um quadro do microfone pronto: vai para quem está no mesmo canal e não está ensurdecido.
    fn send_voice(&self, sequence: u32, level: u8, current: &[u8], previous: &[u8]) {
        let (channel, listeners) = {
            let state = lock(&self.state);
            if !state.in_voice || state.deafened {
                return;
            }
            let channel = state.voice_channel.clone();
            let listeners: Vec<(Uuid, SocketAddr)> = state
                .peers
                .all()
                .filter(|p| p.presence.in_voice_channel(Some(&channel)) && !p.presence.deafened())
                .map(|p| (p.id, p.end_point))
                .collect();
            (channel, listeners)
        };
        let data = if is_call_channel(Some(&channel)) {
            // (1.8.0) Canal de chamada: o quadro vai cifrado com o segredo dela (sem o segredo, nada sai).
            let Some(cipher) = lock(&self.voice_settings).call_ciphers.get(&call_key(&channel)).cloned() else { return };
            let Ok(sealed) = cipher.seal(sequence, current, previous) else { return };
            packet::voice(self.self_id(), sequence, level, &sealed, &[])
        } else {
            packet::voice(self.self_id(), sequence, level, current, previous)
        };
        let Some(data) = data else { return };
        self.send_to_many(&data, &listeners);
    }

    /// Um quadro de voz de alguém. Só toca a voz de quem está no mesmo canal (uma versão antiga na "Geral" manda para
    /// todo mundo na voz dela).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_voice(&self, state: &mut State, sender: Uuid, body: &[u8], from: SocketAddr, now: i64, events: &mut Events) {
        let Some(frame) = packet::read_voice(body) else { return };
        let Some(peer) = state.peers.touch(sender, from, now).cloned() else { return };
        let mine = state.in_voice.then(|| state.voice_channel.clone());
        if !peer.presence.in_voice_channel(mine.as_deref()) {
            return;
        }
        // (1.8.3) Silenciada ou tirada da chamada por enquete: a voz dela não toca.
        if self.is_voice_muted(sender) {
            return;
        }
        let (mut current, mut previous) = (frame.current.to_vec(), frame.previous.to_vec());
        let (cipher, allowed) = {
            let settings = lock(&self.voice_settings);
            let cipher = mine.as_deref().filter(|m| is_call_channel(Some(m))).map(|m| settings.call_ciphers.get(&call_key(m)).cloned());
            (cipher, settings.speaker_allowed.clone())
        };
        if let Some(cipher) = cipher {
            // (1.8.0) Canal de chamada: só toca o que abre com o segredo dela (mexido, repetido ou sem a chave cai aqui).
            let Some((opened, reinforcement)) = cipher.and_then(|c| c.open(sender, frame.sequence, &current)) else { return };
            current = opened;
            previous = reinforcement;
        }
        // (1.7.0) No Palco de um servidor, a voz de quem não pode falar não toca (nem acende como "falando").
        if !self.stage_allows(state, sender, now) || allowed.is_some_and(|allowed| !allowed(sender)) {
            return;
        }
        state.peers.record_voice(sender, frame.level, now);
        if !state.deafened {
            events.voice.push(VoiceAction::Receive(sender, frame.sequence, current, previous));
        }
    }

    /// Os sons de entrar e sair são só de quem entra ou sai do seu canal de voz.
    pub(super) fn voice_presence(&self, state: &State, sender: Uuid, previous: Option<&RoomPresence>, presence: &RoomPresence, events: &mut Events) {
        let mine = state.in_voice.then(|| state.voice_channel.clone());
        let was_here = previous.is_some_and(|p| p.in_voice_channel(mine.as_deref()));
        let is_here = presence.in_voice_channel(mine.as_deref());
        if was_here != is_here {
            if !is_here {
                events.voice.push(VoiceAction::Remove(sender));
            }
            if state.in_voice {
                events.voice.push(VoiceAction::Cue(if is_here { VoiceCue::Join } else { VoiceCue::Leave }));
            }
        } else if is_here && state.in_voice && presence.live() && previous.is_some_and(|p| !p.live()) {
            events.voice.push(VoiceAction::Cue(VoiceCue::Live));
        }
    }

    pub(super) fn voice_peer_gone(&self, state: &State, peer: &RoomPeer, events: &mut Events) {
        let mine = state.in_voice.then(|| state.voice_channel.clone());
        if peer.presence.in_voice_channel(mine.as_deref()) {
            events.voice.push(VoiceAction::Remove(peer.id));
            events.voice.push(VoiceAction::Cue(VoiceCue::Leave));
        }
    }
}
