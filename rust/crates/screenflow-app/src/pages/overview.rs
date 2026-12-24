//! A tela "Visão geral" (`OverviewPage.xaml`): começar a transmitir, conectar em alguém e o resumo deste PC.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use super::settings::{CAMERA_QUALITIES, Images, SettingsAction, music_label};
use super::transmit::check_box;
use crate::theme::{Theme, tokens};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form::{self, Tile};
use crate::ui::paint::{Gradients, color};
use crate::ui::widgets::{self, BoxStyle, Lines, Wrap, solid};
use egui::{Align2, Color32, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2};
use screenflow_media::audio::MUSIC_BITRATES;
use screenflow_media::quality::{FRAME_RATES, Resolution, tier_label};
use screenflow_media::stream_mode::StreamMode;

/// Quantos endereços recentes aparecem.
const RECENT: usize = 4;

/// Um cartão de "Ambiente local".
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fact {
    pub value: String,
    pub detail: String,
}

/// O que está escolhido (vai para as configurações só ao começar).
#[derive(Clone, Debug, PartialEq)]
pub struct Picked {
    pub mode: StreamMode,
    /// Os números nas listas.
    pub resolution: usize,
    pub fps: usize,
    pub camera: usize,
    pub camera_quality: usize,
    pub music: usize,
    pub audio: bool,
    pub with_camera: bool,
}

impl Default for Picked {
    fn default() -> Self {
        Picked { mode: StreamMode::Screen, resolution: 1, fps: 1, camera: 0, camera_quality: 1, music: 2, audio: true, with_camera: false }
    }
}

#[derive(Clone, Debug, Default)]
pub struct OverviewView {
    pub picked: Picked,
    /// "Ao vivo · 2 pessoas" (nada: não está transmitindo).
    pub live: Option<String>,
    pub cameras: Vec<String>,
    pub address: String,
    pub recent: Vec<String>,
    pub monitor: Fact,
    pub gpu: Fact,
    /// O nome inteiro da placa e o driver.
    pub gpu_tip: String,
    pub network: Fact,
    pub network_on: bool,
    pub progress: Option<f64>,
    pub network_button: Option<&'static str>,
}

/// O que foi pedido na Visão geral.
#[derive(Clone, Debug, PartialEq)]
pub enum OverviewAction {
    /// O modo mudou (a câmera precisa ser procurada).
    Mode(StreamMode),
    Start,
    Connect(String),
    Radmin,
}

pub fn page(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, images: &mut Images, view: &mut OverviewView) -> Vec<SettingsAction> {
    let mut actions = Vec::new();
    let subtitle = "Compartilhe a tela, a câmera ou o som do PC com quem está na sua rede Radmin, ou entre na transmissão de alguém.";
    form::page_title(ui, theme, "Visão geral", subtitle);
    let width = ui.available_width();
    let top = ui.cursor().min;
    let side = ((width - 22.0) / 2.65).max(320.0);
    // Janela estreita: um cartão embaixo do outro (lado a lado, o texto do primeiro vazava).
    let column = width - 22.0 - side < 440.0;
    let (main, side) = if column { (width, width) } else { (width - 22.0 - side, side) };

    let texts = Hero::of(view.picked.mode);
    let text = Lines::new(ui, texts.text, Wrap::left((main - 60.0).min(380.0), font(14.5, Weight::Regular), color(0xFFC8D3EC), 22.0));
    let stacked = main - 60.0 < 470.0;
    let hero_height = 26.0 + 44.0 + 22.0 + 36.0 + 6.0 + text.height() + 22.0 + 65.0 + 18.0 + if stacked { 52.0 } else { 26.0 } + 18.0 + 46.0 + 28.0;
    let about = "Digite o IP do Radmin de quem está transmitindo (26.x.x.x). Tela, câmera ou festa de música: o app descobre sozinho.";
    let about = Lines::new(ui, about, Wrap::left(side - 54.0, font(tokens::FONT_SIZE_BODY, Weight::Regular), solid(theme, "TextMuted"), 21.0));
    let chips = place_chips(ui, &view.recent, side - 54.0);
    let recents = chips.last().map_or(0.0, |(_, r)| 18.0 + 17.0 + 8.0 + r.max.y);
    let connect_height = 27.0 + 44.0 + 20.0 + 30.0 + 8.0 + about.height() + 22.0 + 16.0 + 8.0 + 46.0 + 12.0 + 46.0 + recents + 27.0;
    let height = hero_height.max(connect_height).max(404.0);
    let (first, second) = if column { (hero_height, connect_height) } else { (height, height) };
    let total = if column { first + 22.0 + second } else { height };
    let (row, _) = ui.allocate_exact_size(vec2(width, total), Sense::hover());

    let hero = Rect::from_min_size(row.min, vec2(main, first));
    let tint = if view.picked.mode == StreamMode::Screen { 0.0 } else { 0.3 };
    images.hero(ui, theme, gradients, hero, tint, true);
    let mut child = ui.new_child(UiBuilder::new().id_salt("compartilhar").max_rect(hero));
    start_card(&mut child, theme, gradients, hero, (&texts, text, stacked), view, &mut actions);

    let corner = if column { pos2(hero.min.x, hero.max.y + 22.0) } else { pos2(hero.max.x + 22.0, top.y) };
    let card = Rect::from_min_size(corner, vec2(side, second));
    connect_card(ui, theme, card, about, &chips, view, &mut actions);

    ui.add_space(34.0);
    form::paragraph(ui, "Ambiente local", font(19.0, Weight::SemiBold), solid(theme, "Text"), 26.0);
    ui.add_space(16.0);
    environment(ui, theme, gradients, view, &mut actions);
    actions
}

