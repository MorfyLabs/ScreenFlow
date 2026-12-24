//! As janelas de pergunta por cima da tela (`Dialogs.cs`): o bloco colorido, o título, o texto, às vezes um campo, e os
//! botões. Enter confirma, Esc cancela.

use crate::i18n::PainterTr as _;
use super::fonts::{Weight, font};
use super::form::{self, Tile};
use super::paint::Gradients;
use super::widgets::{self, BoxStyle, Lines, Wrap, glyph, solid};
use crate::theme::Theme;
use egui::epaint::RectShape;
use egui::{Align2, Color32, Key, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};

const WIDTH: f32 = 470.0;

/// O que se escreve na janela.
#[derive(Clone, Debug, Default)]
pub struct Field {
    pub text: String,
    pub hint: String,
    /// Bolinhas no lugar das letras (o PIN e as senhas).
    pub password: bool,
    pub max: usize,
    /// O que deu errado da última vez, embaixo do campo.
    pub problem: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Dialog {
    pub tile: Tile,
    pub glyph: &'static str,
    pub title: String,
    pub message: String,
    pub field: Option<Field>,
    pub confirm: String,
    /// Vazio: só o botão de confirmar.
    pub cancel: String,
    pub danger: bool,
}

impl Dialog {
    /// Uma pergunta simples (`ConfirmDialog`).
    pub fn confirm(title: impl Into<String>, message: impl Into<String>, confirm: &str, danger: bool) -> Self {
        let (tile, glyph) = if danger { (Tile::Pink, "\u{E7BA}") } else { (Tile::Violet, "\u{E946}") };
        Dialog { tile, glyph, title: title.into(), message: message.into(), field: None, confirm: confirm.into(), cancel: "Cancelar".into(), danger }
    }

    /// Desenha por cima de tudo. `Some(None)`: cancelou; `Some(Some(texto))`: confirmou, com o que foi escrito.
    pub fn show(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients) -> Option<Option<String>> {
        let screen = ui.ctx().content_rect();
        let (enter, escape) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
        let mut answer = escape.then_some(None);
        egui::Area::new(egui::Id::unique("pergunta")).order(egui::Order::Foreground).fade_in(false).fixed_pos(screen.min).show(ui.ctx(), |ui| {
            // O fundo escurecido segura os cliques da tela de baixo.
            ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(150));
            let title = Lines::new(ui, &self.title, Wrap::left(WIDTH - 56.0 - 60.0 - 40.0, font(19.0, Weight::SemiBold), solid(theme, "Text"), 25.0));
            let message = Lines::new(ui, &self.message, Wrap::left(WIDTH - 56.0 - 60.0, font(14.0, Weight::Regular), solid(theme, "TextMuted"), 21.0));
            let problem = self.field.as_ref().and_then(|f| f.problem.as_ref()).map(|text| {
                Lines::new(ui, text, Wrap::left(WIDTH - 56.0 - 60.0, font(12.0, Weight::Regular), solid(theme, "Danger"), 17.0))
            });
            let head = (9.0 + title.height()).max(44.0);
            let field_h = if self.field.is_some() { 16.0 + 44.0 + problem.as_ref().map_or(0.0, |p| 8.0 + p.height()) } else { 0.0 };
            let height = 24.0 + head + 6.0 + message.height() + field_h + 24.0 + 42.0 + 26.0;
            let card = Rect::from_center_size(screen.center(), vec2(WIDTH, height));
            let painter = ui.painter().clone();
            painter.add(Shape::Rect(RectShape::filled(card.translate(vec2(0.0, 10.0)), 18.0, Color32::from_black_alpha(140)).with_blur_width(40.0)));
            painter.rect(card, 18.0, solid(theme, "Surface"), Stroke::new(1.0, solid(theme, "BorderStrong")), StrokeKind::Inside);
            let inner = Rect::from_min_max(card.min + vec2(28.0, 24.0), card.max - vec2(28.0, 26.0));
            form::tile(ui, theme, Rect::from_min_size(inner.min, vec2(44.0, 44.0)), self.tile, self.glyph, 19.0, 12.0);
            title.paint(&painter, inner.min + vec2(60.0, 9.0));
            let close = Rect::from_min_size(pos2(inner.max.x - 32.0, inner.min.y), vec2(32.0, 32.0));
            if widgets::icon_button(ui, theme, close, glyph::CLOSE, 11.0, "Fechar").clicked() {
                answer = Some(None);
            }
            let mut y = inner.min.y + head + 6.0;
            let message_h = message.height();
            message.paint(&painter, pos2(inner.min.x + 60.0, y));
            y += message_h;
            if let Some(field) = &mut self.field {
                y += 16.0;
                let rect = Rect::from_min_max(pos2(inner.min.x + 60.0, y), pos2(inner.max.x, y + 44.0));
                let style = BoxStyle { placeholder: &field.hint, font: font(15.0, Weight::Regular), padding: vec2(14.0, 0.0), password: field.password };
                let response = widgets::text_box_styled(ui, theme, rect, &mut field.text, &style);
                if !response.has_focus() && ui.memory(|m| m.focused().is_none()) {
                    response.request_focus();
                }
                if field.max > 0 && field.text.chars().count() > field.max {
                    field.text = field.text.chars().take(field.max).collect();
                }
                if let Some(problem) = problem {
                    problem.paint(&painter, pos2(rect.min.x, rect.max.y + 8.0));
                }
            }
            let confirm_w = widgets::button_width(ui, &self.confirm, 14.0, 20.0).max(120.0);
            let yes = Rect::from_min_size(pos2(inner.max.x - confirm_w, inner.max.y - 42.0), vec2(confirm_w, 42.0));
            let clicked = if self.danger { danger_button(ui, theme, yes, &self.confirm) } else { widgets::primary_button(ui, theme, gradients, yes, &self.confirm, 14.0).clicked() };
            if clicked || enter {
                answer = Some(Some(self.field.as_ref().map(|f| f.text.clone()).unwrap_or_default()));
            }
            if !self.cancel.is_empty() {
                let width = widgets::button_width(ui, &self.cancel, 14.0, 20.0).max(110.0);
                let no = Rect::from_min_size(pos2(yes.min.x - 10.0 - width, yes.min.y), vec2(width, 42.0));
                if widgets::button(ui, theme, no, &self.cancel, 14.0).clicked() {
                    answer = Some(None);
                }
            }
        });
        answer
    }
}

