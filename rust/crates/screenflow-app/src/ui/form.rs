//! Os controles dos formulários (as Configurações), desenhados como os estilos de `Controls.xaml`: o cartão com o ícone e
//! o título, o rótulo, a lista de escolher (`ComboBox`), a chave (`Switch`), o campo de texto e a legenda. Cada um ocupa
//! a largura toda da coluna e desce o cursor do `Ui`, com as mesmas margens do XAML.

use crate::i18n::tr;
use crate::i18n::PainterTr as _;
use super::fonts::{Weight, font, icon};
use super::paint::Gradients;
use super::widgets::{self, Lines, Wrap, solid};
use crate::theme::{Theme, tokens};
use egui::epaint::RectShape;
use egui::{Align2, Color32, Id, Pos2, Rect, Sense, Shape, Stroke, Ui, UiBuilder, pos2, vec2};

/// O espaço depois de um controle (`FieldGap`).
pub const FIELD_GAP: f32 = 14.0;
/// O espaço entre os cartões (`StackGap`).
pub const STACK_GAP: f32 = 20.0;

/// A cor de um ícone de cartão (`IconTile`, `IconTileCyan`, …).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Accent,
    Cyan,
    Violet,
    Pink,
    Amber,
    Blue,
}

impl Tile {
    fn keys(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Tile::Accent => ("AccentSoft", "AccentBorder", "AccentText"),
            Tile::Cyan => ("CyanSoft", "CyanSoft", "Cyan"),
            Tile::Violet => ("VioletSoft", "VioletSoft", "Violet"),
            Tile::Pink => ("PinkSoft", "PinkSoft", "Pink"),
            Tile::Amber => ("AmberSoft", "AmberSoft", "Amber"),
            Tile::Blue => ("BlueSoft", "BlueSoft", "Blue"),
        }
    }
}

/// O quadrado do ícone de um cartão.
pub fn tile(ui: &Ui, theme: &Theme, rect: Rect, kind: Tile, g: &str, size: f32, radius: f32) {
    let (fill, border, ink) = kind.keys();
    ui.painter().rect(rect, radius, solid(theme, fill), Stroke::new(1.0, solid(theme, border)), egui::StrokeKind::Inside);
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, g, icon(size), solid(theme, ink));
}

/// Um cartão (`Card`): o vidro com a borda em degradê em volta do que `body` desenhar, com 24 de margem por dentro da
/// borda de 1 e o espaço de baixo (`StackGap`). O fundo é desenhado depois de medir o conteúdo, por baixo dele.
pub fn card(ui: &mut Ui, theme: &Theme, bottom_gap: f32, body: impl FnOnce(&mut Ui)) {
    let background = ui.painter().add(Shape::Noop);
    let width = ui.available_width();
    let top = ui.cursor().min;
    let inner = Rect::from_min_size(top + vec2(25.0, 25.0), vec2(width - 50.0, f32::INFINITY));
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    child.spacing_mut().item_spacing = egui::Vec2::ZERO;
    child.set_width(inner.width());
    body(&mut child);
    let used = child.min_rect().height();
    let rect = Rect::from_min_size(top, vec2(width, used + 50.0));
    ui.painter().set(background, Shape::Rect(RectShape::filled(rect, tokens::RADIUS_XL, solid(theme, "CardGlass"))));
    widgets::gradient_border(ui, theme, rect, tokens::RADIUS_XL, "CardEdge", 1.0);
    ui.allocate_exact_size(vec2(width, rect.height() + bottom_gap), Sense::hover());
}

