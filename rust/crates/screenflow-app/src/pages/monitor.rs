//! A tela "Monitoramento" (`MonitorPage.xaml`): os gráficos dos últimos 90 segundos do que você transmite ou assiste.

use crate::i18n::PainterTr as _;
use super::settings::SettingsAction;
use crate::theme::{Theme, tokens};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form::{self, Tile};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, Lines, Wrap, solid};
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Align2, Color32, Rect, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2};

/// Quantos segundos o gráfico mostra.
pub const SECONDS: usize = 90;

/// Um cartão com o valor de agora e o gráfico.
#[derive(Clone, Debug, Default)]
pub struct Metric {
    pub label: &'static str,
    pub glyph: &'static str,
    /// A cor do tema: Accent, Cyan, Violet, Pink, Amber ou Blue.
    pub color: &'static str,
    pub value: String,
    pub unit: &'static str,
    pub note: String,
    pub points: Vec<f64>,
    /// O alto do gráfico, se os valores ficarem abaixo dele.
    pub ceiling: f64,
}

/// A conexão de alguém que assiste.
#[derive(Clone, Debug, Default)]
pub struct Audience {
    pub name: String,
    pub address: String,
    pub detail: String,
    pub warn: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Showing {
    #[default]
    Nothing,
    Host,
    Viewer,
}

#[derive(Clone, Debug, Default)]
pub struct MonitorView {
    pub showing: Showing,
    /// Transmitindo e assistindo ao mesmo tempo: dá para escolher.
    pub both: bool,
    /// A pessoa escolheu ver o que assiste.
    pub prefer_viewer: bool,
    pub subtitle: String,
    pub metrics: Vec<Metric>,
    pub details: Vec<(&'static str, String)>,
    /// Quem assiste (só na transmissão).
    pub people: Vec<Audience>,
    pub people_text: String,
}

pub fn page(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut MonitorView) -> Vec<SettingsAction> {
    let mut actions = Vec::new();
    let top = ui.cursor().min;
    let right = top.x + ui.available_width();
    form::page_title(ui, theme, "Monitoramento", &view.subtitle);
    let cy = top.y + 22.0 + 20.5;
    let (text, ink, fill) = match view.showing {
        Showing::Nothing => ("Nada ao vivo", "TextSubtle", "SurfaceRaised"),
        Showing::Host => ("Ao vivo", "Pink", "PinkSoft"),
        Showing::Viewer => ("Assistindo", "Cyan", "CyanSoft"),
    };
    let f = font(12.0, Weight::SemiBold);
    let width = widgets::text_width(ui, text, f.clone()) + 24.0 + 15.0 + 2.0;
    let badge = Rect::from_min_size(pos2(right - width, cy - 13.0), vec2(width, 26.0));
    widgets::pill(ui, badge, solid(theme, fill), solid(theme, fill));
    ui.painter().circle_filled(pos2(badge.min.x + 16.5, cy), 3.5, solid(theme, ink));
    widgets::text(ui, pos2(badge.min.x + 28.0, cy), Align2::LEFT_CENTER, text, f, solid(theme, ink));
    if view.both {
        let labels = [(false, "Transmissão"), (true, "Assistindo")];
        let widths = labels.map(|(_, label)| widgets::text_width(ui, label, font(13.0, Weight::SemiBold)) + 28.0);
        let total = widths[0] + widths[1] + 8.0;
        let frame = Rect::from_min_size(pos2(badge.min.x - 12.0 - total, cy - 19.0), vec2(total, 38.0));
        ui.painter().rect(frame, 19.0, solid(theme, "SurfaceRaised"), Stroke::new(1.0, solid(theme, "Border")), StrokeKind::Inside);
        let mut x = frame.min.x + 4.0;
        for ((viewer, label), width) in labels.into_iter().zip(widths) {
            let r = Rect::from_min_size(pos2(x, frame.min.y + 4.0), vec2(width, 30.0));
            if widgets::segment(ui, theme, r, label, view.prefer_viewer == viewer).clicked() {
                view.prefer_viewer = viewer;
            }
            x += width;
        }
    }
    if view.showing == Showing::Nothing {
        empty(ui, theme, gradients, &mut actions);
        return actions;
    }

    let width = ui.available_width();
    let columns = if width >= 900.0 { 3 } else { 2 };
    let cell = vec2((width - 16.0 * (columns - 1) as f32) / columns as f32, 200.0);
    let rows = view.metrics.len().div_ceil(columns);
    let (grid, _) = ui.allocate_exact_size(vec2(width, rows as f32 * 216.0), Sense::hover());
    for (i, metric) in view.metrics.iter().enumerate() {
        let at = grid.min + vec2((i % columns) as f32 * (cell.x + 16.0), (i / columns) as f32 * 216.0);
        card(ui, theme, Rect::from_min_size(at, cell), metric);
    }
    ui.add_space(16.0);

    // Os detalhes e, na transmissão, a conexão de cada pessoa: os dois cartões da mesma altura.
    let row = ui.cursor().min;
    let people = view.showing == Showing::Host;
    let half = if people { ((width - 22.0) / 2.0).floor() } else { width };
    let height_id = ui.scope_id().with("altura");
    let tallest = ui.memory(|m| m.data.get_temp::<f32>(height_id)).unwrap_or(0.0);
    let mut natural = 0.0f32;
    let mut column = |ui: &mut Ui, x: f32, body: &mut dyn FnMut(&mut Ui)| {
        let mut child = ui.new_child(UiBuilder::new().id_salt(x as i32).max_rect(Rect::from_min_size(pos2(x, row.y), vec2(half, f32::INFINITY))));
        child.spacing_mut().item_spacing = Vec2::ZERO;
        child.set_width(half);
        form::card(&mut child, theme, 0.0, |ui| {
            body(ui);
            let used = ui.min_rect().height();
            natural = natural.max(used);
            ui.add_space((tallest - used).max(0.0));
        });
        child.min_rect()
    };
    let mut used = column(ui, row.x, &mut |ui| details(ui, theme, &view.details));
    if people {
        used = used.union(column(ui, row.x + half + 22.0, &mut |ui| audience(ui, theme, gradients, view)));
    }
    if (natural - tallest).abs() > 0.5 {
        ui.memory_mut(|m| m.data.insert_temp(height_id, natural));
    }
    ui.allocate_rect(used, Sense::hover());
    actions
}

fn card(ui: &Ui, theme: &Theme, rect: Rect, metric: &Metric) {
    ui.painter().rect_filled(rect, tokens::RADIUS_XL, solid(theme, "CardGlass"));
    widgets::gradient_border(ui, theme, rect, tokens::RADIUS_XL, "CardEdge", 1.0);
    let inside = Rect::from_min_max(rect.min + vec2(21.0, 19.0), rect.max - vec2(21.0, 17.0));
    let tile = Rect::from_min_size(inside.min, vec2(34.0, 34.0));
    let ink = solid(theme, if metric.color == "Accent" { "AccentText" } else { metric.color });
    ui.painter().rect_filled(tile, 10.0, solid(theme, &format!("{}Soft", metric.color)));
    ui.painter().label(tile.center(), Align2::CENTER_CENTER, metric.glyph, icon(15.0), ink);
    let cy = tile.center().y;
    let note = widgets::text(ui, pos2(inside.max.x, cy), Align2::RIGHT_CENTER, &metric.note, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
    let room = note.min.x - tile.max.x - 20.0;
    widgets::text_trimmed(ui, pos2(tile.max.x + 12.0, cy - 9.0), metric.label, font(14.0, Weight::SemiBold), solid(theme, "Text"), room);
    let value = widgets::text(ui, pos2(inside.min.x, tile.max.y + 16.0), Align2::LEFT_TOP, &metric.value, font(32.0, Weight::DisplayBold), solid(theme, "Text"));
    widgets::text(ui, pos2(value.max.x + 7.0, value.max.y - 6.0), Align2::LEFT_BOTTOM, metric.unit, font(13.0, Weight::Regular), solid(theme, "TextSubtle"));
    let chart = Rect::from_min_max(pos2(inside.min.x, inside.max.y - 64.0), inside.max);
    sparkline(ui, chart, solid(theme, metric.color), &metric.points, metric.ceiling);
}

/// O gráfico de linha com a área embaixo em degradê (o segundo mais novo fica à direita).
fn sparkline(ui: &Ui, rect: Rect, color: Color32, values: &[f64], ceiling: f64) {
    let base = [pos2(rect.min.x, rect.max.y - 0.5), pos2(rect.max.x, rect.max.y - 0.5)];
    ui.painter().extend(Shape::dashed_line(&base, Stroke::new(1.0, color.gamma_multiply(0.19)), 2.0, 2.0));
    if values.len() < 2 {
        return;
    }
    let top = values.iter().copied().fold(ceiling, f64::max);
    let max = if top <= 0.0 { 1.0 } else { top } * 1.15;
    let step = rect.width() / (SECONDS - 1) as f32;
    let start = rect.max.x - step * (values.len() - 1) as f32;
    let points: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(i, value)| pos2(start + i as f32 * step, rect.max.y - 2.0 - (rect.height() - 4.0) * (value / max).clamp(0.0, 1.0) as f32))
        .collect();
    let highest = points.iter().map(|p| p.y).fold(rect.max.y, f32::min);
    let span = (rect.max.y - highest).max(1.0);
    let mut area = Mesh::default();
    for point in &points {
        let at = area.vertices.len() as u32;
        area.vertices.push(Vertex { pos: *point, uv: WHITE_UV, color: color.gamma_multiply((rect.max.y - point.y) / span / 3.0) });
        area.vertices.push(Vertex { pos: pos2(point.x, rect.max.y), uv: WHITE_UV, color: Color32::TRANSPARENT });
        if at > 0 {
            area.add_triangle(at - 2, at - 1, at);
            area.add_triangle(at - 1, at, at + 1);
        }
    }
    ui.painter().add(Shape::mesh(area));
    let last = points[points.len() - 1];
    ui.painter().add(Shape::line(points, Stroke::new(2.0, color)));
    ui.painter().circle_filled(last, 3.5, color);
}

fn details(ui: &mut Ui, theme: &Theme, rows: &[(&'static str, String)]) {
    form::paragraph(ui, "Detalhes", font(tokens::FONT_SIZE_HEADING, Weight::SemiBold), solid(theme, "Text"), 22.0);
    ui.add_space(14.0);
    if rows.is_empty() {
        return form::paragraph(ui, "Esperando os primeiros números…", font(tokens::FONT_SIZE_BODY, Weight::Regular), solid(theme, "TextMuted"), 21.0);
    }
    for (name, value) in rows {
        let width = ui.available_width();
        let lines = Lines::new(ui, value, Wrap::left(width - 130.0, font(13.5, Weight::Regular), solid(theme, "Text"), 21.0));
        let (row, _) = ui.allocate_exact_size(vec2(width, lines.height().max(21.0) + 10.0), Sense::hover());
        widgets::text(ui, row.min + vec2(0.0, 1.0), Align2::LEFT_TOP, name, font(13.0, Weight::Regular), solid(theme, "TextSubtle"));
        lines.paint(ui.painter(), row.min + vec2(130.0, 0.0));
    }
}

fn audience(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &MonitorView) {
    let width = ui.available_width();
    let (head, _) = ui.allocate_exact_size(vec2(width, 22.0), Sense::hover());
    let title = font(tokens::FONT_SIZE_HEADING, Weight::SemiBold);
    widgets::text(ui, head.left_center(), Align2::LEFT_CENTER, "Conexão de cada pessoa", title, solid(theme, "Text"));
    widgets::text(ui, head.right_center(), Align2::RIGHT_CENTER, &view.people_text, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
    ui.add_space(14.0);
    if view.people.is_empty() {
        return form::paragraph(ui, "Ninguém assistindo ainda.", font(tokens::FONT_SIZE_BODY, Weight::Regular), solid(theme, "TextMuted"), 21.0);
    }
    for person in &view.people {
        let ink = solid(theme, if person.warn { "Warning" } else { "TextSubtle" });
        let lines = Lines::new(ui, &person.detail, Wrap::left(width - 30.0 - 48.0, font(12.0, Weight::Regular), ink, 17.0));
        let height = (21.0 + 2.0 + lines.height()).max(36.0) + 30.0;
        let (row, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        widgets::card(ui, theme, row, 16.0, "CardGlassRaised");
        let face = Rect::from_center_size(pos2(row.min.x + 33.0, row.center().y), vec2(36.0, 36.0));
        super::transmit::initial(ui, theme, gradients, face, &person.name, false);
        let x = face.max.x + 12.0;
        let room = row.max.x - 15.0 - x;
        let name = widgets::text_trimmed(ui, pos2(x, row.min.y + 15.0), &person.name, font(14.0, Weight::SemiBold), solid(theme, "Text"), room);
        let left = room - name.width() - 8.0;
        if left > 20.0 {
            let at = pos2(name.max.x + 8.0, row.min.y + 17.0);
            widgets::text_trimmed(ui, at, &person.address, font(12.5, Weight::Regular), solid(theme, "TextSubtle"), left);
        }
        lines.paint(ui.painter(), pos2(x, row.min.y + 38.0));
        ui.add_space(8.0);
    }
}

fn empty(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, actions: &mut Vec<SettingsAction>) {
    form::card(ui, theme, 0.0, |ui| {
        ui.add_space(12.0);
        let width = ui.available_width();
        let (row, _) = ui.allocate_exact_size(vec2(width, 64.0), Sense::hover());
        let center = row.center().x;
        form::tile(ui, theme, Rect::from_center_size(row.center(), vec2(64.0, 64.0)), Tile::Blue, "\u{E9D9}", 28.0, 18.0);
        ui.add_space(20.0);
        let (row, _) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
        let title = font(tokens::FONT_SIZE_TITLE, Weight::Display);
        widgets::text(ui, row.center(), Align2::CENTER_CENTER, "Nada ao vivo agora", title, solid(theme, "Text"));
        ui.add_space(8.0);
        let text = "Comece uma transmissão ou entre na de alguém: FPS, banda, ping, perda e o som aparecem aqui, segundo a segundo.";
        let wrap = width.min(460.0);
        let look = Wrap { width: wrap, font: font(tokens::FONT_SIZE_BODY, Weight::Regular), fill: solid(theme, "TextMuted"), center: true, line_height: Some(21.0) };
        let lines = Lines::new(ui, text, look);
        let (row, _) = ui.allocate_exact_size(vec2(width, lines.height()), Sense::hover());
        lines.paint(ui.painter(), pos2(center - wrap / 2.0, row.min.y));
        ui.add_space(24.0);
        let (row, _) = ui.allocate_exact_size(vec2(width, 42.0), Sense::hover());
        let (first, second) = (142.0, 120.0);
        let start = center - (first + 10.0 + second) / 2.0;
        let one = Rect::from_min_size(pos2(start, row.min.y), vec2(first, 42.0));
        if widgets::primary_button(ui, theme, gradients, one, "", 14.0).clicked() {
            actions.push(SettingsAction::OpenTransmit);
        }
        ui.painter().label(pos2(one.min.x + 30.0, one.center().y), Align2::CENTER_CENTER, "\u{E714}", icon(15.0), solid(theme, "OnAccent"));
        widgets::text(ui, pos2(one.min.x + 47.0, one.center().y), Align2::LEFT_CENTER, "Transmitir", font(14.0, Weight::SemiBold), solid(theme, "OnAccent"));
        let two = Rect::from_min_size(pos2(one.max.x + 10.0, row.min.y), vec2(second, 42.0));
        if form::icon_text_button(ui, theme, two, Some("\u{E768}"), "Assistir").clicked() {
            actions.push(SettingsAction::OpenWatch);
        }
        ui.add_space(12.0);
    });
}
