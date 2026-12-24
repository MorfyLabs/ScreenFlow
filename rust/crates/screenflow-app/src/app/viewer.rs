//! A imagem do chat em tela cheia (`ChatImageViewerWindow`): zoom na roda do mouse, arrastar, a anterior e a próxima do
//! mesmo canal, copiar e salvar.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use super::App;
use super::chat::Shown;
use super::windows::Window;
use crate::pages::chat::gif_frame;
use crate::pictures;
use crate::theme::{Theme, tokens};
use crate::ui::fonts::{Weight, font};
use crate::ui::paint::{Gradients, color};
use crate::ui::widgets::{self, glyph, solid};
use egui::{Align2, Color32, ColorImage, Context, CursorIcon, Key, Modifiers, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2};
use std::sync::{Arc, Mutex};

const STEP: f32 = 1.18;
const MAX_ZOOM: f32 = 8.0;
/// Quanto uma imagem pequena cresce para aparecer inteira na tela.
const MAX_GROWTH: f32 = 3.0;
const HEADER: f32 = 64.0;
const FOOTER: f32 = 88.0;

/// De onde vem a imagem.
#[derive(Clone)]
pub(super) enum Source {
    Chat(Shown),
    /// A foto de uma pessoa (o arquivo dela).
    Photo(String),
}

impl Source {
    fn bytes(&self, app: &App) -> Option<Vec<u8>> {
        match self {
            Source::Chat(shown) => app.image_bytes(shown),
            Source::Photo(file) => app.photo_bytes(file),
        }
    }
}

pub(super) struct Item {
    pub id: String,
    pub source: Source,
    /// O arquivo do GIF, para ele aparecer animado.
    pub gif: Option<String>,
    /// "Ana · 21/12/2026 20:05".
    pub author: String,
    pub caption: String,
}

enum Load {
    Waiting,
    Ready(TextureHandle),
    Missing,
}

pub(super) struct Viewer {
    items: Vec<Item>,
    index: usize,
    /// A imagem que está abrindo e o que já abriu (por outra thread).
    load: Arc<Mutex<(usize, Load)>>,
    asked: Option<usize>,
    zoom: f32,
    pan: Vec2,
}

enum Do {
    Close,
    Go(i32),
    Copy,
    Save,
}

impl Viewer {
    pub(super) fn new(items: Vec<Item>, index: usize) -> Self {
        Self { items, index, load: Arc::new(Mutex::new((index, Load::Waiting))), asked: None, zoom: 1.0, pan: Vec2::ZERO }
    }

    fn open(&mut self, app: &App) {
        if self.asked == Some(self.index) {
            return;
        }
        self.asked = Some(self.index);
        (self.zoom, self.pan) = (1.0, Vec2::ZERO);
        let (index, shared) = (self.index, self.load.clone());
        *lock(&shared) = (index, Load::Waiting);
        let data = self.items[index].source.bytes(app);
        app.jobs.run(
            "imagem no visualizador",
            move || data.and_then(|data| pictures::decode(&data, 0)),
            move |_, ctx, image| {
                let mut load = lock(&shared);
                if load.0 == index {
                    load.1 = image.map_or(Load::Missing, |image| {
                        let size = [image.width() as usize, image.height() as usize];
                        let options = TextureOptions { minification: egui::TextureFilter::Linear, ..TextureOptions::LINEAR };
                        Load::Ready(ctx.load_texture("visualizador", ColorImage::from_rgba_unmultiplied(size, image.as_raw()), options))
                    });
                }
                ctx.request_repaint();
            },
        );
    }

    fn set_zoom(&mut self, value: f32, anchor: Vec2) {
        let next = value.clamp(1.0, MAX_ZOOM);
        // O ponto da imagem embaixo do ponteiro continua embaixo dele.
        self.pan = anchor - (anchor - self.pan) * (next / self.zoom);
        self.zoom = next;
    }

    /// A imagem (de `size`) na área: arrastar não deixa a borda dela entrar na tela.
    fn place(&mut self, area: Rect, size: Vec2) -> Rect {
        let fit = (area.width() / size.x).min(area.height() / size.y).min(MAX_GROWTH);
        let shown = size * fit * self.zoom;
        let limit = ((shown - area.size()) / 2.0).max(Vec2::ZERO);
        self.pan = self.pan.clamp(-limit, limit);
        Rect::from_center_size(area.center() + self.pan, shown)
    }