struct Hero {
    title: &'static str,
    text: &'static str,
    glyph: &'static str,
}

impl Hero {
    fn of(mode: StreamMode) -> Self {
        match mode {
            StreamMode::Camera => Hero { title: "Compartilhar câmera", text: "Mostre a sua webcam ou placa de captura. A câmera só liga quando alguém entra.", glyph: "\u{E8B8}" },
            StreamMode::AudioOnly => Hero { title: "Festa de música", text: "Toque qualquer música no PC e todo mundo ouve junto, sem vídeo e com som de alta qualidade.", glyph: "\u{E8D6}" },
            StreamMode::Screen => Hero {
                title: "Compartilhar tela",
                text: "Escolha a qualidade e inicie. O som do PC e a sua câmera podem ir junto. Quem estiver na sua rede Radmin entra com o seu IP.",
                glyph: "\u{E7F4}",
            },
        }
    }
}

fn start_card(
    ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, (texts, text, stacked): (&Hero, Lines, bool), view: &mut OverviewView, actions: &mut Vec<SettingsAction>,
) {
    let live = view.live.is_some();
    let left = rect.min.x + 30.0;
    let right = rect.max.x - 30.0;
    let mut y = rect.min.y + 26.0;
    let tile = Rect::from_min_size(pos2(left, y), vec2(44.0, 44.0));
    ui.painter().rect(tile, 12.0, color(0x262EE6A6), Stroke::new(1.0, color(0x552EE6A6)), StrokeKind::Inside);
    ui.painter().label(tile.center(), Align2::CENTER_CENTER, texts.glyph, icon(19.0), color(0xFF5DF5C2));

    // Os três modos, encostados à direita (só o ícone quando não cabem).
    let modes = [(StreamMode::Screen, "\u{E7F4}", "Tela"), (StreamMode::Camera, "\u{E8B8}", "Câmera"), (StreamMode::AudioOnly, "\u{E8D6}", "Festa de música")];
    let f = font(13.0, Weight::SemiBold);
    let full: f32 = modes.iter().map(|(_, _, label)| widgets::text_width(ui, label, f.clone()) + 50.0 + 6.0).sum::<f32>() - 6.0;
    let compact = full > right - tile.max.x - 12.0;
    let widths = modes.map(|(_, _, label)| if compact { 42.0 } else { widgets::text_width(ui, label, f.clone()) + 50.0 });
    let mut x = right - widths.iter().sum::<f32>() - 12.0;
    let dim = if live { 0.5 } else { 1.0 };
    for ((mode, glyph, label), width) in modes.into_iter().zip(widths) {
        let r = Rect::from_min_size(pos2(x, tile.center().y - 17.0), vec2(width, 34.0));
        x += width + 6.0;
        let response = widgets::hit(ui, r);
        let checked = view.picked.mode == mode;
        let ink = if checked {
            gradients.fill(ui.painter(), theme, "AccentGradient", r, 17.0);
            solid(theme, "OnAccent")
        } else {
            let fill = if response.hovered() && !live { 0x2B } else { 0x1A };
            ui.painter().rect(r, 17.0, Color32::from_white_alpha(fill), Stroke::new(1.0, Color32::from_white_alpha(0x26)), StrokeKind::Inside);
            color(0xFFD9E2F5).gamma_multiply(dim)
        };
        let gx = if compact { r.center().x } else { r.min.x + 21.0 };
        ui.painter().label(pos2(gx, r.center().y), Align2::CENTER_CENTER, glyph, icon(14.0), ink);
        if !compact {
            widgets::text(ui, pos2(r.min.x + 36.0, r.center().y), Align2::LEFT_CENTER, label, f.clone(), ink);
        }
        if response.hint(label).clicked() && !live && !checked {
            view.picked.mode = mode;
            actions.push(SettingsAction::Overview(OverviewAction::Mode(mode)));
        }
    }
    y += 44.0 + 22.0;
    widgets::text(ui, pos2(left, y + 18.0), Align2::LEFT_CENTER, texts.title, font(tokens::FONT_SIZE_HERO, Weight::DisplayBold), Color32::WHITE);
    y += 36.0 + 6.0;
    let text_height = text.height();
    text.paint(ui.painter(), pos2(left, y));
    y += text_height + 22.0;

    // As listas do modo.
    let area = (right - left).min(440.0);
    let wide = ((area - 14.0) * 1.7 / 2.7).floor();
    let mut fields = ui.new_child(UiBuilder::new().id_salt("listas").max_rect(Rect::from_min_size(pos2(left, y), vec2(area, 65.0))));
    if live {
        fields.disable();
        fields.set_opacity(0.6);
    }
    let picked = &mut view.picked;
    let one = Rect::from_min_size(pos2(left, y), vec2(wide, 65.0));
    let two = Rect::from_min_size(pos2(left + wide + 14.0, y), vec2(area - wide - 14.0, 65.0));
    match picked.mode {
        StreamMode::Screen => {
            let sizes: Vec<String> = Resolution::all().iter().map(|r| format!("{} · {} × {}", r.label, r.width, r.height)).collect();
            choice(&mut fields, theme, one, ("Resolução", "geral-resolucao"), &mut picked.resolution, &sizes);
            let rates: Vec<String> = FRAME_RATES.iter().map(|fps| format!("{fps} FPS")).collect();
            choice(&mut fields, theme, two, ("FPS", "geral-fps"), &mut picked.fps, &rates);
        }
        StreamMode::Camera => {
            let none = [String::from("Nenhuma câmera encontrada")];
            let cameras: &[String] = if view.cameras.is_empty() { &none } else { &view.cameras };
            choice(&mut fields, theme, one, ("Câmera", "geral-camera"), &mut picked.camera, cameras);
            let qualities: Vec<String> = CAMERA_QUALITIES.iter().map(|q| q.2.to_owned()).collect();
            choice(&mut fields, theme, two, ("Qualidade", "geral-qualidade"), &mut picked.camera_quality, &qualities);
        }
        StreamMode::AudioOnly => {
            let labels: Vec<String> = MUSIC_BITRATES.iter().map(|kbps| music_label(*kbps)).collect();
            let r = Rect::from_min_size(one.min, vec2(area.min(270.0), 65.0));
            choice(&mut fields, theme, r, ("Qualidade do som", "geral-musica"), &mut picked.music, &labels);
        }
    }
    y += 65.0 + 18.0;

    let mut check = |ui: &Ui, at: Pos2, label: &str, value: &mut bool, tip: &str, enabled: bool| -> f32 {
        let width = 30.0 + widgets::text_width(ui, label, font(14.0, Weight::Regular));
        let r = Rect::from_min_size(at, vec2(width, 20.0));
        let response = widgets::hit(ui, r);
        check_box(ui, theme, gradients, Rect::from_min_size(at, vec2(20.0, 20.0)), *value);
        widgets::text(ui, pos2(at.x + 30.0, r.center().y), Align2::LEFT_CENTER, label, font(14.0, Weight::Regular), Color32::WHITE.gamma_multiply(if enabled { 1.0 } else { 0.6 }));
        if response.clicked() && enabled {
            *value = !*value;
        }
        if !tip.is_empty() {
            response.hint(tip);
        }
        width
    };
    if picked.mode != StreamMode::AudioOnly {
        let used = check(ui, pos2(left, y), "Compartilhar áudio do computador", &mut picked.audio, "", !live);
        if picked.mode == StreamMode::Screen {
            let at = if stacked { pos2(left, y + 26.0) } else { pos2(left + used + 24.0, y) };
            check(ui, at, "Mandar a câmera junto", &mut picked.with_camera, "Quem assiste vê a sua webcam num quadrinho no canto da tela.", true);
        }
    }

    let label = if live {
        "Abrir painel da transmissão"
    } else if picked.mode == StreamMode::AudioOnly {
        "Começar a festa"
    } else {
        "Iniciar transmissão"
    };
    let y = rect.max.y - 28.0 - 46.0;
    let width = widgets::text_width(ui, label, font(15.0, Weight::SemiBold)) + 44.0 + 28.0;
    let button = Rect::from_min_size(pos2(left, y), vec2(width, 46.0));
    if widgets::primary_button(ui, theme, gradients, button, "", 15.0).clicked() {
        actions.push(SettingsAction::Overview(OverviewAction::Start));
    }
    ui.painter().label(pos2(left + 31.0, button.center().y), Align2::CENTER_CENTER, texts.glyph, icon(17.0), solid(theme, "OnAccent"));
    widgets::text(ui, pos2(left + 50.0, button.center().y), Align2::LEFT_CENTER, label, font(15.0, Weight::SemiBold), solid(theme, "OnAccent"));
    if let Some(live) = &view.live {
        let f = font(12.0, Weight::SemiBold);
        let badge = Rect::from_min_size(pos2(button.max.x + 14.0, button.center().y - 13.0), vec2(widgets::text_width(ui, live, f.clone()) + 39.0, 26.0));
        widgets::pill(ui, badge, color(0x33FF4D8D), color(0x66FF4D8D));
        ui.painter().circle_filled(pos2(badge.min.x + 15.5, badge.center().y), 3.5, color(0xFFFF4D8D));
        widgets::text(ui, pos2(badge.min.x + 27.0, badge.center().y), Align2::LEFT_CENTER, live, f, Color32::WHITE);
    }
}

