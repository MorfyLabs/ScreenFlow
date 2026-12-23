//! As figurinhas no app (`StickerService` e `ChatPage.Stickers.cs`): as das mensagens (chegar, abrir, tocar o som e
//! guardar), a preparada na caixa de escrever, e o que os menus do painel fazem com as figurinhas e os pacotes.

use super::App;
use super::menus::MenuRows;
use super::voice_notes::{request, samples};
use crate::desk::{FileDialog, Filter};
use crate::model::{Center, StickerDraft, VoiceState};
use crate::pages::chat::StickerAct;
use crate::pages::stickers::StickerAction;
use crate::sticker_art::{self, Art};
use crate::ui::dialog::{Dialog, Field};
use crate::ui::form::Tile;
use crate::ui::toast::ToastKind;
use egui::Context;
use screenflow_media::clip::ClipReader;
use screenflow_media::sticker::Sticker;
use screenflow_media::sticker_library::{PACK_EXTENSION, StickerInfo, StickerPack, limits};
use screenflow_media::voice_note;
use screenflow_room::attachments::{ChatSticker, sticker_clean_name};
use screenflow_room::blob_store::RoomBlobStore;
use screenflow_room::{blob, direct, log};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// O lado com que as figurinhas das conversas são abertas (160 pontos, com a escala do Windows).
const SIDE: u32 = 256;
/// O começo do nome das figurinhas da biblioteca entre as da tela.
const LIBRARY: &str = "guardada:";
/// Quanto esperar para o som de uma figurinha nova tocar sozinho.
const AUTO_PLAY_AFTER: Duration = Duration::from_millis(400);
const NO_DECODER: &str = "O som desta figurinha não abriu neste PC (o decodificador Opus do FFmpeg não carregou).";
const NO_SOUND: &str = "Esta figurinha diz ter som, mas o som não abre.";
const NAME_HINT: &str = "ex.: Memes da call";

/// Uma figurinha das conversas (a mesma para todas as mensagens com ela).
struct Item {
    sticker: ChatSticker,
    author: Uuid,
    peer: Option<Uuid>,
    server: Option<Uuid>,
    state: VoiceState,
    repeat: bool,
    problem: &'static str,
}

/// De onde vem o arquivo de uma figurinha.
#[derive(Clone)]
enum Source {
    Chat(ChatSticker),
    Library(String),
    Data(Arc<Vec<u8>>),
}

struct Playing {
    key: String,
    version: u64,
    clip: Option<Arc<ClipReader>>,
    samples: Vec<f32>,
}

#[derive(Default)]
pub(super) struct ChatStickers {
    items: HashMap<String, Item>,
    opening: HashSet<String>,
    playing: Option<Playing>,
    version: u64,
    /// As novas que ainda podem tocar sozinhas, e desde quando.
    waiting: Option<(String, Instant)>,
    heard: HashSet<String>,
    changed: bool,
}

impl ChatStickers {
    pub fn stop(&mut self) {
        let Some(playing) = self.playing.take() else { return };
        self.version += 1;
        if let Some(clip) = playing.clip {
            clip.stop();
        }
        self.changed = true;
    }

    /// Um arquivo que ninguém tinha.
    pub fn failed(&mut self, id: &str) {
        if let Some(item) = self.items.get_mut(id).filter(|item| item.state == VoiceState::Waiting) {
            item.state = VoiceState::Failed;
            self.changed = true;
        }
    }

    /// Tocando: há quanto tempo (nada enquanto abre).
    fn position(&self, key: &str) -> Option<Option<i64>> {
        self.playing.as_ref().filter(|playing| playing.key == key).map(|playing| playing.clip.as_ref().map(|clip| clip.position().as_millis() as i64))
    }
}

/// Os bytes abertos de uma figurinha.
fn read(source: &Source, blobs: Option<&RoomBlobStore>, library: &screenflow_media::sticker_library::StickerLibrary) -> Option<Vec<u8>> {
    match source {
        Source::Data(data) => Some(data.to_vec()),
        Source::Library(id) => library.read(id),
        Source::Chat(sticker) => match (blobs.and_then(|blobs| blobs.get(&sticker.id)), &sticker.key) {
            (Some(data), Some(key)) => direct::open_blob(&data, key),
            (Some(data), None) => Some(data.to_vec()),
            (None, None) => library.read(&sticker.id),
            (None, Some(_)) => None,
        },
    }
}

/// Um nome de arquivo que o Windows aceita (sem os caracteres proibidos nem os nomes reservados).
fn safe_file_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let clean = clean.trim().trim_end_matches(['.', ' ']);
    if clean.is_empty() {
        return "figurinhas".into();
    }
    let upper = clean.to_uppercase();
    let port = upper.strip_prefix("COM").or(upper.strip_prefix("LPT")).is_some_and(|rest| matches!(rest.as_bytes(), [b'1'..=b'9']));
    if port || matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") { format!("_{clean}") } else { clean.to_owned() }
}

