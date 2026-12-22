//! Figurinhas de exemplo para as fotos das telas (como `DemoData.Stickers.cs`), desenhadas aqui mesmo com o desenhista de
//! software: selos com texto (estáticos), um coração batendo e uma buzina (animados). A buzina da versão em C# tem som;
//! aqui vai sem som (o som de exemplo precisa do Opus do FFmpeg, que esta parte não usa). Cada uma passa pelo mesmo
//! montador das figurinhas que as pessoas criam.

use crate::snapshot;
use crate::ui::fonts::{self, Weight, font};
use egui::epaint::{Mesh, PathShape, PathStroke, TextShape, Vertex, WHITE_UV};
use egui::{Color32, Context, Pos2, Shape, Stroke, Vec2, pos2, vec2};
use screenflow_media::sticker::{Sticker, StickerFrame, StickerFrameFormat};
use screenflow_media::sticker_library::StickerLibrary;
use uuid::Uuid;

/// O lado da figurinha em pontos (desenhada com escala 2: 320 pixels, como as da versão em C#).
const SIDE: f32 = 160.0;

/// Desenha `frames` quadros com `draw(painter, quadro)` e monta a figurinha.
fn build(frames: usize, delay_ms: i32, draw: impl Fn(&egui::Painter, usize)) -> Option<Vec<u8>> {
    let ctx = Context::default();
    ctx.set_fonts(fonts::definitions(None));
    let mut list = Vec::with_capacity(frames);
    for i in 0..frames {
        let image = snapshot::capture(&ctx, (SIDE, SIDE), 2.0, 2, |ui| draw(ui.painter(), i));
        let [w, h] = image.resolution();
        let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
        let rgba = image::RgbaImage::from_raw(w as u32, h as u32, bytes)?;
        let mut png = std::io::Cursor::new(Vec::new());
        rgba.write_to(&mut png, image::ImageFormat::Png).ok()?;
        list.push(StickerFrame {
            delay_ms: if frames > 1 { delay_ms } else { 0 },
            x: 0,
            y: 0,
            width: w as i32,
            height: h as i32,
            format: StickerFrameFormat::Png,
            color: png.into_inner(),
            alpha: Vec::new(),
        });
    }
    let side = (SIDE * 2.0) as i32;
    Sticker::write(side, side, &list, 0, &[], 0).ok()
}

fn rotate(point: Vec2, angle: f32) -> Vec2 {
    let (s, c) = angle.sin_cos();
    vec2(point.x * c - point.y * s, point.x * s + point.y * c)
}

/// O contorno de um retângulo arredondado de `size` em volta de `center`, girado `angle` radianos.
fn rounded(center: Pos2, size: Vec2, radius: f32, angle: f32) -> Vec<Pos2> {
    let half = size / 2.0 - Vec2::splat(radius);
    let corners = [(half.x, half.y, 0.0), (-half.x, half.y, 90.0), (-half.x, -half.y, 180.0), (half.x, -half.y, 270.0)];
    let mut points = Vec::new();
    for (x, y, start) in corners {
        for step in 0..=6 {
            let a = (start + step as f32 * 15.0f32).to_radians();
            let local = vec2(x + radius * a.cos(), y + radius * a.sin());
            points.push(center + rotate(local, angle));
        }
    }
    points
}

/// Um polígono convexo pintado com um degradê da esquerda para a direita.
fn gradient(points: &[Pos2], from: Color32, to: Color32) -> Shape {
    let (min, max) = points.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.x), b.max(p.x)));
    let color = |p: Pos2| {
        let t = ((p.x - min) / (max - min).max(1.0)).clamp(0.0, 1.0);
        Color32::from_rgb(
            (from.r() as f32 + (to.r() as f32 - from.r() as f32) * t) as u8,
            (from.g() as f32 + (to.g() as f32 - from.g() as f32) * t) as u8,
            (from.b() as f32 + (to.b() as f32 - from.b() as f32) * t) as u8,
        )
    };
    let center = points.iter().fold(Vec2::ZERO, |s, p| s + p.to_vec2()) / points.len() as f32;
    let mut mesh = Mesh::default();
    mesh.vertices.push(Vertex { pos: center.to_pos2(), uv: WHITE_UV, color: color(center.to_pos2()) });
    for p in points {
        mesh.vertices.push(Vertex { pos: *p, uv: WHITE_UV, color: color(*p) });
    }
    let n = points.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    Shape::mesh(mesh)
}

