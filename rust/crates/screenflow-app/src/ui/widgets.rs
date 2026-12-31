//! Os pedaços que se repetem nas telas, desenhados como os estilos de `Controls.xaml` e `ChatPage.xaml`: botões de ícone,
//! contadores, linhas, campos de texto e cartões com borda em degradê.

use crate::i18n::tr;
use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use super::fonts::{self, Weight, font, icon};
use super::paint::{Gradients, color};
use crate::theme::Theme;
use egui::epaint::{ColorMode, PathShape, PathStroke, RectShape};
use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use std::sync::Arc;

/// Ícones da fonte Segoe (os mesmos códigos do XAML).
pub mod glyph {
    pub const HOME: &str = "\u{E716}";
    pub const ADD: &str = "\u{E710}";
    pub const SEARCH: &str = "\u{E721}";
    pub const WATCH: &str = "\u{E768}";
    pub const STICKER: &str = "\u{E76E}";
    pub const BELL: &str = "\u{EA8F}";
    pub const THEME: &str = "\u{E708}";
    pub const MINIMIZE: &str = "\u{E921}";
    pub const MAXIMIZE: &str = "\u{E922}";
    pub const RESTORE: &str = "\u{E923}";
    pub const CLOSE: &str = "\u{E8BB}";
    pub const MIC: &str = "\u{E720}";
    pub const HEADPHONES: &str = "\u{E7F6}";
    pub const MIXER: &str = "\u{E9E9}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const NETWORK: &str = "\u{E8F2}";
    pub const CHEVRON_DOWN: &str = "\u{E70D}";
    pub const PEOPLE: &str = "\u{E716}";
    pub const CHECK: &str = "\u{E73E}";
    pub const VOLUME: &str = "\u{E767}";
    pub const MIC_OFF: &str = "\u{EC54}";
    pub const LEAVE_CALL: &str = "\u{E778}";
    pub const SCREEN: &str = "\u{E7F4}";
    pub const CAMERA: &str = "\u{E714}";
    pub const MUSIC: &str = "\u{E8D6}";
    pub const GAMEPAD: &str = "\u{E7FC}";
    pub const CHANGED_VOLUME: &str = "\u{E993}";
}

/// A cor de uma chave do tema.
pub fn solid(theme: &Theme, key: &str) -> Color32 {
    color(theme.solid(key))
}

/// Texto numa posição, alinhado. Devolve a caixa ocupada.
pub fn text(ui: &Ui, pos: Pos2, align: Align2, value: &str, font: FontId, fill: Color32) -> Rect {
    ui.painter().label(pos, align, value, font, fill)
}

/// Como `text`, para o que alguém escreveu (nome, mensagem): nunca é traduzido.
pub fn raw_text(ui: &Ui, pos: Pos2, align: Align2, value: &str, font: FontId, fill: Color32) -> Rect {
    ui.painter().text(pos, align, value, font, fill)
}

/// Texto que corta com reticências se passar da largura (`TextTrimming="CharacterEllipsis"`).
pub fn text_trimmed(ui: &Ui, pos: Pos2, value: &str, font: FontId, fill: Color32, max_width: f32) -> Rect {
    raw_trimmed(ui, pos, &tr(value), font, fill, max_width)
}

/// Como `text_trimmed`, sem tradução.
pub fn raw_trimmed(ui: &Ui, pos: Pos2, value: &str, font: FontId, fill: Color32, max_width: f32) -> Rect {
    let galley = ui.fonts_mut(|f| {
        let mut job = egui::text::LayoutJob::simple_singleline(value.to_string(), font, fill);
        job.wrap.max_width = max_width.max(1.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        job.wrap.overflow_character = Some('…');
        f.layout_job(job)
    });
    let rect = Rect::from_min_size(pos, galley.size());
    ui.painter().galley(pos, galley, fill);
    rect
}

/// Largura de um texto numa letra.
pub fn text_width(ui: &Ui, value: &str, font: FontId) -> f32 {
    raw_width(ui, &tr(value), font)
}

/// Como `text_width`, sem tradução.
pub fn raw_width(ui: &Ui, value: &str, font: FontId) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(value.to_string(), font, Color32::WHITE).size().x)
}

