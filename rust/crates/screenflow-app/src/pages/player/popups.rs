//! As caixas que abrem em cima da barra do player: a qualidade da transmissão e os apps que saem do som.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use crate::theme::Theme;
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form;
use crate::ui::paint::{Gradients, color};
use crate::ui::widgets::{self, Lines, Wrap, solid};
use egui::epaint::RectShape;
use egui::{Align2, Color32, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use screenflow_protocol::control::{AudioApps, RemoteState};
use std::collections::BTreeSet;

const WIDTH: f32 = 372.0;

/// Desenha a caixa em cima da barra; devolve onde ela ficou e o que `body` respondeu.
fn card(ui: &Ui, theme: &Theme, bar: Rect, title: &str, text: &str, body: impl FnOnce(&mut Ui) -> bool) -> (Rect, bool) {
    let id = ui.scope_id().with("caixa do player");
    let area = egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fade_in(false)
        .pivot(Align2::CENTER_BOTTOM)
        .fixed_pos(pos2(bar.center().x, bar.min.y - 8.0))
        .show(ui.ctx(), |ui| {
            let background = ui.painter().add(Shape::Noop);
            let shade = ui.painter().add(Shape::Noop);
            let inner = egui::Frame::NONE.inner_margin(egui::Margin { left: 18, right: 18, top: 14, bottom: 16 }).show(ui, |ui| {
                ui.set_width(WIDTH - 36.0);
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                let (r, _) = ui.allocate_exact_size(vec2(WIDTH - 36.0, 21.0), Sense::hover());
                widgets::text(ui, r.min, Align2::LEFT_TOP, title, font(15.5, Weight::SemiBold), solid(theme, "Text"));
                ui.add_space(4.0);
                form::caption(ui, theme, text, 12.0);
                body(ui)
            });
            let rect = inner.response.rect;
            ui.painter().set(background, Shape::Rect(RectShape::filled(rect.translate(vec2(0.0, 8.0)), 18.0, Color32::from_black_alpha(140)).with_blur_width(28.0)));
            ui.painter().set(shade, RectShape::new(rect, 18.0, color(0xFA101932), Stroke::new(1.0, color(0x33FFFFFF)), StrokeKind::Inside));
            inner.inner
        });
    (area.response.rect, area.inner)
}

/// Os botões de escolher um; devolve o clicado.
fn chips(ui: &mut Ui, theme: &Theme, labels: &[String], chosen: Option<usize>) -> Option<usize> {
    let width = ui.available_width();
    let (mut x, mut y) = (0.0, 0.0);
    let mut places = Vec::with_capacity(labels.len());
    for label in labels {
        let w = widgets::text_width(ui, label, font(13.0, Weight::SemiBold)) + 28.0;
        if x > 0.0 && x + w > width {
            (x, y) = (0.0, y + 38.0);
        }
        places.push(Rect::from_min_size(pos2(x, y), vec2(w, 32.0)));
        x += w + 6.0;
    }
    let (area, _) = ui.allocate_exact_size(vec2(width, y + 38.0), Sense::hover());
    let mut picked = None;
    for (i, (label, place)) in labels.iter().zip(places).enumerate() {
        let r = place.translate(area.min.to_vec2());
        let response = widgets::hit(ui, r);
        let (fill, border, ink) = if chosen == Some(i) {
            (solid(theme, "AccentSoft"), solid(theme, "AccentBorder"), solid(theme, "AccentText"))
        } else if response.hovered() {
            (color(0x26FFFFFF), color(0x26FFFFFF), solid(theme, "Text"))
        } else {
            (color(0x14FFFFFF), color(0x26FFFFFF), solid(theme, "TextMuted"))
        };
        ui.painter().rect(r, 16.0, fill, Stroke::new(1.0, border), StrokeKind::Inside);
        ui.painter().label(r.center(), Align2::CENTER_CENTER, label, font(13.0, Weight::SemiBold), ink);
        if response.clicked() {
            picked = Some(i);
        }
    }
    picked
}

/// "Aplicar" à direita e o aviso à esquerda.
fn footer(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, note: &str) -> bool {
    ui.add_space(14.0);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let button = Rect::from_min_max(pos2(row.max.x - 94.0, row.min.y), row.max);
    if !note.is_empty() {
        let lines = Lines::new(ui, note, Wrap::left(button.min.x - row.min.x - 12.0, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), 17.0));
        let height = lines.height();
        lines.paint(ui.painter(), pos2(row.min.x, row.center().y - height / 2.0));
    }
    widgets::primary_button(ui, theme, gradients, button, "Aplicar", 14.0).clicked()
}

/// A qualidade escolhida na caixa.
pub struct Quality {
    resolution: Option<usize>,
    fps: Option<usize>,
    camera: Option<usize>,
    fixed: bool,
    /// As opções no momento em que a caixa abriu.
    state: RemoteState,
    pub note: &'static str,
}