/// Uma lista com o rótulo branco, em cima da aurora.
fn choice(ui: &mut Ui, theme: &Theme, rect: Rect, (title, id): (&str, &str), value: &mut usize, options: &[String]) {
    widgets::text(ui, rect.min, Align2::LEFT_TOP, title, font(13.0, Weight::SemiBold), Color32::WHITE);
    let r = Rect::from_min_size(pos2(rect.min.x, rect.min.y + 23.0), vec2(rect.width(), tokens::CONTROL_HEIGHT));
    if let Some(index) = form::combo_glass(ui, theme, r, id, *value, options) {
        *value = index;
    }
}

/// Onde fica cada endereço recente, a partir de zero.
fn place_chips(ui: &Ui, recent: &[String], width: f32) -> Vec<(String, Rect)> {
    let (mut x, mut y) = (0.0, 0.0);
    recent
        .iter()
        .take(RECENT)
        .map(|host| {
            let w = widgets::text_width(ui, host, egui::FontId::monospace(12.5)) + 26.0;
            if x > 0.0 && x + w > width {
                (x, y) = (0.0, y + 38.0);
            }
            let r = Rect::from_min_size(pos2(x, y), vec2(w, 30.0));
            x += w + 8.0;
            (host.clone(), r)
        })
        .collect()
}