/// O topo de um cartão: o ícone de 38, o título (`Heading`) e a legenda, com 20 embaixo.
pub fn card_header(ui: &mut Ui, theme: &Theme, kind: Tile, g: &str, title: &str, caption: &str) {
    let width = ui.available_width();
    let caption_g = ui.fonts_mut(|f| f.layout(tr(caption).into_owned(), font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"), width - 52.0));
    let height = (22.0 + caption_g.size().y).max(38.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let icon_rect = Rect::from_min_size(pos2(rect.min.x, rect.center().y - 19.0), vec2(38.0, 38.0));
    tile(ui, theme, icon_rect, kind, g, 16.0, 11.0);
    let x = icon_rect.max.x + 14.0;
    let text_top = rect.center().y - (22.0 + caption_g.size().y) / 2.0;
    widgets::text(ui, pos2(x, text_top), Align2::LEFT_TOP, title, font(tokens::FONT_SIZE_HEADING, Weight::SemiBold), solid(theme, "Text"));
    ui.painter().galley(pos2(x, text_top + 22.0), caption_g, solid(theme, "TextSubtle"));
    ui.add_space(20.0);
}

/// O título de uma tela (`PageTitle`, margem `0,22,0,6`) e a frase embaixo dele (`Subtitle`, com 26 depois).
pub fn page_title(ui: &mut Ui, theme: &Theme, title: &str, subtitle: &str) {
    ui.add_space(22.0);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 41.0), Sense::hover());
    widgets::text(ui, pos2(row.min.x, row.center().y), Align2::LEFT_CENTER, title, font(tokens::FONT_SIZE_PAGE, Weight::Display), solid(theme, "Text"));
    ui.add_space(6.0);
    paragraph(ui, subtitle, font(tokens::FONT_SIZE_SUBTITLE, Weight::Regular), solid(theme, "TextMuted"), 22.0);
    ui.add_space(26.0);
}

/// O topo de um cartão sem legenda: o ícone de 38 e o título (`Heading`) ao lado. Devolve a linha.
pub fn card_title(ui: &mut Ui, theme: &Theme, kind: Tile, g: &str, title: &str, bottom: f32) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    let icon_rect = Rect::from_min_size(rect.min, vec2(38.0, 38.0));
    tile(ui, theme, icon_rect, kind, g, 16.0, 11.0);
    widgets::text(ui, pos2(icon_rect.max.x + 14.0, rect.center().y), Align2::LEFT_CENTER, title, font(tokens::FONT_SIZE_HEADING, Weight::SemiBold), solid(theme, "Text"));
    ui.add_space(bottom);
    rect
}

/// Uma linha "nome … valor" (`Caption` 13 à esquerda e `Body` 13,5 à direita, linha de 21).
pub fn fact_row(ui: &mut Ui, theme: &Theme, name: &str, value: &str, bottom: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 21.0), Sense::hover());
    widgets::text(ui, rect.left_center(), Align2::LEFT_CENTER, name, font(13.0, Weight::Regular), solid(theme, "TextSubtle"));
    widgets::text(ui, rect.right_center(), Align2::RIGHT_CENTER, value, font(13.5, Weight::Regular), solid(theme, "Text"));
    ui.add_space(bottom);
}

/// Um link (`LinkButton`) numa linha própria, encostado à esquerda.
pub fn link(ui: &mut Ui, theme: &Theme, label: &str, size: f32) -> egui::Response {
    let f = font(size, Weight::SemiBold);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), (size * 1.21).ceil()), Sense::hover());
    widgets::link(ui, theme, rect.min, Align2::LEFT_TOP, label, f)
}

/// A barra de andamento (`ProgressBar`): o trilho e a parte feita com o degradê da marca e o brilho em volta.
pub fn progress_bar(ui: &Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, fraction: f32, track: Color32) {
    ui.painter().rect_filled(rect, 4.0, track);
    let w = rect.width() * fraction.clamp(0.0, 1.0);
    if w <= 0.0 {
        return;
    }
    let done = Rect::from_min_size(rect.min, vec2(w, rect.height()));
    ui.painter().add(Shape::Rect(RectShape::filled(done, 4.0, solid(theme, "Accent").gamma_multiply(0.45)).with_blur_width(8.0)));
    gradients.fill(ui.painter(), theme, "BrandGradient", done, 4.0);
}

