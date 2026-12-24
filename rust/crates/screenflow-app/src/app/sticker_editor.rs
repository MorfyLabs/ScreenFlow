//! O criador de figurinhas (`StickerEditorWindow`): escolhe o arquivo, recorta, o tamanho, tira o fundo, o trecho da
//! animação, o som, o nome e o pacote. A cada mudança a figurinha é montada de novo fora da thread da tela, e a prévia
//! mostra o arquivo de verdade.

use crate::i18n::ResponseTr as _;
use super::App;
use super::servers::segments;
use super::windows::Window;
use crate::desk::{FileDialog, Filter};
use crate::pages::stickers::sound_button;
use crate::sticker_art::{self, Art, ArtLook};
use crate::sticker_source::{self as source, Built, Crop, Editor, Kind, Options, Sound, Source};
use crate::theme::{Theme, tokens};
use crate::ui::fonts::{Weight, font};
use crate::ui::form::{self, Tile};
use crate::ui::paint::Gradients;
use crate::ui::toast::ToastKind;
use crate::ui::widgets::{self, Lines, Wrap, glyph, solid};
use egui::epaint::RectShape;
use egui::{Align2, Color32, Context, CursorIcon, Key, Modifiers, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, UiBuilder, pos2, vec2};
use screenflow_media::sticker::{MAX_AUDIO_DELAY_MS, MAX_SIDE};
use screenflow_media::sticker_library::limits;
use screenflow_room::attachments::sticker_clean_name;
use screenflow_room::blob;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use uuid::Uuid;

/// A figurinha montada, entre as figurinhas da tela e o som tocando.
const RESULT: &str = "criador";
const DEBOUNCE: f64 = 0.35;
const COLUMN: f32 = 380.0;
const HANDLE: f32 = 10.0;
/// O menor recorte, em pixels da imagem.
const MIN_PIXELS: f64 = 8.0;
const NO_SOUND_TEXT: &str = "Sem som. Com som, a figurinha mostra um botão para tocar (e só toca sozinha para quem ligar isso nas Configurações).";

/// O que as outras threads entregam.
enum Message {
    Open(PathBuf),
    Opened(u64, Result<Box<(Editor, screenflow_media::sticker_pixels::BgraFrame)>, String>),
    Built(u64, Result<Box<Built>, String>),
    Sound(PathBuf),
    SoundOpened(PathBuf, bool, Result<i32, String>),
    Pack(Uuid),
}

type Inbox = Arc<Mutex<Vec<Message>>>;

fn push(inbox: &Inbox, message: Message) {
    inbox.lock().unwrap_or_else(PoisonError::into_inner).push(message);
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Move,
    /// Um recorte novo, ou um canto: o ponto que fica parado e o que anda (de 0 a 1).
    Corner { fixed: (f64, f64), moving: (f64, f64) },
}

struct SoundChoice {
    path: PathBuf,
    follows_video: bool,
    length: i32,
    start: f64,
    ms: f64,
    delay: f64,
}

struct Limits {
    kb: i32,
    seconds: i32,
    audio_seconds: i32,
}

#[derive(Clone, Copy, PartialEq)]
enum Do {
    Pick,
    PickSound,
    VideoSound,
    Close,
    Save,
    Send,
    ResultSound,
    NewPack,
}

