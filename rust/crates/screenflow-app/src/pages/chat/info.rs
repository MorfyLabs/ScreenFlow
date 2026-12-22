//! A lista que abre embaixo do topo da conversa: o resultado da busca, as fixadas, os tópicos e as respostas.

use super::ChatAction;
use crate::model::{ChatView, InfoItem};
use crate::theme::{Theme, tokens};
use crate::ui::fonts::{Weight, font};
use crate::ui::widgets::{self, Lines, Wrap, solid};
use egui::{Align2, Color32, Key, Modifiers, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

const WIDTH: f32 = 420.0;
const LIST_MAX: f32 = 360.0;
const ITEM: f32 = 7.0 + 19.0 + 2.0 + 16.0 + 7.0;

pub(super) fn show(ui: &mut Ui, theme: &Theme, card: Rect, chat: &mut ChatView, actions: &mut Vec<ChatAction>) {
    let Some(panel) = &chat.info else { return };
    let width = WIDTH.min(card.width() - 28.0);
    let hint = Lines::new(ui, &panel.hint, Wrap::left(width - 32.0, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"), 17.0));
    let head = 13.0 + 19.0 + 2.0 + hint.height() + 8.0;
    let list = (panel.items.len() as f32 * (ITEM + 2.0) + 8.0).min(LIST_MAX);
    let rect = Rect::from_min_size(pos2(card.max.x - 14.0 - width, card.min.y + 48.0 + 8.0), vec2(width, head + list));
    let mut closed = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    let mut chosen = None;
    egui::Area::new(egui::Id::unique("lista-da-conversa")).order(egui::Order::Middle).fade_in(false).fixed_pos(rect.min).show(ui.ctx(), |ui| {
        ui.allocate_exact_size(rect.size(), Sense::click());
        let painter = ui.painter().clone();
        painter.add(egui::Shape::Rect(egui::epaint::RectShape::filled(rect.translate(vec2(0.0, 6.0)), 14.0, Color32::from_black_alpha(100)).with_blur_width(28.0)));
        painter.rect(rect, 14.0, solid(theme, "SurfaceRaised"), Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);
        widgets::text(ui, rect.min + vec2(16.0, 13.0), Align2::LEFT_TOP, &panel.title, font(14.0, Weight::SemiBold), solid(theme, "Text"));
        hint.paint(&painter, rect.min + vec2(16.0, 34.0));
        let area = Rect::from_min_max(pos2(rect.min.x + 6.0, rect.min.y + head), pos2(rect.max.x - 6.0, rect.max.y));
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ui.set_clip_rect(area);
            widgets::scroll(ui, "itens").show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                for item in &panel.items {
                    if self::item(ui, theme, area.width(), item) {
                        chosen = Some(item.id.clone());
                    }
                }
            });
        });
    });
    // Um clique fora fecha (menos na busca, enquanto a pessoa escreve nela).
    let outside = ui.input(|i| i.pointer.any_pressed() && i.pointer.latest_pos().is_some_and(|p| !rect.contains(p)));
    closed |= outside && !panel.search;
    if let Some(id) = chosen {
        actions.push(ChatAction::GoTo(id));
        closed = true;
    }
    if closed {
        chat.info = None;
    }
}

fn item(ui: &mut Ui, theme: &Theme, width: f32, item: &InfoItem) -> bool {
    let (slot, response) = ui.allocate_exact_size(vec2(width, ITEM + 2.0), Sense::click());
    let rect = slot.shrink2(vec2(0.0, 1.0));
    if response.hovered() {
        ui.painter().rect_filled(rect, 9.0, solid(theme, "SurfaceHover"));
    }
    let (left, right, y) = (rect.min.x + 10.0, rect.max.x - 10.0, rect.min.y + 7.0 + 9.5);
    let small = font(11.0, Weight::Regular);
    let time = widgets::text(ui, pos2(right, y), Align2::RIGHT_CENTER, &item.time_text, small.clone(), solid(theme, "TextSubtle"));
    let channel = widgets::text(ui, pos2(time.min.x - 10.0, y), Align2::RIGHT_CENTER, &item.channel, small, solid(theme, "AccentText"));
    widgets::text_trimmed(ui, pos2(left, y - 9.5), &item.author, font(14.0, Weight::SemiBold), solid(theme, "Text"), channel.min.x - 10.0 - left);
    widgets::text_trimmed(ui, pos2(left, y + 11.5), &item.snippet, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"), right - left);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