fn count(n: usize) -> String {
    if n == 1 { "1 figurinha".into() } else { format!("{n} figurinhas") }
}

/// Grava num arquivo ao lado e troca no fim, sem deixar um pela metade.
fn write_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    let written = std::fs::write(&temp, data).and_then(|()| std::fs::rename(&temp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

impl App {
    // ───────────────────────── Nas mensagens ─────────────────────────

    /// As figurinhas das duas conversas, com o estado de agora.
    pub(super) fn fill_stickers(&mut self) {
        let settings = &self.store.current;
        let (animate, auto) = (settings.sticker_animate, settings.sticker_auto_play_sound);
        let blobs = self.rooms.blobs();
        for direct in [false, true] {
            let (peer, server) = if direct { (self.direct.current(), None) } else { (None, self.rooms.active().id()) };
            let open = self.model.center() == if direct { Center::Direct } else { Center::Channel };
            let view = if direct { &mut self.model.direct_chat } else { &mut self.model.chat };
            for message in &mut view.messages {
                let Some(card) = message.sticker.as_deref_mut() else { continue };
                let id = &card.sticker.id;
                if !self.chat_stickers.items.contains_key(id) {
                    let here = blobs.as_ref().is_some_and(|blobs| blobs.has(id)) || (card.sticker.key.is_none() && self.stickers.has(id));
                    let asked = here || request(&self.rooms, self.direct.routes(), &card.sticker.blob(), card.author, peer, server);
                    let state = if here { VoiceState::Ready } else if asked { VoiceState::Waiting } else { VoiceState::Failed };
                    let item = Item { sticker: card.sticker.clone(), author: card.author, peer, server, state, repeat: false, problem: "" };
                    self.chat_stickers.items.insert(id.clone(), item);
                }
                card.playing = self.chat_stickers.position(id);
                let Some(item) = self.chat_stickers.items.get(id) else { continue };
                (card.state, card.animate, card.repeat, card.sound_problem) = (item.state, animate, item.repeat, item.problem);
                if auto && open && card.fresh && card.sticker.has_audio() && item.state == VoiceState::Ready && self.chat_stickers.heard.insert(message.id.clone()) {
                    self.chat_stickers.waiting = Some((id.clone(), Instant::now()));
                }
            }
        }
    }

    /// As figurinhas que chegaram, as que a tela quer mostrar e o som tocando. Devolve se a tela mudou.
    pub(super) fn sync_stickers(&mut self, ctx: &Context, arrived: bool) -> bool {
        if arrived && let Some(blobs) = self.rooms.blobs() {
            for (id, item) in self.chat_stickers.items.iter_mut().filter(|(_, item)| matches!(item.state, VoiceState::Waiting | VoiceState::Failed)) {
                if blobs.has(id) {
                    item.state = VoiceState::Ready;
                    self.chat_stickers.changed = true;
                }
            }
        }
        for key in self.shell.stickers().take_wanted() {
            self.open_sticker(&key);
        }
        if let Some((id, since)) = &self.chat_stickers.waiting {
            let left = AUTO_PLAY_AFTER.saturating_sub(since.elapsed());
            if left.is_zero() {
                let id = id.clone();
                self.chat_stickers.waiting = None;
                if self.chat_stickers.playing.is_none() && !self.voices.busy() {
                    self.toggle_sticker_sound(&id, None);
                }
            } else {
                ctx.request_repaint_after(left);
            }
        }
        if let Some(playing) = &self.chat_stickers.playing
            && let Some(clip) = &playing.clip
        {
            self.chat_stickers.changed = true;
            if clip.is_finished() {
                let repeat = self.chat_stickers.items.get(&playing.key).is_some_and(|item| item.repeat);
                match repeat.then(|| ClipReader::new(playing.samples.clone(), 1, voice_note::SAMPLE_RATE, 1.0, Duration::ZERO)).flatten() {
                    Some(clip) => {
                        let clip = Arc::new(clip);
                        self.clips.play_clip(clip.clone());
                        if let Some(playing) = &mut self.chat_stickers.playing {
                            playing.clip = Some(clip);
                        }
                    }
                    None => self.chat_stickers.playing = None,
                }
            }
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        std::mem::take(&mut self.chat_stickers.changed)
    }

    fn sticker_source(&self, key: &str) -> Option<Source> {
        match key.strip_prefix(LIBRARY) {
            Some(id) => Some(Source::Library(id.to_owned())),
            None => self.chat_stickers.items.get(key).map(|item| Source::Chat(item.sticker.clone())),
        }
    }

    /// Abre, fora da thread da tela, uma figurinha que ela quis mostrar.
    fn open_sticker(&mut self, key: &str) {
        let Some(source) = self.sticker_source(key) else { return };
        if !self.chat_stickers.opening.insert(key.to_owned()) {
            return;
        }
        let (blobs, library, key) = (self.rooms.blobs(), self.stickers.clone(), key.to_owned());
        self.jobs.run(
            "figurinha",
            move || {
                let data = read(&source, blobs.as_deref(), &library)?;
                sticker_art::decode(&data, SIDE)
            },
            move |app, ctx, decoded| {
                app.chat_stickers.opening.remove(&key);
                if decoded.is_none() && let Some(item) = app.chat_stickers.items.get_mut(&key) {
                    item.state = VoiceState::Broken;
                    app.chat_stickers.changed = true;
                }
                app.shell.stickers().set(&key, decoded.map(|decoded| Art::load(ctx, &key, decoded)));
                ctx.request_repaint();
            },
        );
    }

    /// Toca o som de uma figurinha, ou para se é ela que toca. `data`: o arquivo que ainda não foi guardado.
    pub(super) fn toggle_sticker_sound(&mut self, key: &str, data: Option<Arc<Vec<u8>>>) {
        let same = self.chat_stickers.playing.as_ref().is_some_and(|playing| playing.key == key);
        self.chat_stickers.stop();
        if same {
            return;
        }
        let Some(source) = data.map(Source::Data).or_else(|| self.sticker_source(key)) else { return };
        self.voices.stop();
        self.chat_stickers.version += 1;
        self.chat_stickers.changed = true;
        let version = self.chat_stickers.version;
        self.chat_stickers.playing = Some(Playing { key: key.to_owned(), version, clip: None, samples: Vec::new() });
        let (blobs, library, key) = (self.rooms.blobs(), self.stickers.clone(), key.to_owned());
        self.jobs.run(
            "som da figurinha",
            move || {
                let sticker = read(&source, blobs.as_deref(), &library).and_then(|data| Sticker::try_read(&data)).ok_or(NO_SOUND)?;
                let note = sticker.audio.as_ref().ok_or(NO_SOUND)?;
                // O som espera o que o criador escolheu, para ficar junto com a animação.
                let delay = sticker.audio_delay_ms.max(0) as usize * voice_note::SAMPLE_RATE as usize / 1000;
                let mut all = vec![0.0; delay];
                all.extend(samples(note, "figurinha").ok_or(NO_DECODER)?);
                Ok::<_, &'static str>(all)
            },
            move |app, _, opened| {
                if app.chat_stickers.playing.as_ref().is_none_or(|playing| playing.version != version) {
                    return;
                }
                app.chat_stickers.changed = true;
                let clip = opened.and_then(|samples| ClipReader::new(samples.clone(), 1, voice_note::SAMPLE_RATE, 1.0, Duration::ZERO).map(|clip| (samples, Arc::new(clip))).ok_or(NO_SOUND));
                match clip {
                    Ok((samples, clip)) => {
                        app.clips.play_clip(clip.clone());
                        if let Some(playing) = &mut app.chat_stickers.playing {
                            (playing.samples, playing.clip) = (samples, Some(clip));
                        }
                    }
                    Err(problem) => {
                        app.chat_stickers.playing = None;
                        match app.chat_stickers.items.get_mut(&key) {
                            Some(item) => item.problem = problem,
                            None => app.toasts.push(ToastKind::Warning, problem),
                        }
                    }
                }
            },
        );
    }

    /// Há quanto tempo o som de uma figurinha toca.
    pub(super) fn sticker_sound(&self, key: &str) -> Option<Option<i64>> {
        self.chat_stickers.position(key)
    }

    /// A figurinha do painel cujo som está tocando.
    pub(super) fn panel_sound(&self) -> Option<String> {
        self.chat_stickers.playing.as_ref().and_then(|playing| playing.key.strip_prefix(LIBRARY)).map(str::to_owned)
    }

    pub(super) fn chat_sticker_action(&mut self, ctx: &Context, id: &str, act: StickerAct) {
        let Some(item) = self.chat_stickers.items.get_mut(id) else { return };
        match act {
            StickerAct::Sound => self.toggle_sticker_sound(id, None),
            StickerAct::Repeat => {
                item.repeat = !item.repeat;
                self.chat_stickers.changed = true;
            }
            StickerAct::Retry => {
                let asked = request(&self.rooms, self.direct.routes(), &item.sticker.blob(), item.author, item.peer, item.server);
                item.state = if asked { VoiceState::Waiting } else { VoiceState::Failed };
                self.chat_stickers.changed = true;
            }
            StickerAct::Menu => {
                let ready = item.state == VoiceState::Ready;
                let name = item.sticker.name.clone();
                // Sem chave, o id já é o da biblioteca; numa conversa privada, só abrindo.
                let saved = self.library_id(id);
                let favorite = saved.as_ref().is_some_and(|id| self.stickers.is_favorite(id));
                let (one, other) = (id.to_owned(), id.to_owned());
                let mut menu = MenuRows::default();
                self.card_quote_items(&mut menu);
                menu.item_if(ready, if favorite { "Tirar das favoritas" } else { "Favoritar" }, "", move |app, _| app.favorite_chat_sticker(&one, !favorite));
                menu.item_if(ready, "Salvar num pacote…", "", move |app, ctx| {
                    let saved = app.library_id(&other);
                    app.pack_menu(ctx, saved, None, move |app, pack| {
                        if app.save_chat_sticker(&other, pack.id).is_some() {
                            app.toasts.push(ToastKind::Success, format!("Figurinha guardada em {}.", pack.name));
                        }
                    });
                });
                menu.item_if(!name.is_empty(), "Copiar o nome", "", move |app, ctx| app.copy_text(ctx, name, "Nome copiado."));
                self.open_menu(ctx, menu);
            }
        }
    }

    fn chat_sticker_data(&self, id: &str) -> Option<Vec<u8>> {
        read(&self.sticker_source(id)?, self.rooms.blobs().as_deref(), &self.stickers)
    }

    /// O id que a figurinha de uma mensagem tem (ou teria) na biblioteca.
    fn library_id(&self, id: &str) -> Option<String> {
        let item = self.chat_stickers.items.get(id)?;
        if item.sticker.key.is_none() { Some(id.to_owned()) } else { self.chat_sticker_data(id).map(|data| blob::id_of(&data)) }
    }

    /// Guarda a figurinha de uma mensagem num pacote.
    fn save_chat_sticker(&mut self, id: &str, pack: Uuid) -> Option<StickerInfo> {
        let name = self.chat_stickers.items.get(id).map(|item| item.sticker.name.clone()).unwrap_or_default();
        let Some(data) = self.chat_sticker_data(id) else {
            self.toasts.push(ToastKind::Warning, "A figurinha ainda não chegou (ou não abre), então não dá para guardar.");
            return None;
        };
        let saved = self.stickers.add(&data, Some(&name), None, Some(pack), false);
        if saved.is_none() {
            self.toasts.push(ToastKind::Warning, "Não deu para guardar a figurinha (o pacote pode estar cheio).");
        }
        saved
    }

    fn favorite_chat_sticker(&mut self, id: &str, favorite: bool) {
        let Some(mut library_id) = self.library_id(id) else {
            return self.toasts.push(ToastKind::Warning, "A figurinha ainda não chegou (ou não abre), então não dá para guardar.");
        };
        if favorite && !self.stickers.has(&library_id) {
            let name = self.chat_stickers.items.get(id).map(|item| item.sticker.name.clone()).unwrap_or_default();
            // As favoritas não precisam de pacote.
            let Some(info) = self.chat_sticker_data(id).and_then(|data| self.stickers.add(&data, Some(&name), None, None, false)) else {
                return self.toasts.push(ToastKind::Warning, "Não deu para guardar a figurinha (o pacote pode estar cheio).");
            };
            library_id = info.id;
        }
        if self.stickers.set_favorite(&library_id, favorite) {
            self.toasts.push(ToastKind::Success, if favorite { "Figurinha guardada nas favoritas." } else { "Figurinha tirada das favoritas." });
        }
    }

    // ───────────────────────── Mandar ─────────────────────────

    /// A faixa da figurinha preparada (nada se ela saiu da biblioteca).
    pub(super) fn sticker_draft(&self, id: &str) -> Option<StickerDraft> {
        let info = self.stickers.find(id)?;
        let title = if info.name.is_empty() { "Figurinha pronta para mandar".to_owned() } else { info.name.clone() };
        Some(StickerDraft { key: format!("{LIBRARY}{id}"), title, text: format!("{} · Enter manda · Esc tira", info.description()) })
    }

    /// Manda uma figurinha da biblioteca na conversa aberta.
    pub(super) fn send_sticker(&mut self, direct: bool, id: &str) -> Result<(), String> {
        if direct && self.direct.current().is_none() {
            return Err("Escolha uma conversa.".into());
        }
        let (Some(info), Some(data)) = (self.stickers.find(id), self.stickers.read(id)) else { return Err("O arquivo dessa figurinha sumiu deste PC.".into()) };
        let opened = Sticker::try_read(&data).ok_or("A figurinha não abriu.")?;
        let mut sticker = ChatSticker {
            id: String::new(),
            size: data.len() as i32,
            width: opened.width,
            height: opened.height,
            animated: opened.is_animated(),
            audio_ms: opened.audio_ms(),
            name: sticker_clean_name(Some(&info.name)),
            key: None,
        };
        if direct {
            let (id, size, key) = self.seal(&data).ok_or("A figurinha não ficou pronta para mandar.")?;
            (sticker.id, sticker.size, sticker.key) = (id, size, Some(key));
        } else {
            sticker.id = self.rooms.blobs().and_then(|blobs| blobs.put(data)).ok_or("A figurinha não ficou pronta para mandar.")?;
        }
        if !sticker.is_valid() {
            return Err("A figurinha não ficou pronta para mandar.".into());
        }
        self.send_attachment(direct, None, Some(sticker))?;
        self.stickers.mark_used(id);
        self.view(direct).follow.jump = true;
        Ok(())
    }

    /// Dá para mandar agora: a conversa está aberta e a caixa de escrever, ligada.
    pub(super) fn can_send_sticker(&self) -> bool {
        let direct = self.in_direct();
        let view = if direct { &self.model.direct_chat } else { &self.model.chat };
        let open = view.closed.is_none() && view.blocked.is_none() && !view.restriction.as_ref().is_some_and(|r| r.closed);
        open && if direct { self.direct.current().is_some() } else { self.model.center() == Center::Channel }
    }

    fn prepare_sticker(&mut self, id: &str) {
        let direct = self.in_direct();
        self.compose(direct).sticker = Some(id.to_owned());
        self.show_compose(direct);
        self.view(direct).focus = true;
        self.model.stickers.open = false;
    }

    // ───────────────────────── O painel ─────────────────────────

    pub(super) fn sticker_action(&mut self, ctx: &Context, action: StickerAction) {
        match action {
            StickerAction::Pick(id) => self.prepare_sticker(&id),
            StickerAction::Create => self.create_sticker(None),
            StickerAction::Import => {
                let sources = crate::sticker_source::PATTERNS;
                let filters = vec![
                    Filter { name: "Pacotes, imagens, GIFs e vídeos".into(), patterns: format!("*{PACK_EXTENSION};{sources}") },
                    Filter { name: "Pacotes de figurinhas do ScreenFlow".into(), patterns: format!("*{PACK_EXTENSION}") },
                    Filter { name: "Imagens, GIFs e vídeos".into(), patterns: sources.into() },
                ];
                self.pick(FileDialog::Open { title: "Importar figurinhas".into(), filters, many: false }, |app, _, paths| {
                    let Some(path) = paths.into_iter().next() else { return };
                    if path.to_string_lossy().to_lowercase().ends_with(PACK_EXTENSION) { app.import_stickers(path) } else { app.create_sticker(Some(path)) }
                });
            }
            StickerAction::Sound(id) => self.toggle_sticker_sound(&format!("{LIBRARY}{id}"), None),
            StickerAction::Menu(id, pack) => self.sticker_menu(ctx, &id, pack),
            StickerAction::PackMenu(pack) => self.sticker_pack_menu(ctx, pack),
        }
    }

    fn sticker_menu(&mut self, ctx: &Context, id: &str, pack: Option<Uuid>) {
        let Some(info) = self.stickers.find(id) else { return };
        let key = || id.to_owned();
        let mut menu = MenuRows::default();
        let (send, prepare) = (key(), key());
        menu.item_if(self.can_send_sticker(), "Mandar agora", "\u{E724}", move |app, _| {
            let direct = app.in_direct();
            match app.send_sticker(direct, &send) {
                Ok(()) => {
                    app.model.stickers.open = false;
                    app.view(direct).focus = true;
                }
                Err(problem) => app.toasts.push(ToastKind::Warning, problem),
            }
        });
        menu.item("Preparar para mandar", "\u{E70F}", move |app, _| app.prepare_sticker(&prepare));
        if info.has_audio() {
            let sound = format!("{LIBRARY}{id}");
            let playing = self.sticker_sound(&sound).is_some();
            let label = if playing { "Parar o som".to_owned() } else { format!("Tocar o som ({})", voice_note::clock(info.audio_ms)) };
            menu.item(label, if playing { "\u{E769}" } else { "\u{E768}" }, move |app, _| app.toggle_sticker_sound(&sound, None));
        }
        menu.separator();
        let favorite = self.stickers.is_favorite(id);
        let (star, rename, other) = (key(), info.clone(), info.clone());
        menu.item(if favorite { "Tirar das favoritas" } else { "Favoritar" }, if favorite { "\u{E735}" } else { "\u{E734}" }, move |app, _| {
            app.stickers.set_favorite(&star, !favorite);
        });
        menu.item("Mudar o nome…", "\u{E8AC}", move |app, _| app.rename_sticker(&rename));
        menu.item("Colocar em outro pacote…", "\u{E7B8}", move |app, ctx| {
            let id = other.id.clone();
            app.pack_menu(ctx, Some(other.id), pack, move |app, pack| {
                if app.stickers.add_to_pack(pack.id, &id) {
                    app.toasts.push(ToastKind::Success, format!("Figurinha colocada em {}.", pack.name));
                } else {
                    app.toasts.push(ToastKind::Warning, format!("Não deu para colocar em {} (o pacote pode estar cheio, com {}).", pack.name, limits::MAX_STICKERS_PER_PACK));
                }
            });
        });
        if let Some(current) = pack.and_then(|pack| self.stickers.find_pack(pack)) {
            let index = current.stickers.iter().position(|s| s == id);
            menu.separator();
            if current.cover_id() != Some(id) {
                let id = key();
                menu.item("Usar como capa do pacote", "\u{E8B9}", move |app, _| {
                    app.stickers.set_cover(current.id, &id);
                });
            }
            if let Some(index) = index {
                let pack = current.id;
                for (show, label, glyph, to) in [(index > 0, "Mover para antes", "\u{E76B}", index as i32 - 1), (index + 1 < current.stickers.len(), "Mover para depois", "\u{E76C}", index as i32 + 1)] {
                    if show {
                        let id = key();
                        menu.item(label, glyph, move |app, _| {
                            app.stickers.move_sticker(pack, &id, to);
                        });
                    }
                }
            }
            let id = key();
            menu.item("Tirar deste pacote", "\u{E738}", move |app, _| app.remove_from_pack(id, current.id));
        }
        menu.separator().danger("Apagar a figurinha…", "\u{E74D}", move |app, _| {
            let title = if info.name.is_empty() { "Apagar a figurinha?".to_owned() } else { format!("Apagar a figurinha “{}”?", info.name) };
            let text = "Ela sai de todos os pacotes, das favoritas e das recentes, e o arquivo some deste PC. Quem já recebeu continua com a dela.";
            app.confirm(Dialog::confirm(title, text, "Apagar", true), move |app, _| {
                app.stickers.delete(&info.id);
                app.library_changed();
            });
        });
        self.open_menu(ctx, menu);
    }

    /// Uma figurinha pode ter saído da biblioteca: a preparada acompanha.
    fn library_changed(&mut self) {
        for direct in [false, true] {
            if self.compose(direct).sticker.clone().is_some_and(|id| !self.stickers.has(&id)) {
                self.compose(direct).sticker = None;
                self.show_compose(direct);
            }
        }
    }

    /// Os pacotes (os cheios e os que já têm a figurinha ficam apagados) e "Novo pacote…".
    fn pack_menu(&mut self, ctx: &Context, sticker: Option<String>, except: Option<Uuid>, choose: impl FnOnce(&mut App, StickerPack) + Clone + Send + 'static) {
        let mut menu = MenuRows::default();
        let packs: Vec<StickerPack> = self.stickers.packs().into_iter().filter(|pack| Some(pack.id) != except).collect();
        let any = !packs.is_empty();
        for pack in packs {
            let has = sticker.as_ref().is_some_and(|id| pack.stickers.contains(id));
            let choose = choose.clone();
            menu.item_if(!has && pack.stickers.len() < limits::MAX_STICKERS_PER_PACK, pack.name.clone(), if has { "\u{E73E}" } else { "" }, move |app, _| choose(app, pack));
        }
        if any {
            menu.separator();
        }
        menu.item("Novo pacote…", "\u{E710}", move |app, _| app.new_sticker_pack(choose));
        self.open_menu(ctx, menu);
    }

    pub(super) fn new_sticker_pack(&mut self, then: impl FnOnce(&mut App, StickerPack) + Send + 'static) {
        let dialog = name_dialog("\u{E7B8}", "Novo pacote de figurinhas", "Dê um nome para o pacote. Dá para mudar depois e mandar o pacote inteiro para alguém.", String::new(), NAME_HINT, limits::MAX_PACK_NAME_LENGTH, "Criar pacote");
        self.ask(dialog, move |app, _, name| {
            let (creator, id) = (app.store.current.device_name.clone(), app.rooms.self_id());
            match app.stickers.create_pack(Some(&name), &creator, id) {
                Some(pack) => then(app, pack),
                None => app.toasts.push(ToastKind::Warning, format!("Dá para ter até {} pacotes. Apague um para criar outro.", limits::MAX_PACKS)),
            }
        });
    }

    fn rename_sticker(&mut self, info: &StickerInfo) {
        let dialog = name_dialog("\u{E8AC}", "Mudar o nome da figurinha", "O nome ajuda a achar a figurinha na busca e vai junto quando você manda.", info.name.clone(), "ex.: gato dançando", ChatSticker::MAX_NAME_LENGTH, "Salvar");
        let id = info.id.clone();
        self.ask(dialog, move |app, _, name| {
            app.stickers.rename(&id, Some(&name), None);
            for direct in [false, true] {
                app.show_compose(direct);
            }
        });
    }

    fn remove_from_pack(&mut self, id: String, pack: Uuid) {
        let library = &self.stickers;
        // Fora de outro pacote, das favoritas e das recentes, ela some deste PC: pergunta antes.
        let elsewhere = library.packs().iter().any(|p| p.id != pack && p.stickers.contains(&id)) || library.is_favorite(&id) || library.recents().iter().any(|r| r.id == id);
        if elsewhere {
            library.remove_from_pack(pack, &id);
            return;
        }
        let text = "Ela não está em outro pacote, nas favoritas nem nas recentes, então some deste PC.";
        self.confirm(Dialog::confirm("Tirar a figurinha do pacote?", text, "Tirar e apagar", true), move |app, _| {
            app.stickers.remove_from_pack(pack, &id);
            app.library_changed();
        });
    }

    // ───────────────────────── Pacotes ─────────────────────────

    fn sticker_pack_menu(&mut self, ctx: &Context, id: Uuid) {
        let packs = self.stickers.packs();
        let Some(index) = packs.iter().position(|pack| pack.id == id) else { return };
        let pack = packs[index].clone();
        let full = !pack.stickers.is_empty();
        let mut menu = MenuRows::default();
        let (rename, share, export) = (pack.clone(), pack.clone(), pack.clone());
        menu.item("Mudar o nome…", "\u{E8AC}", move |app, _| {
            let dialog = name_dialog("\u{E8AC}", "Mudar o nome do pacote", "O nome novo vale aqui e para quem receber o pacote daqui para frente.", rename.name, NAME_HINT, limits::MAX_PACK_NAME_LENGTH, "Salvar");
            app.ask(dialog, move |app, _, name| {
                if !app.stickers.rename_pack(id, Some(&name)) {
                    app.toasts.push(ToastKind::Warning, "Esse pacote não existe mais.");
                }
            });
        });
        menu.item_if(full && self.can_send_sticker(), "Mandar o pacote nesta conversa", "\u{E72D}", move |app, _| app.share_pack(share));
        menu.item_if(full, "Exportar para um arquivo…", "\u{EDE1}", move |app, _| app.export_pack(export));
        if packs.len() > 1 {
            menu.separator();
        }
        for (show, label, glyph, to) in [(index > 0, "Mover para a esquerda", "\u{E76B}", index as i32 - 1), (index + 1 < packs.len(), "Mover para a direita", "\u{E76C}", index as i32 + 1)] {
            if show {
                menu.item(label, glyph, move |app, _| {
                    app.stickers.move_pack(id, to);
                });
            }
        }
        menu.separator().danger("Apagar o pacote…", "\u{E74D}", move |app, _| {
            let text = match pack.stickers.len() {
                0 => "O pacote está vazio.".to_owned(),
                1 => "A figurinha dele some deste PC, a não ser que esteja em outro pacote, nas favoritas ou nas recentes.".to_owned(),
                n => format!("As {n} figurinhas dele somem deste PC, a não ser as que estão em outro pacote, nas favoritas ou nas recentes."),
            };
            let dialog = Dialog::confirm(format!("Apagar o pacote {}?", pack.name), format!("{text} Quem já recebeu o pacote continua com ele."), "Apagar", true);
            app.confirm(dialog, move |app, _| {
                app.stickers.delete_pack(id);
                app.library_changed();
            });
        });
        self.open_menu(ctx, menu);
    }

    fn export_pack(&mut self, pack: StickerPack) {
        let filters = vec![Filter { name: "Pacote de figurinhas do ScreenFlow".into(), patterns: format!("*{PACK_EXTENSION}") }];
        let name = format!("{}{PACK_EXTENSION}", safe_file_name(&pack.name));
        self.pick(FileDialog::Save { title: "Exportar o pacote de figurinhas".into(), name, filters, start: None }, move |app, _, paths| {
            let Some(path) = paths.into_iter().next() else { return };
            let library = app.stickers.clone();
            app.jobs.run(
                "exportar figurinhas",
                move || {
                    let data = library.export_pack(pack.id)?;
                    write_file(&path, &data).map(|()| path).map_err(|error| {
                        log::warn(&format!("Pacote de figurinhas não foi exportado: {error}"));
                        "Não deu para gravar o pacote nessa pasta.".to_owned()
                    })
                },
                move |app, _, written| match written {
                    Ok(path) => {
                        app.toasts.push(ToastKind::Success, format!("Pacote {} exportado.", pack.name));
                        if let Err(problem) = app.platform.reveal(&path) {
                            log::debug(&format!("A pasta do pacote não abriu: {problem}"));
                        }
                    }
                    Err(problem) => app.toasts.push(ToastKind::Warning, problem),
                },
            );
        });
    }

    /// Grava o pacote e anexa na caixa de escrever: vai como um arquivo, e quem recebe importa com um clique.
    fn share_pack(&mut self, pack: StickerPack) {
        let library = self.stickers.clone();
        let direct = self.in_direct();
        let place = self.place(direct);
        self.jobs.run(
            "mandar pacote de figurinhas",
            move || {
                let data = library.export_pack(pack.id)?;
                // O mesmo pacote sem mudanças dá o mesmo arquivo, e quem recebe vê só o nome do pacote.
                let folder = library.folder().join("mandados").join(&blob::id_of(&data)[..16]);
                let path = folder.join(format!("{}{PACK_EXTENSION}", safe_file_name(&pack.name)));
                let ready = path.exists() || std::fs::create_dir_all(&folder).and_then(|()| write_file(&path, &data)).map_err(|error| log::warn(&format!("Pacote de figurinhas não foi preparado: {error}"))).is_ok();
                if ready { Ok((path, pack.name)) } else { Err("Não deu para preparar o arquivo do pacote.".to_owned()) }
            },
            move |app, _, ready| match ready {
                Ok(_) if app.place(direct) != place => {}
                Ok((path, name)) => {
                    app.model.stickers.open = false;
                    app.attach_files(direct, vec![path]);
                    app.toasts.push(ToastKind::Info, format!("O pacote {name} está anexado: aperte Enter para mandar."));
                }
                Err(problem) => app.toasts.push(ToastKind::Warning, problem),
            },
        );
    }

    /// Importa um .sfpack (conferido figurinha por figurinha) e abre o painel nele.
    pub(super) fn import_stickers(&mut self, path: PathBuf) {
        let library = self.stickers.clone();
        self.jobs.run(
            "importar figurinhas",
            move || {
                let data = std::fs::read(&path).map_err(|error| {
                    log::warn(&format!("Pacote de figurinhas não abriu: {error}"));
                    "O Windows não abriu esse arquivo de pacote.".to_owned()
                })?;
                library.import_pack(&data)
            },
            |app, ctx, imported| {
                let result = match imported {
                    Ok(result) => result,
                    Err(problem) => return app.toasts.push(ToastKind::Warning, problem),
                };
                let name = &result.pack.name;
                let mut message = match (result.merged, result.added) {
                    (true, 0) => format!("Você já tinha todas as figurinhas de {name}."),
                    (true, 1) => format!("{name} ganhou 1 figurinha nova."),
                    (true, n) => format!("{name} ganhou {n} figurinhas novas."),
                    (false, _) => format!("Pacote {name} importado, com {}.", count(result.pack.stickers.len())),
                };
                match result.skipped {
                    0 => {}
                    1 => message.push_str(" 1 ficou de fora (não abriu ou passou do limite do pacote)."),
                    n => message.push_str(&format!(" {n} ficaram de fora (não abriram ou passaram do limite do pacote).")),
                }
                app.toasts.push(ToastKind::Success, message);
                app.open_sticker_panel(ctx, Some(result.pack.id));
            },
        );
    }

    /// Abre o painel (em cima da caixa de escrever, ou onde ele estava), na aba de um pacote.
    pub(super) fn open_sticker_panel(&mut self, ctx: &Context, pack: Option<Uuid>) {
        use crate::pages::stickers::{HEIGHT, WIDTH};
        let direct = self.in_direct();
        let row = self.view(direct).composer_row.filter(|_| self.model.center() != Center::Home);
        let at = row.map_or(self.model.stickers.at, |row| egui::pos2(row.max.x - WIDTH, row.min.y - 8.0 - HEIGHT));
        self.model.stickers.open_at(ctx, at);
        if let Some(pack) = pack {
            self.model.stickers.tab = Some(pack.simple().to_string());
        }
    }

    /// O pacote onde as figurinhas criadas vão quando nenhum foi escolhido.
    pub(super) fn default_pack(&self) -> Option<Uuid> {
        let me = self.rooms.self_id();
        let first = self.stickers.packs().into_iter().find(|pack| !pack.imported);
        first.or_else(|| self.stickers.create_pack(Some("Minhas figurinhas"), &self.store.current.device_name, me)).map(|pack| pack.id)
    }
}

fn name_dialog(glyph: &'static str, title: &str, message: &str, text: String, hint: &str, max: usize, confirm: &str) -> Dialog {
    Dialog {
        tile: Tile::Violet,
        glyph,
        title: title.into(),
        message: message.into(),
        field: Some(Field { text, hint: hint.into(), max, ..Default::default() }),
        confirm: confirm.into(),
        cancel: "Cancelar".into(),
        danger: false,
    }
}
