//! As mensagens de voz (`VoiceNoteService`): grava do microfone das Configurações com o mesmo tratamento da voz da sala,
//! deixa ouvir antes de mandar, toca uma de cada vez na velocidade escolhida e lembra quais você já ouviu.

use super::App;
use crate::model::Transcript;
use super::menus::MenuRows;
use crate::model::{Center, VoiceBar, VoiceCard, VoiceState};
use crate::pages::chat::VoiceAct;
use crate::room::direct::Routes;
use crate::room::service::RoomService;
use crate::ui::toast::ToastKind;
use egui::Context;
use screenflow_ffmpeg::audio::{OpusDecoder, OpusEncoder};
use screenflow_media::audio::rms_db;
use screenflow_media::clip::ClipReader;
use screenflow_media::voice::VoiceProcessor;
use screenflow_media::voice_note::{self, VoiceNote, VoiceNoteBuilder};
use screenflow_room::attachments::ChatVoice;
use screenflow_room::blob::{self, RoomBlobRef};
use screenflow_room::blob_store::PlayedVoiceNotes;
use screenflow_room::control::ChatActivity;
use screenflow_room::{direct, log};
use screenflow_session::voice_engine::VoiceInput;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Pausada por mais que isso, a gravação aberta sai da memória (abre de novo se continuar).
const RELEASE_AFTER: Duration = Duration::from_secs(60);
/// Quadros de 20 ms por barra da onda ao vivo.
const FRAMES_PER_BAR: i32 = 5;
/// As barras que a tela mais larga mostra.
const LIVE_BARS: i32 = 240;
/// Sem nenhum quadro novo do microfone por este tempo, a gravação para: ele sumiu.
const STALL: Duration = Duration::from_secs(3);
const SKIP: Duration = Duration::from_secs(5);
/// Terminando a menos disso do fim, tocar de novo começa do começo.
const TAIL: Duration = Duration::from_millis(150);
/// O começo do aviso de quando o Windows não deixa usar o microfone.
const BLOCKED: &str = "O Windows bloqueou o microfone";
const TOO_SHORT: &str = "A gravação ficou curta demais para mandar (grave pelo menos meio segundo).";
/// O nome da prévia entre as mensagens.
const PREVIEW: &str = "prévia";

/// Uma gravação pronta para mandar.
#[derive(Clone)]
pub(super) struct Recorded {
    pub data: Arc<Vec<u8>>,
    pub duration_ms: i32,
    pub waveform: Vec<u8>,
}

// ───────────────────────── Gravar ─────────────────────────

struct Take {
    processor: VoiceProcessor,
    encoder: OpusEncoder,
    builder: VoiceNoteBuilder,
    paused: bool,
    stopped: bool,
}

struct Recorder {
    take: Arc<Mutex<Take>>,
    /// Ao sair de escopo, o microfone fecha.
    _input: Box<dyn VoiceInput>,
}

impl Recorder {
    fn start(mut input: Box<dyn VoiceInput>, gain_db: f64, auto_gain: bool) -> Result<Self, String> {
        let encoder = OpusEncoder::for_voice(voice_note::BITRATE_KBPS, 0, "voip")?;
        let mut processor = VoiceProcessor::new(voice_note::SAMPLE_RATE);
        processor.set_manual_gain_db(gain_db);
        processor.auto_gain = auto_gain;
        let take = Arc::new(Mutex::new(Take { processor, encoder, builder: VoiceNoteBuilder::new(), paused: false, stopped: false }));
        let shared = take.clone();
        input.start(Box::new(move |samples| shared.lock().unwrap_or_else(PoisonError::into_inner).add(samples)));
        log::info(&format!("Gravando mensagem de voz: {}", input.description()));
        Ok(Self { take, _input: input })
    }