pub(super) struct StickerEditor {
    inbox: Inbox,
    /// O arquivo aberto (na mão da thread que monta).
    editor: Option<Arc<Mutex<Editor>>>,
    source: Option<Source>,
    picture: Option<TextureHandle>,
    first_open: Option<PathBuf>,
    opening: Option<String>,
    opens: u64,
    crop: Crop,
    square: bool,
    drag: Option<(Drag, Pos2, Crop)>,
    side: i32,
    background: bool,
    tolerance: f64,
    start: f64,
    duration: f64,
    fps: i32,
    loops: i32,
    sound: Option<SoundChoice>,
    name: String,
    tags: String,
    pack: Option<Uuid>,
    /// As escolhas da última montagem pedida, e quando montar as que mudaram depois.
    seen: Option<Options>,
    due: Option<f64>,
    version: Arc<AtomicU64>,
    building: bool,
    result: Option<Arc<Vec<u8>>>,
    has_sound: bool,
    text: (String, &'static str),
    detail: (String, &'static str),
    shown_start: i32,
    /// O que já foi guardado: a figurinha, o pacote e se foi este criador que pôs ela lá.
    saved: Option<(String, Option<Uuid>, bool)>,
    can_save: bool,
}

impl StickerEditor {
    fn new(pack: Option<Uuid>, path: Option<PathBuf>) -> Self {
        Self {
            inbox: Default::default(),
            editor: None,
            source: None,
            picture: None,
            first_open: path,
            opening: None,
            opens: 0,
            crop: Crop::ALL,
            square: true,
            drag: None,
            side: MAX_SIDE,
            background: false,
            tolerance: 40.0,
            start: 0.0,
            duration: 3000.0,
            fps: 15,
            loops: 0,
            sound: None,
            name: String::new(),
            tags: String::new(),
            pack,
            seen: None,
            due: None,
            version: Default::default(),
            building: false,
            result: None,
            has_sound: false,
            text: ("Escolha um arquivo para começar.".into(), "TextMuted"),
            detail: (String::new(), "TextSubtle"),
            shown_start: 0,
            saved: None,
            can_save: false,
        }
    }

    fn options(&self) -> Options {
        let sound = self.sound.as_ref().map(|s| Sound { path: s.path.clone(), start_ms: s.start.round() as i32, ms: s.ms.round() as i32, delay_ms: s.delay.round() as i32 });
        Options {
            crop: self.crop,
            side: self.side,
            background: self.background.then_some(self.tolerance.round() as i32),
            start_ms: self.start.round() as i32,
            duration_ms: self.duration.round() as i32,
            fps: self.fps,
            loops: self.loops,
            sound,
        }
    }

    fn problem(&mut self, message: impl Into<String>) {
        self.text = (message.into(), "Amber");
        self.detail.0.clear();
        self.can_save = false;
    }

    // ───────────────────────── Abrir e montar ─────────────────────────

    fn open(&mut self, app: &App, path: PathBuf) {
        self.opens += 1;
        self.version.fetch_add(1, Ordering::Relaxed);
        self.building = false;
        self.opening = Some(format!("Abrindo {}…", file_name(&path)));
        let (id, inbox, media) = (self.opens, self.inbox.clone(), app.platform.media_reader());
        app.jobs.run("abrir no criador", move || Editor::open(&path, media), move |_, ctx, opened| {
            push(&inbox, Message::Opened(id, opened.map(Box::new)));
            ctx.request_repaint();
        });
    }

    fn opened(&mut self, ctx: &Context, editor: Editor, frame: &screenflow_media::sticker_pixels::BgraFrame, limits: &Limits) {
        let source = editor.source.clone();
        self.picture = Some(ctx.load_texture("criador-origem", source::to_rgba(frame), TextureOptions::LINEAR));
        self.crop = if self.square { Crop::center_square(frame.width() as f64, frame.height() as f64) } else { Crop::ALL };
        self.start = 0.0;
        self.shown_start = 0;
        if source.animated {
            let (_, max) = duration_range(&source, limits);
            // GIF e WebP: a animação inteira (até o limite); vídeo: os 3 primeiros segundos.
            self.duration = if source.kind == Kind::Video { max.min(3000.0) } else { max };
            self.loops = if source.kind != Kind::Video && (1..=3).contains(&source.loops) { source.loops } else { 0 };
        }
        if self.sound.as_ref().is_some_and(|sound| sound.follows_video) {
            self.sound = None;
        }
        if self.name.trim().is_empty() {
            let stem = source.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            self.name = sticker_clean_name(Some(&stem));
        }
        self.result = None;
        self.source = Some(source);
        self.editor = Some(Arc::new(Mutex::new(editor)));
        self.seen = None;
    }

    fn sound_opened(&mut self, path: PathBuf, follows_video: bool, length: Result<i32, String>, limits: &Limits) {
        match length {
            Err(error) => {
                screenflow_room::log::debug(&format!("Som da figurinha não abriu: {error}"));
                self.problem("O Windows não abriu o som desse arquivo (ou ele não tem som).");
            }
            Ok(length) if length < 200 => self.problem("Esse som é curto demais."),
            Ok(length) => {
                let ms = (limits.audio_seconds as f64 * 1000.0).min(length as f64);
                self.sound = Some(SoundChoice { path, follows_video, length, start: 0.0, ms, delay: 0.0 });
            }
        }
    }

    /// Monta de novo quando as escolhas mudam (arrastar um controle não monta a cada passo).
    fn rebuild(&mut self, app: &App, ctx: &Context, limits: &Limits) {
        let Some(editor) = &self.editor else { return };
        if let (Some(sound), Some(source)) = (&mut self.sound, &self.source)
            && sound.follows_video
        {
            // O som do vídeo usa o mesmo trecho da animação.
            let (min, max) = sound_range(sound.length, limits);
            sound.start = self.start.min((sound.length as f64 - 200.0).max(0.0));
            sound.ms = self.duration.clamp(min, max);
            debug_assert!(source.has_audio);
        }
        let options = self.options();
        let now = ctx.input(|i| i.time);
        if self.seen.as_ref() != Some(&options) {
            self.due = Some(if self.seen.is_none() { now } else { now + DEBOUNCE });
            self.seen = Some(options.clone());
            self.can_save = false;
        }
        let Some(due) = self.due else { return };
        if now < due && !ctx.input(|i| i.pointer.any_released()) {
            return ctx.request_repaint_after(std::time::Duration::from_secs_f64(due - now));
        }
        self.due = None;
        let id = self.version.fetch_add(1, Ordering::Relaxed) + 1;
        self.building = true;
        self.text = ("Montando a figurinha…".into(), "TextMuted");
        self.detail.0.clear();
        let (editor, version, inbox, max) = (editor.clone(), self.version.clone(), self.inbox.clone(), limits.kb as usize * 1024);
        app.jobs.run(
            "montar figurinha",
            move || {
                let stop = || version.load(Ordering::Relaxed) != id;
                let built = editor.lock().unwrap_or_else(PoisonError::into_inner).build(&options, max, &stop);
                built.map(|built| {
                    let decoded = sticker_art::decode(&built.data, 256);
                    (built, decoded)
                })
            },
            move |app, ctx, built| {
                let built = built.and_then(|(built, decoded)| {
                    let decoded = decoded.ok_or("Não deu para montar a figurinha com esse arquivo.")?;
                    app.shell.stickers().set(&format!("{RESULT}-{id}"), Some(Art::load(ctx, RESULT, decoded)));
                    Ok(Box::new(built))
                });
                push(&inbox, Message::Built(id, built));
                ctx.request_repaint();
            },
        );
    }

    fn built(&mut self, app: &mut App, ctx: &Context, built: Built, limits: &Limits) {
        let Some((options, source)) = self.seen.clone().zip(self.source.as_ref()) else { return };
        // O recorte mostra o começo do trecho escolhido.
        if source.animated && options.start_ms != self.shown_start {
            self.shown_start = options.start_ms;
            self.picture = Some(ctx.load_texture("criador-origem", source::to_rgba(&built.first), TextureOptions::LINEAR));
        }
        if app.sticker_sound(RESULT).is_some() {
            app.toggle_sticker_sound(RESULT, None);
        }
        self.has_sound = options.sound.is_some();
        self.text = (built.summary(), "Text");
        let mut notes = Vec::new();
        let (w, h) = (built.first.width() as f64 * options.crop.w, built.first.height() as f64 * options.crop.h);
        let largest = built.width.max(built.height);
        if largest < source::output_side(w, h, options.side) - 2 {
            notes.push(format!("diminuiu para {largest} px"));
        }
        if source.animated && built.frames > 1 && built.fps + 0.5 < options.fps as f64 && (built.frames as f64) < built.source_frames as f64 / 1.5 {
            notes.push(format!("ficou com {:.0} quadros por segundo", built.fps));
        }
        if !built.lossless && built.quality < 72 {
            notes.push(format!("a qualidade baixou para {}", built.quality));
        }
        self.detail = if notes.is_empty() {
            (if self.has_sound { "Toque o som na prévia para conferir se está junto da animação.".into() } else { String::new() }, "TextSubtle")
        } else {
            (format!("Para caber em {} KB, {}. Um trecho mais curto ou um tamanho menor ficam com mais qualidade.", limits.kb, notes.join(", ")), "Amber")
        };
        self.result = Some(Arc::new(built.data));
        self.can_save = true;
    }

    fn receive(&mut self, app: &mut App, ctx: &Context, limits: &Limits) {
        let messages = std::mem::take(&mut *self.inbox.lock().unwrap_or_else(PoisonError::into_inner));
        for message in messages {
            match message {
                Message::Open(path) => self.open(app, path),
                Message::Opened(id, opened) if id == self.opens => {
                    self.opening = None;
                    match opened {
                        Ok(opened) => self.opened(ctx, opened.0, &opened.1, limits),
                        Err(problem) => self.problem(problem),
                    }
                }
                Message::Built(id, built) if id == self.version.load(Ordering::Relaxed) => {
                    self.building = false;
                    match built {
                        Ok(built) => self.built(app, ctx, *built, limits),
                        Err(problem) => self.problem(problem),
                    }
                }
                Message::Opened(..) | Message::Built(..) => {}
                Message::Sound(path) => self.open_sound(app, path, false),
                Message::SoundOpened(path, follows, length) => self.sound_opened(path, follows, length, limits),
                Message::Pack(id) => self.pack = Some(id),
            }
        }
    }

    fn open_sound(&self, app: &App, path: PathBuf, follows_video: bool) {
        let (inbox, media, open) = (self.inbox.clone(), app.platform.media_reader(), path.clone());
        app.jobs.run(
            "som do criador",
            move || media.map_or(Err("Só no Windows.".into()), |media| (media.sound_ms)(&open)),
            move |_, ctx, length| {
                push(&inbox, Message::SoundOpened(path, follows_video, length));
                ctx.request_repaint();
            },
        );
    }

    // ───────────────────────── Guardar ─────────────────────────

    /// Guarda na biblioteca. Se algo mudou depois de guardar (o envio não deu), a versão de antes sai do pacote.
    fn save(&mut self, app: &mut App) -> Option<String> {
        let data = self.result.clone()?;
        let pack = self.pack.filter(|id| app.stickers.find_pack(*id).is_some()).or_else(|| app.default_pack());
        let id = blob::id_of(&data);
        let already = pack.is_some_and(|pack| app.stickers.in_pack(pack).iter().any(|s| s.id == id));
        let tags: Vec<String> = self.tags.split([',', ';']).map(str::trim).filter(|tag| !tag.is_empty()).map(str::to_owned).collect();
        let Some(info) = app.stickers.add(&data, Some(&self.name), Some(&tags), pack, true) else {
            self.problem(match pack {
                None => "Não deu para guardar a figurinha (a biblioteca está cheia ou a pasta não deixa gravar).".to_owned(),
                Some(_) => format!("O pacote já tem {} figurinhas. Escolha outro pacote ou crie um novo.", limits::MAX_STICKERS_PER_PACK),
            });
            return None;
        };
        let same = self.saved.as_ref().is_some_and(|(old, old_pack, _)| *old == info.id && *old_pack == pack);
        if !same {
            if let Some((old, Some(old_pack), true)) = &self.saved {
                app.stickers.remove_from_pack(*old_pack, old);
            }
            self.saved = Some((info.id.clone(), pack, !already && pack.is_some()));
        }
        Some(info.id)
    }

    /// Falso: fechou.
    fn act(&mut self, app: &mut App, act: Do) -> bool {
        match act {
            Do::Pick => {
                let filters = vec![
                    Filter { name: "Imagens, GIFs e vídeos".into(), patterns: source::PATTERNS.into() },
                    Filter { name: "Todos os arquivos".into(), patterns: "*.*".into() },
                ];
                let inbox = self.inbox.clone();
                app.pick(FileDialog::Open { title: "Escolha a imagem, o GIF, o WebP ou o vídeo".into(), filters, many: false }, move |_, _, paths| {
                    paths.into_iter().take(1).for_each(|path| push(&inbox, Message::Open(path)));
                });
            }
            Do::PickSound => {
                let filters = vec![
                    Filter { name: "Sons".into(), patterns: source::SOUND_PATTERNS.into() },
                    Filter { name: "Todos os arquivos".into(), patterns: "*.*".into() },
                ];
                let inbox = self.inbox.clone();
                app.pick(FileDialog::Open { title: "Escolha o som da figurinha".into(), filters, many: false }, move |_, _, paths| {
                    paths.into_iter().take(1).for_each(|path| push(&inbox, Message::Sound(path)));
                });
            }
            Do::VideoSound => {
                if let Some(source) = &self.source {
                    self.open_sound(app, source.path.clone(), true);
                }
            }
            Do::ResultSound => app.toggle_sticker_sound(RESULT, self.result.clone()),
            Do::NewPack => {
                let inbox = self.inbox.clone();
                app.new_sticker_pack(move |_, pack| push(&inbox, Message::Pack(pack.id)));
            }
            Do::Close => return false,
            Do::Save => return self.save(app).is_none(),
            Do::Send => {
                let Some(id) = self.save(app) else { return true };
                let direct = app.in_direct();
                match app.send_sticker(direct, &id) {
                    Ok(()) => {
                        app.model.stickers.open = false;
                        return false;
                    }
                    Err(problem) => {
                        self.problem(format!("A figurinha foi guardada, mas não foi mandada: {problem}"));
                        self.can_save = true;
                    }
                }
            }
        }
        true
    }

    // ───────────────────────── Desenho ─────────────────────────

    fn draw(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &View) -> Option<Do> {
        let screen = ui.ctx().content_rect();
        let mut act = None;
        egui::Area::new(egui::Id::unique("criador")).order(egui::Order::Foreground).fade_in(false).fixed_pos(screen.min).show(ui.ctx(), |ui| {
            ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(150));
            let size = vec2(1060.0f32.min(screen.width() - 32.0), 760.0f32.min(screen.height() - 32.0));
            let card = Rect::from_center_size(screen.center(), size);
            ui.painter().add(Shape::Rect(RectShape::filled(card.translate(vec2(0.0, 10.0)), 18.0, Color32::from_black_alpha(140)).with_blur_width(40.0)));
            ui.painter().rect(card, 18.0, solid(theme, "Background"), Stroke::new(1.0, solid(theme, "BorderStrong")), StrokeKind::Outside);
            let line = Stroke::new(1.0, solid(theme, "Border"));
            let head = Rect::from_min_size(card.min, vec2(card.width(), 68.0));
            let foot = Rect::from_min_max(pos2(card.min.x, card.max.y - 70.0), card.max);
            let options = Rect::from_min_max(pos2(card.max.x - COLUMN, head.max.y), pos2(card.max.x, foot.min.y));
            let left = Rect::from_min_max(pos2(card.min.x + 22.0, head.max.y + 18.0), pos2(options.min.x - 14.0, foot.min.y - 18.0));
            let corners = |nw, ne, sw, se| egui::CornerRadius { nw, ne, sw, se };
            ui.painter().rect_filled(head, corners(18, 18, 0, 0), solid(theme, "Surface"));
            ui.painter().rect_filled(foot, corners(0, 0, 18, 18), solid(theme, "Surface"));
            ui.painter().rect_filled(options, 0.0, solid(theme, "Surface"));
            ui.painter().hline(head.x_range(), head.max.y, line);
            ui.painter().hline(foot.x_range(), foot.min.y, line);
            ui.painter().vline(options.min.x, options.y_range(), line);

            form::tile(ui, theme, Rect::from_min_size(head.min + vec2(22.0, 15.0), vec2(38.0, 38.0)), Tile::Violet, "\u{E76E}", 17.0, 11.0);
            let caption = font(tokens::FONT_SIZE_CAPTION, Weight::Regular);
            let room = head.width() - 74.0 - 70.0;
            widgets::text_trimmed(ui, head.min + vec2(74.0, 14.0), "Criar figurinha", font(17.0, Weight::SemiBold), solid(theme, "Text"), room);
            let text = "De uma imagem, GIF, WebP ou vídeo. Recorte, escolha o tamanho, ponha um som se quiser e veja como fica antes de guardar.";
            widgets::text_trimmed(ui, head.min + vec2(74.0, 38.0), text, caption.clone(), solid(theme, "TextSubtle"), room);
            let close = Rect::from_center_size(pos2(head.max.x - 34.0, head.center().y), vec2(32.0, 32.0));
            if widgets::icon_button(ui, theme, close, glyph::CLOSE, 11.0, "Fechar").clicked() {
                act = Some(Do::Close);
            }

            let result = Rect::from_min_max(pos2(left.min.x, left.max.y - 160.0), left.max);
            let origin = Rect::from_min_max(left.min, pos2(left.max.x, result.min.y - 14.0));
            act = act.or(self.draw_origin(ui, theme, gradients, origin));
            act = act.or(self.draw_result(ui, theme, gradients, result, view));
            ui.scope_builder(UiBuilder::new().max_rect(options.shrink2(vec2(1.0, 0.0))), |ui| {
                widgets::scroll(ui, "criador-opcoes").max_height(options.height()).show(ui, |ui| {
                    let at = ui.cursor().min;
                    let mut child = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(at + vec2(21.0, 4.0), vec2(COLUMN - 44.0, f32::INFINITY))));
                    child.spacing_mut().item_spacing = egui::Vec2::ZERO;
                    child.set_width(COLUMN - 44.0);
                    act = act.or(self.draw_options(&mut child, theme, gradients, view));
                    let used = child.min_rect().height();
                    ui.allocate_exact_size(vec2(COLUMN - 2.0, used + 26.0), Sense::hover());
                });
            });
            act = act.or(self.draw_foot(ui, theme, gradients, foot, view));
        });
        act
    }

    fn draw_foot(&self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, foot: Rect, view: &View) -> Option<Do> {
        let mut act = None;
        let mut right = foot.max.x - 22.0;
        let mut slot = |ui: &Ui, label: &str, min: f32| {
            let w = widgets::button_width(ui, label, 14.0, 20.0).max(min);
            let rect = Rect::from_min_size(pos2(right - w, foot.center().y - 21.0), vec2(w, 42.0));
            right = rect.min.x - 10.0;
            rect
        };
        ui.add_enabled_ui(self.can_save, |ui| {
            if view.can_send {
                let rect = slot(ui, "Guardar e mandar", 160.0);
                if widgets::primary_button(ui, theme, gradients, rect, "Guardar e mandar", 14.0).clicked() {
                    act = Some(Do::Send);
                }
            }
            let rect = slot(ui, "Guardar", 120.0);
            let clicked = if view.can_send { widgets::button(ui, theme, rect, "Guardar", 14.0) } else { widgets::primary_button(ui, theme, gradients, rect, "Guardar", 14.0) };
            if clicked.clicked() {
                act = Some(Do::Save);
            }
        });
        let rect = slot(ui, "Cancelar", 110.0);
        if widgets::button(ui, theme, rect, "Cancelar", 14.0).clicked() {
            act = Some(Do::Close);
        }
        let l = &view.limits;
        let text = format!("Até {} KB · animação de até {} s · som de até {} s (Configurações › Voz e sala)", l.kb, l.seconds, l.audio_seconds);
        widgets::text_trimmed(ui, pos2(foot.min.x + 22.0, foot.center().y - 8.0), &text, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"), rect.min.x - foot.min.x - 40.0);
        act
    }

    /// A origem com o recorte por cima, ou o convite para escolher um arquivo.
    fn draw_origin(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect) -> Option<Do> {
        widgets::card(ui, theme, rect, tokens::RADIUS_XL, "CardGlass");
        let center = rect.center();
        if let Some(text) = &self.opening {
            busy(ui, theme, Rect::from_center_size(center - vec2(0.0, 10.0), vec2(180.0, 4.0)));
            widgets::text(ui, center + vec2(0.0, 12.0), Align2::CENTER_CENTER, text, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"));
            return None;
        }
        let Some(picture) = self.picture.clone() else {
            form::tile(ui, theme, Rect::from_center_size(center - vec2(0.0, 82.0), vec2(56.0, 56.0)), Tile::Cyan, "\u{EB9F}", 24.0, 16.0);
            widgets::text(ui, center - vec2(0.0, 28.0), Align2::CENTER_CENTER, "Escolha uma imagem, GIF, WebP ou vídeo", font(16.0, Weight::SemiBold), solid(theme, "Text"));
            let text = "PNG e WebP com fundo transparente continuam transparentes. Do vídeo e das animações você escolhe o trecho.";
            let width = (rect.width() - 40.0).min(420.0);
            let wrap = Wrap { width, font: font(14.0, Weight::Regular), fill: solid(theme, "TextMuted"), center: true, line_height: Some(21.0) };
            let lines = Lines::new(ui, text, wrap);
            let bottom = center.y - 10.0 + lines.height();
            lines.paint(ui.painter(), pos2(center.x - width / 2.0, center.y - 10.0));
            let w = widgets::button_width(ui, "Escolher arquivo…", 14.0, 18.0);
            let button = Rect::from_min_size(pos2(center.x - w / 2.0, bottom + 18.0), vec2(w, 42.0));
            return widgets::primary_button(ui, theme, gradients, button, "Escolher arquivo…", 14.0).clicked().then_some(Do::Pick);
        };
        let area = Rect::from_min_max(rect.min + vec2(12.0, 12.0), rect.max - vec2(12.0, 30.0));
        self.draw_crop(ui, &picture, area);
        let hint = "Arraste o quadro para mover, pelos cantos para mudar o tamanho, ou fora dele para desenhar outro.";
        widgets::text(ui, pos2(center.x, rect.max.y - 15.0), Align2::CENTER_CENTER, hint, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"));
        None
    }

    fn draw_crop(&mut self, ui: &mut Ui, picture: &TextureHandle, area: Rect) {
        let size = picture.resolution_vec2();
        let image = Rect::from_center_size(area.center(), size * (area.width() / size.x).min(area.height() / size.y));
        let painter = ui.painter().with_clip_rect(area.expand(2.0));
        checker(&painter, image);
        painter.image(picture.id(), image, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        let on_screen = |c: Crop| Rect::from_min_size(image.min + vec2(c.x as f32 * image.width(), c.y as f32 * image.height()), vec2(c.w as f32 * image.width(), c.h as f32 * image.height()));

        let response = ui.interact(area, ui.scope_id().with("recorte"), Sense::drag());
        let zone = |crop: Crop, at: Pos2| {
            let rect = on_screen(crop);
            let (l, t, r, b) = (crop.x, crop.y, crop.x + crop.w, crop.y + crop.h);
            for (corner, moving, fixed, cursor) in [
                (rect.left_top(), (l, t), (r, b), CursorIcon::ResizeNwSe),
                (rect.right_top(), (r, t), (l, b), CursorIcon::ResizeNeSw),
                (rect.left_bottom(), (l, b), (r, t), CursorIcon::ResizeNeSw),
                (rect.right_bottom(), (r, b), (l, t), CursorIcon::ResizeNwSe),
            ] {
                if (at.x - corner.x).abs() <= HANDLE && (at.y - corner.y).abs() <= HANDLE {
                    return Some((Drag::Corner { fixed, moving }, cursor));
                }
            }
            if rect.contains(at) {
                return Some((Drag::Move, CursorIcon::Move));
            }
            let point = (((at.x - image.min.x) / image.width()) as f64, ((at.y - image.min.y) / image.height()) as f64);
            image.contains(at).then_some((Drag::Corner { fixed: point, moving: point }, CursorIcon::Crosshair))
        };
        if let Some(at) = response.hover_pos().filter(|_| self.drag.is_none())
            && let Some((_, cursor)) = zone(self.crop, at)
        {
            ui.ctx().set_cursor_icon(cursor);
        }
        if response.drag_started()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            self.drag = zone(self.crop, origin).map(|(drag, _)| (drag, origin, self.crop));
        }
        if let (Some((drag, origin, start)), Some(at)) = (self.drag, response.interact_pointer_pos()) {
            let (dx, dy) = (((at.x - origin.x) / image.width()) as f64, ((at.y - origin.y) / image.height()) as f64);
            self.crop = match drag {
                Drag::Move => Crop { x: (start.x + dx).clamp(0.0, (1.0 - start.w).max(0.0)), y: (start.y + dy).clamp(0.0, (1.0 - start.h).max(0.0)), ..start },
                Drag::Corner { fixed, moving } => from_corners(fixed, (moving.0 + dx, moving.1 + dy), (size.x as f64, size.y as f64), self.square),
            };
        }
        if response.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
            self.drag = None;
        }

        let crop = on_screen(self.crop);
        let shade = Color32::from_black_alpha(150);
        for rect in [
            Rect::from_min_max(image.min, pos2(image.max.x, crop.min.y)),
            Rect::from_min_max(pos2(image.min.x, crop.max.y), image.max),
            Rect::from_min_max(pos2(image.min.x, crop.min.y), pos2(crop.min.x, crop.max.y)),
            Rect::from_min_max(pos2(crop.max.x, crop.min.y), pos2(image.max.x, crop.max.y)),
        ] {
            painter.rect_filled(rect, 0.0, shade);
        }
        let grid = Stroke::new(1.0, Color32::from_white_alpha(90));
        for i in 1..3 {
            let part = i as f32 / 3.0;
            painter.vline(crop.min.x + crop.width() * part, crop.y_range(), grid);
            painter.hline(crop.x_range(), crop.min.y + crop.height() * part, grid);
        }
        let shadow = Stroke::new(3.5, Color32::from_black_alpha(160));
        painter.rect_stroke(crop, 0.0, shadow, StrokeKind::Middle);
        painter.rect_stroke(crop, 0.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Middle);
        for corner in [crop.left_top(), crop.right_top(), crop.left_bottom(), crop.right_bottom()] {
            painter.rect(Rect::from_center_size(corner, vec2(HANDLE, HANDLE)), 0.0, Color32::WHITE, shadow, StrokeKind::Outside);
        }
    }

    /// A figurinha pronta, como vai chegar para os outros.
    fn draw_result(&self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, view: &View) -> Option<Do> {
        widgets::card(ui, theme, rect, tokens::RADIUS_XL, "CardGlass");
        let mut act = None;
        let tile = Rect::from_min_size(rect.min + vec2(14.0, 14.0), vec2(132.0, 132.0));
        checker(ui.painter(), tile);
        ui.painter().rect_stroke(tile, 2.0, Stroke::new(1.0, solid(theme, "Border")), StrokeKind::Inside);
        if self.result.is_some()
            && let ArtLook::Ready(art) = gradients.stickers.get(&view.art)
        {
            let elapsed = view.sound.flatten().unwrap_or_else(|| ui.input(|i| i.time * 1000.0) as i64);
            let texture = art.frame(elapsed);
            if art.animated() {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(20));
            }
            let (id, size) = (texture.id(), texture.resolution_vec2());
            Gradients::contain(ui.painter(), id, size, tile.shrink(6.0));
            if self.has_sound {
                let playing = view.sound.is_some();
                let button = Rect::from_min_size(tile.left_bottom() + vec2(6.0, -32.0), vec2(26.0, 26.0));
                let tip = if playing { "Pausar o som" } else { "Tocar o som" };
                if sound_button(ui, theme, button, if playing { "\u{E769}" } else { "\u{E768}" }).hint(tip).clicked() {
                    act = Some(Do::ResultSound);
                }
            }
        }
        let (x, width) = (tile.max.x + 16.0, rect.max.x - 14.0 - tile.max.x - 16.0);
        let text = Lines::new(ui, &self.text.0, Wrap::left(width, font(14.0, Weight::Regular), solid(theme, self.text.1), 21.0));
        let detail = Lines::new(ui, &self.detail.0, Wrap::left(width, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, self.detail.1), 17.0));
        let (text_h, detail_h) = (text.height(), if self.detail.0.is_empty() { 0.0 } else { 8.0 + detail.height() });
        let height = 19.0 + 4.0 + text_h + if self.building { 13.0 } else { 0.0 } + detail_h;
        let mut y = rect.center().y - height / 2.0;
        widgets::text(ui, pos2(x, y), Align2::LEFT_TOP, "Como vai ficar", font(14.0, Weight::SemiBold), solid(theme, "Text"));
        y += 23.0;
        text.paint(ui.painter(), pos2(x, y));
        y += text_h;
        if self.building {
            busy(ui, theme, Rect::from_min_size(pos2(x, y + 10.0), vec2(width, 3.0)));
            y += 13.0;
        }
        if !self.detail.0.is_empty() {
            detail.paint(ui.painter(), pos2(x, y + 8.0));
        }
        act
    }

    fn draw_options(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &View) -> Option<Do> {
        let mut act = None;
        section(ui, theme, "ARQUIVO");
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
        let w = widgets::button_width(ui, "Trocar…", 14.0, 14.0);
        if widgets::button(ui, theme, Rect::from_min_size(pos2(row.max.x - w, row.center().y - 17.0), vec2(w, 34.0)), "Trocar…", 14.0).clicked() {
            act = Some(Do::Pick);
        }
        let name = self.source.as_ref().map_or("Nenhum arquivo".into(), |source| file_name(&source.path));
        widgets::text_trimmed(ui, row.min, &name, font(14.0, Weight::SemiBold), solid(theme, "Text"), row.width() - w - 10.0);
        if let Some(source) = &self.source {
            widgets::text_trimmed(ui, row.min + vec2(0.0, 21.0), &describe(source), font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"), row.width() - w - 10.0);
        }
        let ready = self.editor.is_some();
        act.or(ui.add_enabled_ui(ready, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            self.shape_options(ui, theme, gradients);
            if self.source.as_ref().is_some_and(|source| source.animated) {
                self.animation_options(ui, theme, gradients, view);
            }
            let sound = self.sound_options(ui, theme, gradients, view);
            sound.or(self.name_options(ui, theme, view))
        })
        .inner)
    }

    fn shape_options(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients) {
        section(ui, theme, "RECORTE E TAMANHO");
        let size = self.picture.as_ref().map_or(vec2(1.0, 1.0), |p| p.resolution_vec2());
        let (iw, ih) = (size.x as f64, size.y as f64);
        if form::switch(ui, theme, gradients, &mut self.square, "Recorte quadrado (o mais comum nas figurinhas)", 10.0) && self.square {
            // O maior quadrado dentro do recorte atual, no meio dele.
            let c = self.crop;
            let side = (c.w * iw).min(c.h * ih);
            let (w, h) = (side / iw, side / ih);
            self.crop = Crop { x: c.x + (c.w - w) / 2.0, y: c.y + (c.h - h) / 2.0, w, h }.normalized();
        }
        match buttons(ui, theme, &[("Imagem inteira", "Usa a imagem toda, sem recortar."), ("Centralizar", "O maior quadrado no meio da imagem.")]) {
            Some(0) => (self.square, self.crop) = (false, Crop::ALL),
            Some(_) => (self.square, self.crop) = (true, Crop::center_square(iw, ih)),
            None => {}
        }
        ui.add_space(10.0);
        form::label(ui, theme, "Tamanho (o maior lado)");
        self.side = segments(ui, theme, &[(512, "512"), (384, "384"), (256, "256")], self.side).unwrap_or(self.side);
        form::switch(ui, theme, gradients, &mut self.background, "Tirar o fundo de cor lisa", 8.0);
        let text = "Funciona com fundo de uma cor só (branco, tela verde): tudo o que tem a cor da borda e encosta nela fica transparente. Fundo de foto não sai.";
        form::caption(ui, theme, text, 8.0);
        if self.background {
            let value = if self.tolerance < 25.0 {
                "pouco (só a cor exata)"
            } else if self.tolerance < 60.0 {
                "médio"
            } else {
                "muito (cores parecidas também)"
            };
            form::value_row(ui, theme, "Quanto tirar", value);
            form::slider(ui, theme, gradients, &mut self.tolerance, (5.0, 120.0, 1.0), 0.0);
        }
    }

    fn animation_options(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &View) {
        let Some(source) = &self.source else { return };
        let total = (source.duration_ms as f64).max(100.0);
        let (min, max) = duration_range(source, &view.limits);
        section(ui, theme, "ANIMAÇÃO");
        form::value_row(ui, theme, "Começa em", &seconds(self.start));
        ui.add_enabled_ui(total > view.limits.seconds as f64 * 1000.0, |ui| form::slider(ui, theme, gradients, &mut self.start, (0.0, (total - 100.0).max(0.0), 100.0), 12.0));
        form::value_row(ui, theme, "Duração", &seconds(self.duration));
        ui.add_enabled_ui(max > min, |ui| form::slider(ui, theme, gradients, &mut self.duration, (min, max, 100.0), 12.0));
        form::label(ui, theme, "Quadros por segundo");
        self.fps = segments(ui, theme, &[(10, "10"), (15, "15"), (20, "20"), (25, "25")], self.fps).unwrap_or(self.fps);
        form::label(ui, theme, "Repetir");
        self.loops = segments(ui, theme, &[(0, "Sempre"), (1, "1 vez"), (2, "2 vezes"), (3, "3 vezes")], self.loops).unwrap_or(self.loops);
    }

    fn sound_options(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &View) -> Option<Do> {
        section(ui, theme, "SOM (OPCIONAL)");
        let mut options = vec![("Escolher som…", "MP3, M4A, WAV, OGG ou o som de um vídeo")];
        let video = self.source.as_ref().is_some_and(|source| source.kind == Kind::Video && source.has_audio);
        if video {
            options.push(("Usar o som do vídeo", ""));
        }
        if self.sound.is_some() {
            options.push(("Tirar o som", ""));
        }
        let act = match buttons(ui, theme, &options).map(|i| options[i].0) {
            Some("Escolher som…") => Some(Do::PickSound),
            Some("Usar o som do vídeo") => Some(Do::VideoSound),
            Some(_) => {
                self.sound = None;
                None
            }
            None => None,
        };
        ui.add_space(6.0);
        let Some(sound) = &mut self.sound else {
            form::caption(ui, theme, NO_SOUND_TEXT, 8.0);
            return act;
        };
        let most = view.limits.audio_seconds as f64 * 1000.0;
        let text = if sound.follows_video {
            "Som do vídeo, do mesmo trecho da animação.".to_owned()
        } else {
            let note = if sound.length as f64 > most { format!(" (vai no máximo {})", seconds(most)) } else { String::new() };
            format!("{} · {}{note}", file_name(&sound.path), seconds(sound.length as f64))
        };
        form::caption(ui, theme, &text, 8.0);
        let (min, max) = sound_range(sound.length, &view.limits);
        form::value_row(ui, theme, "O som começa em", &seconds(sound.start));
        ui.add_enabled_ui(!sound.follows_video, |ui| {
            form::slider(ui, theme, gradients, &mut sound.start, (0.0, (sound.length as f64 - 200.0).max(0.0), 100.0), 12.0);
        });
        form::value_row(ui, theme, "Duração do som", &seconds(sound.ms));
        ui.add_enabled_ui(!sound.follows_video && max > min, |ui| {
            form::slider(ui, theme, gradients, &mut sound.ms, (min, max, 100.0), 12.0);
        });
        form::value_row(ui, theme, "Esperar antes de tocar", &if sound.delay < 1.0 { "junto".into() } else { seconds(sound.delay) });
        form::slider(ui, theme, gradients, &mut sound.delay, (0.0, MAX_AUDIO_DELAY_MS as f64, 50.0), 4.0);
        act
    }

    fn name_options(&mut self, ui: &mut Ui, theme: &Theme, view: &View) -> Option<Do> {
        section(ui, theme, "NOME E PACOTE");
        form::text_field(ui, theme, &mut self.name, "Nome da figurinha (para procurar depois)", 10.0);
        super::servers::limit(&mut self.name, 40);
        let mut names: Vec<String> = view.packs.iter().map(|(_, name)| name.clone()).collect();
        if names.is_empty() {
            names.push("Minhas figurinhas".into());
        }
        let new = names.len();
        names.push("＋ Novo pacote…".into());
        let selected = self.pack.and_then(|id| view.packs.iter().position(|(pack, _)| *pack == id)).or(view.own).unwrap_or(0);
        let chosen = form::combo(ui, theme, "criador-pacote", selected, &names);
        ui.add_space(10.0);
        form::text_field(ui, theme, &mut self.tags, "Etiquetas, separadas por vírgula (opcional)", 0.0);
        super::servers::limit(&mut self.tags, 200);
        match chosen {
            Some(i) if i == new => Some(Do::NewPack),
            Some(i) => {
                self.pack = view.packs.get(i).map(|(id, _)| *id);
                None
            }
            None => None,
        }
    }
}