/// O botão vermelho (`DangerButton`).
pub fn danger_button(ui: &mut Ui, theme: &Theme, rect: Rect, label: &str) -> bool {
    let response = widgets::hit(ui, rect);
    ui.painter().rect_filled(rect, 10.0, solid(theme, "DangerSoft"));
    if response.hovered() {
        ui.painter().rect_stroke(rect, 10.0, Stroke::new(1.0, solid(theme, "Danger")), StrokeKind::Inside);
    }
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, label, font(14.0, Weight::SemiBold), solid(theme, "Danger"));
    response.clicked()
}

/// O topo e os botões de uma janela com conteúdo próprio ([`window`]).
pub struct Head<'a> {
    pub tile: Tile,
    pub glyph: &'a str,
    pub title: &'a str,
    pub message: &'a str,
    /// Vazio: só o botão de fechar.
    pub confirm: &'a str,
    pub cancel: &'a str,
    pub width: f32,
}

/// Uma janela por cima da tela com o conteúdo que `body` desenhar (rola quando não cabe). `Some(true)`: confirmou;
/// `Some(false)`: fechou. A altura é a do conteúdo no quadro anterior.
pub fn window(
    ui: &mut Ui,
    theme: &Theme,
    gradients: &mut Gradients,
    head: &Head,
    enabled: bool,
    body: impl FnOnce(&mut Ui, &mut Gradients),
) -> Option<bool> {
    let screen = ui.ctx().content_rect();
    let id = egui::Id::unique(("janela", head.title));
    let known: Option<f32> = ui.data(|d| d.get_temp(id));
    let mut answer = None;
    let width = head.width.min(screen.width() - 32.0);
    egui::Area::new(id).order(egui::Order::Foreground).fade_in(false).fixed_pos(screen.min).show(ui.ctx(), |ui| {
        ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
        ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(150));
        if known.is_none() {
            // O primeiro quadro só mede.
            ui.set_opacity(0.0);
            ui.ctx().request_repaint();
        }
        let title = Lines::new(ui, head.title, Wrap::left(width - 56.0 - 100.0, font(19.0, Weight::SemiBold), solid(theme, "Text"), 25.0));
        let message = Lines::new(ui, head.message, Wrap::left(width - 56.0 - 60.0, font(14.0, Weight::Regular), solid(theme, "TextMuted"), 21.0));
        let top_h = (9.0 + title.height() + 6.0 + message.height()).max(44.0);
        let fixed = 24.0 + top_h + 18.0 + 20.0 + 42.0 + 26.0;
        let content = known.unwrap_or(200.0);
        let shown = content.min((screen.height() - 40.0 - fixed).max(120.0));
        let card = Rect::from_center_size(screen.center(), vec2(width, fixed + shown));
        let painter = ui.painter().clone();
        painter.add(Shape::Rect(RectShape::filled(card.translate(vec2(0.0, 10.0)), 18.0, Color32::from_black_alpha(140)).with_blur_width(40.0)));
        painter.rect(card, 18.0, solid(theme, "Surface"), Stroke::new(1.0, solid(theme, "BorderStrong")), StrokeKind::Inside);
        let inner = Rect::from_min_max(card.min + vec2(28.0, 24.0), card.max - vec2(28.0, 26.0));
        form::tile(ui, theme, Rect::from_min_size(inner.min, vec2(44.0, 44.0)), head.tile, head.glyph, 19.0, 12.0);
        let title_h = title.height();
        title.paint(&painter, inner.min + vec2(60.0, 9.0));
        message.paint(&painter, inner.min + vec2(60.0, 9.0 + title_h + 6.0));
        let close = Rect::from_min_size(pos2(inner.max.x - 32.0, inner.min.y), vec2(32.0, 32.0));
        if widgets::icon_button(ui, theme, close, glyph::CLOSE, 11.0, "Fechar").clicked() {
            answer = Some(false);
        }
        // Uma folga dos lados, para as bordas dos campos não serem cortadas pela rolagem.
        let area = Rect::from_min_size(pos2(inner.min.x - 6.0, inner.min.y + top_h + 18.0), vec2(inner.width() + 12.0, shown));
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            widgets::scroll(ui, "conteudo").max_height(shown).show(ui, |ui| {
                let at = ui.cursor().min;
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(at + vec2(6.0, 0.0), vec2(inner.width(), f32::INFINITY))));
                child.spacing_mut().item_spacing = egui::Vec2::ZERO;
                child.set_width(inner.width());
                body(&mut child, gradients);
                let used = child.min_rect().height();
                ui.allocate_exact_size(vec2(area.width(), used), Sense::hover());
                if known.is_none_or(|k| (k - used).abs() > 0.5) {
                    ui.data_mut(|d| d.insert_temp(id, used));
                    ui.ctx().request_repaint();
                }
            });
        });
        let mut right = inner.max.x;
        if !head.confirm.is_empty() {
            let w = widgets::button_width(ui, head.confirm, 14.0, 20.0).max(120.0);
            let rect = Rect::from_min_size(pos2(right - w, inner.max.y - 42.0), vec2(w, 42.0));
            ui.add_enabled_ui(enabled, |ui| {
                if widgets::primary_button(ui, theme, gradients, rect, head.confirm, 14.0).clicked() {
                    answer = Some(true);
                }
            });
            right = rect.min.x - 10.0;
        }
        if !head.cancel.is_empty() {
            let w = widgets::button_width(ui, head.cancel, 14.0, 20.0).max(110.0);
            let rect = Rect::from_min_size(pos2(right - w, inner.max.y - 42.0), vec2(w, 42.0));
            if widgets::button(ui, theme, rect, head.cancel, 14.0).clicked() {
                answer = Some(false);
            }
        }
    });
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        answer = Some(false);
    }
    if answer.is_some() {
        ui.data_mut(|d| d.remove_temp::<f32>(id));
    }
    answer
}