fn chip(ui: &Ui, theme: &Theme, rect: Rect, label: &str, f: egui::FontId) -> egui::Response {
    let response = widgets::hit(ui, rect);
    let fill = if response.hovered() { "SurfaceHover" } else { "SurfaceRaised" };
    ui.painter().rect(rect, rect.height() / 2.0, solid(theme, fill), Stroke::new(1.0, solid(theme, "Border")), StrokeKind::Inside);
    widgets::text(ui, rect.center(), Align2::CENTER_CENTER, label, f, solid(theme, "TextMuted"));
    response
}

fn connect_card(ui: &mut Ui, theme: &Theme, rect: Rect, about: Lines, chips: &[(String, Rect)], view: &mut OverviewView, actions: &mut Vec<SettingsAction>) {
    ui.painter().rect_filled(rect, tokens::RADIUS_XL, solid(theme, "CardGlass"));
    widgets::gradient_border(ui, theme, rect, tokens::RADIUS_XL, "CardEdge", 1.0);
    let left = rect.min.x + 27.0;
    let width = rect.width() - 54.0;
    let mut y = rect.min.y + 27.0;
    form::tile(ui, theme, Rect::from_min_size(pos2(left, y), vec2(44.0, 44.0)), Tile::Violet, "\u{E71B}", 19.0, 12.0);
    y += 64.0;
    widgets::text(ui, pos2(left, y + 15.0), Align2::LEFT_CENTER, "Conectar a uma sessão", font(tokens::FONT_SIZE_TITLE, Weight::Display), solid(theme, "Text"));
    y += 38.0;
    let height = about.height();
    about.paint(ui.painter(), pos2(left, y));
    y += height + 22.0;
    widgets::text(ui, pos2(left, y), Align2::LEFT_TOP, "IP do anfitrião", font(13.0, Weight::SemiBold), solid(theme, "Text"));
    y += 24.0;
    let field = Rect::from_min_size(pos2(left, y), vec2(width, 46.0));
    let style = BoxStyle { placeholder: "26.x.x.x", font: egui::FontId::monospace(16.0), padding: vec2(14.0, 0.0), password: false };
    let response = widgets::text_box_styled(ui, theme, field, &mut view.address, &style);
    let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    y += 58.0;
    let button = Rect::from_min_size(pos2(left, y), vec2(width, 46.0));
    if widgets::button(ui, theme, button, "Conectar  →", 15.0).clicked() || enter {
        if view.address.trim().is_empty() {
            response.request_focus();
        }
        actions.push(SettingsAction::Overview(OverviewAction::Connect(view.address.trim().to_owned())));
    }
    if chips.is_empty() {
        return;
    }
    y += 46.0 + 18.0;
    widgets::text(ui, pos2(left, y), Align2::LEFT_TOP, "Recentes", font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
    y += 25.0;
    for (host, place) in chips {
        let r = place.translate(vec2(left, y));
        if chip(ui, theme, r, host, egui::FontId::monospace(12.5)).hint(format!("Conectar em {host}")).clicked() {
            view.address.clone_from(host);
            actions.push(SettingsAction::Overview(OverviewAction::Connect(host.clone())));
        }
    }
}

fn environment(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &OverviewView, actions: &mut Vec<SettingsAction>) {
    let network = if view.network_on { Tile::Cyan } else { Tile::Amber };
    let quality = profile(&view.picked);
    let cards = [
        (Tile::Accent, "\u{E7F4}", "Monitor atual", &view.monitor, 20.0),
        (Tile::Violet, "\u{E81E}", "Perfil de qualidade", &quality, 20.0),
        (Tile::Blue, "\u{E950}", "Placa de vídeo", &view.gpu, 17.0),
        (network, "\u{E774}", "Rede Radmin", &view.network, 20.0),
    ];
    let width = ui.available_width();
    let columns = if width >= 1060.0 { 4 } else { 2 };
    let cell = (width - 16.0 * (columns - 1) as f32) / columns as f32;
    let text_width = cell - 42.0 - 60.0;
    let parts = cards.map(|(tile, glyph, caption, fact, size)| {
        let value = if fact.value.is_empty() { "—" } else { &fact.value };
        let value = Lines::new(ui, value, Wrap::left(text_width, font(size, Weight::Bold), solid(theme, "Text"), size * 1.3));
        let detail = Lines::new(ui, &fact.detail, Wrap::left(text_width, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), 17.0));
        (tile, glyph, caption, value, detail)
    });
    let extra = |i: usize| if i < 3 { 0.0 } else { view.progress.map_or(0.0, |_| 13.0) + view.network_button.map_or(0.0, |_| 40.0) };
    let heights: Vec<f32> = parts.iter().enumerate().map(|(i, part)| 17.0 + 3.0 + part.3.height() + 2.0 + part.4.height() + extra(i)).collect();
    let height = heights.iter().copied().fold(65.0, f32::max) + 42.0;
    let rows = 4usize.div_ceil(columns);
    let (grid, _) = ui.allocate_exact_size(vec2(width, rows as f32 * (height + 16.0) - 16.0), Sense::hover());
    for (i, (tile, glyph, caption, value, detail)) in parts.into_iter().enumerate() {
        let at = grid.min + vec2((i % columns) as f32 * (cell + 16.0), (i / columns) as f32 * (height + 16.0));
        let r = Rect::from_min_size(at, vec2(cell, height));
        ui.painter().rect_filled(r, tokens::RADIUS_XL, solid(theme, "CardGlass"));
        widgets::gradient_border(ui, theme, r, tokens::RADIUS_XL, "CardEdge", 1.0);
        form::tile(ui, theme, Rect::from_center_size(pos2(r.min.x + 43.0, r.center().y), Vec2::splat(44.0)), tile, glyph, 19.0, 12.0);
        let x = r.min.x + 81.0;
        let mut y = r.center().y - heights[i] / 2.0;
        widgets::text(ui, pos2(x, y), Align2::LEFT_TOP, caption, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
        y += 20.0;
        let value_height = value.height();
        value.paint(ui.painter(), pos2(x, y));
        if i == 2 && !view.gpu_tip.is_empty() {
            ui.interact(Rect::from_min_size(pos2(x, y), vec2(text_width, value_height)), ui.scope_id().with("placa"), Sense::hover()).hint(&view.gpu_tip);
        }
        y += value_height + 2.0;
        let detail_height = detail.height();
        detail.paint(ui.painter(), pos2(x, y));
        y += detail_height;
        if i < 3 {
            continue;
        }
        if let Some(progress) = view.progress {
            form::progress_bar(ui, theme, gradients, Rect::from_min_size(pos2(x, y + 8.0), vec2(text_width, 5.0)), progress as f32, solid(theme, "SurfaceSunken"));
            y += 13.0;
        }
        if let Some(label) = view.network_button {
            let f = font(12.5, Weight::Medium);
            let w = (widgets::text_width(ui, label, f.clone()) + 26.0).min(text_width);
            if chip(ui, theme, Rect::from_min_size(pos2(x, y + 10.0), vec2(w, 30.0)), label, f).clicked() {
                actions.push(SettingsAction::Overview(OverviewAction::Radmin));
            }
        }
    }
}

/// O cartão "Perfil de qualidade" do que está escolhido.
fn profile(picked: &Picked) -> Fact {
    match picked.mode {
        StreamMode::AudioOnly => {
            let kbps = MUSIC_BITRATES[picked.music.min(MUSIC_BITRATES.len() - 1)];
            Fact { value: "Música".into(), detail: format!("Opus estéreo · {kbps} kbps") }
        }
        StreamMode::Camera => {
            let (label, fps, _) = CAMERA_QUALITIES[picked.camera_quality.min(CAMERA_QUALITIES.len() - 1)];
            let size = Resolution::from_label(Some(label));
            Fact { value: tier_label(&size, fps).into(), detail: format!("Câmera · {} × {} · {fps} FPS", size.width, size.height) }
        }
        StreamMode::Screen => {
            let sizes = Resolution::all();
            let size = &sizes[picked.resolution.min(sizes.len() - 1)];
            let fps = FRAME_RATES[picked.fps.min(FRAME_RATES.len() - 1)];
            Fact { value: tier_label(size, fps).into(), detail: format!("{} × {} · até {fps} FPS", size.width, size.height) }
        }
    }
}
