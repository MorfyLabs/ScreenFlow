//! O ícone do programa na cor do tema (`BrandLogo.AppIcon` e o `RenderIcon` da bandeja): o símbolo sobre um quadrado
//! escuro arredondado e, na bandeja, a bolinha do que está acontecendo.

use super::logo_paths::{BODY, PLAY, SOURCE};
use super::vector;
use egui::Color32;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Transform};

/// A bolinha no canto do ícone da bandeja.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Badge {
    #[default]
    None,
    /// Ao vivo (rosa).
    Live,
    /// Assistindo (ciano).
    Watching,
    /// Na voz (verde).
    Voice,
}

fn paint(color: Color32) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(color.r(), color.g(), color.b(), color.a()));
    paint.anti_alias = true;
    paint
}

fn rounded_square(size: f32, radius: f32) -> Option<tiny_skia::Path> {
    // Um arco de 90 graus por curva de Bézier.
    const K: f32 = 0.552_284_8;
    let (r, k) = (radius, radius * (1.0 - K));
    let mut path = PathBuilder::new();
    path.move_to(r, 0.0);
    path.line_to(size - r, 0.0);
    path.cubic_to(size - k, 0.0, size, k, size, r);
    path.line_to(size, size - r);
    path.cubic_to(size, size - k, size - k, size, size - r, size);
    path.line_to(r, size);
    path.cubic_to(k, size, 0.0, size - k, 0.0, size - r);
    path.line_to(0.0, r);
    path.cubic_to(0.0, k, k, 0.0, r, 0.0);
    path.close();
    path.finish()
}

/// O ícone em `size`×`size` pixels RGBA com alfa reto (o que o Windows, o PNG e o egui pedem).
pub fn render(size: u32, accent: Color32, badge: Badge) -> Vec<u8> {
    let Some(mut pixmap) = Pixmap::new(size, size) else { return Vec::new() };
    let side = size as f32;
    if let Some(square) = rounded_square(side, side * 0.22) {
        pixmap.fill_path(&square, &paint(Color32::from_rgb(0x0B, 0x0B, 0x12)), FillRule::Winding, Transform::identity(), None);
    }
    // Margem de uns 17% em volta do símbolo.
    let scale = side * 0.66 / SOURCE.0;
    let place = Transform::from_row(scale, 0.0, 0.0, scale, (side - SOURCE.0 * scale) / 2.0, (side - SOURCE.1 * scale) / 2.0);
    for (path, color) in [(BODY, accent), (PLAY, Color32::WHITE)] {
        if let Some(path) = vector::parse(path) {
            pixmap.fill_path(&path, &paint(color), FillRule::EvenOdd, place, None);
        }
    }
    let dot = match badge {
        Badge::None => None,
        Badge::Live => Some(Color32::from_rgb(0xFF, 0x4D, 0x8D)),
        Badge::Watching => Some(Color32::from_rgb(0x22, 0xD3, 0xEE)),
        Badge::Voice => Some(Color32::from_rgb(0x2E, 0xE6, 0xA6)),
    };
    if let Some(color) = dot {
        let radius = side * 0.2;
        let center = side - radius - side * 0.04;
        // O anel escuro faz a bolinha aparecer em cima da logo e de qualquer barra de tarefas.
        for (r, color) in [(radius + side * 0.075, Color32::from_rgb(0x0A, 0x10, 0x22)), (radius, color)] {
            if let Some(circle) = Rect::from_xywh(center - r, center - r, r * 2.0, r * 2.0).and_then(PathBuilder::from_oval) {
                pixmap.fill_path(&circle, &paint(color), FillRule::Winding, Transform::identity(), None);
            }
        }
    }
    pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

/// O ícone em PNG.
pub fn png(size: u32, accent: Color32) -> Option<Vec<u8>> {
    let pixels = render(size, accent, Badge::None);
    let mut out = std::io::Cursor::new(Vec::new());
    image::write_buffer_with_format(&mut out, &pixels, size, size, image::ExtendedColorType::Rgba8, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}
