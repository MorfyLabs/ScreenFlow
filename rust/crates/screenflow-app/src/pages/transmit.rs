//! A tela "Transmissão" (`TransmitPage.xaml`): o que mandar, quem pode entrar e, no ar, os números, o que está tocando, o
//! som do PC e quem assiste.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use crate::theme::{Theme, tokens};
use crate::ui::dialog;
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form::{self, Pair, Tile};
use crate::ui::paint::Gradients;
use crate::ui::spectrum::Spectrum;
use crate::ui::widgets::{self, Lines, Wrap, glyph, solid};
use egui::epaint::RectShape;
use egui::{Align2, Color32, Id, Order, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, TextureHandle, Ui, UiBuilder, Vec2, pos2, vec2};
use screenflow_media::meter::AudioMeter;
use screenflow_media::stream_mode::StreamMode;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Badge {
    #[default]
    Stopped,
    Starting,
    Camera,
    Live,
    Error,
}

impl Badge {
    /// O texto, a cor dele e a do fundo.
    fn look(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Badge::Stopped => ("Parado", "TextSubtle", "SurfaceRaised"),
            Badge::Starting => ("Iniciando…", "Warning", "AmberSoft"),
            Badge::Camera => ("Ligando a câmera…", "Warning", "AmberSoft"),
            Badge::Live => ("Ao vivo", "Pink", "PinkSoft"),
            Badge::Error => ("Erro", "Danger", "DangerSoft"),
        }
    }
}

/// Uma lista e a opção marcada.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub options: Vec<String>,
    pub selected: usize,
}

/// O que falta de VPN neste PC.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VpnMissing {
    pub text: String,
    pub button: &'static str,
}

