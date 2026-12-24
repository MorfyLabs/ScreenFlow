//! A festa de música: sem imagem, com quem está tocando, a música de agora, as barras do som e os números da conexão.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use super::bar::button;
use super::{Place, Player, stats};
use crate::theme::{Brush, Shape, Theme};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::paint::{Gradients, color};
use crate::ui::widgets::{self, Lines, Wrap, solid};
use base64::Engine;
use egui::{Align2, Color32, Rect, Stroke, StrokeKind, TextureOptions, Ui, pos2, vec2};
use screenflow_protocol::control::MediaCommand;

/// Uma capa maior que isto (em base64) não é aberta.
const MAX_COVER: usize = 256 * 1024;
const COVER_SIDE: u32 = 256;

impl Player {
    pub(super) fn party(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, place: Place) {
        let painter = ui.painter().clone();
        let radius = if place.embedded { 10.0 } else { 0.0 };
        painter.rect_filled(rect, radius, color(0xFF090E1C));
        let glow = |center: (f64, f64), size: f64, from: u32| Brush { shape: Shape::Radial { center, radius: (size, size) }, stops: vec![(from, 0.0), (0x00090E1C, 1.0)] };
        gradients.fill_brush(&painter, "festa-violeta", &glow((0.15, 0.1), 0.9, 0x3A9D84FF), rect, radius);
        gradients.fill_brush(&painter, "festa-rosa", &glow((0.9, 0.95), 0.8, 0x33FF5C97), rect, radius);

        // Num quadro pequeno, só as barras do som.
        let small = rect.width() < 620.0 || rect.height() < 460.0;
        if small {
            if rect.height() > 80.0 {
                let area = rect.shrink2(vec2(rect.width() * 0.1, rect.height() * 0.22));
                self.spectrum.paint(&painter, area);
            }
            return;
        }
        let area = Rect::from_min_max(rect.min + vec2(64.0, 56.0), rect.max - vec2(64.0, 120.0));
        let f = font(12.0, Weight::SemiBold);
        let label = "Festa de música · ao vivo";
        let pill = Rect::from_min_size(area.min, vec2(widgets::text_width(ui, label, f.clone()) + 41.0, 28.0));
        painter.rect(pill, 14.0, solid(theme, "PinkSoft"), Stroke::new(1.0, color(0x66FF5C97)), StrokeKind::Inside);
        painter.circle_filled(pos2(pill.min.x + 16.5, pill.center().y), 3.5, solid(theme, "Pink"));
        painter.label(pos2(pill.min.x + 28.0, pill.center().y), Align2::LEFT_CENTER, label, f, solid(theme, "Pink"));
        let mut y = pill.max.y + 18.0;
        let title = widgets::text_trimmed(ui, pos2(area.min.x, y), &self.label, font(46.0, Weight::DisplayBold), solid(theme, "Text"), area.width());
        y = title.max.y + 6.0;
        let (playing, hold) = self.media_shown();
        if playing || (hold && self.media.available()) {
            y = self.party_media(ui, theme, gradients, pos2(area.min.x, y + 8.0), area.width().min(660.0));
        } else {
            let text = "O som que toca no PC de quem transmite chega aqui em qualidade de música. Ajuste o volume na barra de baixo.";
            let lines = Lines::new(ui, text, Wrap::left(area.width(), font(15.0, Weight::Regular), solid(theme, "TextMuted"), 21.0));
            let height = lines.height();
            lines.paint(&painter, pos2(area.min.x, y));
            y += height;
        }
        // Os quatro números, embaixo.
        let numbers = Rect::from_min_max(pos2(area.min.x, area.max.y - 74.0), pos2(area.min.x + area.width().min(760.0), area.max.y));
        let stats = self.stats.as_ref().filter(|s| stats::is_party(s));
        let value = |text: Option<String>| text.unwrap_or_else(|| "—".into());
        let cells = [
            ("Qualidade", value(stats.filter(|s| s.audio_kbps > 0.0).map(|s| format!("{:.0} kbps", s.audio_kbps / 2.0)))),
            ("Atraso do som", value(stats.map(|s| format!("{:.0} ms", s.audio_buffer_ms)))),
            ("Ping", value(stats.map(|s| format!("{:.0} ms", s.round_trip_ms)))),
            ("Pacotes salvos", value(stats.map(|s| stats::thousands(s.audio_recovered)))),
        ];
        let width = (numbers.width() + 14.0) / 4.0;
        for (i, (name, text)) in cells.into_iter().enumerate() {
            let r = Rect::from_min_size(numbers.min + vec2(width * i as f32, 0.0), vec2(width - 14.0, 74.0));
            painter.rect(r, 16.0, color(0xB3101932), Stroke::new(1.0, solid(theme, "CardEdge")), StrokeKind::Inside);
            painter.label(r.min + vec2(17.0, 13.0), Align2::LEFT_TOP, name, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
            painter.label(r.min + vec2(17.0, 32.0), Align2::LEFT_TOP, text, font(20.0, Weight::DisplayBold), solid(theme, "Text"));
        }
        let room = Rect::from_min_max(pos2(area.min.x, y + 36.0), pos2(area.max.x, numbers.min.y - 28.0));
        if room.height() > 40.0 {
            let height = room.height().min(380.0);
            self.spectrum.paint(&painter, Rect::from_center_size(room.center(), vec2(room.width(), height)));
        }
    }

    /// O cartão da música de agora; devolve onde ele termina.
    fn party_media(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, at: egui::Pos2, width: f32) -> f32 {
        let seekable = self.media.duration_seconds > 0.0 || !self.seek_range().is_empty();
        let note = self.seek_note().1.or_else(|| self.seek_problem().map(str::to_owned));
        let note = note.map(|text| Lines::new(ui, &text, Wrap::left(width - 30.0, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), 17.0)));
        let height = 30.0 + 76.0 + if seekable { 12.0 + 38.0 } else { 0.0 } + note.as_ref().map_or(0.0, |n| 8.0 + n.height());
        let card = Rect::from_min_size(at, vec2(width, height));
        let painter = ui.painter().clone();
        painter.rect(card, 18.0, color(0xB3101932), Stroke::new(1.0, color(0x26FFFFFF)), StrokeKind::Inside);
        self.own_areas.push(card);
        let cover = Rect::from_min_size(card.min + vec2(15.0, 15.0), vec2(76.0, 76.0));
        gradients.fill(&painter, theme, "BrandGradient", cover, 13.0);
        match self.cover_texture(ui.ctx()) {
            Some(texture) => {
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                painter.add(egui::epaint::RectShape::filled(cover, 13.0, Color32::WHITE).with_texture(texture, uv));
            }
            None => {
                painter.label(cover.center(), Align2::CENTER_CENTER, "\u{E8D6}", icon(26.0), solid(theme, "OnAccent"));
            }
        }
        let controls = self.remote.can_control_media;
        let buttons_w = if controls { 38.0 + 10.0 + 52.0 + 10.0 + 38.0 + 16.0 } else { 0.0 };
        let text_x = cover.max.x + 16.0;
        let text_w = card.max.x - 15.0 - buttons_w - text_x;
        let state = format!("{} · {}", self.media.app_name, if self.media.playing { "tocando agora" } else { "pausado" });
        let has_artist = !self.media.artist.is_empty();
        let top = cover.center().y - if has_artist { 32.0 } else { 22.0 };
        widgets::text_trimmed(ui, pos2(text_x, top), &state, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), text_w);
        widgets::text_trimmed(ui, pos2(text_x, top + 18.0), self.media_title(), font(19.0, Weight::SemiBold), solid(theme, "Text"), text_w);
        if has_artist {
            widgets::text_trimmed(ui, pos2(text_x, top + 45.0), &self.media.artist, font(14.0, Weight::Regular), solid(theme, "TextMuted"), text_w);
        }
        if controls {
            let y = cover.center().y;
            let next = Rect::from_center_size(pos2(card.max.x - 15.0 - 19.0, y), vec2(38.0, 38.0));
            let play = Rect::from_center_size(pos2(next.min.x - 10.0 - 26.0, y), vec2(52.0, 44.0));
            let previous = Rect::from_center_size(pos2(play.min.x - 10.0 - 19.0, y), vec2(38.0, 38.0));
            if button(ui, theme, previous, ("\u{E892}", 16.0), "Voltar (vale para todo mundo)", None, self.media.can_previous) {
                self.media_command(MediaCommand::PREVIOUS);
            }
            if button(ui, theme, next, ("\u{E893}", 16.0), "Pular (vale para todo mundo)", None, self.media.can_next) {
                self.media_command(MediaCommand::NEXT);
            }
            let (glyph, tip) = self.play_look();
            let clicked = widgets::primary_button(ui, theme, gradients, play, "", 14.0).hint(tip).clicked();
            painter.label(play.center(), Align2::CENTER_CENTER, glyph, icon(16.0), solid(theme, "OnAccent"));
            if clicked && self.media.can_play_pause {
                self.media_command(MediaCommand::PLAY_PAUSE);
            }
        }
        let mut y = cover.max.y;
        if seekable {
            let row = Rect::from_min_size(pos2(cover.min.x, y + 12.0), vec2(width - 30.0, 38.0));
            let back = Rect::from_min_size(row.min, vec2(44.0, 38.0));
            let forward = Rect::from_min_max(pos2(row.max.x - 44.0, row.min.y), row.max);
            self.party_skip(ui, theme, back, forward);
            let bar = Rect::from_min_max(pos2(back.max.x + 6.0 + 48.0 + 10.0, row.min.y), pos2(forward.min.x - 6.0 - 48.0 - 10.0, row.max.y));
            // Aqui o motivo de não buscar fica embaixo, então a barra só some.
            let shown = if self.seek_problem().is_none() { self.seek_bar(ui, theme, gradients, bar, 1.0) } else { self.position() };
            let caption = font(12.0, Weight::Regular);
            widgets::text(ui, pos2(back.max.x + 6.0, row.center().y), Align2::LEFT_CENTER, &super::bar::clock(shown), caption.clone(), solid(theme, "TextSubtle"));
            widgets::text(ui, pos2(forward.min.x - 6.0, row.center().y), Align2::RIGHT_CENTER, &self.duration_text(), caption, solid(theme, "TextSubtle"));
            y = row.max.y;
        }
        if let Some(note) = note {
            note.paint(&painter, pos2(cover.min.x, y + 8.0));
        }
        card.max.y
    }

    /// A capa chega em JPEG pequeno (base64); uma quebrada ou grande demais fica sem capa.
    fn cover_texture(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        let cover = self.media.cover.clone().filter(|text| !text.is_empty() && text.len() <= MAX_COVER)?;
        if self.cover.as_ref().is_none_or(|(shown, _)| *shown != cover) {
            let image = base64::engine::general_purpose::STANDARD.decode(&cover).ok().and_then(|data| crate::pictures::decode(&data, COVER_SIDE));
            let texture = image.map(|image| {
                let size = [image.width() as usize, image.height() as usize];
                ctx.load_texture("capa", egui::ColorImage::from_rgba_unmultiplied(size, &image), TextureOptions::LINEAR)
            });
            self.cover = Some((cover, texture));
        }
        self.cover.as_ref().and_then(|(_, texture)| texture.as_ref()).map(|texture| texture.id())
    }
}