    fn take(&self) -> MutexGuard<'_, Take> {
        self.take.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fecha a gravação (nada se ficou curta demais para mandar).
    fn finish(self) -> Option<Recorded> {
        let mut take = self.take();
        take.stopped = true;
        let duration_ms = take.builder.duration_ms();
        if duration_ms < voice_note::MIN_DURATION_MS {
            return None;
        }
        match take.builder.build() {
            Ok(data) => Some(Recorded { data: Arc::new(data), duration_ms, waveform: take.builder.waveform(voice_note::WAVEFORM_BARS) }),
            Err(error) => {
                log::warn(&format!("A mensagem de voz não fechou: {error:?}"));
                None
            }
        }
    }
}

impl Take {
    fn add(&mut self, samples: &[f32]) {
        if self.stopped || self.paused {
            return;
        }
        let mut frame = samples[..samples.len().min(voice_note::FRAME_SAMPLES as usize)].to_vec();
        self.processor.apply_manual_gain(&mut frame);
        let speech = rms_db(&frame) > -48.0;
        self.processor.process(&mut frame, speech);
        if let Some(packet) = self.encoder.encode(&frame) {
            self.builder.add(packet, &frame);
        }
        self.stopped = self.builder.is_full();
    }
}

/// A gravação de agora e de qual conversa ela é.
struct Recording {
    direct: bool,
    place: Option<Uuid>,
    /// Nada enquanto o microfone abre.
    recorder: Option<Recorder>,
    frames: usize,
    changed: Instant,
}

// ───────────────────────── Tocar ─────────────────────────

/// Uma mensagem de voz (a mesma para todas as mensagens com ela).
struct Item {
    voice: ChatVoice,
    author: Uuid,
    /// A conversa privada de onde veio (nada: de um canal).
    peer: Option<Uuid>,
    /// O servidor de onde veio (nada: a sala da rede).
    server: Option<Uuid>,
    state: VoiceState,
    unplayed: bool,
    position: Duration,
    /// A gravação ainda não mandada fica só aqui.
    local: Option<Arc<Vec<u8>>>,
}

impl Item {
    fn duration(&self) -> Duration {
        Duration::from_millis(self.voice.duration_ms.max(0) as u64)
    }
}

/// A mensagem tocando, abrindo ou pausada há pouco.
struct Playing {
    id: String,
    version: u64,
    clip: Option<Arc<ClipReader>>,
    paused: Option<Instant>,
}

#[derive(Default)]
pub(super) struct VoiceNotes {
    items: HashMap<String, Item>,
    played: Option<PlayedVoiceNotes>,
    playing: Option<Playing>,
    version: u64,
    recording: Option<Recording>,
    changed: bool,
}

/// Abre a mensagem inteira e confere se a duração bate com a que ela diz.
pub(super) fn decode(data: &[u8], voice: &ChatVoice) -> Option<Vec<f32>> {
    let opened = match &voice.key {
        Some(key) => direct::open_blob(data, key)?,
        None => data.to_vec(),
    };
    let note = VoiceNote::try_decode(&opened).filter(|note| (note.duration_ms - voice.duration_ms).abs() <= voice_note::FRAME_MS)?;
    samples(&note, "mensagem de voz")
}

/// O som inteiro de uma mensagem de voz ou de uma figurinha.
pub(super) fn samples(note: &VoiceNote, name: &str) -> Option<Vec<f32>> {
    let mut decoder = OpusDecoder::new(1, name).map_err(|error| log::warn(&format!("O som não abriu ({name}): {error}"))).ok()?;
    let frame = voice_note::FRAME_SAMPLES as usize;
    let mut samples = Vec::with_capacity(note.packets.len() * frame);
    for packet in &note.packets {
        let decoded = decoder.decode_voice(packet);
        if decoded.is_empty() {
            // Um quadro que não abriu vira silêncio, para a onda continuar batendo com o som.
            samples.resize(samples.len() + frame, 0.0);
        } else {
            // O decodificador da voz devolve estéreo (o mesmo som nos dois lados); a mensagem toca como mono. Levar os
            // dois lados fazia o som sair na metade da velocidade e distorcido.
            samples.extend(decoded.iter().step_by(2).copied());
        }
    }
    Some(samples)
}