    fn keys(&mut self, ui: &Ui) -> Option<Do> {
        let pressed = |modifiers, key| ui.input_mut(|i| i.consume_key(modifiers, key));
        if ui.input(|i| i.events.iter().any(|event| matches!(event, egui::Event::Copy))) {
            return Some(Do::Copy);
        }
        if pressed(Modifiers::COMMAND, Key::S) {
            return Some(Do::Save);
        }
        for (key, act) in [(Key::Escape, Do::Close), (Key::ArrowLeft, Do::Go(-1)), (Key::ArrowRight, Do::Go(1))] {
            if pressed(Modifiers::NONE, key) {
                return Some(act);
            }
        }
        if pressed(Modifiers::NONE, Key::Plus) || pressed(Modifiers::SHIFT, Key::Plus) || pressed(Modifiers::NONE, Key::Equals) {
            self.set_zoom(self.zoom * STEP, Vec2::ZERO);
        } else if pressed(Modifiers::NONE, Key::Minus) {
            self.set_zoom(self.zoom / STEP, Vec2::ZERO);
        }
        None
    }

    fn draw(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients) -> Option<Do> {
        let screen = ui.ctx().content_rect();
        let mut act = self.keys(ui);
        ui.painter().rect_filled(screen, 0.0, color(0xF2000000));
        let header = Rect::from_min_size(screen.min, vec2(screen.width(), HEADER));
        let footer = Rect::from_min_max(pos2(screen.min.x, screen.max.y - FOOTER), screen.max);
        let area = Rect::from_min_max(header.left_bottom(), footer.right_top());
        if self.picture(ui, gradients, area) {
            act = Some(Do::Close);
        }

        for (rect, edge) in [(header, header.max.y - 1.0), (footer, footer.min.y)] {
            ui.painter().rect_filled(rect, 0.0, solid(theme, "Surface"));
            ui.painter().rect_filled(Rect::from_min_size(pos2(rect.min.x, edge), vec2(rect.width(), 1.0)), 0.0, solid(theme, "Border"));
        }
        let caption = font(tokens::FONT_SIZE_CAPTION, Weight::Regular);
        let count = self.items.len();
        let photo = matches!(self.items[self.index].source, Source::Photo(_));
        let position = match (photo, count) {
            (true, _) => "Foto do perfil".to_owned(),
            (_, 1) => "Imagem desta conversa".into(),
            _ => format!("{} de {count} imagens desta conversa", self.index + 1),
        };
        widgets::text(ui, header.min + vec2(22.0, 12.0), Align2::LEFT_TOP, if photo { "Foto" } else { "Imagem do chat" }, font(17.0, Weight::SemiBold), solid(theme, "Text"));
        widgets::text(ui, header.min + vec2(22.0, 35.0), Align2::LEFT_TOP, &position, caption.clone(), solid(theme, "TextSubtle"));
        let close = Rect::from_center_size(pos2(header.max.x - 22.0 - 18.0, header.center().y), vec2(36.0, 36.0));
        if widgets::icon_button(ui, theme, close, glyph::CLOSE, 14.0, "Fechar (Esc)").clicked() {
            act = Some(Do::Close);
        }
        if count > 1 {
            for (label, by, x, tip) in [("‹", -1, area.min.x + 18.0, "Imagem anterior (←)"), ("›", 1, area.max.x - 18.0 - 52.0, "Próxima imagem (→)")] {
                let rect = Rect::from_min_size(pos2(x, area.center().y - 36.0), vec2(52.0, 72.0));
                let enabled = if by < 0 { self.index > 0 } else { self.index + 1 < count };
                if ui.add_enabled_ui(enabled, |ui| arrow(ui, theme, rect, label, tip)).inner {
                    act = Some(Do::Go(by));
                }
            }
        }
        // Os botões, da direita para a esquerda.
        let mut right = footer.max.x - 20.0;
        let cy = footer.center().y;
        let mut slot = |w: f32| {
            right -= w;
            let rect = Rect::from_min_size(pos2(right, cy - 18.0), vec2(w, 36.0));
            right -= 6.0;
            rect
        };
        let save = slot(widgets::button_width(ui, "Salvar", 14.0, 16.0));
        if widgets::primary_button(ui, theme, gradients, save, "Salvar", 14.0).hint("Salvar imagem (Ctrl+S)").clicked() {
            act = Some(Do::Save);
        }
        let copy = slot(widgets::button_width(ui, "Copiar", 14.0, 12.0));
        if widgets::ghost_button(ui, theme, copy, "Copiar", 14.0).hint("Copiar imagem (Ctrl+C)").clicked() {
            act = Some(Do::Copy);
        }
        let fit = slot(widgets::button_width(ui, "Ajustar", 14.0, 12.0));
        if widgets::ghost_button(ui, theme, fit, "Ajustar", 14.0).hint("Ajustar à janela").clicked() {
            (self.zoom, self.pan) = (1.0, Vec2::ZERO);
        }
        let plus = slot(36.0);
        if widgets::ghost_button(ui, theme, plus, "+", 18.0).hint("Aumentar zoom").clicked() {
            self.set_zoom(self.zoom * STEP, Vec2::ZERO);
        }
        let label = slot(48.0);
        widgets::text(ui, label.center(), Align2::CENTER_CENTER, &format!("{:.0}%", self.zoom * 100.0), font(14.0, Weight::Regular), solid(theme, "Text"));
        let minus = slot(36.0);
        if widgets::ghost_button(ui, theme, minus, "−", 20.0).hint("Diminuir zoom").clicked() {
            self.set_zoom(self.zoom / STEP, Vec2::ZERO);
        }
        let item = &self.items[self.index];
        let room = minus.min.x - 14.0 - footer.min.x - 20.0;
        let top = if item.caption.is_empty() { cy - 9.5 } else { cy - 19.0 };
        widgets::text_trimmed(ui, pos2(footer.min.x + 20.0, top), &item.author, font(14.0, Weight::SemiBold), solid(theme, "Text"), room);
        if !item.caption.is_empty() {
            widgets::text_trimmed(ui, pos2(footer.min.x + 20.0, cy + 3.0), &item.caption.replace('\n', " "), caption, solid(theme, "TextSubtle"), room);
        }
        act
    }

