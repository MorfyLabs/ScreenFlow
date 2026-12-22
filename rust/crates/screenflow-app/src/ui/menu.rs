//! O menu do botão direito e dos botões (`ContextMenu` e `MenuItem` de `Controls.xaml`): um cartão com o ícone, o texto e,
//! à direita, o visto do que está escolhido.

use super::fonts::{Weight, font, icon};
use super::widgets::{self, glyph, solid};
use crate::theme::Theme;
use egui::{Align2, Color32, Key, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};

const ROW: f32 = 36.0;
const PADDING: f32 = 7.0;
const MIN_WIDTH: f32 = 250.0;
const SEPARATOR: f32 = 11.0;
const TITLE: f32 = 32.0;

#[derive(Clone, Debug)]
pub enum Entry {
    Item { text: String, glyph: &'static str, danger: bool, enabled: bool, checked: bool },
    /// Um título, que não é clicável.
    Title(String),
    Separator,
}

#[derive(Clone, Debug)]
pub struct Menu {
    at: Pos2,
    entries: Vec<Entry>,
    opened: u64,
}

impl Menu {
    /// Um menu no ponteiro (ou no meio da janela, sem ponteiro).
    pub fn at_pointer(ctx: &egui::Context, entries: Vec<Entry>) -> Self {
        let at = ctx.pointer_latest_pos().unwrap_or_else(|| ctx.content_rect().center());
        Self { at: at + vec2(10.0, 6.0), entries, opened: ctx.cumulative_pass_nr() }
    }

    /// Desenha por cima de tudo. `Some(None)`: fechou sem escolher; `Some(Some(i))`: a linha escolhida.
    pub fn show(&self, ui: &mut Ui, theme: &Theme) -> Option<Option<usize>> {
        let f = font(13.5, Weight::Regular);
        let text_width = self.entries.iter().map(|entry| match entry {
            Entry::Item { text, .. } => widgets::text_width(ui, text, f.clone()) + 28.0 + 2.0 + 18.0 + 12.0 + 20.0,
            Entry::Title(text) => widgets::text_width(ui, text, font(13.5, Weight::SemiBold)) + 24.0,
            Entry::Separator => 0.0,
        });
        let width = (text_width.fold(0.0, f32::max) + 2.0 * PADDING).clamp(MIN_WIDTH, 460.0);
        let height = 2.0 * PADDING
            + self
                .entries
                .iter()
                .map(|entry| match entry {
                    Entry::Item { .. } => ROW,
                    Entry::Title(_) => TITLE,
                    Entry::Separator => SEPARATOR,
                })
                .sum::<f32>();
        let screen = ui.ctx().content_rect().shrink(8.0);
        let shown = height.min(screen.height());
        let at = pos2(self.at.x.min(screen.max.x - width).max(screen.min.x), self.at.y.min(screen.max.y - shown).max(screen.min.y));
        let card = Rect::from_min_size(at, vec2(width, shown));
        let fresh = ui.ctx().cumulative_pass_nr() <= self.opened + 1;
        let mut answer = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)).then_some(None);
        egui::Area::new(egui::Id::unique("menu")).order(egui::Order::Foreground).fade_in(false).fixed_pos(ui.ctx().content_rect().min).show(ui.ctx(), |ui| {
            // Um clique fora só fecha o menu: não chega ao que está embaixo.
            let (_, outside) = ui.allocate_exact_size(ui.ctx().content_rect().size(), Sense::click());
            if !fresh && ui.input(|i| i.pointer.any_pressed()) && !outside.interact_pointer_pos().or(ui.ctx().pointer_latest_pos()).is_some_and(|p| card.contains(p)) {
                answer = Some(None);
            }
            let painter = ui.painter().clone();
            painter.add(egui::Shape::Rect(egui::epaint::RectShape::filled(card.translate(vec2(0.0, 6.0)), 12.0, Color32::from_black_alpha(102)).with_blur_width(22.0)));
            painter.rect(card, 12.0, solid(theme, "SurfaceRaised"), Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);
            let inner = card.shrink(PADDING);
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                ui.set_clip_rect(card);
                widgets::scroll(ui, "menu-linhas").show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                    for (index, entry) in self.entries.iter().enumerate() {
                        match entry {
                            Entry::Separator => {
                                let (slot, _) = ui.allocate_exact_size(vec2(inner.width(), SEPARATOR), Sense::hover());
                                widgets::divider(ui, theme, Rect::from_min_size(slot.min + vec2(8.0, 5.0), vec2(slot.width() - 16.0, 1.0)));
                            }
                            Entry::Title(text) => {
                                let (slot, _) = ui.allocate_exact_size(vec2(inner.width(), TITLE), Sense::hover());
                                widgets::text_trimmed(ui, slot.min + vec2(12.0, 7.0), text, font(13.5, Weight::SemiBold), solid(theme, "Text"), slot.width() - 24.0);
                            }
                            Entry::Item { text, glyph: mark, danger, enabled, checked } => {
                                let (slot, response) = ui.allocate_exact_size(vec2(inner.width(), ROW), if *enabled { Sense::click() } else { Sense::hover() });
                                let hot = *enabled && response.hovered();
                                if hot {
                                    ui.painter().rect_filled(slot, 8.0, solid(theme, "SurfaceHover"));
                                }
                                let fade = if *enabled { 1.0 } else { 0.45 };
                                let ink = solid(theme, if *danger { "Danger" } else { "Text" }).gamma_multiply(fade);
                                let mark_ink = if *danger { ink } else { solid(theme, if hot { "Text" } else { "TextMuted" }).gamma_multiply(fade) };
                                let cy = slot.center().y;
                                if !mark.is_empty() {
                                    widgets::text(ui, pos2(slot.min.x + 10.0, cy), Align2::LEFT_CENTER, mark, icon(14.0), mark_ink);
                                }
                                let x = slot.min.x + 10.0 + 28.0 + 2.0;
                                widgets::text_trimmed(ui, pos2(x, cy - 9.0), text, f.clone(), ink, slot.max.x - 28.0 - x);
                                if *checked {
                                    widgets::text(ui, pos2(slot.max.x - 10.0, cy), Align2::RIGHT_CENTER, glyph::CHECK, icon(12.0), solid(theme, "AccentText"));
                                }
                                if response.clicked() {
                                    answer = Some(Some(index));
                                }
                            }
                        }
                    }
                });
            });
        });
        answer
    }
}