/// O que o desenho precisa saber do app.
struct View {
    limits: Limits,
    packs: Vec<(Uuid, String)>,
    /// O primeiro pacote que não veio de outra pessoa.
    own: Option<usize>,
    can_send: bool,
    sound: Option<Option<i64>>,
    art: String,
}

impl Window for StickerEditor {
    fn show(&mut self, app: &mut App, ui: &mut Ui, ctx: &Context) -> bool {
        let settings = &app.store.current;
        let limits = Limits { kb: settings.sticker_max_kb, seconds: settings.sticker_max_seconds, audio_seconds: settings.sticker_max_audio_seconds };
        if let Some(path) = self.first_open.take() {
            self.open(app, path);
        }
        if let Some(path) = std::mem::take(&mut app.dropped).into_iter().next() {
            self.open(app, path);
        }
        self.receive(app, ctx, &limits);
        self.rebuild(app, ctx, &limits);
        let packs = app.stickers.packs();
        let view = View {
            limits,
            own: packs.iter().position(|pack| !pack.imported),
            packs: packs.into_iter().map(|pack| (pack.id, pack.name)).collect(),
            can_send: app.can_send_sticker(),
            sound: app.sticker_sound(RESULT),
            art: format!("{RESULT}-{}", self.version.load(Ordering::Relaxed)),
        };
        let mut act = app.shell.overlay(ui, |ui, theme, gradients| self.draw(ui, theme, gradients, &view));
        // Com uma pergunta por cima, as teclas são dela.
        if app.asks.is_empty() {
            let pressed = |modifiers, key| ctx.input_mut(|i| i.consume_key(modifiers, key));
            if pressed(Modifiers::NONE, Key::Escape) {
                act = Some(Do::Close);
            } else if pressed(Modifiers::COMMAND, Key::O) {
                act = Some(Do::Pick);
            } else if pressed(Modifiers::NONE, Key::Enter) && self.can_save {
                act = Some(if view.can_send { Do::Send } else { Do::Save });
            }
        }
        let open = act.is_none_or(|act| self.act(app, act));
        if !open {
            // Para o que ainda estiver montando.
            self.version.fetch_add(1, Ordering::Relaxed);
            if app.sticker_sound(RESULT).is_some() {
                app.toggle_sticker_sound(RESULT, None);
            }
        }
        open
    }
}