/// Pede um arquivo da conversa a quem mandou (e, num canal, a quem mais está na sala). `false`: não há a quem pedir.
pub(super) fn request(rooms: &RoomService, routes: &Routes, blob: &RoomBlobRef, author: Uuid, peer: Option<Uuid>, server: Option<Uuid>) -> bool {
    if let Some(peer) = peer {
        if routes.key_of(peer).is_none() {
            return false;
        }
        routes.fetch(peer, blob);
        return true;
    }
    let Some(server) = rooms.server(server).filter(|server| server.is_available()) else { return false };
    let Some(room) = server.room() else { return false };
    let sources: Vec<Uuid> = std::iter::once(author).chain(server.people().iter().map(|p| p.id).filter(|id| *id != author)).collect();
    room.fetch_blob(blob, &sources);
    true
}

impl VoiceNotes {
    pub fn open(data: &Path, key: &[u8]) -> Self {
        let played = PlayedVoiceNotes::new(Some(&data.join("mensagens de voz").join("ouvidas.dat")), Some(key), usize::MAX);
        Self { played: Some(played), ..Default::default() }
    }

    /// Alguma coisa tocando ou gravando.
    pub fn busy(&self) -> bool {
        self.recording.is_some() || self.playing.as_ref().is_some_and(|playing| playing.paused.is_none())
    }

    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    fn position(&self, id: &str) -> Duration {
        let live = self.playing.as_ref().filter(|playing| playing.id == id).and_then(|playing| playing.clip.as_ref());
        live.map_or_else(|| self.items.get(id).map_or(Duration::ZERO, |item| item.position), |clip| clip.position())
    }

    fn fill(&self, card: &mut VoiceCard, speed: f64) {
        let id = if card.preview { PREVIEW } else { &card.voice.id };
        let Some(item) = self.items.get(id) else { return };
        let playing = self.playing.as_ref().filter(|playing| playing.id == id);
        card.state = item.state;
        card.unplayed = item.unplayed;
        card.loading = playing.is_some_and(|playing| playing.clip.is_none());
        card.playing = playing.is_some_and(|playing| playing.clip.is_some() && playing.paused.is_none());
        let position = self.position(id);
        card.progress = if item.voice.duration_ms > 0 { (position.as_secs_f32() / item.duration().as_secs_f32()).clamp(0.0, 1.0) } else { 0.0 };
        let total = item.voice.duration_text();
        card.started = card.playing || position > Duration::ZERO;
        card.time = if card.started { format!("{} / {total}", voice_note::clock_of(position)) } else { total };
        card.speed = voice_note::speed_text(speed);
    }

    /// Um arquivo que ninguém tinha.
    pub fn failed(&mut self, id: &str) {
        if let Some(item) = self.items.get_mut(id).filter(|item| item.state == VoiceState::Waiting) {
            item.state = VoiceState::Failed;
            self.changed = true;
        }
    }

    /// Para de tocar e guarda onde estava.
    pub fn stop(&mut self) {
        let Some(playing) = self.playing.take() else { return };
        self.version += 1;
        if let Some(clip) = playing.clip {
            if let Some(item) = self.items.get_mut(&playing.id) {
                item.position = clip.position();
            }
            clip.stop();
        }
        self.changed = true;
    }

    fn seek(&mut self, id: &str, position: Duration) {
        let Some(item) = self.items.get_mut(id).filter(|item| item.state == VoiceState::Ready) else { return };
        item.position = position.min(item.duration());
        if let Some(clip) = self.playing.as_ref().filter(|playing| playing.id == id).and_then(|playing| playing.clip.as_ref()) {
            clip.seek(item.position);
        }
        self.changed = true;
    }
}

impl App {
    /// As mensagens de voz das duas conversas e a prévia, com o estado de agora.
    /// O que é preciso para abrir o som de uma mensagem de voz que já está neste PC.
    pub(super) fn voice_source(&self, id: &str) -> Option<(ChatVoice, Option<Arc<Vec<u8>>>)> {
        let item = self.voices.items.get(id).filter(|item| item.state == VoiceState::Ready)?;
        Some((item.voice.clone(), item.local.clone()))
    }