    /// Verdadeiro: a pessoa clicou fora da imagem (fecha, como no Discord).
    fn picture(&mut self, ui: &mut Ui, gradients: &mut Gradients, area: Rect) -> bool {
        let response = ui.interact(area, ui.scope_id().with("imagem"), Sense::click_and_drag());
        let load = self.load.clone();
        let load = lock(&load);
        let gif = self.items[self.index].gif.clone().and_then(|share| gif_frame(ui, gradients, &share));
        let (texture, size) = match (gif, &load.1) {
            (Some(frame), _) => frame,
            (_, Load::Ready(texture)) => (texture.id(), texture.resolution_vec2()),
            (_, Load::Waiting) => return false,
            (_, Load::Missing) => {
                let white = Color32::WHITE;
                widgets::text(ui, area.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, "Imagem indisponível", font(18.0, Weight::SemiBold), white);
                let text = "Ela pode ter sido removida do histórico guardado.";
                widgets::text(ui, area.center() + vec2(0.0, 14.0), Align2::CENTER_CENTER, text, font(12.0, Weight::Regular), white.gamma_multiply(0.7));
                return response.clicked();
            }
        };
        if let Some(pointer) = response.hover_pos() {
            let wheel = ui.input(|i| i.smooth_scroll_delta().y);
            if wheel != 0.0 {
                self.set_zoom(self.zoom * STEP.powf(wheel / 50.0), pointer - area.center());
            }
        }
        if response.double_clicked() {
            (self.zoom, self.pan) = (1.0, Vec2::ZERO);
        } else if self.zoom > 1.01 && response.dragged() {
            self.pan += response.drag_delta();
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if self.zoom > 1.01 && response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        // Uma imagem pequena cresce, mas não a ponto de virar um borrão.
        let rect = self.place(area, size);
        let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        ui.painter().with_clip_rect(area).image(texture, rect, uv, Color32::WHITE);
        response.clicked() && response.interact_pointer_pos().is_some_and(|at| !rect.contains(at))
    }
}

fn arrow(ui: &mut Ui, theme: &Theme, rect: Rect, label: &str, tip: &str) -> bool {
    let response = widgets::hit(ui, rect).hint(tip);
    let (fill, border) = if response.hovered() { (color(0xE31D2945), solid(theme, "Accent")) } else { (color(0xB30B1224), color(0x55FFFFFF)) };
    ui.painter().rect(rect, 14.0, fill, Stroke::new(1.0, border), egui::StrokeKind::Inside);
    ui.painter().label(rect.center() - vec2(0.0, 3.0), Align2::CENTER_CENTER, label, font(36.0, Weight::Regular), Color32::WHITE);
    response.clicked()
}

fn lock(load: &Mutex<(usize, Load)>) -> std::sync::MutexGuard<'_, (usize, Load)> {
    load.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Window for Viewer {
    fn show(&mut self, app: &mut App, ui: &mut Ui, _: &Context) -> bool {
        self.open(app);
        let screen = ui.ctx().content_rect();
        let act = app.shell.overlay(ui, |ui, theme, gradients| {
            egui::Area::new(egui::Id::unique("visualizador")).order(egui::Order::Foreground).fade_in(false).fixed_pos(screen.min).show(ui.ctx(), |ui| {
                ui.allocate_exact_size(screen.size(), Sense::click());
                self.draw(ui, theme, gradients)
            })
        });
        match act.inner {
            Some(Do::Close) => return false,
            Some(Do::Go(by)) => self.index = self.index.saturating_add_signed(by as isize).min(self.items.len() - 1),
            Some(act) => {
                let item = &self.items[self.index];
                let gif = item.gif.as_ref().filter(|_| matches!(act, Do::Save)).and_then(|share| app.gif_bytes(share));
                if let Some(data) = gif.or_else(|| item.source.bytes(app)) {
                    if matches!(act, Do::Copy) { app.copy_image(&data) } else { app.save_image(data) }
                }
            }
            None => {}
        }
        true
    }
}