impl App {
    /// Abre o criador, com o pacote aberto no painel já escolhido.
    pub(super) fn create_sticker(&mut self, path: Option<PathBuf>) {
        if screenflow_ffmpeg::ensure_loaded().is_err() {
            self.toasts.push(ToastKind::Info, "Sem o FFmpeg, a figurinha pode ser criada só sem som.");
        }
        let pack = self.model.stickers.tab.as_deref().and_then(|tab| Uuid::parse_str(tab).ok());
        self.open_window(StickerEditor::new(pack, path));
    }
}

// ───────────────────────── Peças ─────────────────────────

/// O recorte entre um canto parado e o que está sendo arrastado, dentro da imagem (e quadrado, se pedido).
fn from_corners(fixed: (f64, f64), moving: (f64, f64), (iw, ih): (f64, f64), square: bool) -> Crop {
    let moving = (moving.0.clamp(0.0, 1.0), moving.1.clamp(0.0, 1.0));
    let mut w = (moving.0 - fixed.0).abs().max(MIN_PIXELS / iw);
    let mut h = (moving.1 - fixed.1).abs().max(MIN_PIXELS / ih);
    if square {
        // Quadrado em pixels: o lado é o menor dos dois arrastes, sem sair da imagem.
        let room_x = if moving.0 >= fixed.0 { 1.0 - fixed.0 } else { fixed.0 };
        let room_y = if moving.1 >= fixed.1 { 1.0 - fixed.1 } else { fixed.1 };
        let side = (w * iw).min(h * ih).min(room_x * iw).min(room_y * ih).max(MIN_PIXELS);
        (w, h) = (side / iw, side / ih);
    }
    let x = if moving.0 >= fixed.0 { fixed.0 } else { fixed.0 - w };
    let y = if moving.1 >= fixed.1 { fixed.1 } else { fixed.1 - h };
    Crop { x: x.clamp(0.0, (1.0 - w).max(0.0)), y: y.clamp(0.0, (1.0 - h).max(0.0)), w: w.min(1.0), h: h.min(1.0) }
}