    pub(super) fn fill_voices(&mut self) {
        let speed = self.store.current.voice_note_speed;
        let blobs = self.rooms.blobs();
        for direct in [false, true] {
            let (peer, server) = if direct { (self.direct.current(), None) } else { (None, self.rooms.active().id()) };
            let view = if direct { &mut self.model.direct_chat } else { &mut self.model.chat };
            for card in view.messages.iter_mut().filter_map(|message| message.voice.as_deref_mut()) {
                let id = &card.voice.id;
                if !self.voices.items.contains_key(id) {
                    let here = blobs.as_ref().is_some_and(|blobs| blobs.has(id));
                    let asked = here || request(&self.rooms, self.direct.routes(), &card.voice.blob(), card.author, peer, server);
                    let item = Item {
                        voice: card.voice.clone(),
                        author: card.author,
                        peer,
                        server,
                        state: if here { VoiceState::Ready } else if asked { VoiceState::Waiting } else { VoiceState::Failed },
                        unplayed: !card.mine && self.voices.played.as_ref().is_some_and(|played| !played.contains(id)),
                        position: Duration::ZERO,
                        local: None,
                    };
                    self.voices.items.insert(id.clone(), item);
                }
                self.voices.fill(card, speed);
                card.transcript = self.transcripts.state(&card.voice.id).cloned();
            }
            if let Some(card) = view.voice.as_mut().and_then(|bar| bar.preview.as_deref_mut()) {
                self.voices.fill(card, speed);
            }
        }
        self.fill_stickers();
    }

    /// Os arquivos que chegaram, onde está o que toca e a gravação de agora. Devolve se a tela mudou.
    pub(super) fn sync_voices(&mut self, ctx: &Context, arrived: bool) -> bool {
        if arrived && let Some(blobs) = self.rooms.blobs() {
            for (id, item) in self.voices.items.iter_mut().filter(|(_, item)| matches!(item.state, VoiceState::Waiting | VoiceState::Failed)) {
                if blobs.has(id) {
                    item.state = VoiceState::Ready;
                    self.voices.changed = true;
                }
            }
        }
        if let Some(playing) = &self.voices.playing {
            let ended = playing.clip.as_ref().is_some_and(|clip| clip.is_finished());
            if ended {
                // Terminou: volta para o começo.
                let id = playing.id.clone();
                self.voices.playing = None;
                if let Some(item) = self.voices.items.get_mut(&id) {
                    item.position = Duration::ZERO;
                }
                self.voices.changed = true;
            } else if playing.paused.is_some_and(|at| at.elapsed() >= RELEASE_AFTER) {
                self.voices.stop();
            } else if playing.clip.is_some() {
                let step = if playing.paused.is_some() { RELEASE_AFTER } else { Duration::from_millis(60) };
                self.voices.changed |= playing.paused.is_none();
                ctx.request_repaint_after(step);
            }
        }
        self.sync_recording(ctx);
        let stickers = self.sync_stickers(ctx, arrived);
        let transcribed = self.transcripts.take_changed();
        self.voices.take_changed() || stickers || transcribed
    }