#[derive(Clone, Default)]
pub struct MediaCard {
    pub app: String,
    pub title: String,
    pub artist: String,
    pub art: Option<TextureHandle>,
    pub playing: bool,
    pub can_previous: bool,
    pub can_next: bool,
    pub can_play_pause: bool,
    /// O trecho em que dá para buscar, em segundos (nada: a barra só mostra).
    pub range: Option<(f64, f64)>,
    pub position: f64,
    /// Nada: o app não informa a duração e não deixa buscar.
    pub duration: Option<f64>,
    pub live: bool,
    /// Uma busca esperando o app confirmar.
    pub pending: bool,
    pub note: Option<String>,
    /// Os apps que dá para controlar, quando há o que escolher.
    pub sessions: Option<Choice>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioCard {
    pub state: &'static str,
    pub description: String,
    pub muted: String,
    pub can_choose: bool,
}

#[derive(Clone, Default)]
pub struct AppRow {
    pub exe: String,
    pub name: String,
    pub detail: &'static str,
    pub icon: Option<TextureHandle>,
    pub muted: bool,
}

/// A janelinha "Tirar o som de apps".
#[derive(Clone, Default)]
pub struct AppsPopup {
    pub status: Option<&'static str>,
    pub rows: Vec<AppRow>,
    /// O Windows separa o som por app.
    pub supported: bool,
    /// Em que volta abriu: o clique que abre não fecha.
    pub opened: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Asking {
    pub id: Uuid,
    pub name: String,
    pub address: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewerRow {
    pub id: Uuid,
    pub name: String,
    pub address: String,
    pub details: String,
    pub server: bool,
    pub testing: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RemoteTone {
    #[default]
    Quiet,
    Asked,
    InUse,
}

#[derive(Default)]
pub struct TransmitView {
    pub badge: Badge,
    pub state: String,
    pub mode: StreamMode,
    pub live: bool,
    pub starting: bool,

    pub sources: Choice,
    pub resolutions: Choice,
    pub frame_rates: Choice,
    pub area: String,
    pub area_chosen: bool,
    pub area_changed: bool,
    pub cursor: bool,
    pub hide_notifications: bool,
    pub camera_with: bool,
    pub cameras: Choice,
    pub camera_qualities: Choice,
    pub effects: Choice,
    /// O fundo é uma imagem: o nome dela (vazio: nenhuma ainda).
    pub background: Option<String>,
    pub party_apps: Choice,
    pub music: Choice,
    pub party_hint: String,
    pub fixed: bool,
    pub sound: bool,
    pub hint: String,

    pub ip_caption: &'static str,
    pub ip: String,
    pub ip_hint: &'static str,
    pub vpn: Option<VpnMissing>,
    pub networks: Choice,
    /// Transmitir também pelo servidor: ligado, e a explicação.
    pub server: Option<(bool, String)>,
    pub audience: Choice,
    pub audience_hint: String,
    pub approve: bool,
    pub pin: String,
    pub viewer_controls: bool,

    pub stats: [(&'static str, String); 4],
    pub details: String,
    pub media: Option<MediaCard>,
    /// Arrastando a barra: o ponto escolhido até soltar.
    pub seeking: Option<f64>,
    pub audio: Option<AudioCard>,
    pub meter: Option<Arc<AudioMeter>>,
    pub spectrum: Spectrum,
    pub apps: Option<AppsPopup>,
    pub asking: Vec<Asking>,
    pub viewers: Vec<ViewerRow>,
    pub viewer_count: String,
    /// Como está a cópia no servidor: o texto e a cor.
    pub server_live: Option<(String, &'static str)>,
    pub remote: Option<(String, RemoteTone)>,
    /// O menu do botão Trocar está aberto.
    pub switching: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TransmitAction {
    Start,
    Stop,
    Switch(StreamMode),
    Mode(StreamMode),
    Source(usize),
    RefreshSources,
    Resolution(usize),
    FrameRate(usize),
    PickArea,
    PickMask,
    ShowAll,
    Cursor(bool),
    HideNotifications(bool),
    CameraWith(bool),
    Camera(usize),
    RefreshCameras,
    CameraQuality(usize),
    Effect(usize),
    PickBackground,
    PartyApp(usize),
    RefreshParty,
    Music(usize),
    Fixed(bool),
    Sound(bool),
    CopyIp,
    Vpn,
    RefreshNetworks,
    Network(usize),
    ViaServer(bool),
    Audience(usize),
    Approve(bool),
    Pin,
    ViewerControls(bool),
    MediaSession(usize),
    MediaPrevious,
    MediaPlayPause,
    MediaNext,
    MediaSkip(f64),
    MediaSeek(f64),
    OpenApps,
    RefreshApps,
    /// A janelinha dos apps fechou: vale o que está marcado.
    CloseApps,
    Answer(Uuid, bool),
    Kick(Uuid),
    TestBandwidth(Uuid),
    RemoteControl,
}

use TransmitAction as Do;

struct Page<'a> {
    theme: &'a Theme,
    gradients: &'a mut Gradients,
    actions: Vec<TransmitAction>,
}

pub fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut TransmitView) -> Vec<TransmitAction> {
    let full = ui.max_rect();
    let mut page = Page { theme, gradients, actions: Vec::new() };
    widgets::scroll(ui, "transmitir").show(ui, |ui| {
        let width = (full.width() - 80.0).min(tokens::CONTENT_MAX_WIDTH);
        let left = full.min.x + ((full.width() - 80.0 - width) / 2.0).max(0.0) + 40.0;
        let area = Rect::from_min_size(pos2(left, ui.cursor().min.y + 8.0), vec2(width, f32::INFINITY));
        let used = ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            page.header(ui, view);
            let locked = view.live || view.starting;
            ui.add_enabled_ui(!locked, |ui| page.modes(ui, view));
            let row = ui.cursor().min;
            let split = width >= 1000.0;
            let first = if split { 410.0 } else { width };
            let one = column(ui, row, first, |ui| {
                page.options(ui, view, locked);
                page.access(ui, view, locked);
            });
            let (at, second) = if split { (pos2(row.x + first + 22.0, row.y), width - first - 22.0) } else { (pos2(row.x, one.max.y), width) };
            let two = column(ui, at, second, |ui| {
                page.stats(ui, view);
                page.media(ui, view);
                page.audio(ui, view);
                page.asking(ui, view);
                page.viewers(ui, view);
            });
            ui.allocate_rect(one.union(two), Sense::hover());
        });
        ui.allocate_rect(used.response.rect.expand2(vec2(0.0, 20.0)), Sense::hover());
    });
    page.actions
}

fn column(ui: &mut Ui, at: Pos2, width: f32, body: impl FnOnce(&mut Ui)) -> Rect {
    let mut child = ui.new_child(UiBuilder::new().id_salt((at.x as i32, "coluna")).max_rect(Rect::from_min_size(at, vec2(width, f32::INFINITY))));
    child.spacing_mut().item_spacing = Vec2::ZERO;
    child.set_width(width);
    body(&mut child);
    child.min_rect()
}

/// Um cartão de dentro (`InsetCard`): `body` desenha com a margem dada.
fn inset(ui: &mut Ui, theme: &Theme, padding: Vec2, bottom: f32, body: impl FnOnce(&mut Ui)) -> Rect {
    let background = ui.painter().add(Shape::Noop);
    let (top, width) = (ui.cursor().min, ui.available_width());
    let inner = Rect::from_min_size(top + padding, vec2(width - padding.x * 2.0, f32::INFINITY));
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
    child.spacing_mut().item_spacing = Vec2::ZERO;
    child.set_width(inner.width());
    body(&mut child);
    let rect = Rect::from_min_size(top, vec2(width, child.min_rect().height() + padding.y * 2.0));
    ui.painter().set(background, RectShape::filled(rect, 16.0, solid(theme, "CardGlassRaised")));
    widgets::gradient_border(ui, theme, rect, 16.0, "CardEdge", 1.0);
    ui.allocate_rect(rect, Sense::hover());
    ui.add_space(bottom);
    rect
}

fn heading(ui: &mut Ui, theme: &Theme, text: &str, bottom: f32) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    widgets::text(ui, rect.left_center(), Align2::LEFT_CENTER, text, font(tokens::FONT_SIZE_HEADING, Weight::SemiBold), solid(theme, "Text"));
    ui.add_space(bottom);
    rect
}

/// A inicial num círculo com o degradê da marca (ou um ícone).
pub(crate) fn initial(ui: &Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, name: &str, server: bool) {
    gradients.fill(ui.painter(), theme, "BrandGradient", rect, rect.width() / 2.0);
    let ink = solid(theme, "OnAccent");
    if server {
        ui.painter().label(rect.center(), Align2::CENTER_CENTER, "\u{E753}", icon(16.0), ink);
    } else {
        let letter = name.trim().chars().next().map_or("?".into(), |c| c.to_uppercase().to_string());
        ui.painter().label(rect.center(), Align2::CENTER_CENTER, letter, font(14.0, Weight::Bold), ink);
    }
}

fn time(seconds: f64) -> String {
    screenflow_media::media_apps::format_time(chrono::TimeDelta::milliseconds((seconds.clamp(0.0, 1e9) * 1000.0) as i64))
}

impl Page<'_> {
    fn act(&mut self, action: TransmitAction) {
        self.actions.push(action);
    }

    // ───────────────────────── O topo ─────────────────────────

    fn header(&mut self, ui: &mut Ui, view: &mut TransmitView) {
        let theme = self.theme;
        ui.add_space(22.0);
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
        widgets::text(ui, row.left_center(), Align2::LEFT_CENTER, "Transmissão", font(tokens::FONT_SIZE_PAGE, Weight::Display), solid(theme, "Text"));
        let mut right = row.max.x;
        let mut place = |width: f32| {
            let rect = Rect::from_min_max(pos2(right - width, row.min.y), pos2(right, row.max.y));
            right -= width + 10.0;
            rect
        };
        if view.live {
            let stop = place(widgets::button_width(ui, "Encerrar", 15.0, 24.0) + 24.0);
            if self.live_button(ui, stop, "\u{E71A}", "Encerrar") {
                self.act(Do::Stop);
            }
            let switch = place(widgets::button_width(ui, "Trocar", 14.0, 18.0) + 24.0);
            let response = widgets::ghost_button(ui, theme, switch, "", 14.0)
                .hint("Trocar entre tela, câmera e festa de música sem derrubar quem assiste: cada um segue sozinho para a nova");
            let ink = solid(theme, "Text");
            ui.painter().label(pos2(switch.min.x + 18.0, switch.center().y), Align2::LEFT_CENTER, "\u{E8AB}", icon(14.0), ink);
            widgets::text(ui, pos2(switch.min.x + 42.0, switch.center().y), Align2::LEFT_CENTER, "Trocar", font(14.0, Weight::SemiBold), ink);
            let opened = response.clicked() && !view.starting;
            if opened {
                view.switching = !view.switching;
            }
            if view.switching {
                self.switch_menu(ui, view, switch, opened);
            }
        } else {
            view.switching = false;
            let (g, label) = match view.mode {
                StreamMode::Screen => (glyph::SCREEN, "Iniciar transmissão"),
                StreamMode::Camera => ("\u{E8B8}", "Iniciar transmissão"),
                StreamMode::AudioOnly => (glyph::MUSIC, "Começar a festa"),
            };
            let rect = place(widgets::button_width(ui, label, 15.0, 24.0) + 26.0);
            ui.add_enabled_ui(!view.starting, |ui| {
                if widgets::primary_button(ui, theme, self.gradients, rect, "", 15.0).clicked() {
                    self.act(Do::Start);
                }
                let ink = solid(theme, "OnAccent");
                ui.painter().label(pos2(rect.min.x + 24.0, rect.center().y), Align2::LEFT_CENTER, g, icon(16.0), ink);
                widgets::text(ui, pos2(rect.min.x + 50.0, rect.center().y), Align2::LEFT_CENTER, label, font(15.0, Weight::SemiBold), ink);
            });
        }
        let (text, ink, fill) = view.badge.look();
        let f = font(12.5, Weight::SemiBold);
        let width = widgets::text_width(ui, text, f.clone()) + 24.0 + 14.0;
        let slot = place(width);
        let pill = Rect::from_center_size(slot.center(), vec2(width, 28.0));
        ui.painter().rect_filled(pill, 14.0, solid(theme, fill));
        ui.painter().circle_filled(pos2(pill.min.x + 15.5, pill.center().y), 3.5, solid(theme, ink));
        widgets::text(ui, pos2(pill.min.x + 26.0, pill.center().y), Align2::LEFT_CENTER, text, f, solid(theme, ink));
        ui.add_space(6.0);
        form::paragraph(ui, &view.state, font(tokens::FONT_SIZE_SUBTITLE, Weight::Regular), solid(theme, "TextMuted"), 22.0);
        ui.add_space(24.0);
    }

    fn live_button(&mut self, ui: &mut Ui, rect: Rect, g: &str, label: &str) -> bool {
        let response = widgets::hit(ui, rect);
        let glow = solid(self.theme, "Live").gamma_multiply(if response.hovered() { 0.5 } else { 0.3 });
        ui.painter().add(Shape::Rect(RectShape::filled(Rect::from_min_max(rect.min + vec2(4.0, 6.0), rect.max + vec2(-4.0, 2.0)), 12.0, glow).with_blur_width(16.0)));
        self.gradients.fill(ui.painter(), self.theme, "LiveGradient", rect, 12.0);
        ui.painter().label(pos2(rect.min.x + 24.0, rect.center().y), Align2::LEFT_CENTER, g, icon(14.0), Color32::WHITE);
        widgets::text(ui, pos2(rect.min.x + 48.0, rect.center().y), Align2::LEFT_CENTER, label, font(15.0, Weight::SemiBold), Color32::WHITE);
        response.clicked()
    }

    fn switch_menu(&mut self, ui: &mut Ui, view: &mut TransmitView, anchor: Rect, just_opened: bool) {
        let theme = self.theme;
        let options: Vec<(StreamMode, &str)> = [
            (StreamMode::Screen, "Trocar para a tela"),
            (StreamMode::Camera, "Trocar para a câmera"),
            (StreamMode::AudioOnly, "Trocar para a festa de música"),
        ]
        .into_iter()
        .filter(|(mode, _)| *mode != view.mode)
        .collect();
        let size = vec2(260.0, options.len() as f32 * 36.0 + 8.0);
        let area = egui::Area::new(Id::unique("trocar-modo")).order(Order::Foreground).fade_in(false).fixed_pos(pos2(anchor.max.x - size.x, anchor.max.y + 4.0)).show(ui.ctx(), |ui| {
            let (frame, _) = ui.allocate_exact_size(size, Sense::hover());
            popup_frame(ui, theme, frame, 12.0);
            for (i, (mode, label)) in options.iter().enumerate() {
                let item = Rect::from_min_size(frame.min + vec2(4.0, 4.0 + 36.0 * i as f32), vec2(size.x - 8.0, 36.0));
                let response = widgets::hit(ui, item);
                if response.hovered() {
                    ui.painter().rect_filled(item, 8.0, solid(theme, "SurfaceHover"));
                }
                widgets::text(ui, pos2(item.min.x + 12.0, item.center().y), Align2::LEFT_CENTER, label, font(14.0, Weight::Medium), solid(theme, "Text"));
                if response.clicked() {
                    self.actions.push(Do::Switch(*mode));
                    view.switching = false;
                }
            }
        });
        if !just_opened && ui.input(|i| i.pointer.any_click()) && !area.response.contains_pointer() {
            view.switching = false;
        }
    }

    // ───────────────────────── O que transmitir ─────────────────────────

    fn modes(&mut self, ui: &mut Ui, view: &TransmitView) {
        let cards = [
            (StreamMode::Screen, Tile::Accent, glyph::SCREEN, "Tela", "Monitor ou janela, até 4K a 165 FPS, com o som do PC."),
            (StreamMode::Camera, Tile::Cyan, "\u{E8B8}", "Câmera", "Webcam ou placa de captura. Só liga quando alguém entra."),
            (StreamMode::AudioOnly, Tile::Pink, glyph::MUSIC, "Festa de música", "Só o som do PC, em qualidade de música, sem vídeo."),
        ];
        let width = ui.available_width();
        let columns = if width >= 700.0 { 3 } else { 1 };
        let card_w = (width - 16.0 * (columns - 1) as f32) / columns as f32;
        let texts: Vec<Lines> =
            cards.iter().map(|c| Lines::new(ui, c.4, Wrap::left(card_w - 40.0, font(13.0, Weight::Regular), solid(self.theme, "TextMuted"), 19.0))).collect();
        let text_h = texts.iter().map(Lines::height).fold(0.0, f32::max);
        let height = 18.0 + 44.0 + 14.0 + 21.0 + 4.0 + text_h + 18.0;
        let rows = cards.len().div_ceil(columns);
        let (area, _) = ui.allocate_exact_size(vec2(width, rows as f32 * height + (rows - 1) as f32 * 16.0), Sense::hover());
        for (i, ((mode, tile, g, title, _), text)) in cards.into_iter().zip(texts).enumerate() {
            let at = area.min + vec2((i % columns) as f32 * (card_w + 16.0), (i / columns) as f32 * (height + 16.0));
            let rect = Rect::from_min_size(at, vec2(card_w, height));
            let checked = view.mode == mode;
            let response = widgets::hit(ui, rect);
            self.choice_card(ui, rect, checked, response.hovered());
            let inner = rect.min + vec2(20.0, 18.0);
            form::tile(ui, self.theme, Rect::from_min_size(inner, vec2(44.0, 44.0)), tile, g, 19.0, 12.0);
            widgets::text(ui, inner + vec2(0.0, 58.0), Align2::LEFT_TOP, title, font(16.0, Weight::SemiBold), solid(self.theme, "Text"));
            text.paint(ui.painter(), inner + vec2(0.0, 83.0));
            if response.clicked() && !checked {
                self.act(Do::Mode(mode));
            }
        }
        ui.add_space(20.0);
    }

    fn choice_card(&mut self, ui: &Ui, rect: Rect, checked: bool, hovered: bool) {
        choice_card(ui, self.theme, self.gradients, rect, checked, hovered, 14.0);
    }

    fn combo(&mut self, ui: &mut Ui, title: &str, id: &str, choice: &Choice, pick: fn(usize) -> TransmitAction) {
        form::label(ui, self.theme, title);
        if let Some(i) = form::combo(ui, self.theme, id, choice.selected, &choice.options) {
            self.act(pick(i));
        }
        ui.add_space(form::FIELD_GAP);
    }

    fn refreshable(&mut self, ui: &mut Ui, (title, id, tip): (&str, &str, &str), choice: &Choice, pick: fn(usize) -> TransmitAction, refresh: TransmitAction) {
        form::label(ui, self.theme, title);
        let (picked, again) = form::combo_with_refresh(ui, self.theme, id, choice.selected, &choice.options, tip);
        if let Some(i) = picked {
            self.act(pick(i));
        }
        if again {
            self.act(refresh);
        }
    }

    fn switch(&mut self, ui: &mut Ui, on: bool, text: &str, change: fn(bool) -> TransmitAction) {
        let mut value = on;
        if form::switch(ui, self.theme, self.gradients, &mut value, text, form::FIELD_GAP) {
            self.act(change(value));
        }
    }

    fn options(&mut self, ui: &mut Ui, view: &TransmitView, locked: bool) {
        let theme = self.theme;
        form::card(ui, theme, form::STACK_GAP, |ui| {
            heading(ui, theme, match view.mode { StreamMode::Screen => "Tela", StreamMode::Camera => "Câmera", StreamMode::AudioOnly => "Festa de música" }, 18.0);
            match view.mode {
                StreamMode::Screen => {
                    ui.add_enabled_ui(!locked, |ui| {
                        self.refreshable(ui, ("Monitor ou janela", "tx-fonte", "Atualizar a lista"), &view.sources, Do::Source, Do::RefreshSources);
                    });
                    let pair = Pair {
                        ratio: 0.6,
                        left: ("Resolução", "tx-resolucao", view.resolutions.selected, &view.resolutions.options),
                        right: ("FPS", "tx-fps", view.frame_rates.selected, &view.frame_rates.options),
                    };
                    let (resolution, rate) = form::combo_pair(ui, theme, pair);
                    self.actions.extend(resolution.map(Do::Resolution));
                    self.actions.extend(rate.map(Do::FrameRate));
                    ui.add_space(form::FIELD_GAP);
                    self.area(ui, view);
                    self.switch(ui, view.cursor, "Mostrar o cursor do mouse", Do::Cursor);
                    self.switch(ui, view.hide_notifications, "Tapar as notificações do Windows", Do::HideNotifications);
                    ui.add_enabled_ui(!locked, |ui| self.switch(ui, view.camera_with, "Mandar a câmera junto", Do::CameraWith));
                    if view.camera_with {
                        ui.add_enabled_ui(!locked, |ui| {
                            self.refreshable(ui, ("Câmera que vai junto", "tx-camera-junto", "Procurar câmeras de novo"), &view.cameras, Do::Camera, Do::RefreshCameras);
                        });
                        self.background(ui, view);
                    }
                }
                StreamMode::Camera => {
                    ui.add_enabled_ui(!locked, |ui| {
                        self.refreshable(ui, ("Câmera", "tx-camera", "Procurar câmeras de novo"), &view.cameras, Do::Camera, Do::RefreshCameras);
                    });
                    self.combo(ui, "Qualidade", "tx-camera-qualidade", &view.camera_qualities, Do::CameraQuality);
                    self.background(ui, view);
                }
                StreamMode::AudioOnly => {
                    self.refreshable(ui, ("O que toca na festa", "tx-festa", "Procurar os apps de novo"), &view.party_apps, Do::PartyApp, Do::RefreshParty);
                    ui.add_enabled_ui(!locked, |ui| self.combo(ui, "Qualidade do som", "tx-musica", &view.music, Do::Music));
                    inset(ui, theme, vec2(16.0, 14.0), form::FIELD_GAP, |ui| {
                        let top = ui.cursor().min;
                        ui.painter().label(top + vec2(0.0, 2.0), Align2::LEFT_TOP, "\u{E946}", icon(16.0), solid(theme, "Violet"));
                        indented(ui, 28.0, |ui| form::paragraph(ui, &view.party_hint, font(13.0, Weight::Regular), solid(theme, "TextMuted"), 19.0));
                    });
                }
            }
            if view.mode != StreamMode::AudioOnly {
                self.switch(ui, view.fixed, "Qualidade fixa (não baixa sozinha quando a rede aperta)", Do::Fixed);
                ui.add_enabled_ui(!locked, |ui| self.switch(ui, view.sound, "Compartilhar o som do PC", Do::Sound));
            }
            form::caption(ui, theme, &view.hint, 0.0);
        });
    }

    fn area(&mut self, ui: &mut Ui, view: &TransmitView) {
        let theme = self.theme;
        form::label(ui, theme, "O que aparece para quem assiste");
        inset(ui, theme, vec2(16.0, 14.0), form::FIELD_GAP, |ui| {
            let top = ui.cursor().min;
            ui.painter().label(top + vec2(0.0, 2.0), Align2::LEFT_TOP, "\u{E7B3}", icon(16.0), solid(theme, "Violet"));
            indented(ui, 28.0, |ui| form::paragraph(ui, &view.area, font(13.0, Weight::Regular), solid(theme, "TextMuted"), 19.0));
            ui.add_space(12.0);
            let mut chips = vec![(if view.area_chosen { "Escolher outra parte" } else { "Escolher uma parte" }, Do::PickArea), ("Tapar uma área", Do::PickMask)];
            if view.area_changed {
                chips.push(("Mostrar tudo de novo", Do::ShowAll));
            }
            let (start, width) = (ui.cursor().min, ui.available_width());
            let (mut x, mut y) = (0.0, 0.0);
            for (label, action) in chips {
                let f = font(12.5, Weight::Medium);
                let w = widgets::text_width(ui, label, f.clone()) + 26.0;
                if x > 0.0 && x + w > width {
                    (x, y) = (0.0, y + 38.0);
                }
                let rect = Rect::from_min_size(start + vec2(x, y), vec2(w, 30.0));
                let response = widgets::hit(ui, rect);
                let (fill, ink) = if response.hovered() { ("SurfaceHover", "Text") } else { ("SurfaceRaised", "TextMuted") };
                ui.painter().rect(rect, 15.0, solid(theme, fill), Stroke::new(1.0, solid(theme, "Border")), StrokeKind::Inside);
                widgets::text(ui, rect.center(), Align2::CENTER_CENTER, label, f, solid(theme, ink));
                if response.clicked() {
                    self.act(action);
                }
                x += w + 8.0;
            }
            ui.allocate_exact_size(vec2(width, y + 30.0), Sense::hover());
        });
    }

    fn background(&mut self, ui: &mut Ui, view: &TransmitView) {
        form::label(ui, self.theme, "Fundo da câmera");
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), tokens::CONTROL_HEIGHT), Sense::hover());
        let combo = Rect::from_min_max(row.min, pos2(row.max.x - 44.0, row.max.y));
        if let Some(i) = form::combo_at(ui, self.theme, combo, "tx-fundo", view.effects.selected, &view.effects.options) {
            self.act(Do::Effect(i));
        }
        let button = Rect::from_min_size(pos2(row.max.x - 36.0, row.center().y - 18.0), vec2(36.0, 36.0));
        ui.add_enabled_ui(view.background.is_some(), |ui| {
            let tip = match view.background.as_deref() {
                Some(name) if !name.is_empty() => format!("Imagem do fundo: {name} (clique para trocar)"),
                _ => "Escolher a imagem do fundo".into(),
            };
            if widgets::icon_button(ui, self.theme, button, "\u{EB9F}", 14.0, &tip).clicked() {
                self.act(Do::PickBackground);
            }
        });
        ui.add_space(form::FIELD_GAP);
    }

    // ───────────────────────── Quem pode entrar ─────────────────────────

    fn access(&mut self, ui: &mut Ui, view: &mut TransmitView, locked: bool) {
        let theme = self.theme;
        form::card(ui, theme, form::STACK_GAP, |ui| {
            heading(ui, theme, "Quem pode entrar", 14.0);
            form::caption(ui, theme, view.ip_caption, 2.0);
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
            let text = if view.ip.is_empty() { "—" } else { &view.ip };
            let used = widgets::text(ui, row.left_center(), Align2::LEFT_CENTER, text, font(30.0, Weight::DisplayBold), solid(theme, "AccentText"));
            ui.add_enabled_ui(!view.ip.is_empty(), |ui| {
                let copy = Rect::from_min_size(pos2(used.max.x + 10.0, row.center().y - 18.0), vec2(36.0, 36.0));
                if widgets::icon_button(ui, theme, copy, "\u{E8C8}", 15.0, "Copiar o IP").clicked() {
                    self.act(Do::CopyIp);
                }
            });
            form::caption(ui, theme, view.ip_hint, form::FIELD_GAP);
            if let Some(vpn) = &view.vpn {
                self.vpn(ui, vpn);
            }
            ui.add_enabled_ui(!locked, |ui| {
                self.combo(ui, "Rede usada", "tx-rede", &view.networks, Do::Network);
                if let Some((on, hint)) = &view.server {
                    inset(ui, theme, vec2(16.0, 14.0), form::FIELD_GAP, |ui| {
                        self.switch(ui, *on, "Transmitir também pelo servidor", Do::ViaServer);
                        form::caption(ui, theme, hint, 0.0);
                    });
                }
                form::label(ui, theme, "Quem pode assistir");
                if let Some(i) = form::combo(ui, theme, "tx-publico", view.audience.selected, &view.audience.options) {
                    self.act(Do::Audience(i));
                }
                ui.add_space(6.0);
                form::caption(ui, theme, &view.audience_hint, form::FIELD_GAP);
                self.switch(ui, view.approve, "Aprovar cada pessoa antes de entrar", Do::Approve);
                form::label(ui, theme, "PIN (opcional)");
                if form::text_field(ui, theme, &mut view.pin, "Sem PIN", 8.0).changed() {
                    if view.pin.chars().count() > 32 {
                        view.pin = view.pin.chars().take(32).collect();
                    }
                    self.act(Do::Pin);
                }
                let hint = if view.server.as_ref().is_some_and(|(on, _)| *on) {
                    "Qualquer pessoa na mesma rede (Radmin VPN ou Tailscale) alcança o seu IP. O PIN e a aprovação valem para quem entra direto no seu IP; pelo servidor, vale a senha do servidor."
                } else {
                    "Qualquer pessoa na mesma rede (Radmin VPN ou Tailscale) alcança o seu IP. Use PIN ou aprovação para controlar quem entra."
                };
                form::caption(ui, theme, hint, form::FIELD_GAP);
            });
            self.switch(ui, view.viewer_controls, "Quem assiste pode mexer nos controles", Do::ViewerControls);
            form::caption(
                ui,
                theme,
                "Pelo player: trocar a qualidade, pausar e pular a música ou o vídeo e tirar apps do som. Vale para todo mundo e dá para desligar com a transmissão no ar.",
                0.0,
            );
        });
    }

    fn vpn(&mut self, ui: &mut Ui, vpn: &VpnMissing) {
        let theme = self.theme;
        let background = ui.painter().add(Shape::Noop);
        let (top, width) = (ui.cursor().min, ui.available_width());
        ui.add_space(12.0);
        let mut bottom = top.y;
        indented(ui, 14.0, |ui| {
            ui.set_width(width - 28.0);
            form::paragraph(ui, &vpn.text, font(13.0, Weight::Regular), solid(theme, "Text"), 19.0);
            ui.add_space(12.0);
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
            let first = Rect::from_min_size(row.min, vec2(widgets::button_width(ui, vpn.button, 13.0, 14.0), 36.0));
            if widgets::primary_button(ui, theme, self.gradients, first, vpn.button, 13.0).clicked() {
                self.act(Do::Vpn);
            }
            let again = Rect::from_min_size(pos2(first.max.x + 8.0, row.min.y), vec2(widgets::button_width(ui, "Tentar de novo", 13.0, 14.0), 36.0));
            if widgets::button(ui, theme, again, "Tentar de novo", 13.0).clicked() {
                self.act(Do::RefreshNetworks);
            }
            bottom = row.max.y;
        });
        let rect = Rect::from_min_max(top, pos2(top.x + width, bottom + 12.0));
        ui.painter().set(background, RectShape::new(rect, 12.0, solid(theme, "AmberSoft"), Stroke::new(1.0, solid(theme, "Amber")), StrokeKind::Inside));
        ui.add_space(12.0 + form::FIELD_GAP);
    }

    // ───────────────────────── No ar ─────────────────────────

    fn stats(&mut self, ui: &mut Ui, view: &TransmitView) {
        let theme = self.theme;
        form::card(ui, theme, form::STACK_GAP, |ui| {
            let width = ui.available_width();
            let columns = if width >= 470.0 { 4 } else { 2 };
            let (w, h) = ((width - 12.0 * (columns - 1) as f32) / columns as f32, 14.0 + 17.0 + 4.0 + 34.0 + 14.0);
            let rows = 4 / columns;
            let (area, _) = ui.allocate_exact_size(vec2(width, rows as f32 * h + (rows - 1) as f32 * 12.0), Sense::hover());
            for (i, (label, value)) in view.stats.iter().enumerate() {
                let rect = Rect::from_min_size(area.min + vec2((i % columns) as f32 * (w + 12.0), (i / columns) as f32 * (h + 12.0)), vec2(w, h));
                widgets::card(ui, theme, rect, 16.0, "CardGlassRaised");
                widgets::text(ui, rect.min + vec2(16.0, 14.0), Align2::LEFT_TOP, label, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
                widgets::text(ui, rect.min + vec2(16.0, 35.0), Align2::LEFT_TOP, value, font(26.0, Weight::DisplayBold), solid(theme, "Text"));
            }
            ui.add_space(14.0);
            form::caption(ui, theme, &view.details, 0.0);
        });
    }

    fn media(&mut self, ui: &mut Ui, view: &mut TransmitView) {
        let theme = self.theme;
        let Some(media) = &view.media else {
            view.seeking = None;
            return;
        };
        let seeking = &mut view.seeking;
        form::card(ui, theme, form::STACK_GAP, |ui| {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::hover());
            let art = Rect::from_min_size(row.min, vec2(60.0, 60.0));
            match &media.art {
                Some(texture) => {
                    let size = texture.resolution_vec2();
                    // Preenche o quadrado e corta o que sobra.
                    let part = vec2((size.y / size.x).min(1.0), (size.x / size.y).min(1.0));
                    let uv = Rect::from_center_size(pos2(0.5, 0.5), part);
                    ui.painter().add(Shape::Rect(RectShape::filled(art, 14.0, Color32::WHITE).with_texture(texture.id(), uv)));
                }
                None => {
                    self.gradients.fill(ui.painter(), theme, "BrandGradient", art, 14.0);
                    ui.painter().label(art.center(), Align2::CENTER_CENTER, glyph::MUSIC, icon(22.0), solid(theme, "OnAccent"));
                }
            }
            let mut end = row.max.x;
            if let Some(sessions) = &media.sessions {
                let rect = Rect::from_min_size(pos2(row.max.x - 190.0, row.min.y), vec2(190.0, tokens::CONTROL_HEIGHT));
                if let Some(i) = form::combo_at(ui, theme, rect, "tx-midia", sessions.selected, &sessions.options) {
                    self.act(Do::MediaSession(i));
                }
                end = rect.min.x - 12.0;
            }
            let (x, max) = (art.max.x + 14.0, end - art.max.x - 14.0);
            let mut y = row.min.y + if media.artist.is_empty() { 11.0 } else { 2.0 };
            widgets::text_trimmed(ui, pos2(x, y), &media.app, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), max);
            y += 18.0;
            widgets::text_trimmed(ui, pos2(x, y), &media.title, font(15.5, Weight::SemiBold), solid(theme, "Text"), max);
            y += 21.0;
            widgets::text_trimmed(ui, pos2(x, y), &media.artist, font(13.0, Weight::Regular), solid(theme, "TextMuted"), max);

            let can_seek = media.range.is_some();
            if let Some(duration) = media.duration {
                ui.add_space(14.0);
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                let (min, max) = media.range.unwrap_or((0.0, duration.max(1.0)));
                let mut value = seeking.unwrap_or(media.position).clamp(min, max);
                let f = font(12.0, Weight::Regular);
                widgets::text(ui, row.left_center(), Align2::LEFT_CENTER, &time(value), f.clone(), solid(theme, "TextSubtle"));
                let total = if media.live { "ao vivo".into() } else { time(duration) };
                widgets::text(ui, row.right_center(), Align2::RIGHT_CENTER, &total, f, solid(theme, "TextSubtle"));
                let rect = Rect::from_min_max(pos2(row.min.x + 48.0, row.min.y), pos2(row.max.x - 52.0, row.max.y));
                ui.add_enabled_ui(can_seek, |ui| {
                    let response = form::slider_at(ui, theme, self.gradients, rect, &mut value, (min, max, 0.0), 1.0);
                    // Arrastando, só a prévia muda aqui; a posição vai para o app uma vez, ao soltar.
                    if can_seek && (response.dragged() || response.clicked()) {
                        *seeking = Some(value);
                    }
                    if can_seek && (response.drag_stopped() || response.clicked()) {
                        self.act(Do::MediaSeek(seeking.take().unwrap_or(value)));
                    }
                });
            }
            if let Some(note) = &media.note {
                ui.add_space(6.0);
                form::caption(ui, theme, note, 0.0);
            }
            ui.add_space(10.0);
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
            let skips = media.duration.is_some();
            let total = 38.0 * 2.0 + 52.0 + 24.0 + if skips { 2.0 * 52.0 } else { 0.0 };
            let mut x = row.center().x - total / 2.0;
            let mut next = |w: f32, h: f32, gap: f32| {
                let rect = Rect::from_min_size(pos2(x, row.center().y - h / 2.0), vec2(w, h));
                x += w + gap;
                rect
            };
            let previous = next(38.0, 38.0, if skips { 8.0 } else { 12.0 });
            ui.add_enabled_ui(media.can_previous, |ui| {
                if widgets::icon_button(ui, theme, previous, "\u{E892}", 16.0, "Voltar").clicked() {
                    self.act(Do::MediaPrevious);
                }
            });
            if skips {
                let back = next(44.0, 38.0, 12.0);
                self.skip(ui, back, -10.0, can_seek && !media.pending);
            }
            let play = next(52.0, 44.0, 12.0);
            ui.add_enabled_ui(media.can_play_pause, |ui| {
                let response = widgets::primary_button(ui, theme, self.gradients, play, "", 14.0).hint(if media.playing { "Pausar" } else { "Tocar" });
                ui.painter().label(play.center(), Align2::CENTER_CENTER, if media.playing { "\u{E769}" } else { "\u{E768}" }, icon(16.0), solid(theme, "OnAccent"));
                if response.clicked() {
                    self.act(Do::MediaPlayPause);
                }
            });
            if skips {
                let forward = next(44.0, 38.0, 8.0);
                self.skip(ui, forward, 10.0, can_seek && !media.pending);
            }
            let after = next(38.0, 38.0, 0.0);
            ui.add_enabled_ui(media.can_next, |ui| {
                if widgets::icon_button(ui, theme, after, "\u{E893}", 16.0, "Pular").clicked() {
                    self.act(Do::MediaNext);
                }
            });
        });
    }

    fn skip(&mut self, ui: &mut Ui, rect: Rect, seconds: f64, enabled: bool) {
        ui.add_enabled_ui(enabled, |ui| {
            let tip = if seconds < 0.0 { "Voltar 10 segundos" } else { "Avançar 10 segundos" };
            let response = widgets::hit(ui, rect).hint(tip);
            if response.hovered() {
                ui.painter().rect_filled(rect, 10.0, solid(self.theme, "SurfaceHover"));
            }
            let label = if seconds < 0.0 { "−10" } else { "+10" };
            widgets::text(ui, rect.center(), Align2::CENTER_CENTER, label, font(12.5, Weight::SemiBold), solid(self.theme, "TextMuted"));
            if response.clicked() {
                self.act(Do::MediaSkip(seconds));
            }
        });
    }

    fn audio(&mut self, ui: &mut Ui, view: &mut TransmitView) {
        let theme = self.theme;
        let Some(audio) = &view.audio else { return };
        let mut button = Rect::NOTHING;
        form::card(ui, theme, form::STACK_GAP, |ui| {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
            form::tile(ui, theme, Rect::from_min_size(pos2(row.min.x, row.center().y - 19.0), vec2(38.0, 38.0)), Tile::Pink, glyph::MUSIC, 16.0, 10.0);
            let f = font(12.0, Weight::SemiBold);
            let w = widgets::text_width(ui, audio.state, f.clone()) + 24.0;
            let pill = Rect::from_min_size(pos2(row.max.x - w, row.center().y - 12.0), vec2(w, 24.0));
            ui.painter().rect(pill, 12.0, solid(theme, "AccentSoft"), Stroke::new(1.0, solid(theme, "AccentBorder")), StrokeKind::Inside);
            widgets::text(ui, pill.center(), Align2::CENTER_CENTER, audio.state, f, solid(theme, "AccentText"));
            let x = row.min.x + 50.0;
            widgets::text(ui, pos2(x, row.min.y), Align2::LEFT_TOP, "Som do PC", font(16.0, Weight::SemiBold), solid(theme, "Text"));
            widgets::text_trimmed(ui, pos2(x, row.min.y + 23.0), &audio.description, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), pill.min.x - 12.0 - x);
            ui.add_space(20.0);
            let (bars, _) = ui.allocate_exact_size(vec2(ui.available_width(), 150.0), Sense::hover());
            view.spectrum.step(view.meter.as_deref());
            view.spectrum.paint(ui.painter(), bars);
            if view.meter.is_some() {
                ui.ctx().request_repaint_after_secs(1.0 / 30.0);
            }
            ui.add_space(18.0);
            inset(ui, theme, vec2(16.0, 14.0), 0.0, |ui| {
                let width = ui.available_width();
                let button_w = widgets::button_width(ui, "Escolher apps", 14.0, 14.0);
                let lines = Lines::new(ui, &audio.muted, Wrap::left(width - button_w - 12.0 - 28.0, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), 17.0));
                let (row, _) = ui.allocate_exact_size(vec2(width, (20.0 + lines.height()).max(34.0)), Sense::hover());
                ui.painter().label(row.min + vec2(0.0, 3.0), Align2::LEFT_TOP, "\u{E74F}", icon(16.0), solid(theme, "Pink"));
                widgets::text(ui, row.min + vec2(28.0, 0.0), Align2::LEFT_TOP, "Fica fora da transmissão", font(14.0, Weight::SemiBold), solid(theme, "Text"));
                lines.paint(ui.painter(), row.min + vec2(28.0, 20.0));
                button = Rect::from_min_size(pos2(row.max.x - button_w, row.center().y - 17.0), vec2(button_w, 34.0));
                ui.add_enabled_ui(audio.can_choose, |ui| {
                    if widgets::button(ui, theme, button, "Escolher apps", 14.0).clicked() && view.apps.is_none() {
                        self.act(Do::OpenApps);
                    }
                });
            });
        });
        if let Some(popup) = &mut view.apps {
            self.apps(ui, popup, button);
        }
    }

    fn apps(&mut self, ui: &mut Ui, popup: &mut AppsPopup, button: Rect) {
        let theme = self.theme;
        const WIDTH: f32 = 380.0;
        let screen = ui.ctx().content_rect();
        let list_h = (popup.rows.len() as f32 * 46.0).min(340.0);
        let status = popup.status.map(|text| Lines::new(ui, text, Wrap::left(WIDTH - 36.0, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), 17.0)));
        let caption = "Marque os apps que quem assiste não deve ouvir. A voz da rede e os sons do ScreenFlow já ficam de fora.";
        let caption = Lines::new(ui, caption, Wrap::left(WIDTH - 36.0, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), 17.0));
        let status_h = status.as_ref().map_or(0.0, |s| s.height() + 18.0);
        let height = 12.0 + 38.0 + 2.0 + caption.height() + 12.0 + 1.0 + status_h + 6.0 + list_h + 12.0 + 34.0 + 14.0;
        let at = pos2((button.max.x - WIDTH).max(screen.min.x + 8.0), (button.max.y + 6.0).min(screen.max.y - height - 8.0).max(screen.min.y + 8.0));
        let mut close = false;
        let area = egui::Area::new(Id::unique("tx-apps")).order(Order::Foreground).fade_in(false).fixed_pos(at).show(ui.ctx(), |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let (frame, _) = ui.allocate_exact_size(vec2(WIDTH, height), Sense::click());
            popup_frame(ui, theme, frame, 18.0);
            let head = Rect::from_min_size(frame.min + vec2(18.0, 12.0), vec2(WIDTH - 28.0, 38.0));
            widgets::text(ui, head.left_center(), Align2::LEFT_CENTER, "Tirar o som de apps", font(15.5, Weight::SemiBold), solid(theme, "Text"));
            let refresh = Rect::from_min_size(pos2(head.max.x - 38.0, head.min.y), vec2(38.0, 38.0));
            if widgets::icon_button(ui, theme, refresh, "\u{E72C}", 16.0, "Procurar os apps de novo").clicked() {
                self.act(Do::RefreshApps);
            }
            let mut y = head.max.y + 2.0;
            let caption_h = caption.height();
            caption.paint(ui.painter(), pos2(head.min.x, y));
            y += caption_h + 12.0;
            ui.painter().hline(frame.x_range(), y, Stroke::new(1.0, solid(theme, "Border")));
            y += 1.0;
            if let Some(status) = status {
                let h = status.height();
                status.paint(ui.painter(), pos2(head.min.x, y + 14.0));
                y += h + 18.0;
            }
            y += 6.0;
            let list = Rect::from_min_size(pos2(frame.min.x + 10.0, y), vec2(WIDTH - 20.0, list_h));
            ui.scope_builder(UiBuilder::new().max_rect(list), |ui| {
                widgets::scroll(ui, "tx-apps-lista").max_height(list_h).show(ui, |ui| {
                    for row in &mut popup.rows {
                        self.app_row(ui, row);
                    }
                });
            });
            let foot = Rect::from_min_max(pos2(frame.min.x + 18.0, frame.max.y - 48.0), pos2(frame.max.x - 18.0, frame.max.y - 14.0));
            let hint = if popup.supported { "Vale na hora, até no meio da transmissão." } else { "Precisa do Windows 10 versão 2004 ou mais novo." };
            widgets::text(ui, foot.left_center(), Align2::LEFT_CENTER, hint, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
            let w = widgets::button_width(ui, "Pronto", 14.0, 18.0);
            let done = Rect::from_min_size(pos2(foot.max.x - w, foot.min.y), vec2(w, 34.0));
            close = widgets::primary_button(ui, theme, self.gradients, done, "Pronto", 14.0).clicked();
        });
        let outside = ui.ctx().cumulative_pass_nr() > popup.opened + 1 && ui.input(|i| i.pointer.any_click()) && !area.response.contains_pointer();
        if close || outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.act(Do::CloseApps);
        }
    }

    fn app_row(&mut self, ui: &mut Ui, row: &mut AppRow) {
        let theme = self.theme;
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
        if response.hovered() {
            ui.painter().rect_filled(rect, 8.0, solid(theme, "SurfaceHover"));
        }
        let tick = Rect::from_center_size(pos2(rect.min.x + 18.0, rect.center().y), vec2(20.0, 20.0));
        check_box(ui, theme, self.gradients, tick, row.muted);
        let picture = Rect::from_center_size(pos2(rect.min.x + 52.0, rect.center().y), vec2(28.0, 28.0));
        match &row.icon {
            Some(texture) => {
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().image(texture.id(), picture, uv, Color32::WHITE);
            }
            None => {
                self.gradients.fill(ui.painter(), theme, "BrandGradient", picture, 8.0);
                let letter = row.name.chars().next().map_or("?".into(), |c| c.to_uppercase().to_string());
                ui.painter().label(picture.center(), Align2::CENTER_CENTER, letter, font(13.0, Weight::Bold), solid(theme, "OnAccent"));
            }
        }
        let x = picture.max.x + 10.0;
        widgets::text_trimmed(ui, pos2(x, rect.min.y + 6.0), &row.name, font(14.0, Weight::SemiBold), solid(theme, "Text"), rect.max.x - x - 8.0);
        widgets::text(ui, pos2(x, rect.min.y + 25.0), Align2::LEFT_TOP, row.detail, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
        if response.hint(&row.exe).clicked() {
            row.muted = !row.muted;
        }
    }

    fn asking(&mut self, ui: &mut Ui, view: &TransmitView) {
        let theme = self.theme;
        if view.asking.is_empty() {
            return;
        }
        let top = ui.cursor().min;
        let width = ui.available_width();
        form::card(ui, theme, form::STACK_GAP, |ui| {
            heading(ui, theme, "Pedindo para entrar", 12.0);
            for person in &view.asking {
                inset(ui, theme, vec2(16.0, 14.0), 8.0, |ui| {
                    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
                    initial(ui, theme, self.gradients, Rect::from_min_size(row.min, vec2(38.0, 38.0)), &person.name, false);
                    let no_w = widgets::button_width(ui, "Recusar", 14.0, 18.0);
                    let no = Rect::from_min_size(pos2(row.max.x - no_w, row.center().y - 18.0), vec2(no_w, 36.0));
                    let yes_w = widgets::button_width(ui, "Aceitar", 14.0, 18.0);
                    let yes = Rect::from_min_size(pos2(no.min.x - 8.0 - yes_w, no.min.y), vec2(yes_w, 36.0));
                    if widgets::button(ui, theme, no, "Recusar", 14.0).clicked() {
                        self.act(Do::Answer(person.id, false));
                    }
                    if widgets::primary_button(ui, theme, self.gradients, yes, "Aceitar", 14.0).clicked() {
                        self.act(Do::Answer(person.id, true));
                    }
                    let x = row.min.x + 50.0;
                    widgets::text_trimmed(ui, pos2(x, row.min.y), &person.name, font(14.0, Weight::SemiBold), solid(theme, "Text"), yes.min.x - 12.0 - x);
                    widgets::text(ui, pos2(x, row.min.y + 20.0), Align2::LEFT_TOP, &person.address, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
                });
            }
        });
        let rect = Rect::from_min_max(top, pos2(top.x + width, ui.cursor().min.y - form::STACK_GAP));
        ui.painter().rect_stroke(rect, 20.0, Stroke::new(1.0, solid(theme, "AccentBorder")), StrokeKind::Inside);
    }

    fn viewers(&mut self, ui: &mut Ui, view: &TransmitView) {
        let theme = self.theme;
        form::card(ui, theme, form::STACK_GAP, |ui| {
            let row = heading(ui, theme, "Quem está assistindo", 0.0);
            let mut right = row.max.x;
            if !view.viewer_count.is_empty() {
                let used = widgets::text(ui, row.right_center(), Align2::RIGHT_CENTER, &view.viewer_count, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
                right = used.min.x - 12.0;
            }
            if let Some((label, tone)) = &view.remote {
                let w = widgets::button_width(ui, label, 12.5, 12.0);
                let rect = Rect::from_min_size(pos2(right - w, row.center().y - 16.0), vec2(w, 32.0));
                let response = widgets::button(ui, theme, rect, "", 12.5).hint("Deixe alguém controlar o seu PC (mouse, teclado e controle de jogo). Só você liga e corta.");
                let ink = match tone {
                    RemoteTone::Quiet => "Text",
                    RemoteTone::Asked => "Amber",
                    RemoteTone::InUse => "AccentText",
                };
                widgets::text(ui, rect.center(), Align2::CENTER_CENTER, label, font(12.5, Weight::SemiBold), solid(theme, ink));
                if response.clicked() {
                    self.act(Do::RemoteControl);
                }
            }
            if let Some((text, color)) = &view.server_live {
                ui.add_space(12.0);
                inset(ui, theme, vec2(12.0, 10.0), 0.0, |ui| {
                    ui.painter().label(ui.cursor().min + vec2(0.0, 1.0), Align2::LEFT_TOP, "\u{E753}", icon(16.0), solid(theme, "AccentText"));
                    indented(ui, 26.0, |ui| form::paragraph(ui, text, font(13.0, Weight::Regular), solid(theme, color), 19.0));
                });
            }
            if view.viewers.is_empty() {
                ui.add_space(6.0);
                let text = "Ninguém ainda. Quem estiver na sua rede (Radmin VPN ou Tailscale) vê você na tela Assistir, ou entra digitando o seu IP.";
                form::paragraph(ui, text, font(14.0, Weight::Regular), solid(theme, "TextMuted"), 21.0);
                return;
            }
            ui.add_space(14.0);
            for person in &view.viewers {
                self.viewer(ui, person);
            }
        });
    }

    fn viewer(&mut self, ui: &mut Ui, person: &ViewerRow) {
        let theme = self.theme;
        inset(ui, theme, vec2(16.0, 14.0), 8.0, |ui| {
            let width = ui.available_width();
            let test = if person.testing { "Testando…" } else { "Testar banda" };
            let test_w = widgets::button_width(ui, test, 12.5, 12.0);
            let buttons = test_w + 14.0 + if person.server { 0.0 } else { 38.0 };
            let lines = Lines::new(ui, &person.details, Wrap::left(width - 50.0 - buttons, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), 17.0));
            let (row, _) = ui.allocate_exact_size(vec2(width, (22.0 + lines.height()).max(38.0)), Sense::hover());
            initial(ui, theme, self.gradients, Rect::from_min_size(pos2(row.min.x, row.center().y - 19.0), vec2(38.0, 38.0)), &person.name, person.server);
            let mut right = row.max.x;
            if !person.server {
                let kick = Rect::from_min_size(pos2(right - 38.0, row.center().y - 19.0), vec2(38.0, 38.0));
                if widgets::icon_button(ui, theme, kick, glyph::CLOSE, 14.0, "Remover da transmissão").clicked() {
                    self.act(Do::Kick(person.id));
                }
                right = kick.min.x - 6.0;
            }
            let rect = Rect::from_min_size(pos2(right - test_w, row.center().y - 17.0), vec2(test_w, 34.0));
            ui.add_enabled_ui(!person.testing, |ui| {
                if widgets::button(ui, theme, rect, test, 12.5).hint("Mede a banda até esta pessoa por 3 segundos").clicked() {
                    self.act(Do::TestBandwidth(person.id));
                }
            });
            let x = row.min.x + 50.0;
            let used = widgets::text_trimmed(ui, pos2(x, row.min.y), &person.name, font(14.0, Weight::SemiBold), solid(theme, "Text"), rect.min.x - 8.0 - x);
            widgets::text_trimmed(ui, pos2(used.max.x + 8.0, row.min.y + 2.0), &person.address, font(12.5, Weight::Regular), solid(theme, "TextSubtle"), (rect.min.x - 16.0 - used.max.x).max(0.0));
            lines.paint(ui.painter(), pos2(x, row.min.y + 22.0));
        });
    }
}

/// `body` com um recuo à esquerda.
fn indented(ui: &mut Ui, left: f32, body: impl FnOnce(&mut Ui)) {
    let area = Rect::from_min_size(ui.cursor().min + vec2(left, 0.0), vec2(ui.available_width() - left, f32::INFINITY));
    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.set_width(area.width());
        body(ui);
    });
}