/// A linha fina (`DividerLine`).
pub fn divider(ui: &Ui, theme: &Theme, rect: Rect) {
    ui.painter().rect_filled(rect, 0.0, solid(theme, "Divider"));
}

/// O contador vermelho de não lidas (`CountBadge`): degradê ao vivo, letra branca 10,5 negrito. `ring`: a borda em volta
/// (cor e espessura), como no selo dos servidores.
pub fn count_badge(ui: &Ui, theme: &Theme, gradients: &mut Gradients, anchor: Rect, text_value: &str, height: f32, ring: Option<(&str, f32)>) {
    let f = font(10.5, Weight::Bold);
    let width = (text_width(ui, text_value, f.clone()) + 10.0).max(height);
    let rect = Rect::from_min_size(anchor.min, vec2(width, height));
    let painter = ui.painter();
    if let Some((key, thickness)) = ring {
        painter.rect_filled(rect.expand(0.0), height / 2.0, solid(theme, key));
        gradients.fill(painter, theme, "LiveGradient", rect.shrink(thickness), (height / 2.0 - thickness).max(0.0));
    } else {
        gradients.fill(painter, theme, "LiveGradient", rect, height / 2.0);
    }
    painter.label(rect.center() + vec2(0.0, 0.5), Align2::CENTER_CENTER, text_value, f, Color32::WHITE);
}

/// Um botão só de ícone (`IconButton`/`GhostButton`): sem fundo, com fundo `SurfaceHover` ao passar o mouse.
pub fn icon_button(ui: &mut Ui, theme: &Theme, rect: Rect, glyph: &str, size: f32, tooltip: &str) -> Response {
    let response = hit(ui, rect).hint(tooltip);
    let hovered = response.hovered();
    if hovered {
        ui.painter().rect_filled(rect, 10.0, solid(theme, "SurfaceHover"));
    }
    let fill = if hovered { solid(theme, "Text") } else { solid(theme, "TextMuted") };
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, glyph, icon(size), fill);
    response
}

/// Um botão só de ícone com a cor do ícone escolhida (o microfone vermelho quando desligado).
pub fn icon_button_ink(ui: &mut Ui, theme: &Theme, rect: Rect, glyph: &str, size: f32, tooltip: &str, ink: Option<Color32>) -> Response {
    let Some(ink) = ink else {
        return icon_button(ui, theme, rect, glyph, size, tooltip);
    };
    let response = hit(ui, rect).hint(tooltip);
    if response.hovered() {
        ui.painter().rect_filled(rect, 10.0, solid(theme, "SurfaceHover"));
    }
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, glyph, icon(size), ink);
    response
}

/// Um botão de ligar e desligar: quando o estado muda, o ícone dá uma balançada.
#[allow(clippy::too_many_arguments)]
pub fn toggle_button(ui: &mut Ui, theme: &Theme, rect: Rect, glyph: &str, size: f32, tooltip: &str, ink: Option<Color32>, off: bool) -> Response {
    let response = hit(ui, rect).hint(tooltip);
    let hovered = response.hovered();
    if hovered {
        ui.painter().rect_filled(rect, 10.0, solid(theme, "SurfaceHover"));
    }
    let fill = ink.unwrap_or_else(|| solid(theme, if hovered { "Text" } else { "TextMuted" }));
    let t = since_change(ui, response.id.with("balanca"), off, 0.35);
    // Vai e volta duas vezes e para.
    let swing = (t * std::f32::consts::TAU * 2.0).sin() * (1.0 - t);
    let galley = ui.fonts_mut(|f| f.layout_no_wrap(glyph.to_owned(), icon(size * (1.0 + 0.15 * swing.abs())), fill));
    let at = rect.center() - galley.size() / 2.0;
    ui.painter().add(egui::epaint::TextShape::new(at, galley, fill).with_angle_and_anchor(0.3 * swing, Align2::CENTER_CENTER));
    response
}