/// O rótulo em cima de um controle (`Label`: 13 seminegrito e 7 embaixo).
pub fn label(ui: &mut Ui, theme: &Theme, value: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
    widgets::text(ui, rect.min, Align2::LEFT_TOP, value, font(13.0, Weight::SemiBold), solid(theme, "Text"));
    ui.add_space(7.0);
}

/// Uma legenda (`Caption`: 12, `TextSubtle`, linha de 17), com quebra de linha.
pub fn caption(ui: &mut Ui, theme: &Theme, value: &str, bottom: f32) {
    paragraph(ui, value, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"), 17.0);
    ui.add_space(bottom);
}

/// Um texto com quebra de linha na largura toda, com a altura da linha dada.
pub fn paragraph(ui: &mut Ui, value: &str, f: egui::FontId, fill: Color32, line_height: f32) {
    let width = ui.available_width();
    let lines = Lines::new(ui, value, Wrap::left(width, f, fill, line_height));
    let (rect, _) = ui.allocate_exact_size(vec2(width, lines.height()), Sense::hover());
    lines.paint(ui.painter(), rect.min);
}

/// A lista de escolher (`ComboBox`): 42 de altura, fundo `SurfaceSunken`, a seta à direita e as opções numa caixa por
/// cima de tudo. Devolve a opção escolhida neste quadro.
pub fn combo(ui: &mut Ui, theme: &Theme, id: &str, selected: usize, options: &[String]) -> Option<usize> {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, tokens::CONTROL_HEIGHT), Sense::hover());
    combo_at(ui, theme, rect, id, selected, options)
}

/// A lista de escolher numa caixa já calculada.
pub fn combo_at(ui: &mut Ui, theme: &Theme, rect: Rect, id: &str, selected: usize, options: &[String]) -> Option<usize> {
    combo_look(ui, theme, rect, id, selected, options, false)
}

/// A mesma lista em cima da aurora: vidro escuro e letra branca nos dois temas.
pub fn combo_glass(ui: &mut Ui, theme: &Theme, rect: Rect, id: &str, selected: usize, options: &[String]) -> Option<usize> {
    combo_look(ui, theme, rect, id, selected, options, true)
}