/// O fundo de uma janelinha por cima da tela.
pub(crate) fn popup_frame(ui: &Ui, theme: &Theme, rect: Rect, radius: f32) {
    ui.painter().add(Shape::Rect(RectShape::filled(rect.translate(vec2(0.0, 8.0)), radius, Color32::from_black_alpha(110)).with_blur_width(28.0)));
    ui.painter().rect(rect, radius, solid(theme, "SurfaceRaised"), Stroke::new(1.0, solid(theme, "BorderStrong")), StrokeKind::Inside);
}

/// A caixinha de marcar (`CheckBox`).
pub(crate) fn check_box(ui: &Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, on: bool) {
    if on {
        gradients.fill(ui.painter(), theme, "AccentGradient", rect, 6.0);
        ui.painter().label(rect.center(), Align2::CENTER_CENTER, glyph::CHECK, icon(11.0), solid(theme, "OnAccent"));
    } else {
        ui.painter().rect(rect, 6.0, solid(theme, "SurfaceSunken"), Stroke::new(1.0, solid(theme, "BorderStrong")), StrokeKind::Inside);
    }
}

/// O fundo de um cartão de escolha (`ModeCard`), com o contorno e o visto quando marcado.
pub(crate) fn choice_card(ui: &Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, checked: bool, hovered: bool, corner: f32) {
    let fill = if checked || hovered { "SurfaceRaised" } else { "Surface" };
    ui.painter().rect_filled(rect, tokens::RADIUS_LG, solid(theme, fill));
    if checked {
        widgets::gradient_border(ui, theme, rect, tokens::RADIUS_LG, "BrandGradient", 2.0);
        let check = Rect::from_min_size(pos2(rect.max.x - corner - 22.0, rect.min.y + corner), vec2(22.0, 22.0));
        gradients.fill(ui.painter(), theme, "AccentGradient", check, 11.0);
        ui.painter().label(check.center(), Align2::CENTER_CENTER, glyph::CHECK, icon(11.0), solid(theme, "OnAccent"));
    } else {
        let border = if hovered { "BorderStrong" } else { "Border" };
        ui.painter().rect_stroke(rect, tokens::RADIUS_LG, Stroke::new(1.0, solid(theme, border)), StrokeKind::Inside);
    }
}