/// Um selo com texto, inclinado, com o degradê escolhido.
pub fn badge(text: &str, from: Color32, to: Color32, degrees: f32) -> Option<Vec<u8>> {
    build(1, 0, |painter, _| {
        let angle = degrees.to_radians();
        let center = pos2(SIDE / 2.0, SIDE / 2.0);
        let galley = painter.layout_no_wrap(text.to_owned(), font(if text.chars().count() > 3 { 34.0 } else { 46.0 }, Weight::Bold), Color32::WHITE);
        let size = vec2((galley.size().x + 44.0).max(78.0), 92.0);
        let shadow: Vec<Pos2> = rounded(center + vec2(0.0, 5.0), size, 20.0, angle);
        painter.add(Shape::convex_polygon(shadow, Color32::from_black_alpha(70), Stroke::NONE));
        let outline = rounded(center, size, 20.0, angle);
        painter.add(PathShape::closed_line(outline.clone(), PathStroke::new(9.0, Color32::WHITE)));
        painter.add(gradient(&outline, from, to));
        let offset = rotate(-galley.size() / 2.0, angle);
        let mut shadow_text = TextShape::new(center + offset + vec2(0.0, 2.5), galley.clone(), Color32::from_black_alpha(90));
        shadow_text.angle = angle;
        shadow_text.override_text_color = Some(Color32::from_black_alpha(90));
        painter.add(shadow_text);
        let mut shape = TextShape::new(center + offset, galley, Color32::WHITE);
        shape.angle = angle;
        painter.add(shape);
    })
}

/// O contorno de um coração de `size` em volta de `center`.
fn heart_points(center: Pos2, size: f32) -> Vec<Pos2> {
    (0..64)
        .map(|i| {
            let t = i as f32 / 64.0 * std::f32::consts::TAU;
            let x = 16.0 * t.sin().powi(3);
            let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
            center + vec2(x, -y) * (size / 34.0)
        })
        .collect()
}

/// Um coração batendo duas vezes e descansando (16 quadros), com brilhos em volta.
pub fn heart() -> Option<Vec<u8>> {
    build(16, 70, |painter, i| {
        let t = i as f32 / 16.0;
        let beat = if t < 0.5 { (t * std::f32::consts::PI * 4.0).sin().max(0.0) } else { 0.0 };
        let center = pos2(SIDE / 2.0, SIDE / 2.0 + 4.0);
        let size = 92.0 * (1.0 + 0.14 * beat);
        let points = heart_points(center, size);
        // O coração não é convexo: um leque a partir do centro cobre ele inteiro (o centro fica dentro).
        let mut mesh = Mesh::default();
        let top = Color32::from_rgb(0xFF, 0x7A, 0xA8);
        let bottom = Color32::from_rgb(0xE1, 0x1D, 0x48);
        let (min, max) = points.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.y), b.max(p.y)));
        let shade = |p: Pos2| {
            let k = ((p.y - min) / (max - min)).clamp(0.0, 1.0);
            Color32::from_rgb(
                (top.r() as f32 + (bottom.r() as f32 - top.r() as f32) * k) as u8,
                (top.g() as f32 + (bottom.g() as f32 - top.g() as f32) * k) as u8,
                (top.b() as f32 + (bottom.b() as f32 - top.b() as f32) * k) as u8,
            )
        };
        mesh.vertices.push(Vertex { pos: center, uv: WHITE_UV, color: shade(center) });
        for p in &points {
            mesh.vertices.push(Vertex { pos: *p, uv: WHITE_UV, color: shade(*p) });
        }
        let n = points.len() as u32;
        for k in 0..n {
            mesh.add_triangle(0, 1 + k, 1 + (k + 1) % n);
        }
        // A borda branca é um coração um pouco maior por baixo (um traço faria uma ponta comprida no bico de baixo).
        let border = heart_points(center + vec2(0.0, 1.0), size * 1.1);
        let n_border = border.len() as u32;
        let mut under = Mesh::default();
        under.vertices.push(Vertex { pos: center, uv: WHITE_UV, color: Color32::WHITE });
        for p in &border {
            under.vertices.push(Vertex { pos: *p, uv: WHITE_UV, color: Color32::WHITE });
        }
        for k in 0..n_border {
            under.add_triangle(0, 1 + k, 1 + (k + 1) % n_border);
        }
        painter.add(Shape::mesh(under));
        painter.add(Shape::mesh(mesh));
        painter.add(Shape::ellipse_filled(center + vec2(-size * 0.2, -size * 0.18), vec2(size * 0.1, size * 0.06), Color32::from_white_alpha(120)));
        for (k, (x, y)) in [(22.0, 30.0), (138.0, 26.0), (140.0, 128.0), (20.0, 120.0)].into_iter().enumerate() {
            let glow = ((t * 2.0 + k as f32 * 0.25) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
            sparkle(painter, pos2(x, y), 5.0 + 4.0 * glow);
        }
    })
}