fn combo_look(ui: &mut Ui, theme: &Theme, rect: Rect, id: &str, selected: usize, options: &[String], glass: bool) -> Option<usize> {
    let popup_id = Id::unique(("lista", id));
    let open = ui.memory(|m| m.data.get_temp::<bool>(popup_id).unwrap_or(false));
    let response = widgets::hit(ui, rect);
    let border = if open {
        solid(theme, "Accent")
    } else if response.hovered() {
        solid(theme, "TextSubtle")
    } else if glass {
        Color32::from_white_alpha(0x40)
    } else {
        solid(theme, "BorderStrong")
    };
    let (fill, ink, arrow) = if glass {
        (super::paint::color(0xB30B1430), Color32::WHITE, Color32::from_white_alpha(0xB3))
    } else {
        (solid(theme, "SurfaceSunken"), solid(theme, "Text"), solid(theme, "TextMuted"))
    };
    ui.painter().rect(rect, 10.0, fill, Stroke::new(1.0, border), egui::StrokeKind::Inside);
    let text = options.get(selected).map_or("", String::as_str);
    widgets::text_trimmed(ui, pos2(rect.min.x + 14.0, rect.center().y - 9.0), text, font(14.0, Weight::Medium), ink, rect.width() - 14.0 - 38.0);
    chevron(ui, pos2(rect.max.x - 20.0, rect.center().y), arrow);
    if response.clicked() {
        ui.memory_mut(|m| m.data.insert_temp(popup_id, !open));
    }
    if !open {
        return None;
    }
    let mut picked = None;
    let area = egui::Area::new(popup_id.with("caixa"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos2(rect.min.x, rect.max.y + 4.0))
        .show(ui.ctx(), |area| {
            area.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let item_h = 9.0 + 18.0 + 9.0;
            let full = item_h * options.len() as f32;
            // Uma lista grande (as janelas abertas) rola, sem passar do fim da tela.
            let shown = full.min((area.ctx().content_rect().max.y - rect.max.y - 20.0).clamp(item_h * 4.0, item_h * 9.0));
            let (frame, _) = area.allocate_exact_size(vec2(rect.width(), shown + 8.0), Sense::hover());
            area.painter().add(Shape::Rect(RectShape::filled(frame.translate(vec2(0.0, 6.0)), 12.0, Color32::from_black_alpha(90)).with_blur_width(18.0)));
            area.painter().rect(frame, 12.0, solid(theme, "SurfaceRaised"), Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);
            let inside = frame.shrink(4.0);
            area.scope_builder(UiBuilder::new().max_rect(inside), |area| {
                widgets::scroll(area, "opcoes").max_height(shown).show(area, |area| {
                    let (list, _) = area.allocate_exact_size(vec2(inside.width(), full), Sense::hover());
                    for (i, option) in options.iter().enumerate() {
                        let item = Rect::from_min_size(pos2(list.min.x, list.min.y + item_h * i as f32), vec2(list.width(), item_h));
                        if !area.is_rect_visible(item) {
                            continue;
                        }
                        let r = widgets::hit(area, item);
                        if r.hovered() {
                            area.painter().rect_filled(item, 8.0, solid(theme, "SurfaceHover"));
                        }
                        let ink = if i == selected { solid(theme, "AccentText") } else { solid(theme, "Text") };
                        widgets::text_trimmed(area, pos2(item.min.x + 12.0, item.center().y - 9.0), option, font(14.0, Weight::Medium), ink, item.width() - 44.0);
                        if i == selected {
                            area.painter().label(pos2(item.max.x - 16.0, item.center().y), Align2::CENTER_CENTER, widgets::glyph::CHECK, icon(12.0), ink);
                        }
                        if r.clicked() {
                            picked = Some(i);
                        }
                    }
                });
            });
        });
    let clicked_outside = ui.input(|i| i.pointer.any_click()) && !area.response.contains_pointer() && !response.contains_pointer();
    if picked.is_some() || clicked_outside {
        ui.memory_mut(|m| m.data.insert_temp(popup_id, false));
    }
    picked.filter(|&i| i != selected)
}

/// A seta para baixo das listas (o `Path` da `ComboBox`), desenhada.
fn chevron(ui: &Ui, center: egui::Pos2, color: Color32) {
    let points = vec![center + vec2(-4.5, -2.0), center + vec2(0.0, 2.5), center + vec2(4.5, -2.0)];
    ui.painter().add(Shape::line(points, Stroke::new(1.4, color)));
}

/// Duas listas lado a lado com rótulo (as colunas `*`/`12`/`*` do XAML). `ratio`: a parte da esquerda (1,5* = 0,6).
pub struct Pair<'a> {
    pub ratio: f32,
    pub left: (&'a str, &'a str, usize, &'a [String]),
    pub right: (&'a str, &'a str, usize, &'a [String]),
}

/// Desenha duas listas lado a lado; devolve a escolha da esquerda e a da direita.
pub fn combo_pair(ui: &mut Ui, theme: &Theme, pair: Pair) -> (Option<usize>, Option<usize>) {
    let width = ui.available_width();
    let left_w = (width - 12.0) * pair.ratio;
    let (rect, _) = ui.allocate_exact_size(vec2(width, 16.0 + 7.0 + tokens::CONTROL_HEIGHT), Sense::hover());
    let mut column = |x: f32, w: f32, (title, id, selected, options): (&str, &str, usize, &[String])| {
        widgets::text(ui, pos2(x, rect.min.y), Align2::LEFT_TOP, title, font(13.0, Weight::SemiBold), solid(theme, "Text"));
        combo_at(ui, theme, Rect::from_min_size(pos2(x, rect.min.y + 23.0), vec2(w, tokens::CONTROL_HEIGHT)), id, selected, options)
    };
    let a = column(rect.min.x, left_w, pair.left);
    let b = column(rect.min.x + left_w + 12.0, width - left_w - 12.0, pair.right);
    ui.add_space(FIELD_GAP);
    (a, b)
}

/// A chave liga/desliga com o texto à esquerda (`Switch`): trilho de 44 × 24, ligado com o degradê do destaque.
pub fn switch(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, value: &mut bool, text: &str, bottom: f32) -> bool {
    let width = ui.available_width();
    let text_w = width - 44.0 - 16.0;
    let lines = Lines::new(ui, text, Wrap::left(text_w, font(tokens::FONT_SIZE_BODY, Weight::Regular), solid(theme, "Text"), 20.0));
    let text_h = lines.height();
    let (rect, response) = ui.allocate_exact_size(vec2(width, text_h.max(24.0)), Sense::click());
    lines.paint(ui.painter(), pos2(rect.min.x, rect.center().y - text_h / 2.0));
    let track = Rect::from_min_size(pos2(rect.max.x - 44.0, rect.center().y - 12.0), vec2(44.0, 24.0));
    if *value {
        gradients.fill(ui.painter(), theme, "AccentGradient", track, 12.0);
        ui.painter().circle_filled(pos2(track.max.x - 3.0 - 8.0, track.center().y), 8.0, Color32::WHITE);
    } else {
        ui.painter().rect(track, 12.0, solid(theme, "SurfaceHover"), Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);
        ui.painter().circle_filled(pos2(track.min.x + 3.0 + 8.0, track.center().y), 8.0, solid(theme, "TextMuted"));
    }
    ui.add_space(bottom);
    if response.clicked() {
        *value = !*value;
        return true;
    }
    false
}

/// Um campo de texto de 42 (`TextBox`) na largura toda.
pub fn text_field(ui: &mut Ui, theme: &Theme, value: &mut String, placeholder: &str, bottom: f32) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), tokens::CONTROL_HEIGHT), Sense::hover());
    let response = widgets::text_box(ui, theme, rect, value, placeholder, 14.0, vec2(14.0, 0.0));
    ui.add_space(bottom);
    response
}

