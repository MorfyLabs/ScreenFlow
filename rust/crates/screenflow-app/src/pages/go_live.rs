//! A janela antes de entrar ao vivo (`GoLiveDialog.cs`): a tela ou janela com as miniaturas (ou a câmera, ou o app da
//! festa), o som e a qualidade.

use crate::i18n::PainterTr as _;
use super::transmit::{Choice, choice_card};
use crate::theme::Theme;
use crate::ui::dialog::{self, Head};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form::{self, Tile};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, glyph, solid};
use egui::epaint::RectShape;
use egui::{Align2, Color32, Rect, Sense, Shape, TextureHandle, Ui, Vec2, pos2, vec2};
use screenflow_media::stream_mode::StreamMode;

const TILE: f32 = 214.0;
/// O tamanho da miniatura na tela (a captura é feita com o dobro).
pub const THUMB: (i32, i32) = (190, 107);

pub struct Source {
    pub window: bool,
    pub name: String,
    pub detail: String,
    pub picture: Option<TextureHandle>,
}

#[derive(Default)]
pub struct GoLiveView {
    pub mode: StreamMode,
    pub windows_tab: bool,
    pub sources: Vec<Source>,
    pub source: Option<usize>,
    pub sound: Choice,
    pub resolutions: Choice,
    pub frame_rates: Choice,
    pub cameras: Choice,
    pub camera_qualities: Choice,
    /// A lista das câmeras já chegou e tem alguma.
    pub has_camera: bool,
    pub problem: Option<&'static str>,
    /// A senha para assistir (nada: o campo não aparece).
    pub password: Option<String>,
    /// Mandar a câmera junto da tela (nada: a opção não aparece).
    pub camera_with: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoLiveAction {
    Source(usize),
    /// O som foi escolhido por você (daí em diante o app não sugere mais).
    Sound(usize),
    Start,
    Cancel,
}

fn section(ui: &mut Ui, theme: &Theme, text: &str, top: f32) {
    ui.add_space(top);
    form::label(ui, theme, text);
}

/// Uma lista com a largura dada.
fn combo(ui: &mut Ui, theme: &Theme, id: &str, choice: &mut Choice, width: f32) -> bool {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
    let rect = Rect::from_min_size(row.min, vec2(width.min(row.width()), 42.0));
    let picked = form::combo_at(ui, theme, rect, id, choice.selected, &choice.options);
    if let Some(i) = picked {
        choice.selected = i;
    }
    picked.is_some()
}

pub fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut GoLiveView) -> Option<GoLiveAction> {
    let (title, message, g, tile, confirm) = match view.mode {
        StreamMode::Camera => ("Transmitir a câmera", "Escolha a câmera e o som. Ninguém vê nada antes de você clicar em Ao vivo.", "\u{E8B8}", Tile::Cyan, "Ao vivo"),
        StreamMode::AudioOnly => ("Começar uma festa de música", "Escolha o que toca. Ninguém ouve nada antes de você começar.", glyph::MUSIC, Tile::Amber, "Começar a festa"),
        StreamMode::Screen => {
            ("Transmitir a tela", "Escolha a tela ou a janela, o som e a qualidade. Ninguém vê nada antes de você clicar em Ao vivo.", glyph::SCREEN, Tile::Pink, "Ao vivo")
        }
    };
    let width = if view.mode == StreamMode::Screen { 740.0 } else { 540.0 };
    let head = Head { tile, glyph: g, title, message, confirm, cancel: "Cancelar", width };
    let mut action = None;
    let answer = dialog::window(ui, theme, gradients, &head, true, |ui, gradients| match view.mode {
        StreamMode::Screen => {
            sources(ui, theme, gradients, view, &mut action);
            section(ui, theme, "Som", 18.0);
            if combo(ui, theme, "ao-vivo-som", &mut view.sound, f32::INFINITY) {
                action = Some(GoLiveAction::Sound(view.sound.selected));
            }
            section(ui, theme, "Qualidade", 18.0);
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
            let left = Rect::from_min_size(row.min, vec2(220.0, 42.0));
            if let Some(i) = form::combo_at(ui, theme, left, "ao-vivo-resolucao", view.resolutions.selected, &view.resolutions.options) {
                view.resolutions.selected = i;
            }
            let right = Rect::from_min_size(pos2(left.max.x + 10.0, row.min.y), vec2(120.0, 42.0));
            if let Some(i) = form::combo_at(ui, theme, right, "ao-vivo-fps", view.frame_rates.selected, &view.frame_rates.options) {
                view.frame_rates.selected = i;
            }
            if let Some(with) = &mut view.camera_with {
                ui.add_space(14.0);
                form::switch(ui, theme, gradients, with, "Mandar a câmera junto", 0.0);
            }
            if let Some(password) = &mut view.password {
                section(ui, theme, "Senha para assistir (opcional, 8 letras ou mais é melhor)", 18.0);
                form::text_field(ui, theme, password, "Sem senha", 0.0);
            }
        }
        StreamMode::Camera => {
            section(ui, theme, "Câmera", 0.0);
            combo(ui, theme, "ao-vivo-camera", &mut view.cameras, f32::INFINITY);
            section(ui, theme, "Qualidade", 18.0);
            combo(ui, theme, "ao-vivo-camera-qualidade", &mut view.camera_qualities, 260.0);
            section(ui, theme, "Som", 18.0);
            if combo(ui, theme, "ao-vivo-som", &mut view.sound, f32::INFINITY) {
                action = Some(GoLiveAction::Sound(view.sound.selected));
            }
        }
        StreamMode::AudioOnly => {
            section(ui, theme, "O que toca na festa", 0.0);
            if combo(ui, theme, "ao-vivo-som", &mut view.sound, f32::INFINITY) {
                action = Some(GoLiveAction::Sound(view.sound.selected));
            }
            ui.add_space(8.0);
            form::caption(ui, theme, "Escolha só o app da música para notificações, jogos e o resto do PC ficarem de fora. Dá para trocar com a festa no ar.", 0.0);
        }
    });
    match answer {
        Some(false) => Some(GoLiveAction::Cancel),
        Some(true) if view.mode == StreamMode::Screen && view.source.is_none() => {
            view.problem = Some("Escolha uma tela ou uma janela.");
            None
        }
        Some(true) if view.mode == StreamMode::Camera && !view.has_camera => None,
        Some(true) => Some(GoLiveAction::Start),
        None => action,
    }
}