    pub(super) fn voice_action(&mut self, ctx: &Context, id: &str, act: VoiceAct) {
        // Na prévia, o nome é outro.
        let Some((state, duration)) = self.voices.items.get(id).map(|item| (item.state, item.duration())) else { return };
        let step = |app: &mut App, forward: bool| {
            let now = app.voices.position(id);
            app.voices.seek(id, if forward { now + SKIP } else { now.saturating_sub(SKIP) });
        };
        match act {
            VoiceAct::Toggle => self.toggle_voice(id),
            VoiceAct::Seek(thousandth) => self.voices.seek(id, duration.mul_f64(f64::from(thousandth.min(1000)) / 1000.0)),
            VoiceAct::Back => step(self, false),
            VoiceAct::Forward => step(self, true),
            VoiceAct::Speed => {
                let speed = voice_note::next_speed(self.store.current.voice_note_speed);
                self.store.current.voice_note_speed = speed;
                self.save_soon();
                if let Some(clip) = self.voices.playing.as_ref().and_then(|playing| playing.clip.as_ref()) {
                    clip.set_speed(speed);
                }
                self.voices.changed = true;
            }
            VoiceAct::Menu => {
                let ready = state == VoiceState::Ready;
                let (start, back, forward) = (id.to_owned(), id.to_owned(), id.to_owned());
                let mut menu = MenuRows::default();
                self.card_quote_items(&mut menu);
                if self.transcripts.engine.is_some() && id != PREVIEW {
                    let id = id.to_owned();
                    match self.transcripts.state(&id) {
                        Some(Transcript::Working(_)) => {
                            menu.item("Cancelar a transcrição", "", |app, _| app.transcripts.cancel());
                        }
                        Some(Transcript::Done(text)) => {
                            let text = text.clone();
                            menu.item("Copiar a transcrição", "", move |_, ctx| ctx.copy_text(text));
                            menu.item("Ocultar a transcrição", "", move |app, _| app.transcripts.hide(&id));
                        }
                        _ => {
                            menu.item_if(ready, "Transcrever", "", move |app, _| app.transcribe_voice(&id));
                        }
                    }
                }
                menu.item_if(ready, "Ouvir do começo", "", move |app, _| {
                    app.voices.seek(&start, Duration::ZERO);
                    let playing = app.voices.playing.as_ref().is_some_and(|playing| playing.id == start && playing.paused.is_none());
                    if !playing {
                        app.toggle_voice(&start);
                    }
                });
                menu.item_if(ready, "Voltar 5 segundos", "", move |app, ctx| app.voice_action(ctx, &back, VoiceAct::Back));
                menu.item_if(ready, "Avançar 5 segundos", "", move |app, ctx| app.voice_action(ctx, &forward, VoiceAct::Forward));
                self.open_menu(ctx, menu);
            }
        }
    }

    /// O botão do player: tocar, pausar, continuar ou pedir o arquivo de novo.
    fn toggle_voice(&mut self, id: &str) {
        let Some(item) = self.voices.items.get(id) else { return };
        match item.state {
            VoiceState::Broken => return,
            VoiceState::Waiting | VoiceState::Failed => return self.request_voice(id),
            VoiceState::Ready => {}
        }
        self.voices.changed = true;
        if let Some(playing) = self.voices.playing.as_mut().filter(|playing| playing.id == id) {
            match &playing.clip {
                None => self.voices.stop(),
                Some(clip) if playing.paused.take().is_some() => clip.set_paused(false),
                Some(clip) => {
                    clip.set_paused(true);
                    playing.paused = Some(Instant::now());
                }
            }
            return;
        }
        self.play_voice(id);
    }

    fn play_voice(&mut self, id: &str) {
        self.chat_stickers.stop();
        self.voices.stop();
        let (Some(item), Some(blobs)) = (self.voices.items.get(id), self.rooms.blobs()) else { return };
        self.voices.version += 1;
        let version = self.voices.version;
        let (voice, local, key) = (item.voice.clone(), item.local.clone(), id.to_owned());
        self.voices.playing = Some(Playing { id: key.clone(), version, clip: None, paused: None });
        self.jobs.run(
            "mensagem de voz",
            move || {
                let data = local.or_else(|| blobs.get(&voice.id));
                (data.is_some(), data.and_then(|data| decode(&data, &voice)))
            },
            move |app, _, (found, samples)| {
                // Pausada, ou outra começou a tocar enquanto esta abria.
                if app.voices.playing.as_ref().is_none_or(|playing| playing.version != version) {
                    return;
                }
                app.voices.changed = true;
                let Some(samples) = samples else {
                    app.voices.playing = None;
                    if !found {
                        app.request_voice(&key);
                    } else if let Some(item) = app.voices.items.get_mut(&key) {
                        item.state = VoiceState::Broken;
                    }
                    return;
                };
                let Some(item) = app.voices.items.get_mut(&key) else { return };
                let start = if item.position + TAIL >= item.duration() { Duration::ZERO } else { item.position };
                let speed = app.store.current.voice_note_speed;
                let Some(clip) = ClipReader::new(samples, 1, voice_note::SAMPLE_RATE, speed, start).map(Arc::new) else { return app.voices.playing = None };
                app.clips.play_clip(clip.clone());
                item.position = start;
                if std::mem::take(&mut item.unplayed) && item.local.is_none() && let Some(played) = &mut app.voices.played {
                    played.add(&key);
                }
                if let Some(playing) = &mut app.voices.playing {
                    playing.clip = Some(clip);
                }
            },
        );
    }