// ───────────────────────── O controle remoto ─────────────────────────

/// Uma pessoa na janela do controle remoto.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ControlRow {
    pub id: Uuid,
    pub name: String,
    pub identity: String,
    pub verified: bool,
    pub now: String,
    /// Mouse, teclado e controle de jogo marcados.
    pub wanted: [bool; 3],
    pub duration: usize,
    pub granted: bool,
    pub asked: bool,
    /// A chave desta pessoa (já conferida): sem ela não dá para "sempre permitir".
    pub key: Option<String>,
    pub always: bool,
}

#[derive(Default)]
pub struct ControlView {
    pub open: bool,
    pub rows: Vec<ControlRow>,
    /// O driver do controle virtual não está instalado.
    pub driver_missing: bool,
    pub in_use: bool,
    /// O que aparece sem ninguém na lista.
    pub empty: &'static str,
    pub history: Vec<String>,
    /// Quem controla sem perguntar: chave e nome.
    pub trusted: Vec<(String, String)>,
    /// Cada pessoa com o seu mouse, sem o ponteiro de quem transmite.
    pub own_mice: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlAction {
    /// Marcar ou desmarcar "sempre permitir" para quem está na lista.
    Always(Uuid, bool),
    /// Tirar alguém do "sempre permitir" (pela chave).
    Forget(String),
    Close,
    Grant(Uuid),
    Deny(Uuid),
    Cut(Uuid),
    CutAll,
    InstallDriver,
    OwnMice(bool),
}

pub const DURATIONS: [(&str, i64); 5] =
    [("Até eu cortar", 0), ("Por 5 minutos", 5), ("Por 15 minutos", 15), ("Por 30 minutos", 30), ("Por 1 hora", 60)];

/// A janela "Controle remoto do seu PC" (`RemoteControlDialog.cs`).
pub fn show_control(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut ControlView) -> Vec<ControlAction> {
    let mut actions = Vec::new();
    let head = dialog::Head {
        tile: Tile::Pink,
        glyph: "\u{E7F4}",
        title: "Controle remoto do seu PC",
        message: "Quem você liberar mexe no seu PC como se estivesse na frente dele. Só entra sem perguntar quem você marcar em \"Sempre permitir\", e você corta quando quiser. Tecla de pânico (corta todo mundo, até o controle de jogo e com jogo em tela cheia): Ctrl+Alt+F12.",
        confirm: "",
        cancel: "Fechar",
        width: 580.0,
    };
    let answer = dialog::window(ui, theme, gradients, &head, true, |ui, gradients| {
        if view.rows.is_empty() {
            form::paragraph(ui, view.empty, font(14.0, Weight::Regular), solid(theme, "TextMuted"), 21.0);
            ui.add_space(14.0);
        }
        {
            let label = "Cada pessoa usa um mouse só dela (o seu ponteiro não se mexe)";
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            let rect = Rect::from_min_size(line.min, vec2(28.0 + widgets::text_width(ui, label, font(13.0, Weight::Regular)), 24.0));
            if widgets::hit(ui, rect).clicked() {
                actions.push(ControlAction::OwnMice(!view.own_mice));
            }
            check_box(ui, theme, gradients, Rect::from_min_size(rect.min + vec2(0.0, 2.0), vec2(20.0, 20.0)), view.own_mice);
            widgets::text(ui, pos2(line.min.x + 28.0, line.center().y), Align2::LEFT_CENTER, label, font(13.0, Weight::Regular), solid(theme, "Text"));
            form::paragraph(ui, "Jogos, a barra de tarefas e o menu Iniciar só atendem o mouse de verdade: para mexer neles, desmarque.", font(12.0, Weight::Regular), solid(theme, "TextSubtle"), 17.0);
            ui.add_space(8.0);
        }
        for row in &mut view.rows {
            inset(ui, theme, vec2(16.0, 14.0), 10.0, |ui| {
                form::paragraph(ui, &row.name, font(15.0, Weight::SemiBold), solid(theme, "Text"), 21.0);
                form::paragraph(ui, &row.identity, font(12.0, Weight::Regular), solid(theme, if row.verified { "TextSubtle" } else { "Amber" }), 17.0);
                ui.add_space(4.0);
                form::paragraph(ui, &row.now, font(13.0, Weight::Regular), solid(theme, "TextMuted"), 19.0);
                ui.add_space(10.0);
                let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                let mut x = line.min.x;
                let mut changed = false;
                for (label, on) in ["Mouse (seta própria)", "Teclado", "Controle de jogo"].into_iter().zip(&mut row.wanted) {
                    let w = 28.0 + widgets::text_width(ui, label, font(13.0, Weight::Regular));
                    let rect = Rect::from_min_size(pos2(x, line.min.y), vec2(w, 24.0));
                    if widgets::hit(ui, rect).clicked() {
                        *on = !*on;
                        // Já liberado: a marca vale na hora, sem precisar de "Atualizar".
                        changed = row.granted;
                    }
                    check_box(ui, theme, gradients, Rect::from_min_size(rect.min + vec2(0.0, 2.0), vec2(20.0, 20.0)), *on);
                    widgets::text(ui, pos2(x + 28.0, line.center().y), Align2::LEFT_CENTER, label, font(13.0, Weight::Regular), solid(theme, "Text"));
                    x += w + 18.0;
                }
                if changed {
                    actions.push(ControlAction::Grant(row.id));
                }
                if row.key.is_some() {
                    ui.add_space(10.0);
                    let label = "Sempre permitir o controle total (não perguntar mais)";
                    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                    let rect = Rect::from_min_size(line.min, vec2(28.0 + widgets::text_width(ui, label, font(13.0, Weight::Regular)), 24.0));
                    if widgets::hit(ui, rect).clicked() {
                        actions.push(ControlAction::Always(row.id, !row.always));
                    }
                    check_box(ui, theme, gradients, Rect::from_min_size(rect.min + vec2(0.0, 2.0), vec2(20.0, 20.0)), row.always);
                    widgets::text(ui, pos2(line.min.x + 28.0, line.center().y), Align2::LEFT_CENTER, label, font(13.0, Weight::Regular), solid(theme, "Text"));
                }
                ui.add_space(12.0);
                let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
                let options: Vec<String> = DURATIONS.iter().map(|d| d.0.to_owned()).collect();
                let combo = Rect::from_min_size(line.min, vec2(170.0, 38.0));
                if let Some(i) = form::combo_at(ui, theme, combo, &format!("controle-{}", row.id), row.duration, &options) {
                    row.duration = i;
                }
                let mut right = line.max.x;
                let mut place = |ui: &Ui, label: &str| {
                    let w = widgets::button_width(ui, label, 13.0, 16.0);
                    let rect = Rect::from_min_size(pos2(right - w, line.min.y + 1.0), vec2(w, 36.0));
                    right -= w + 8.0;
                    rect
                };
                let label = if row.granted { "Atualizar" } else { "Liberar" };
                let rect = place(ui, label);
                ui.add_enabled_ui(row.wanted.contains(&true) || row.granted, |ui| {
                    if widgets::primary_button(ui, theme, gradients, rect, label, 13.0).clicked() {
                        actions.push(ControlAction::Grant(row.id));
                    }
                });
                if row.asked {
                    let rect = place(ui, "Recusar");
                    if widgets::button(ui, theme, rect, "Recusar", 13.0).clicked() {
                        actions.push(ControlAction::Deny(row.id));
                    }
                }
                if row.granted {
                    let rect = place(ui, "Cortar");
                    if dialog::danger_button(ui, theme, rect, "Cortar") {
                        actions.push(ControlAction::Cut(row.id));
                    }
                }
                // O botão fica apagado até marcar alguma coisa: sem este aviso, parecia quebrado.
                if !row.granted && !row.wanted.contains(&true) {
                    ui.add_space(6.0);
                    form::paragraph(ui, "Marque acima o que quer liberar e clique em Liberar.", font(12.0, Weight::Regular), solid(theme, "Amber"), 17.0);
                }
            });
        }
        if view.driver_missing || view.in_use {
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
            let mut x = line.min.x;
            if view.driver_missing {
                let label = "Instalar o driver do controle virtual";
                let rect = Rect::from_min_size(pos2(x, line.min.y), vec2(widgets::button_width(ui, label, 13.0, 16.0), 38.0));
                if widgets::button(ui, theme, rect, label, 13.0).clicked() {
                    actions.push(ControlAction::InstallDriver);
                }
                x = rect.max.x + 10.0;
            }
            if view.in_use {
                let rect = Rect::from_min_size(pos2(x, line.min.y), vec2(widgets::button_width(ui, "Cortar tudo agora", 13.0, 16.0), 38.0));
                if dialog::danger_button(ui, theme, rect, "Cortar tudo agora") {
                    actions.push(ControlAction::CutAll);
                }
            }
            ui.add_space(12.0);
        }
        if !view.trusted.is_empty() {
            form::label(ui, theme, "Entram sem perguntar");
            for (key, name) in &view.trusted {
                let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
                widgets::text(ui, pos2(line.min.x, line.center().y), Align2::LEFT_CENTER, name, font(13.0, Weight::Regular), solid(theme, "Text"));
                let w = widgets::button_width(ui, "Remover", 13.0, 16.0);
                let rect = Rect::from_min_size(pos2(line.max.x - w, line.min.y + 1.0), vec2(w, 34.0));
                if widgets::button(ui, theme, rect, "Remover", 13.0).clicked() {
                    actions.push(ControlAction::Forget(key.clone()));
                }
            }
            ui.add_space(12.0);
        }
        if !view.history.is_empty() {
            form::label(ui, theme, "Registro");
            for line in &view.history {
                form::caption(ui, theme, line, 2.0);
            }
        }
    });
    if answer.is_some() {
        actions.push(ControlAction::Close);
    }
    actions
}