/// Um brilho de quatro pontas.
fn sparkle(painter: &egui::Painter, center: Pos2, size: f32) {
    let points: Vec<Pos2> = (0..8)
        .map(|k| {
            let a = k as f32 * std::f32::consts::FRAC_PI_4;
            let r = if k % 2 == 0 { size } else { size * 0.28 };
            center + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    for k in 0..points.len() {
        painter.add(Shape::convex_polygon(vec![center, points[k], points[(k + 1) % points.len()]], Color32::WHITE, Stroke::NONE));
    }
}

/// Uma buzina de festa com as ondas saindo (12 quadros).
pub fn horn() -> Option<Vec<u8>> {
    build(12, 90, |painter, i| {
        let t = i as f32 / 12.0;
        let mouth = pos2(98.0, 80.0);
        let cone = [pos2(30.0, 72.0), pos2(30.0, 88.0), pos2(mouth.x, mouth.y + 30.0), pos2(mouth.x, mouth.y - 30.0)];
        painter.add(Shape::convex_polygon(cone.to_vec(), Color32::WHITE, Stroke::new(8.0, Color32::WHITE)));
        painter.add(gradient(&cone, Color32::from_rgb(0xF5, 0x9E, 0x0B), Color32::from_rgb(0xEC, 0x48, 0x99)));
        painter.add(Shape::ellipse_filled(mouth, vec2(9.0, 30.0), Color32::from_rgb(0xFB, 0xBF, 0x24)));
        painter.add(Shape::rect_filled(egui::Rect::from_center_size(pos2(26.0, 80.0), vec2(14.0, 22.0)), 4.0, Color32::from_rgb(0x7C, 0x3A, 0xED)));
        for k in 0..3 {
            let phase = (t + k as f32 / 3.0) % 1.0;
            let radius = 16.0 + phase * 40.0;
            let alpha = ((1.0 - phase) * 255.0) as u8;
            let arc: Vec<Pos2> = (0..=12).map(|s| mouth + vec2(8.0, 0.0) + Vec2::angled((-45.0 + s as f32 * 7.5).to_radians()) * radius).collect();
            painter.add(PathShape::line(arc, PathStroke::new(5.0, Color32::from_rgba_unmultiplied(0x38, 0xBD, 0xF8, alpha))));
        }
    })
}

/// Enche a biblioteca de exemplo: dois pacotes, favoritas e recentes, para o painel das figurinhas ter o que mostrar.
/// Não faz nada se já tiver pacotes. Devolve o id do pacote "Reações".
pub fn fill(library: &StickerLibrary) -> Option<Uuid> {
    if let Some(first) = library.packs().first() {
        return Some(first.id);
    }
    let ana = Uuid::parse_str("0d6f3a52-8b1e-4c9a-a7f2-5e3b9c1d2f42").ok()?;
    let reactions = library.create_pack(Some("Reações"), "Ana Lu", ana)?;
    let matches = library.create_pack(Some("Campeonato"), "PC da Sala", Uuid::nil())?;
    let rgb = Color32::from_rgb;
    let badges: [(&str, Color32, Color32, f32, &[&str]); 6] = [
        ("GG", rgb(0x7C, 0x5C, 0xFF), rgb(0xE2, 0x55, 0xA1), -8.0, &["vitória", "jogo"]),
        ("BOA!", rgb(0x22, 0xC5, 0x5E), rgb(0x0E, 0xA5, 0xE9), 6.0, &["parabéns"]),
        ("KKKK", rgb(0xF5, 0x9E, 0x0B), rgb(0xEF, 0x44, 0x44), -5.0, &["risada", "rir"]),
        ("F", rgb(0x47, 0x55, 0x69), rgb(0x1E, 0x29, 0x3B), 0.0, &["luto", "perdemos"]),
        ("AFK", rgb(0x06, 0xB6, 0xD4), rgb(0x63, 0x66, 0xF1), 4.0, &["ausente", "já volto"]),
        ("OPA", rgb(0xEC, 0x48, 0x99), rgb(0xF9, 0x73, 0x16), -10.0, &["oi"]),
    ];
    let mut gg = None;
    for (text, from, to, angle, tags) in badges {
        let tags: Vec<String> = tags.iter().map(|t| t.to_string()).collect();
        if let Some(data) = badge(text, from, to, angle) {
            let added = library.add(&data, Some(text.trim_end_matches('!')), Some(&tags), Some(reactions.id), false);
            if text == "GG" {
                gg = added.map(|info| info.id);
            }
        }
    }
    let heart = heart().and_then(|data| library.add(&data, Some("coração batendo"), Some(&["amor".into(), "valeu".into()]), Some(reactions.id), false));
    let horn = horn().and_then(|data| library.add(&data, Some("buzina da vitória"), Some(&["festa".into()]), Some(matches.id), false));
    if let Some(id) = &gg {
        library.add_to_pack(matches.id, id);
    }
    for info in [&heart, &horn].into_iter().flatten() {
        library.set_favorite(&info.id, true);
    }
    for id in [gg, heart.map(|i| i.id), horn.map(|i| i.id)].into_iter().flatten() {
        library.mark_used(&id);
    }
    Some(reactions.id)
}
