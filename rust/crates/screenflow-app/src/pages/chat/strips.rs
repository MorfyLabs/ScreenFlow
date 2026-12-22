//! O que aparece entre as mensagens e a caixa de escrever: avisos, enquetes e o que está pronto para mandar.

use super::ChatAction;
use crate::model::{ChatView, KeyBanner};
use crate::theme::Theme;
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, Lines, Wrap, solid};
use egui::{Align2, Pos2, Rect, Stroke, Ui, pos2, vec2};

/// O espaço embaixo de cada faixa.
const GAP: f32 = 10.0;

/// A altura de tudo, com o espaço embaixo de cada faixa.
pub(super) fn height(ui: &Ui, theme: &Theme, width: f32, chat: &ChatView) -> f32 {
    chat.banner.as_ref().map_or(0.0, |banner| KeyStrip::new(ui, theme, width, banner).height() + GAP)
}

pub(super) fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, at: Pos2, width: f32, chat: &mut ChatView, actions: &mut Vec<ChatAction>) {
    if let Some(banner) = &chat.banner {
        let strip = KeyStrip::new(ui, theme, width, banner);
        let rect = Rect::from_min_size(at, vec2(width, strip.height()));
        strip.show(ui, theme, gradients, rect, actions);
    }
}

/// O cartão de uma faixa (`InsetCard`).
pub(super) fn card(ui: &Ui, theme: &Theme, rect: Rect, border: &str) {
    ui.painter().rect(rect, 12.0, solid(theme, "SurfaceSunken"), Stroke::new(1.0, solid(theme, border)), egui::StrokeKind::Inside);
}

struct KeyStrip {
    title: Lines,
    text: Lines,
}

impl KeyStrip {
    fn new(ui: &Ui, theme: &Theme, width: f32, banner: &KeyBanner) -> Self {
        let inner = width - 28.0 - 28.0;
        Self {
            title: Lines::new(ui, &banner.title, Wrap::left(inner, font(14.0, Weight::SemiBold), solid(theme, "Text"), 19.0)),
            text: Lines::new(ui, &banner.text, Wrap::left(inner, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), 17.0)),
        }
    }

    fn height(&self) -> f32 {
        12.0 + self.title.height() + 3.0 + self.text.height() + 10.0 + 32.0 + 12.0
    }

    fn show(self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, actions: &mut Vec<ChatAction>) {
        card(ui, theme, rect, "AmberSoft");
        let top = rect.min + vec2(14.0, 12.0);
        ui.painter().text(top + vec2(0.0, 1.0), Align2::LEFT_TOP, "\u{E7BA}", icon(16.0), solid(theme, "Amber"));
        let x = top.x + 28.0;
        let (title, text) = (self.title.height(), self.text.height());
        self.title.paint(ui.painter(), pos2(x, top.y));
        self.text.paint(ui.painter(), pos2(x, top.y + title + 3.0));
        let y = top.y + title + 3.0 + text + 10.0;
        let accept = Rect::from_min_size(pos2(x, y), vec2(widgets::button_width(ui, "Aceitar a chave nova", 12.5, 12.0), 32.0));
        let keep = Rect::from_min_size(pos2(accept.max.x + 8.0, y), vec2(widgets::button_width(ui, "Manter a antiga", 12.5, 12.0), 32.0));
        if widgets::primary_button(ui, theme, gradients, accept, "Aceitar a chave nova", 12.5).clicked() {
            actions.push(ChatAction::AcceptKey);
        }
        if widgets::button(ui, theme, keep, "Manter a antiga", 12.5).clicked() {
            actions.push(ChatAction::KeepKey);
        }
    }
}
