//! O balão do servidor na coluna da esquerda: quem está em call e quem está transmitindo.

use crate::model::{Connection, RailServer};
use crate::theme::Theme;
use crate::ui::avatar::{self, Avatar};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, glyph, solid};
use egui::{Align2, Color32, Rect, Sense, Stroke, Ui, pos2, vec2};

const WIDTH: f32 = 250.0;
/// Quantas fotos cabem antes do "+N".
const FACES: usize = 5;

/// `tile` é o ícone em cima do qual está o ponteiro.
pub fn show(ctx: &egui::Context, theme: &Theme, gradients: &mut Gradients, tile: Rect, server: &RailServer) {
    let at = pos2(tile.max.x + 16.0, tile.min.y - 4.0);
    egui::Area::new(egui::Id::unique("balao-do-servidor")).order(egui::Order::Tooltip).fade_in(false).interactable(false).constrain(true).fixed_pos(at).show(ctx, |ui| {
        egui::Frame::new().fill(solid(theme, "SurfaceRaised")).stroke(Stroke::new(1.0, solid(theme, "BorderStrong"))).corner_radius(12).inner_margin(12).show(ui, |ui| {
            ui.set_width(WIDTH);
            ui.spacing_mut().item_spacing = vec2(0.0, 6.0);
            let (title, _) = ui.allocate_exact_size(vec2(WIDTH, 20.0), Sense::hover());
            widgets::text_trimmed(ui, title.min, &server.name, font(14.5, Weight::Bold), solid(theme, "Text"), WIDTH);
            for (channel, members) in &server.calls {
                let faces: Vec<(&str, &str, usize)> = members.iter().map(|m| (m.id.as_str(), m.name.as_str(), m.palette)).collect();
                line(ui, theme, gradients, glyph::VOLUME, &faces, channel, false);
            }
            for (id, name, palette) in &server.live {
                line(ui, theme, gradients, glyph::SCREEN, &[(id, name, *palette)], name, true);
            }
            if server.calls.is_empty() && server.live.is_empty() {
                let status = if server.connection == Connection::Online {
                    format!("Ninguém em call · {} online", server.online)
                } else {
                    server.hint.strip_prefix(&server.name).unwrap_or(&server.hint).trim_start_matches(" · ").to_owned()
                };
                ui.add(egui::Label::new(egui::RichText::new(status).font(font(12.0, Weight::Regular)).color(solid(theme, "TextSubtle"))).wrap());
            }
        });
    });
}

fn line(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, mark: &str, faces: &[(&str, &str, usize)], label: &str, live: bool) {
    let (row, _) = ui.allocate_exact_size(vec2(WIDTH, 28.0), Sense::hover());
    ui.painter().text(pos2(row.min.x + 9.0, row.center().y), Align2::CENTER_CENTER, mark, icon(14.0), solid(theme, "TextMuted"));
    let mut x = row.min.x + 28.0;
    for &(id, name, palette) in faces.iter().take(FACES) {
        let face = Rect::from_min_size(pos2(x, row.center().y - 12.0), vec2(24.0, 24.0));
        let photo = gradients.photo(id);
        avatar::paint(ui.painter(), gradients, face, &Avatar { name, palette, photo, font_size: 10.0 });
        ui.painter().circle_stroke(face.center(), 12.5, Stroke::new(1.5, solid(theme, "SurfaceRaised")));
        x += 19.0;
    }
    x += 5.0;
    if faces.len() > FACES {
        let more = format!("+{}", faces.len() - FACES);
        ui.painter().text(pos2(x + 4.0, row.center().y), Align2::LEFT_CENTER, &more, font(11.5, Weight::Bold), solid(theme, "Text"));
        x += 28.0;
    }
    let tag = Rect::from_min_size(pos2(row.max.x - 52.0, row.center().y - 8.0), vec2(52.0, 16.0));
    let right = if live { tag.min.x - 6.0 } else { row.max.x };
    widgets::text_trimmed(ui, pos2(x + 4.0, row.center().y - 8.0), label, font(12.5, Weight::Regular), solid(theme, "TextSubtle"), (right - x - 4.0).max(0.0));
    if live {
        ui.painter().rect_filled(tag, 5.0, solid(theme, "Danger"));
        ui.painter().text(tag.center(), Align2::CENTER_CENTER, "AO VIVO", font(9.5, Weight::Bold), Color32::WHITE);
    }
}