/// Um campo de texto com rótulo numa coluna dada (para pares de campo e lista).
pub fn labeled_field_at(ui: &mut Ui, theme: &Theme, rect: Rect, title: &str, value: &mut String, placeholder: &str) -> egui::Response {
    widgets::text(ui, rect.min, Align2::LEFT_TOP, title, font(13.0, Weight::SemiBold), solid(theme, "Text"));
    let field = Rect::from_min_size(pos2(rect.min.x, rect.min.y + 23.0), vec2(rect.width(), tokens::CONTROL_HEIGHT));
    widgets::text_box(ui, theme, field, value, placeholder, 14.0, vec2(14.0, 0.0))
}

/// Um rótulo de lista numa coluna dada.
pub fn labeled_combo_at(ui: &mut Ui, theme: &Theme, rect: Rect, title: &str, id: &str, selected: usize, options: &[String]) -> Option<usize> {
    widgets::text(ui, rect.min, Align2::LEFT_TOP, title, font(13.0, Weight::SemiBold), solid(theme, "Text"));
    combo_at(ui, theme, Rect::from_min_size(pos2(rect.min.x, rect.min.y + 23.0), vec2(rect.width(), tokens::CONTROL_HEIGHT)), id, selected, options)
}

/// O título de um controle com o valor à direita (o `DockPanel` do rótulo e da legenda, com 6 embaixo).
pub fn value_row(ui: &mut Ui, theme: &Theme, title: &str, value: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 17.0), Sense::hover());
    widgets::text(ui, pos2(rect.min.x, rect.center().y), Align2::LEFT_CENTER, title, font(13.0, Weight::SemiBold), solid(theme, "Text"));
    widgets::text(ui, pos2(rect.max.x, rect.center().y), Align2::RIGHT_CENTER, value, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"));
    ui.add_space(6.0);
}