fn sources(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut GoLiveView, action: &mut Option<GoLiveAction>) {
    let windows = view.sources.iter().filter(|s| s.window).count();
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let mut x = row.min.x;
    let label = if windows > 0 { format!("Janelas ({windows})") } else { "Janelas".into() };
    for (text, tab) in [("Telas", false), (label.as_str(), true)] {
        let w = widgets::button_width(ui, text, 13.5, 16.0);
        let rect = Rect::from_min_size(pos2(x, row.min.y), vec2(w, 34.0));
        if widgets::segment(ui, theme, rect, text, view.windows_tab == tab).clicked() {
            view.windows_tab = tab;
        }
        x += w + 6.0;
    }
    ui.add_space(12.0);
    let shown: Vec<usize> = (0..view.sources.len()).filter(|i| view.sources[*i].window == view.windows_tab).collect();
    let empty = (view.windows_tab && windows == 0).then_some("Nenhuma janela aberta para transmitir.").or(view.problem);
    let columns = (((ui.available_width() + 10.0) / (TILE + 10.0)) as usize).max(1);
    let tile_h = 12.0 + THUMB.1 as f32 + 8.0 + 17.0 + 2.0 + 16.0 + 12.0;
    let rows = shown.len().div_ceil(columns);
    let full = rows as f32 * (tile_h + 10.0);
    let area = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), full.min(320.0)));
    ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
        widgets::scroll(ui, ("ao-vivo-fontes", view.windows_tab)).max_height(area.height()).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let (grid, _) = ui.allocate_exact_size(vec2(area.width(), full), Sense::hover());
            for (place, i) in shown.into_iter().enumerate() {
                let at = grid.min + vec2((place % columns) as f32 * (TILE + 10.0), (place / columns) as f32 * (tile_h + 10.0));
                let rect = Rect::from_min_size(at, vec2(TILE, tile_h));
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let source = &view.sources[i];
                let checked = view.source == Some(i);
                let response = widgets::hit(ui, rect);
                let frame = Rect::from_min_size(rect.min + vec2(12.0, 12.0), vec2(THUMB.0 as f32, THUMB.1 as f32));
                // O visto fica por cima da miniatura.
                choice_card(ui, theme, gradients, rect, false, response.hovered() || checked, 14.0);
                ui.painter().rect_filled(frame, 6.0, solid(theme, "Background"));
                match &source.picture {
                    Some(texture) => {
                        let size = texture.resolution_vec2();
                        let scale = (frame.width() / size.x).min(frame.height() / size.y);
                        let picture = Rect::from_center_size(frame.center(), size * scale);
                        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                        ui.painter().add(Shape::Rect(RectShape::filled(picture, 6.0, Color32::WHITE).with_texture(texture.id(), uv)));
                    }
                    None => {
                        let g = if source.window { "\u{E737}" } else { glyph::SCREEN };
                        ui.painter().label(frame.center(), Align2::CENTER_CENTER, g, icon(22.0), solid(theme, "Text").gamma_multiply(0.35));
                    }
                }
                if checked {
                    widgets::gradient_border(ui, theme, rect, crate::theme::tokens::RADIUS_LG, "BrandGradient", 2.0);
                    let check = Rect::from_min_size(pos2(rect.max.x - 36.0, rect.min.y + 14.0), vec2(22.0, 22.0));
                    gradients.fill(ui.painter(), theme, "AccentGradient", check, 11.0);
                    ui.painter().label(check.center(), Align2::CENTER_CENTER, glyph::CHECK, icon(11.0), solid(theme, "OnAccent"));
                }
                let x = rect.min.x + 14.0;
                widgets::raw_trimmed(ui, pos2(x, frame.max.y + 8.0), &source.name, font(12.5, Weight::SemiBold), solid(theme, "Text"), TILE - 28.0);
                widgets::text(ui, pos2(x, frame.max.y + 27.0), Align2::LEFT_TOP, &source.detail, font(11.5, Weight::Regular), solid(theme, "TextSubtle"));
                if response.on_hover_text(source.name.as_str()).clicked() {
                    view.problem = None;
                    *action = Some(GoLiveAction::Source(i));
                }
            }
        });
    });
    if let Some(text) = empty {
        ui.add_space(6.0);
        form::paragraph(ui, text, font(14.0, Weight::Regular), solid(theme, "TextMuted"), 21.0);
    }
}