    /// Pede de novo o arquivo de uma mensagem.
    fn request_voice(&mut self, id: &str) {
        let here = self.rooms.blobs().is_some_and(|blobs| blobs.has(id));
        let Some(item) = self.voices.items.get_mut(id).filter(|item| item.local.is_none()) else { return };
        let asked = here || request(&self.rooms, self.direct.routes(), &item.voice.blob(), item.author, item.peer, item.server);
        item.state = if here { VoiceState::Ready } else if asked { VoiceState::Waiting } else { VoiceState::Failed };
        self.voices.changed = true;
    }

    // ───────────────────────── Gravar ─────────────────────────

    pub(super) fn record_voice(&mut self, direct: bool) {
        if self.voices.recording.is_some() || self.compose(direct).voice.is_some() {
            return;
        }
        let Some(open) = self.platform.microphone() else {
            return self.toasts.push(ToastKind::Info, "Este PC não grava mensagens de voz.");
        };
        // Nada tocando enquanto grava: o microfone pegaria o som.
        self.chat_stickers.stop();
        self.voices.stop();
        let place = self.place(direct);
        self.voices.recording = Some(Recording { direct, place, recorder: None, frames: 0, changed: Instant::now() });
        let settings = &self.store.current;
        let (device, gain, auto) = (settings.microphone_id.clone(), settings.mic_gain_db, settings.voice_auto_gain);
        self.jobs.run(
            "gravar mensagem de voz",
            move || Recorder::start(open(device.as_deref())?, gain, auto),
            move |app, _, started| match started {
                Err(problem) => {
                    log::warn(&format!("A gravação da mensagem de voz não começou: {problem}"));
                    app.voices.recording = None;
                    app.show_compose(direct);
                    if problem.starts_with(BLOCKED) {
                        app.toasts.push_with(ToastKind::Warning, problem, "Abrir as configurações", super::Command::Open("ms-settings:privacy-microphone"));
                    } else {
                        app.toasts.push(ToastKind::Warning, problem);
                    }
                }
                // Descartada ou em outra conversa enquanto o microfone abria: nada foi gravado, e ele fecha.
                Ok(recorder) => match app.voices.recording.as_mut().filter(|now| now.recorder.is_none() && now.direct == direct && now.place == place) {
                    Some(recording) => (recording.recorder, recording.changed) = (Some(recorder), Instant::now()),
                    None => drop(recorder),
                },
            },
        );
        self.show_compose(direct);
    }

    fn sync_recording(&mut self, ctx: &Context) {
        let Some((direct, place)) = self.voices.recording.as_ref().map(|recording| (recording.direct, recording.place)) else { return };
        // Saiu da conversa: para de gravar, e a gravação espera nela.
        let center = if direct { Center::Direct } else { Center::Channel };
        if self.model.center() != center || self.place(direct) != place {
            self.finish_recording(None);
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(50));
        let Some(recording) = &mut self.voices.recording else { return };
        let Some(recorder) = &recording.recorder else { return };
        let (frames, paused, stopped) = {
            let take = recorder.take();
            (take.builder.frames(), take.paused, take.stopped)
        };
        if frames != recording.frames || paused {
            (recording.frames, recording.changed) = (frames, Instant::now());
        }
        let stalled = recording.changed.elapsed() > STALL;
        if stopped {
            self.finish_recording(Some("Chegou no limite de 5 minutos: ouça e mande quando quiser."));
        } else if stalled {
            self.finish_recording(Some(if frames == 0 {
                "O microfone não mandou som nenhum. Confira o microfone em Configurações › Voz e sala."
            } else {
                "O microfone parou de mandar som (foi desconectado?). A gravação parou aqui."
            }));
        } else {
            if !paused {
                self.activity(direct, ChatActivity::Recording);
            }
            self.show_compose(direct);
        }
    }