/// O controle deslizante (`Slider`): 24 de altura, trilho de 4 com o degradê até a bolinha branca de 16. Arrastar ou clicar
/// muda o valor, que anda de `step` em `step`. Devolve a resposta (para saber quando a pessoa soltou).
pub fn slider(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, value: &mut f64, range: (f64, f64, f64), bottom: f32) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let response = slider_at(ui, theme, gradients, rect, value, range, 1.0);
    ui.add_space(bottom);
    response
}

/// O controle deslizante numa caixa já calculada; `opacity` apaga o trilho (o mudo do mixer).
pub fn slider_at(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, value: &mut f64, (min, max, step): (f64, f64, f64), opacity: f32) -> egui::Response {
    let response = ui.interact(rect, ui.scope_id().with(("deslizante", rect.min.x as i32, rect.min.y as i32)), Sense::click_and_drag());
    let track = Rect::from_min_max(pos2(rect.min.x + 8.0, rect.center().y - 2.0), pos2(rect.max.x - 8.0, rect.center().y + 2.0));
    if let Some(pointer) = response.interact_pointer_pos()
        && (response.dragged() || response.clicked())
    {
        let fraction = ((pointer.x - track.min.x) / track.width()).clamp(0.0, 1.0) as f64;
        *value = snap(min + fraction * (max - min), min, max, step);
    }
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fraction = if max > min { ((*value - min) / (max - min)).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let x = track.min.x + track.width() * fraction;
    // Sem som, o controle inteiro fica pela metade (a `Opacity` do `Slider`).
    let mut painter = ui.painter().clone();
    painter.multiply_opacity(opacity);
    painter.rect_filled(track, 2.0, solid(theme, "BorderStrong"));
    if x > track.min.x {
        gradients.fill(&painter, theme, "AccentGradient", Rect::from_min_max(track.min, pos2(x, track.max.y)), 2.0);
    }
    let knob = pos2(x, rect.center().y);
    painter.add(Shape::Rect(RectShape::filled(Rect::from_center_size(knob, vec2(16.0, 16.0)), 8.0, solid(theme, "Accent").gamma_multiply(0.7)).with_blur_width(10.0)));
    painter.circle(knob, 7.0, Color32::WHITE, Stroke::new(2.0, solid(theme, "Accent")));
    response
}

/// O valor no passo mais perto, dentro da faixa.
pub fn snap(value: f64, min: f64, max: f64, step: f64) -> f64 {
    let stepped = if step > 0.0 { min + ((value - min) / step).round() * step } else { value };
    stepped.clamp(min, max)
}

/// Uma tecla desenhada (`KeyCap`): `SurfaceRaised`, borda mais grossa embaixo, letra mono 12. Devolve a largura usada.
pub fn key_cap(ui: &Ui, theme: &Theme, left: Pos2, height: f32, text: &str) -> f32 {
    // Os símbolos (⏯ ⏭) não existem na fonte mono do egui: vão na fonte do texto, que cai na de emoji do Windows.
    let mono = if text.is_ascii() || text.chars().all(|c| ('\u{2190}'..='\u{21FF}').contains(&c)) { egui::FontId::monospace(12.0) } else { font(12.0, Weight::Regular) };
    let width = (widgets::text_width(ui, text, mono.clone()) + 16.0).max(30.0);
    let rect = Rect::from_min_size(left, vec2(width, height));
    ui.painter().rect_filled(rect, 6.0, solid(theme, "BorderStrong"));
    ui.painter().rect_filled(Rect::from_min_max(rect.min + vec2(1.0, 1.0), rect.max - vec2(1.0, 2.0)), 5.0, solid(theme, "SurfaceRaised"));
    ui.painter().label(rect.center() - vec2(0.0, 0.5), Align2::CENTER_CENTER, text, mono, solid(theme, "Text"));
    width + 6.0
}

/// Um botão com texto ao lado de uma legenda à direita (`MinHeight 34`, `MinWidth 172`), como o "Testar microfone": a
/// legenda quebra na largura que sobra. Devolve o clique do botão.
pub fn caption_with_button(ui: &mut Ui, theme: &Theme, caption: &str, button: &str, glyph: Option<&str>, bottom: f32) -> egui::Response {
    caption_with_button_ink(ui, theme, (caption, "TextSubtle"), button, glyph, bottom)
}

/// [`caption_with_button`] com a legenda na cor dada.
pub fn caption_with_button_ink(ui: &mut Ui, theme: &Theme, (caption, ink): (&str, &str), button: &str, glyph: Option<&str>, bottom: f32) -> egui::Response {
    let width = ui.available_width();
    let button_w = (widgets::text_width(ui, button, font(14.0, Weight::SemiBold)) + 28.0 + if glyph.is_some() { 22.0 } else { 0.0 }).max(172.0);
    let text_w = width - button_w - 12.0;
    let lines = Lines::new(ui, caption, Wrap::left(text_w, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, ink), 17.0));
    let text_h = lines.height();
    let (rect, _) = ui.allocate_exact_size(vec2(width, text_h.max(34.0)), Sense::hover());
    lines.paint(ui.painter(), pos2(rect.min.x, rect.center().y - text_h / 2.0));
    let b = Rect::from_min_size(pos2(rect.max.x - button_w, rect.center().y - 17.0), vec2(button_w, 34.0));
    let response = icon_text_button(ui, theme, b, glyph, button);
    ui.add_space(bottom);
    response
}