/// De 0 a 1 nos `seconds` depois que `value` mudou; 1 parado (também na primeira vez).
pub fn since_change(ui: &Ui, id: egui::Id, value: bool, seconds: f32) -> f32 {
    let now = ui.input(|i| i.time);
    let (last, at) = ui.data(|d| d.get_temp::<(bool, f64)>(id)).unwrap_or((value, f64::NEG_INFINITY));
    let at = if last == value { at } else { now };
    ui.data_mut(|d| d.insert_temp(id, (value, at)));
    let t = (((now - at) / f64::from(seconds)).clamp(0.0, 1.0)) as f32;
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    t
}

/// Um botão da janela (minimizar, maximizar, fechar: `WindowButton`/`CloseButton`).
pub fn window_button(ui: &mut Ui, theme: &Theme, rect: Rect, glyph: &str, close: bool, tooltip: &str) -> Response {
    let response = hit(ui, rect).hint(tooltip);
    let hovered = response.hovered();
    if hovered {
        let fill = if close { Color32::from_rgb(0xE5, 0x35, 0x4F) } else { solid(theme, "SurfaceHover") };
        ui.painter().rect_filled(rect, 8.0, fill);
    }
    let fill = match (hovered, close) {
        (true, true) => Color32::WHITE,
        (true, false) => solid(theme, "Text"),
        _ => solid(theme, "TextMuted"),
    };
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, glyph, icon(10.0), fill);
    response
}

/// O contorno de um retângulo arredondado como caminho (para bordas em degradê).
pub fn rounded_outline(rect: Rect, radius: f32) -> Vec<Pos2> {
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.0);
    let mut points = Vec::new();
    let corners = [
        (pos2(rect.max.x - r, rect.min.y + r), -90.0f32),
        (pos2(rect.max.x - r, rect.max.y - r), 0.0),
        (pos2(rect.min.x + r, rect.max.y - r), 90.0),
        (pos2(rect.min.x + r, rect.min.y + r), 180.0),
    ];
    for (center, start) in corners {
        let steps = if r < 1.0 { 1 } else { 8 };
        for i in 0..=steps {
            let a = (start + 90.0 * i as f32 / steps as f32).to_radians();
            points.push(center + vec2(a.cos(), a.sin()) * r);
        }
    }
    points
}

/// Borda de 1 px com um degradê do tema (`CardEdge`, `NeonBorder`).
pub fn gradient_border(ui: &Ui, theme: &Theme, rect: Rect, radius: f32, key: &str, width: f32) {
    let Some(brush) = theme.brush(key).cloned() else { return };
    let inner = rect.shrink(width / 2.0);
    let stroke = PathStroke {
        width,
        color: ColorMode::UV(Arc::new(move |bounds: Rect, p: Pos2| {
            let u = ((p.x - bounds.min.x) / bounds.width().max(1.0)) as f64;
            let v = ((p.y - bounds.min.y) / bounds.height().max(1.0)) as f64;
            color(brush.at(brush.position(u, v)))
        })),
        kind: egui::StrokeKind::Middle,
    };
    ui.painter().add(Shape::Path(PathShape { points: rounded_outline(inner, radius), closed: true, fill: Color32::TRANSPARENT, stroke }));
}

/// Um cartão (`Card`): vidro translúcido com borda em degradê.
pub fn card(ui: &Ui, theme: &Theme, rect: Rect, radius: f32, fill_key: &str) {
    ui.painter().add(Shape::Rect(RectShape::filled(rect, radius, solid(theme, fill_key))));
    gradient_border(ui, theme, rect, radius, "CardEdge", 1.0);
}

