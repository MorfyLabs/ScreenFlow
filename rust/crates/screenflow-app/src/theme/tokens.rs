//! Os tokens que não dependem do tema (`Themes/Tokens.xaml`): tamanhos de letra, espaçamentos, raios e tempos de animação.
//! Medidas em pixels lógicos (DIP), como no WPF.

pub const FONT_SIZE_CAPTION: f32 = 12.0;
pub const FONT_SIZE_BODY: f32 = 14.0;
pub const FONT_SIZE_SUBTITLE: f32 = 15.0;
pub const FONT_SIZE_HEADING: f32 = 18.0;
pub const FONT_SIZE_TITLE: f32 = 24.0;
pub const FONT_SIZE_HERO: f32 = 30.0;
pub const FONT_SIZE_PAGE: f32 = 34.0;
pub const FONT_SIZE_DISPLAY: f32 = 40.0;

/// Margem (esquerda, cima, direita, baixo).
pub type Thickness = (f32, f32, f32, f32);

pub const STACK_GAP: Thickness = (0.0, 0.0, 0.0, 20.0);
pub const FIELD_GAP: Thickness = (0.0, 0.0, 0.0, 14.0);
pub const LABEL_GAP: Thickness = (0.0, 0.0, 0.0, 7.0);
pub const CONTROL_PADDING: Thickness = (14.0, 0.0, 14.0, 0.0);
pub const CARD_PADDING: Thickness = (24.0, 24.0, 24.0, 24.0);
pub const PAGE_PADDING: Thickness = (40.0, 8.0, 40.0, 40.0);

pub const RADIUS_SM: f32 = 8.0;
pub const RADIUS_MD: f32 = 10.0;
pub const RADIUS_LG: f32 = 16.0;
pub const RADIUS_XL: f32 = 20.0;
pub const RADIUS_PILL: f32 = 999.0;

pub const CONTROL_HEIGHT: f32 = 42.0;
pub const CONTENT_MAX_WIDTH: f32 = 1240.0;
pub const FAST_SECONDS: f32 = 0.12;
pub const MEDIUM_SECONDS: f32 = 0.22;

/// A janela principal (`MainWindow.xaml`).
pub const WINDOW_SIZE: (f32, f32) = (1320.0, 860.0);
pub const WINDOW_MIN_SIZE: (f32, f32) = (1000.0, 660.0);
pub const CAPTION_HEIGHT: f32 = 36.0;
pub const RESIZE_BORDER: f32 = 6.0;