/// Um botão comum com um ícone opcional antes do texto, centralizados.
pub fn icon_text_button(ui: &mut Ui, theme: &Theme, rect: Rect, glyph: Option<&str>, label: &str) -> egui::Response {
    let response = widgets::button(ui, theme, rect, "", 14.0);
    let ink = solid(theme, "Text");
    let text_w = widgets::text_width(ui, label, font(14.0, Weight::SemiBold));
    let total = text_w + if glyph.is_some() { 22.0 } else { 0.0 };
    let mut x = rect.center().x - total / 2.0;
    if let Some(g) = glyph {
        ui.painter().label(pos2(x, rect.center().y), Align2::LEFT_CENTER, g, icon(14.0), ink);
        x += 22.0;
    }
    ui.painter().label(pos2(x, rect.center().y), Align2::LEFT_CENTER, label, font(14.0, Weight::SemiBold), ink);
    response
}

/// Uma lista de escolher com o botão de procurar de novo à direita (o microfone e a saída da voz). Devolve a escolha e
/// se o botão foi clicado.
pub fn combo_with_refresh(ui: &mut Ui, theme: &Theme, id: &str, selected: usize, options: &[String], tooltip: &str) -> (Option<usize>, bool) {
    let width = ui.available_width();
    let (row, _) = ui.allocate_exact_size(vec2(width, tokens::CONTROL_HEIGHT), Sense::hover());
    let picked = combo_at(ui, theme, Rect::from_min_max(row.min, pos2(row.max.x - 44.0, row.max.y)), id, selected, options);
    let button = Rect::from_min_size(pos2(row.max.x - 36.0, row.center().y - 18.0), vec2(36.0, 36.0));
    let refresh = widgets::icon_button(ui, theme, button, "\u{E72C}", 14.0, tooltip).clicked();
    ui.add_space(FIELD_GAP);
    (picked, refresh)
}
