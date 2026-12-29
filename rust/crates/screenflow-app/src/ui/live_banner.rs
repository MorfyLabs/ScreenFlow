//! "Você está transmitindo", com o Parar.

use crate::ui::fonts::{font, Weight};
use crate::theme::Theme;
use crate::ui::widgets::solid;
use crate::ui::paint::Gradients;
use crate::ui::widgets;
use egui::{pos2, vec2, Rect, Stroke, Ui};

/// Devolve se pediram para parar.
pub fn show(ui: &mut Ui, theme: &Theme, _gradients: &mut Gradients, area: Rect) -> bool {
    let danger = solid(theme, "Danger");
    ui.painter().rect(area, 10.0, danger.gamma_multiply(0.18), Stroke::new(1.0, danger), egui::StrokeKind::Inside);
    ui.painter().circle_filled(pos2(area.min.x + 14.0, area.center().y), 4.5, danger);
    let stop = Rect::from_min_size(pos2(area.max.x - 58.0, area.center().y - 13.0), vec2(52.0, 26.0));
    widgets::text_trimmed(ui, pos2(area.min.x + 26.0, area.center().y - 8.0), "Transmitindo", font(12.5, Weight::SemiBold), solid(theme, "Text"), stop.min.x - area.min.x - 30.0);
    widgets::button(ui, theme, stop, "Parar", 12.0).clicked()
}