/// O xadrez que mostra o que é transparente.
fn checker(painter: &egui::Painter, rect: Rect) {
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    painter.rect_filled(rect, 0.0, Color32::from_rgb(0xC8, 0xC8, 0xD0));
    let dark = Color32::from_rgb(0x9A, 0x9A, 0xA6);
    let mut mesh = egui::Mesh::default();
    for row in 0..(rect.height() / 8.0).ceil() as usize {
        for column in (row % 2..(rect.width() / 8.0).ceil() as usize).step_by(2) {
            mesh.add_colored_rect(Rect::from_min_size(rect.min + vec2(column as f32 * 8.0, row as f32 * 8.0), vec2(8.0, 8.0)), dark);
        }
    }
    painter.add(mesh);
}

/// A barra de quem está trabalhando sem saber quanto falta.
fn busy(ui: &Ui, theme: &Theme, rect: Rect) {
    ui.painter().rect_filled(rect, 2.0, solid(theme, "SurfaceSunken"));
    let at = (ui.input(|i| i.time) as f32 * 0.8).fract() * 1.3 - 0.3;
    let part = Rect::from_min_size(pos2(rect.min.x + at * rect.width(), rect.min.y), vec2(rect.width() * 0.3, rect.height())).intersect(rect);
    if part.is_positive() {
        ui.painter().rect_filled(part, 2.0, solid(theme, "Accent"));
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

fn section(ui: &mut Ui, theme: &Theme, title: &str) {
    ui.add_space(18.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
    widgets::text(ui, rect.left_center(), Align2::LEFT_CENTER, title, font(11.5, Weight::Bold), solid(theme, "TextSubtle"));
    ui.add_space(8.0);
}

/// Uma linha de botões, que passam para a de baixo quando não cabem. Devolve o clicado.
fn buttons(ui: &mut Ui, theme: &Theme, options: &[(&str, &str)]) -> Option<usize> {
    let (start, room) = (ui.cursor().min, ui.available_width());
    let (mut x, mut y, mut chosen) = (0.0, 0.0, None);
    for (i, (label, tip)) in options.iter().enumerate() {
        let w = widgets::button_width(ui, label, 14.0, 14.0);
        if x > 0.0 && x + w > room {
            (x, y) = (0.0, y + 40.0);
        }
        let response = widgets::button(ui, theme, Rect::from_min_size(start + vec2(x, y), vec2(w, 32.0)), label, 14.0);
        let response = if tip.is_empty() { response } else { response.hint(*tip) };
        if response.clicked() {
            chosen = Some(i);
        }
        x += w + 8.0;
    }
    ui.allocate_exact_size(vec2(room, y + 40.0), Sense::hover());
    chosen
}

fn duration_range(source: &Source, limits: &Limits) -> (f64, f64) {
    let total = (source.duration_ms as f64).max(100.0);
    let min = total.min(500.0);
    (min, total.min(limits.seconds as f64 * 1000.0).max(min))
}

fn sound_range(length: i32, limits: &Limits) -> (f64, f64) {
    let min = (length as f64).min(500.0);
    (min, (length as f64).min(limits.audio_seconds as f64 * 1000.0).max(min))
}

fn seconds(ms: f64) -> String {
    let value = ms / 1000.0;
    if ms < 10_000.0 { format!("{value:.1} s").replace('.', ",") } else { format!("{value:.0} s") }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn describe(source: &Source) -> String {
    let kind = match (source.kind, source.animated) {
        (Kind::Gif, true) => "GIF animado",
        (Kind::Gif, false) => "GIF",
        (Kind::WebP, true) => "WebP animado",
        (Kind::WebP, false) => "WebP",
        (Kind::Video, _) if source.has_audio => "Vídeo com som",
        (Kind::Video, _) => "Vídeo",
        (Kind::Image, _) => "Imagem",
    };
    let text = format!("{kind} · {}×{}", source.width, source.height);
    if source.animated { format!("{text} · {}", seconds(source.duration_ms as f64)) } else { text }
}
