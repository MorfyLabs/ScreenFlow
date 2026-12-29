//! O desenho das telas em egui: cores, degradês, fontes e o estilo base dos controles.

pub mod server_card;
pub mod live_banner;
pub mod app_icon;
pub mod avatar;
pub mod dialog;
pub mod fonts;
pub mod form;
pub mod menu;
pub mod popover;
pub mod mixer;
pub mod logo;
mod logo_paths;
pub mod paint;
pub mod soft;
pub mod spectrum;
pub mod toast;
pub mod vector;
pub mod widgets;

use crate::theme::{Theme, tokens};
use egui::{Context, CornerRadius, Stroke, Visuals};
use paint::color;

/// Aplica o tema ao estilo do egui: fundo, texto, seleção, bordas e raios, como os estilos de `Controls.xaml`.
pub fn apply_style(ctx: &Context, theme: &Theme) {
    let mut visuals = if theme.dark() { Visuals::dark() } else { Visuals::light() };
    let solid = |key: &str| color(theme.solid(key));
    visuals.override_text_color = Some(solid("Text"));
    visuals.panel_fill = solid("Background");
    visuals.window_fill = solid("SurfaceRaised");
    visuals.window_stroke = Stroke::new(1.0, solid("BorderStrong"));
    visuals.window_corner_radius = CornerRadius::same(tokens::RADIUS_LG as u8);
    visuals.menu_corner_radius = CornerRadius::same(tokens::RADIUS_MD as u8);
    visuals.extreme_bg_color = solid("SurfaceSunken");
    visuals.faint_bg_color = solid("Surface");
    visuals.hyperlink_color = solid("AccentText");
    visuals.warn_fg_color = solid("Warning");
    visuals.error_fg_color = solid("Danger");
    // O texto de exemplo das caixas, a seleção (o `SelectionBrush` do WPF aparece com 40%) e o cursor.
    visuals.weak_text_color = Some(solid("TextSubtle"));
    visuals.selection.bg_fill = solid("Accent").gamma_multiply(0.4);
    visuals.selection.stroke = Stroke::new(1.0, solid("Text"));
    visuals.text_cursor.stroke = Stroke::new(1.0, solid("Accent"));
    let radius = CornerRadius::same(tokens::RADIUS_MD as u8);
    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = solid("Surface");
    widgets.noninteractive.weak_bg_fill = solid("Surface");
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, solid("Border"));
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, solid("Text"));
    widgets.noninteractive.corner_radius = radius;
    widgets.inactive.bg_fill = solid("SurfaceRaised");
    widgets.inactive.weak_bg_fill = solid("SurfaceRaised");
    widgets.inactive.bg_stroke = Stroke::new(1.0, solid("Border"));
    widgets.inactive.fg_stroke = Stroke::new(1.0, solid("Text"));
    widgets.inactive.corner_radius = radius;
    widgets.hovered.bg_fill = solid("SurfaceHover");
    widgets.hovered.weak_bg_fill = solid("SurfaceHover");
    widgets.hovered.bg_stroke = Stroke::new(1.0, solid("BorderStrong"));
    widgets.hovered.fg_stroke = Stroke::new(1.0, solid("Text"));
    widgets.hovered.corner_radius = radius;
    widgets.hovered.expansion = 0.0;
    widgets.active.bg_fill = solid("SurfaceHover");
    widgets.active.weak_bg_fill = solid("SurfaceHover");
    widgets.active.bg_stroke = Stroke::new(1.0, solid("AccentBorder"));
    widgets.active.fg_stroke = Stroke::new(1.0, solid("Text"));
    widgets.active.corner_radius = radius;
    widgets.active.expansion = 0.0;
    widgets.open = widgets.active;
    // O `bg_fill` só aparece na barra de rolagem (os controles são desenhados por aqui): as cores do `ScrollThumb`.
    widgets.inactive.bg_fill = solid("BorderStrong");
    widgets.hovered.bg_fill = solid("TextSubtle");
    widgets.active.bg_fill = solid("TextMuted");
    ctx.set_visuals(visuals);
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(tokens::CONTROL_PADDING.0, 6.0);
        style.spacing.interact_size.y = 24.0;
        style.animation_time = tokens::MEDIUM_SECONDS;
        style.spacing.scroll = scroll_style();
        style.override_font_id = Some(fonts::font(tokens::FONT_SIZE_BODY, fonts::Weight::Regular));
    });
}

/// A barra de rolagem da 1.8.5 (`PageScroll`): 8 de largura a 3 da borda, por cima do conteúdo e à vista sempre que há o
/// que rolar, sem o fundo nem o desbotado do egui.
fn scroll_style() -> egui::style::ScrollStyle {
    egui::style::ScrollStyle {
        floating: true,
        bar_width: 8.0,
        floating_width: 8.0,
        floating_allocated_width: 0.0,
        bar_outer_margin: 3.0,
        handle_min_length: 24.0,
        foreground_color: false,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        dormant_handle_opacity: 1.0,
        active_handle_opacity: 1.0,
        interact_handle_opacity: 1.0,
        fade: egui::style::ScrollFadeStyle { strength: 0.0, size: 0.0 },
        ..egui::style::ScrollStyle::solid()
    }
}