impl Quality {
    pub fn new(state: &RemoteState) -> Self {
        Quality {
            resolution: state.resolutions.iter().position(|r| *r == state.resolution),
            fps: state.frame_rates.iter().position(|f| *f == state.fps),
            camera: state.camera_qualities.iter().position(|q| q.resolution == state.resolution && q.fps == state.fps),
            fixed: !state.adaptive,
            state: state.clone(),
            note: "",
        }
    }

    /// A resolução, os quadros por segundo e se ela pode baixar sozinha.
    pub fn chosen(&mut self) -> Option<(String, i32, bool)> {
        let picked = if self.state.camera_qualities.is_empty() {
            self.resolution.and_then(|i| self.state.resolutions.get(i)).cloned().zip(self.fps.and_then(|i| self.state.frame_rates.get(i)).copied())
        } else {
            self.camera.and_then(|i| self.state.camera_qualities.get(i)).map(|q| (q.resolution.clone(), q.fps))
        };
        if picked.is_none() {
            self.note = "Escolha a resolução e o FPS.";
        }
        picked.map(|(resolution, fps)| (resolution, fps, !self.fixed))
    }

    pub fn show(&mut self, ui: &Ui, theme: &Theme, gradients: &mut Gradients, bar: Rect) -> (Rect, bool) {
        let text = "Muda para todo mundo que está assistindo. Na qualidade automática, ela ainda baixa sozinha quando a rede aperta.";
        card(ui, theme, bar, "Qualidade da transmissão", text, |ui| {
            let group = |ui: &mut Ui, title: &str, labels: Vec<String>, chosen: &mut Option<usize>| {
                form::label(ui, theme, title);
                ui.add_space(4.0);
                if let Some(i) = chips(ui, theme, &labels, *chosen) {
                    *chosen = Some(i);
                }
                ui.add_space(4.0);
            };
            if self.state.camera_qualities.is_empty() {
                group(ui, "Resolução", self.state.resolutions.clone(), &mut self.resolution);
                group(ui, "FPS", self.state.frame_rates.iter().map(i32::to_string).collect(), &mut self.fps);
            } else {
                let labels = self.state.camera_qualities.iter().map(|q| format!("{} · {} FPS", q.resolution, q.fps)).collect();
                group(ui, "Câmera", labels, &mut self.camera);
            }
            form::switch(ui, theme, gradients, &mut self.fixed, "Qualidade fixa (não baixa sozinha)", 0.0);
            footer(ui, theme, gradients, self.note)
        })
    }
}

/// Os apps marcados para sair do som.
pub struct Apps {
    pub excluded: BTreeSet<String>,
    pub note: &'static str,
}

impl Apps {
    pub fn new(apps: &AudioApps) -> Self {
        Apps { excluded: apps.apps.iter().filter(|app| app.excluded).map(|app| app.exe.clone()).collect(), note: "" }
    }

    pub fn show(&mut self, ui: &Ui, theme: &Theme, gradients: &mut Gradients, bar: Rect, apps: &AudioApps) -> (Rect, bool) {
        card(ui, theme, bar, "Tirar apps do som", "Marque o que ninguém deve ouvir. Muda o som para todo mundo que está assistindo.", |ui| {
            if apps.apps.is_empty() {
                form::caption(ui, theme, "Nenhum app com som no PC de quem transmite agora.", 6.0);
            }
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for app in &apps.apps {
                    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
                    let response = response.hint(&app.exe);
                    let on = self.excluded.contains(&app.exe);
                    let tick = Rect::from_center_size(pos2(row.min.x + 10.0, row.center().y), vec2(20.0, 20.0));
                    let border = if on || response.hovered() { "Accent" } else { "BorderStrong" };
                    ui.painter().rect(tick, 6.0, solid(theme, if on { "Accent" } else { "SurfaceSunken" }), Stroke::new(1.0, solid(theme, border)), StrokeKind::Inside);
                    if on {
                        ui.painter().label(tick.center(), Align2::CENTER_CENTER, widgets::glyph::CHECK, icon(11.0), solid(theme, "OnAccent"));
                    }
                    let state = if app.excluded {
                        "Fora do som agora"
                    } else if app.playing {
                        "Tocando som agora"
                    } else {
                        "Com som aberto"
                    };
                    widgets::text_trimmed(ui, pos2(row.min.x + 32.0, row.min.y + 5.0), &app.name, font(14.0, Weight::SemiBold), solid(theme, "Text"), 280.0);
                    widgets::text(ui, pos2(row.min.x + 32.0, row.min.y + 25.0), Align2::LEFT_TOP, state, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
                    if response.clicked() && !self.excluded.remove(&app.exe) {
                        self.excluded.insert(app.exe.clone());
                    }
                }
            });
            footer(ui, theme, gradients, self.note)
        })
    }
}