    /// Para de gravar: a gravação vira uma prévia na conversa dela. `false`: ficou curta demais.
    fn finish_recording(&mut self, message: Option<&'static str>) -> bool {
        let Some(recording) = self.voices.recording.take() else { return false };
        let direct = recording.direct;
        let opened = recording.recorder.is_some();
        let note = recording.recorder.and_then(Recorder::finish);
        let kept = note.is_some();
        self.activity(direct, ChatActivity::None);
        self.compose(direct).voice = note;
        if let Some(message) = message.or((opened && !kept).then_some(TOO_SHORT)) {
            self.toasts.push(ToastKind::Info, message);
        }
        self.show_compose(direct);
        kept
    }

    /// A conversa está sendo trocada: a gravação de agora fica guardada nela.
    pub(super) fn park_recording(&mut self, direct: bool) {
        if self.voices.recording.as_ref().is_some_and(|recording| recording.direct == direct) {
            self.finish_recording(None);
        }
        if self.voices.playing.as_ref().is_some_and(|playing| playing.id == PREVIEW) {
            self.voices.stop();
        }
    }

    pub(super) fn pause_recording(&mut self, direct: bool) {
        if let Some(recorder) = self.voices.recording.as_ref().and_then(|recording| recording.recorder.as_ref()) {
            let mut take = recorder.take();
            take.paused = !take.paused;
        }
        self.show_compose(direct);
    }

    pub(super) fn stop_recording(&mut self) {
        self.finish_recording(None);
    }

    pub(super) fn discard_voice(&mut self, direct: bool) {
        self.voices.recording = None;
        self.close_preview(direct);
        self.activity(direct, ChatActivity::None);
        self.view(direct).focus = true;
    }

    fn close_preview(&mut self, direct: bool) {
        if self.voices.playing.as_ref().is_some_and(|playing| playing.id == PREVIEW) {
            self.voices.stop();
        }
        self.voices.items.remove(PREVIEW);
        self.compose(direct).voice = None;
        self.show_compose(direct);
    }

    /// Manda a gravação (gravando ainda: para e manda).
    pub(super) fn send_voice(&mut self, direct: bool) {
        if self.voices.recording.as_ref().is_some_and(|recording| recording.recorder.is_none()) {
            return;
        }
        if self.voices.recording.is_some() && !self.finish_recording(None) {
            return;
        }
        let Some(note) = self.compose(direct).voice.clone() else { return };
        match self.send_recorded(direct, &note) {
            Ok(()) => {
                self.close_preview(direct);
                self.view(direct).focus = true;
            }
            Err(problem) => self.toasts.push(ToastKind::Warning, problem),
        }
    }

    fn send_recorded(&mut self, direct: bool, note: &Recorded) -> Result<(), String> {
        const NOT_READY: &str = "A mensagem de voz não ficou pronta para mandar.";
        let mut voice = ChatVoice { id: String::new(), size: note.data.len() as i32, duration_ms: note.duration_ms, waveform: note.waveform.clone(), key: None };
        if direct {
            let (id, size, key) = self.seal(&note.data).ok_or("A mensagem de voz é grande demais para mandar.")?;
            (voice.id, voice.size, voice.key) = (id, size, Some(key));
        } else {
            voice.id = self.rooms.blobs().and_then(|blobs| blobs.put(note.data.to_vec())).ok_or(NOT_READY)?;
        }
        if !voice.is_valid() {
            return Err(NOT_READY.into());
        }
        self.send_attachment(direct, Some(voice), None)
    }