/// Um campo de texto com o visual do tema (`TextBox`): fundo `SurfaceSunken`, borda `BorderStrong` (destaque com o foco,
/// `TextSubtle` com o mouse em cima) e o texto de exemplo em `TextSubtle`.
pub fn text_box(ui: &mut Ui, theme: &Theme, rect: Rect, value: &mut String, placeholder: &str, font_size: f32, padding: Vec2) -> Response {
    text_box_styled(ui, theme, rect, value, &BoxStyle { placeholder, font: font(font_size, Weight::Regular), padding, password: false })
}

/// Como uma caixa de texto aparece: a dica, a fonte (a mono nos endereços e portas), a margem e se esconde o texto.
pub struct BoxStyle<'a> {
    pub placeholder: &'a str,
    pub font: egui::FontId,
    pub padding: Vec2,
    /// `PasswordBox`: mostra bolinhas no lugar das letras.
    pub password: bool,
}

/// A caixa de texto com o estilo dado.
pub fn text_box_styled(ui: &mut Ui, theme: &Theme, rect: Rect, value: &mut String, style: &BoxStyle) -> Response {
    let id = ui.scope_id().with(("caixa", rect.min.x as i32, rect.min.y as i32));
    let focused = ui.memory(|m| m.has_focus(id));
    let hovered = ui.rect_contains_pointer(rect);
    let border = if focused {
        solid(theme, "Accent")
    } else if hovered {
        solid(theme, "TextSubtle")
    } else {
        solid(theme, "BorderStrong")
    };
    ui.painter().rect(rect, CornerRadius::same(10), solid(theme, "SurfaceSunken"), Stroke::new(1.0, border), egui::StrokeKind::Inside);
    let inner = rect.shrink2(style.padding);
    let edit = egui::TextEdit::singleline(value)
        .id(id)
        .frame(egui::Frame::NONE)
        .font(style.font.clone())
        .password(style.password)
        .text_color(solid(theme, "Text"))
        .align(Align2::LEFT_CENTER)
        .hint_text(egui::RichText::new(tr(style.placeholder)).color(solid(theme, "TextSubtle")).font(style.font.clone()))
        .desired_width(inner.width());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    child.add_sized(inner.size(), edit)
}

/// A categoria de uma lista ("MENSAGENS DIRETAS", "▾ CANAIS DE TEXTO").
pub fn category(ui: &Ui, theme: &Theme, pos: Pos2, value: &str) -> Rect {
    text(ui, pos, Align2::LEFT_CENTER, value, font(11.5, Weight::Bold), solid(theme, "TextSubtle"))
}

/// A família de ícones existe? (sem a fonte do Windows, os ícones não aparecem nas fotos de teste.)
pub fn has_icons(ui: &Ui) -> bool {
    ui.fonts(|f| f.definitions().font_data.contains_key(fonts::ICONS))
}

/// O botão principal (`PrimaryButton`): degradê do destaque, letra `OnAccent` seminegrito e um brilho embaixo.
pub fn primary_button(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, label: &str, font_size: f32) -> Response {
    let response = hit(ui, rect);
    let hovered = response.hovered();
    let glow_rect = Rect::from_min_max(rect.min + vec2(4.0, 6.0), rect.max + vec2(-4.0, 2.0));
    let opacity = if hovered { 0.45 } else { 0.28 };
    ui.painter().add(Shape::Rect(RectShape::filled(glow_rect, 10.0, super::paint::fade(theme.solid("Accent"), opacity)).with_blur_width(16.0)));
    let rect = if response.is_pointer_button_down_on() { rect.shrink2(rect.size() * 0.01) } else { rect };
    gradients.fill(ui.painter(), theme, if hovered { "AccentGradientHover" } else { "AccentGradient" }, rect, 10.0);
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, label, font(font_size, Weight::SemiBold), solid(theme, "OnAccent"));
    response
}

