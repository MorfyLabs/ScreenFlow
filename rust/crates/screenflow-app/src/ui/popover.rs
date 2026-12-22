//! Um cartão que abre junto do que foi clicado e fecha ao clicar fora (o `Popup` da versão em C#).

use super::paint::Gradients;
use super::widgets::solid;
use crate::theme::Theme;
use egui::{Color32, Key, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};

/// Onde o cartão fica em relação ao ponto.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// O canto de cima, à esquerda, no ponto.
    Below,
    /// O canto de baixo, à esquerda, no ponto.
    Above,
}

#[derive(Clone, Copy, Debug)]
pub struct Popover {
    pub at: Pos2,
    pub side: Side,
    pub width: f32,
    pub padding: f32,
    opened: u64,
    height: f32,
}

impl Popover {
    pub fn new(ctx: &egui::Context, at: Pos2, side: Side, width: f32, padding: f32) -> Self {
        Self { at, side, width, padding, opened: ctx.cumulative_pass_nr(), height: 0.0 }
    }

    pub fn at_pointer(ctx: &egui::Context, width: f32, padding: f32) -> Self {
        let at = ctx.pointer_latest_pos().unwrap_or_else(|| ctx.content_rect().center());
        Self::new(ctx, at + vec2(8.0, 6.0), Side::Below, width, padding)
    }

    /// Desenha o cartão com o que `body` puser nele. Devolve se fechou (um clique fora ou Esc).
    pub fn show(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, body: impl FnOnce(&mut Ui, &mut Gradients)) -> bool {
        let screen = ui.ctx().content_rect();
        let room = screen.shrink(8.0);
        let known = self.height > 0.0;
        let height = if known { self.height } else { 300.0 }.min(room.height());
        let y = if self.side == Side::Above { self.at.y - height } else { self.at.y };
        let at = pos2(self.at.x.min(room.max.x - self.width).max(room.min.x), y.min(room.max.y - height).max(room.min.y));
        let card = Rect::from_min_size(at, vec2(self.width, height));
        let fresh = ui.ctx().cumulative_pass_nr() <= self.opened + 1;
        let mut closed = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        let padding = self.padding;
        let measured = egui::Area::new(egui::Id::unique("cartao-aberto")).order(egui::Order::Foreground).fade_in(false).fixed_pos(screen.min).show(ui.ctx(), |ui| {
            // Um clique fora só fecha o cartão: não chega ao que está embaixo.
            ui.allocate_exact_size(screen.size(), Sense::click());
            if !fresh && ui.input(|i| i.pointer.any_pressed()) && !ui.ctx().pointer_latest_pos().is_some_and(|p| card.contains(p)) {
                closed = true;
            }
            if !known {
                ui.set_opacity(0.0);
                ui.ctx().request_repaint();
            }
            let painter = ui.painter().clone();
            painter.add(egui::Shape::Rect(egui::epaint::RectShape::filled(card.translate(vec2(0.0, 8.0)), 18.0, Color32::from_black_alpha(115)).with_blur_width(32.0)));
            painter.rect(card, 18.0, solid(theme, "SurfaceRaised"), Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);
            let inner = Rect::from_min_size(card.min + vec2(padding, padding), vec2(card.width() - 2.0 * padding, f32::INFINITY));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
            child.spacing_mut().item_spacing = egui::Vec2::ZERO;
            child.set_width(inner.width());
            body(&mut child, gradients);
            child.min_rect().height() + 2.0 * padding
        });
        if (measured.inner - self.height).abs() > 0.5 {
            self.height = measured.inner;
            ui.ctx().request_repaint();
        }
        closed
    }
}
