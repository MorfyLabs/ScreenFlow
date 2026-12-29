//! Os menus das setinhas do seu cartão: o aparelho, o perfil de entrada, o volume e o atalho das configurações.

use crate::pages::settings::Device;
use crate::ui::fonts::{font, icon, Weight};
use crate::theme::Theme;
use crate::ui::widgets::solid;
use crate::ui::form;
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, glyph};
use egui::{pos2, vec2, Align2, Rect, Sense, Stroke, Ui};

const WIDTH: f32 = 280.0;

#[derive(Clone, Debug, Default)]
pub struct DeviceMenu {
    pub open: bool,
    /// A setinha do microfone (senão, a do fone).
    pub microphone: bool,
    pub devices: Vec<Device>,
    pub current: Option<String>,
    pub noise: bool,
    /// O ganho do microfone em dB, ou o volume da voz em %.
    pub volume: f64,
    /// A lista aberta: 1 os aparelhos, 2 os perfis.
    expanded: u8,
    button: Option<Rect>,
    opened_pass: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DeviceMenuAction {
    Device(Option<String>),
    Noise(bool),
    Volume(f64),
    Mixer,
    VoiceSettings,
}

impl DeviceMenu {
    /// Abre em cima da setinha, ou fecha se ela já tinha aberto este.
    pub fn toggle(&mut self, ctx: &egui::Context, button: Rect, microphone: bool) -> bool {
        self.open = !(self.open && self.microphone == microphone);
        (self.microphone, self.button, self.expanded, self.opened_pass) = (microphone, Some(button), 0, ctx.cumulative_pass_nr());
        self.open
    }
}

/// Uma linha clicável: o título, um texto menor embaixo e uma marca à direita.
fn line(ui: &mut Ui, theme: &Theme, title: &str, detail: &str, mark: &str) -> bool {
    let height = if detail.is_empty() { 32.0 } else { 46.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let response = widgets::hit(ui, rect);
    if response.hovered() {
        ui.painter().rect_filled(rect, 7.0, solid(theme, "SurfaceHover"));
    }
    let y = if detail.is_empty() { rect.center().y - 9.0 } else { rect.min.y + 6.0 };
    let width = rect.width() - 36.0;
    widgets::text_trimmed(ui, pos2(rect.min.x + 10.0, y), title, font(13.5, Weight::SemiBold), solid(theme, "Text"), width);
    if !detail.is_empty() {
        widgets::text_trimmed(ui, pos2(rect.min.x + 10.0, y + 19.0), detail, font(11.5, Weight::Regular), solid(theme, "TextSubtle"), width);
    }
    widgets::text(ui, pos2(rect.max.x - 10.0, rect.center().y), Align2::RIGHT_CENTER, mark, icon(10.0), solid(theme, "TextMuted"));
    response.clicked()
}

fn divider(ui: &mut Ui, theme: &Theme) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 13.0), Sense::hover());
    widgets::divider(ui, theme, Rect::from_min_size(pos2(rect.min.x + 4.0, rect.center().y), vec2(rect.width() - 8.0, 1.0)));
}

pub fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, menu: &mut DeviceMenu) -> Vec<DeviceMenuAction> {
    let mut actions = Vec::new();
    let Some(button) = menu.button.filter(|_| menu.open) else { return actions };
    let screen = ui.ctx().content_rect();
    let at = pos2((button.center().x - WIDTH / 2.0).clamp(screen.min.x + 8.0, (screen.max.x - WIDTH - 8.0).max(8.0)), button.min.y - 8.0);
    let area = egui::Area::new(egui::Id::unique("menu-aparelhos")).order(egui::Order::Foreground).fade_in(false).pivot(Align2::LEFT_BOTTOM).fixed_pos(at).show(ui.ctx(), |ui| {
        egui::Frame::new().fill(solid(theme, "SurfaceRaised")).stroke(Stroke::new(1.0, solid(theme, "BorderStrong"))).corner_radius(10).inner_margin(8).show(ui, |ui| {
            ui.set_width(WIDTH - 16.0);
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let chosen = menu.devices.iter().find(|d| Some(&d.id) == menu.current.as_ref()).map_or("Padrão do Windows", |d| d.name.as_str()).to_owned();
            let title = if menu.microphone { "Dispositivo de entrada" } else { "Dispositivo de saída" };
            if line(ui, theme, title, &chosen, glyph::CHEVRON_DOWN) {
                menu.expanded = if menu.expanded == 1 { 0 } else { 1 };
            }
            if menu.expanded == 1 {
                let windows = std::iter::once((None, "Padrão do Windows".to_owned()));
                for (id, name) in windows.chain(menu.devices.iter().map(|d| (Some(d.id.clone()), d.name.clone()))) {
                    if line(ui, theme, &name, "", if id == menu.current { glyph::CHECK } else { "" }) {
                        menu.current.clone_from(&id);
                        menu.expanded = 0;
                        actions.push(DeviceMenuAction::Device(id));
                    }
                }
            }
            if menu.microphone {
                let profile = if menu.noise { "Supressão de ruído" } else { "Sem filtro" };
                if line(ui, theme, "Perfil de entrada", profile, glyph::CHEVRON_DOWN) {
                    menu.expanded = if menu.expanded == 2 { 0 } else { 2 };
                }
                if menu.expanded == 2 {
                    for (name, noise) in [("Supressão de ruído", true), ("Sem filtro", false)] {
                        if line(ui, theme, name, "", if noise == menu.noise { glyph::CHECK } else { "" }) {
                            (menu.noise, menu.expanded) = (noise, 0);
                            actions.push(DeviceMenuAction::Noise(noise));
                        }
                    }
                }
            }
            divider(ui, theme);
            let (title, range, value) = if menu.microphone {
                ("Volume de entrada", (-12.0, 24.0, 1.0), crate::pages::settings::gain_text(menu.volume))
            } else {
                ("Volume de saída", (0.0, 100.0, 1.0), format!("{:.0}%", menu.volume))
            };
            form::value_row(ui, theme, title, &value);
            let slider = form::slider(ui, theme, gradients, &mut menu.volume, range, 0.0);
            // Grava quando solta (ou no clique), não a cada pixel.
            if slider.drag_stopped() || slider.clicked() {
                actions.push(DeviceMenuAction::Volume(menu.volume));
            }
            divider(ui, theme);
            if !menu.microphone && line(ui, theme, "Mixer: voz, transmissões e sons", "", "") {
                actions.push(DeviceMenuAction::Mixer);
            }
            if line(ui, theme, "Configurações de voz", "", "") {
                actions.push(DeviceMenuAction::VoiceSettings);
            }
        });
    });
    // A própria setinha não conta como fora: é ela que fecha.
    let on_button = ui.input(|i| i.pointer.interact_pos()).is_some_and(|at| button.contains(at));
    let outside = ui.input(|i| i.pointer.any_click()) && !on_button && !area.response.contains_pointer() && ui.ctx().cumulative_pass_nr() != menu.opened_pass;
    let leaving = actions.iter().any(|a| matches!(a, DeviceMenuAction::Mixer | DeviceMenuAction::VoiceSettings));
    if outside || leaving || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        menu.open = false;
    }
    actions
}