/// O botão comum (`Button`): fundo `SurfaceRaised`, borda `BorderStrong`, seminegrito.
pub fn button(ui: &mut Ui, theme: &Theme, rect: Rect, label: &str, font_size: f32) -> Response {
    let response = hit(ui, rect);
    let fill = if response.hovered() { solid(theme, "SurfaceHover") } else { solid(theme, "SurfaceRaised") };
    ui.painter().rect(rect, 10.0, fill, Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, label, font(font_size, Weight::SemiBold), solid(theme, "Text"));
    response
}

/// O botão fantasma (`GhostButton`): sem fundo nem borda, texto `TextMuted`; fundo `SurfaceHover` com o mouse.
pub fn ghost_button(ui: &mut Ui, theme: &Theme, rect: Rect, label: &str, font_size: f32) -> Response {
    let response = hit(ui, rect);
    if response.hovered() {
        ui.painter().rect_filled(rect, 10.0, solid(theme, "SurfaceHover"));
    }
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, label, font(font_size, Weight::SemiBold), solid(theme, "TextMuted"));
    response
}

/// Um botão de link (`LinkButton`): o texto na cor do destaque, um pouco apagado com o mouse em cima.
pub fn link(ui: &mut Ui, theme: &Theme, pos: Pos2, align: Align2, label: &str, font: FontId) -> Response {
    let height = (font.size * 1.21).ceil();
    let rect = align.anchor_size(pos, vec2(text_width(ui, label, font.clone()), height));
    let response = hit(ui, rect);
    let ink = solid(theme, "AccentText");
    let ink = if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ink.gamma_multiply(0.8)
    } else {
        ink
    };
    ui.painter().label(rect.left_center(), Align2::LEFT_CENTER, label, font, ink);
    response
}

/// Largura de um botão com texto e o recuo dos lados.
pub fn button_width(ui: &Ui, label: &str, font_size: f32, padding: f32) -> f32 {
    text_width(ui, label, font(font_size, Weight::SemiBold)) + padding * 2.0
}

/// Uma aba em pílula (`Segment`): marcada com fundo `AccentSoft` e texto `AccentText`.
pub fn segment(ui: &mut Ui, theme: &Theme, rect: Rect, label: &str, checked: bool) -> Response {
    let response = hit(ui, rect);
    if checked {
        ui.painter().rect_filled(rect, 16.0, solid(theme, "AccentSoft"));
    }
    let ink = if checked {
        solid(theme, "AccentText")
    } else if response.hovered() {
        solid(theme, "Text")
    } else {
        solid(theme, "TextMuted")
    };
    ui.painter().label(pos2(rect.min.x + 14.0, rect.center().y), Align2::LEFT_CENTER, label, font(13.0, Weight::SemiBold), ink);
    response
}

/// O selo de rede em texto (RADMIN, TAILSCALE, REDE LOCAL, AMIGO): borda e letra na mesma cor. Devolve a caixa.
pub fn network_badge(ui: &Ui, theme: &Theme, right: Pos2, label: &str, key: &str) -> Rect {
    let f = font(9.5, Weight::Bold);
    let w = text_width(ui, label, f.clone()) + 10.0 + 2.0;
    let rect = Rect::from_min_size(pos2(right.x - w, right.y - 8.0), vec2(w, 16.0));
    ui.painter().rect_stroke(rect, 5.0, Stroke::new(1.0, solid(theme, key)), egui::StrokeKind::Inside);
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, label, f, solid(theme, key));
    rect
}

/// O quadrado do ícone (`IconTile`): fundo `AccentSoft`, borda `AccentBorder` e o ícone em `AccentText`.
pub fn icon_tile(ui: &Ui, theme: &Theme, rect: Rect, g: &str, size: f32) {
    ui.painter().rect(rect, 12.0, solid(theme, "AccentSoft"), Stroke::new(1.0, solid(theme, "AccentBorder")), egui::StrokeKind::Inside);
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, g, icon(size), solid(theme, "AccentText"));
}

/// Uma área que rola na vertical ocupando o espaço que sobra, com a barra a 4 de cima e de baixo (`PageScroll`).
pub fn scroll(ui: &Ui, id: impl std::hash::Hash + std::fmt::Debug) -> egui::ScrollArea {
    let bar = ui.available_rect_before_wrap().shrink2(vec2(0.0, 4.0));
    egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]).scroll_bar_rect(bar)
}

