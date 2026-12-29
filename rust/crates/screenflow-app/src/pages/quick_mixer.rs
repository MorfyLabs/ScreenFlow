//! O mixer rápido (`MixerPopup` de `MainWindow.xaml`), aberto pelo botão do mixer embaixo da coluna: os três volumes
//! compactos e "Mais opções de som", que abre as Configurações de voz.

use crate::i18n::tr;
use crate::theme::Theme;
use crate::ui::fonts::{Weight, font};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, solid};
use egui::{Align2, Color32, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use screenflow_settings::settings::AudioMixerSettings;

pub const WIDTH: f32 = 360.0;

/// O que foi pedido no mixer rápido.
#[derive(Clone, Debug, PartialEq)]
pub enum QuickMixerAction {
    /// Um volume mudou: vale e grava na hora.
    Changed(AudioMixerSettings),
    /// "Mais opções de som": as Configurações de voz.
    More,
}

/// O estado do mixer rápido.
#[derive(Clone, Debug, Default)]
pub struct QuickMixer {
    /// O botão que abriu.
    button: Option<Rect>,
    pub open: bool,
    /// O canto de cima à esquerda do cartão.
    pub at: Pos2,
    /// Os volumes mostrados (copiados das configurações ao abrir).
    pub mixer: AudioMixerSettings,
    opened_pass: u64,
}

impl QuickMixer {
    /// Abre (ou fecha) à direita do botão, com os volumes de agora.
    pub fn toggle(&mut self, ctx: &egui::Context, button: Rect, current: &AudioMixerSettings) {
        self.open = !self.open;
        self.button = Some(button);
        self.at = pos2(button.max.x + 14.0 + 14.0, button.min.y - 150.0 + 4.0);
        self.mixer = current.clone();
        self.opened_pass = ctx.cumulative_pass_nr();
    }
}

/// A altura do cartão (as três linhas compactas, o título e a nota em duas linhas).
const HEIGHT: f32 = 14.0 + 21.0 + 12.0 + 3.0 * 42.0 + 2.0 * 10.0 + 6.0 + 2.0 * 17.0 + 6.0 + 8.0;

/// Desenha o mixer (se aberto) por cima de tudo.
pub fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, panel: &mut QuickMixer) -> Vec<QuickMixerAction> {
    let mut actions = Vec::new();
    if !panel.open {
        return actions;
    }
    let screen = ui.ctx().content_rect();
    let at = pos2(panel.at.x, panel.at.y.clamp(screen.min.y + 8.0, (screen.max.y - HEIGHT - 20.0).max(8.0)));
    let area = egui::Area::new(egui::Id::unique("mixer-rapido")).order(egui::Order::Foreground).fade_in(false).fixed_pos(at).show(ui.ctx(), |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let (card, _) = ui.allocate_exact_size(vec2(WIDTH, HEIGHT), Sense::click());
        let painter = ui.painter().clone();
        painter.add(egui::Shape::Rect(egui::epaint::RectShape::filled(card.translate(vec2(0.0, 8.0)), 18.0, Color32::from_black_alpha(115)).with_blur_width(32.0)));
        painter.rect(card, 18.0, solid(theme, "SurfaceRaised"), Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);
        let inner = Rect::from_min_max(card.min + vec2(18.0, 14.0), card.max - vec2(18.0, 8.0));
        widgets::text(ui, inner.min, Align2::LEFT_TOP, "Mixer", font(15.5, Weight::SemiBold), solid(theme, "Text"));
        if widgets::link(ui, theme, pos2(inner.max.x, inner.min.y + 3.0), Align2::RIGHT_TOP, "Mais opções de som", font(12.5, Weight::SemiBold)).clicked() {
            actions.push(QuickMixerAction::More);
        }
        let rows = Rect::from_min_max(pos2(inner.min.x, inner.min.y + 21.0 + 12.0), inner.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(rows), |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            if crate::ui::mixer::rows(ui, theme, gradients, &mut panel.mixer, true) {
                actions.push(QuickMixerAction::Changed(panel.mixer.clone()));
            }
            ui.add_space(6.0);
            let note = ui.fonts_mut(|f| f.layout(tr("Só o som do ScreenFlow: os mesmos volumes aparecem no misturador do Windows.").into_owned(), font(12.0, Weight::Regular), solid(theme, "TextSubtle"), rows.width()));
            let (slot, _) = ui.allocate_exact_size(vec2(rows.width(), note.size().y), Sense::hover());
            ui.painter().galley(slot.min, note, Color32::PLACEHOLDER);
        });
    });
    let pass = ui.ctx().cumulative_pass_nr();
    // O próprio botão não conta como fora: é ele que fecha (senão fechava aqui e reabria em seguida).
    let on_button = ui.input(|i| i.pointer.interact_pos()).is_some_and(|at| panel.button.is_some_and(|b| b.contains(at)));
    let clicked_outside = ui.input(|i| i.pointer.any_click()) && !on_button && !area.response.contains_pointer() && pass != panel.opened_pass;
    if clicked_outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) || actions.contains(&QuickMixerAction::More) {
        panel.open = false;
    }
    actions
}