    /// A barra de gravar no lugar da caixa de escrever, se houver.
    pub(super) fn voice_bar(&mut self, direct: bool) -> Option<VoiceBar> {
        if let Some(recording) = self.voices.recording.as_ref().filter(|recording| recording.direct == direct) {
            let mut bar = VoiceBar { clock: "…".into(), hint: "Gravando do microfone das Configurações (até 5 minutos) · Enter manda · Esc descarta".into(), ..Default::default() };
            if let Some(recorder) = &recording.recorder {
                let take = recorder.take();
                let frames = take.builder.frames() as i32;
                let recent = take.builder.recent_levels((LIVE_BARS * FRAMES_PER_BAR + FRAMES_PER_BAR) as usize);
                let duration = frames * voice_note::FRAME_MS;
                let left = (voice_note::MAX_DURATION_MS - duration) / 1000;
                bar.paused = take.paused;
                bar.ending = left <= 30;
                bar.clock = if bar.ending { format!("{} · faltam {} s", voice_note::clock(duration), left.max(0)) } else { voice_note::clock(duration) };
                bar.levels = voice_note::live_bars(&recent, frames, FRAMES_PER_BAR, LIVE_BARS);
                if bar.paused {
                    bar.hint = "Gravação pausada · continue quando quiser · Enter manda · Esc descarta".into();
                }
            }
            if !bar.paused && self.rooms.voice_channel().is_some() && !self.rooms.microphone_off() {
                bar.hint = "Você está num canal de voz com o microfone aberto: quem está nele também ouve enquanto você grava".into();
                bar.hint_warning = true;
            }
            return Some(bar);
        }
        let note = self.compose(direct).voice.clone()?;
        let voice = ChatVoice { id: blob::id_of(&note.data), size: note.data.len() as i32, duration_ms: note.duration_ms, waveform: note.waveform, key: None };
        let author = self.rooms.self_id();
        if self.voices.items.get(PREVIEW).is_none_or(|item| item.voice.id != voice.id) {
            let item = Item { voice: voice.clone(), author, peer: None, server: None, state: VoiceState::Ready, unplayed: false, position: Duration::ZERO, local: Some(note.data) };
            self.voices.items.insert(PREVIEW.into(), item);
        }
        let mut card = VoiceCard { key: PREVIEW.into(), preview: true, author, mine: true, voice, ..Default::default() };
        self.voices.fill(&mut card, self.store.current.voice_note_speed);
        Some(VoiceBar { preview: Some(Box::new(card)), hint: "Ouça antes de mandar · Enter manda · Esc descarta".into(), ..Default::default() })
    }

    /// O app está fechando: para de tocar e fecha o microfone.
    pub(super) fn close_voices(&mut self) {
        self.voices.recording = None;
        self.voices.stop();
        self.chat_stickers.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Um quadro de 20 ms gravado são 960 amostras ao tocar: nem o dobro (som lento) nem a metade.
    #[test]
    fn a_voice_note_plays_at_the_speed_it_was_recorded() {
        let frame = voice_note::FRAME_SAMPLES as usize;
        let Ok(mut encoder) = OpusEncoder::for_voice(24, 0, "voip") else { return };
        let packets: Vec<Vec<u8>> = (0..25)
            .filter_map(|n| {
                let tone: Vec<f32> = (0..frame).map(|i| (((n * frame + i) as f32) * 0.0576).sin() * 0.3).collect();
                encoder.encode(&tone)
            })
            .collect();
        let count = packets.len();
        assert!(count > 20);
        let note = VoiceNote { duration_ms: count as i32 * 20, waveform: Vec::new(), packets };
        let played = samples(&note, "teste").expect("decoder");
        assert_eq!(played.len(), count * frame);
        // 440 Hz continua 440 Hz: conta as subidas por zero no miolo.
        let middle = &played[frame * 5..frame * 20];
        let rises = middle.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        let hertz = rises as f32 * voice_note::SAMPLE_RATE as f32 / middle.len() as f32;
        assert!((hertz - 440.0).abs() < 15.0, "{hertz} Hz");
    }
}