/// O fundo de um selo (`Pill`). O raio de 999 da 1.8.5 vira uma elipse no WPF (cada eixo para na metade da caixa), e não
/// uma pílula.
pub fn pill(ui: &Ui, rect: Rect, fill: Color32, border: Color32) {
    let radius = rect.size() / 2.0;
    ui.painter().add(egui::epaint::EllipseShape { center: rect.center(), radius: radius - vec2(0.5, 0.5), fill, stroke: Stroke::new(1.0, border), angle: 0.0 });
}

/// Como quebrar um texto: largura, letra, cor, centralizado e a altura da linha (`LineHeight`).
pub struct Wrap {
    pub width: f32,
    pub font: FontId,
    pub fill: Color32,
    pub center: bool,
    pub line_height: Option<f32>,
}

impl Wrap {
    /// Alinhado à esquerda, com a altura de linha dada.
    pub fn left(width: f32, font: FontId, fill: Color32, line_height: f32) -> Self {
        Wrap { width, font, fill, center: false, line_height: Some(line_height) }
    }
}

/// Um texto com quebra de linha já medido. Com a altura de linha dada, a folga fica toda embaixo das letras, como no WPF
/// (o egui a divide entre cima e baixo).
pub struct Lines {
    galley: std::sync::Arc<egui::Galley>,
    /// Quanto o texto sobe para a folga ficar embaixo.
    lift: f32,
    /// De `pos` até onde o egui ancora o texto (o meio, quando centralizado).
    anchor: f32,
    fill: Color32,
}

impl Lines {
    pub fn new(ui: &Ui, value: &str, wrap: Wrap) -> Self {
        let Wrap { width, font, fill, center, line_height } = wrap;
        let value = &*tr(value);
        ui.fonts_mut(|f| {
            let natural = f.row_height(&font);
            let line_height = line_height.map(|h| h.max(natural));
            let mut job = egui::text::LayoutJob::default();
            job.append(value, 0.0, egui::TextFormat { font_id: font, color: fill, line_height, ..Default::default() });
            job.wrap.max_width = width.max(1.0);
            job.halign = if center { egui::Align::Center } else { egui::Align::LEFT };
            Lines { galley: f.layout_job(job), lift: line_height.map_or(0.0, |h| (h - natural) / 2.0), anchor: if center { width / 2.0 } else { 0.0 }, fill }
        })
    }

    pub fn height(&self) -> f32 {
        self.galley.size().y
    }

    /// Desenha com o canto de cima da esquerda da coluna em `pos`.
    pub fn paint(self, painter: &egui::Painter, pos: Pos2) {
        painter.galley(pos2(pos.x + self.anchor, pos.y - self.lift), self.galley, self.fill);
    }
}

impl Lines {
    /// Desenha com o meio do bloco em `center` (para textos centralizados).
    pub fn paint_centered(self, painter: &egui::Painter, center: Pos2) {
        let at = pos2(center.x - self.anchor, center.y - self.height() / 2.0);
        self.paint(painter, at);
    }
}

/// Texto com quebra de linha numa largura, alinhado à esquerda ou centralizado. Devolve a altura.
pub fn wrapped(ui: &Ui, pos: Pos2, value: &str, wrap: Wrap) -> f32 {
    let lines = Lines::new(ui, value, wrap);
    let height = lines.height();
    lines.paint(ui.painter(), pos);
    height
}

/// Um clique numa caixa posicionada à mão, sem ocupar espaço no layout (o id vem da posição da caixa).
pub fn hit(ui: &Ui, rect: Rect) -> Response {
    let id = ui.scope_id().with(("botao", (rect.min.x * 4.0) as i32, (rect.min.y * 4.0) as i32, (rect.width() * 4.0) as i32));
    ui.interact(rect, id, Sense::click())
}
