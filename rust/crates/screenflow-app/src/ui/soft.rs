//! Um desenhista de software para o egui: transforma a saída de um quadro (triângulos com cor e textura) em pixels, sem
//! placa de vídeo. Serve para fotografar as telas em teste (Linux ou o CI do Windows) e comparar com as fotos da 1.8.5.
//! Mistura em espaço gama com alfa pré-multiplicado, como o desenhista wgpu do egui.

use egui::epaint::{ClippedPrimitive, Primitive, Vertex};
use egui::{Color32, ColorImage, TextureId, TexturesDelta};
use std::collections::HashMap;

/// As texturas que o egui pediu, e a imagem final.
#[derive(Default)]
pub struct SoftRenderer {
    textures: HashMap<TextureId, ColorImage>,
}

impl SoftRenderer {
    /// Aplica as mudanças de textura de um quadro.
    pub fn update(&mut self, delta: &TexturesDelta) {
        for (id, change) in delta.set.iter().flat_map(|(id, changes)| changes.iter().map(move |c| (id, c))) {
            let egui::ImageData::Color(image) = &change.image;
            match change.pos {
                None => {
                    self.textures.insert(*id, (**image).clone());
                }
                Some([x0, y0]) => {
                    let Some(target) = self.textures.get_mut(id) else { continue };
                    let width = target.width();
                    for y in 0..image.height() {
                        for x in 0..image.width() {
                            let (tx, ty) = (x0 + x, y0 + y);
                            if tx < width && ty < target.height() {
                                target.pixels_mut()[ty * width + tx] = image.pixels()[y * image.width() + x];
                            }
                        }
                    }
                }
            }
        }
    }

    /// Esquece as texturas liberadas no quadro (depois de desenhar).
    pub fn free(&mut self, delta: &TexturesDelta) {
        for id in &delta.free {
            self.textures.remove(id);
        }
    }

    /// Desenha os triângulos numa imagem de `size` pixels (o fundo começa transparente).
    pub fn render(&self, primitives: &[ClippedPrimitive], pixels_per_point: f32, size: [usize; 2]) -> ColorImage {
        let [width, height] = size;
        let mut target = vec![[0f32; 4]; width * height];
        for primitive in primitives {
            let Primitive::Mesh(mesh) = &primitive.primitive else { continue };
            let clip = primitive.clip_rect;
            let clip_x0 = ((clip.min.x * pixels_per_point).round().max(0.0)) as usize;
            let clip_y0 = ((clip.min.y * pixels_per_point).round().max(0.0)) as usize;
            let clip_x1 = ((clip.max.x * pixels_per_point).round().max(0.0) as usize).min(width);
            let clip_y1 = ((clip.max.y * pixels_per_point).round().max(0.0) as usize).min(height);
            let texture = self.textures.get(&mesh.texture_id);
            for tri in mesh.indices.as_chunks::<3>().0 {
                let mut v = [&mesh.vertices[tri[0] as usize], &mesh.vertices[tri[1] as usize], &mesh.vertices[tri[2] as usize]];
                let mut p = v.map(|v| (subpixel(v.pos.x * pixels_per_point), subpixel(v.pos.y * pixels_per_point)));
                let mut area = edge(p[0], p[1], p[2]);
                if area == 0 {
                    continue;
                }
                if area < 0 {
                    // Sempre no mesmo sentido, para a regra das bordas valer.
                    v.swap(1, 2);
                    p.swap(1, 2);
                    area = -area;
                }
                let range = |from: i64, to: i64, low: usize, high: usize| (from.div_euclid(SUBPIXELS).max(low as i64), (to.div_euclid(SUBPIXELS) + 1).min(high as i64));
                let (min_x, max_x) = range(p.iter().map(|q| q.0).min().unwrap_or(0), p.iter().map(|q| q.0).max().unwrap_or(0), clip_x0, clip_x1);
                let (min_y, max_y) = range(p.iter().map(|q| q.1).min().unwrap_or(0), p.iter().map(|q| q.1).max().unwrap_or(0), clip_y0, clip_y1);
                if min_x >= max_x || min_y >= max_y {
                    continue;
                }
                let sides = [(p[1], p[2]), (p[2], p[0]), (p[0], p[1])];
                // O pixel em cima da linha é só do triângulo de quem ela é a borda de cima ou da esquerda, como nas placas:
                // dois vizinhos nunca pintam o mesmo pixel.
                let least = sides.map(|(a, b)| if b.1 < a.1 || (b.1 == a.1 && b.0 > a.0) { 0 } else { 1 });
                let step = sides.map(|(a, b)| -(b.1 - a.1) * SUBPIXELS);
                // Uma peça de uma cor só não precisa misturar os cantos em cada pixel.
                let flat_uv = v[0].uv == v[1].uv && v[1].uv == v[2].uv;
                let flat = (flat_uv && v[0].color == v[1].color && v[1].color == v[2].color).then(|| shade(&v, [1.0, 0.0, 0.0], texture));
                for y in min_y..max_y {
                    let first = (min_x * SUBPIXELS + SUBPIXELS / 2, y * SUBPIXELS + SUBPIXELS / 2);
                    let mut w = sides.map(|(a, b)| edge(a, b, first));
                    for x in min_x..max_x {
                        if w[0] >= least[0] && w[1] >= least[1] && w[2] >= least[2] {
                            let color = flat.unwrap_or_else(|| shade(&v, w.map(|w| w as f32 / area as f32), texture));
                            let dst = &mut target[y as usize * width + x as usize];
                            let k = 1.0 - color[3];
                            for i in 0..4 {
                                dst[i] = color[i] + dst[i] * k;
                            }
                        }
                        for i in 0..3 {
                            w[i] += step[i];
                        }
                    }
                }
            }
        }
        let pixels = target
            .iter()
            .map(|p| {
                let q = |x: f32| (x * 255.0).round().clamp(0.0, 255.0) as u8;
                Color32::from_rgba_premultiplied(q(p[0]), q(p[1]), q(p[2]), q(p[3]))
            })
            .collect();
        ColorImage::new(size, pixels)
    }
}

/// As posições dos cantos são arredondadas para 1/256 de pixel, como nas placas: as contas das bordas ficam exatas.
const SUBPIXELS: i64 = 256;

fn subpixel(v: f32) -> i64 {
    (v * SUBPIXELS as f32).round() as i64
}

fn edge(a: (i64, i64), b: (i64, i64), c: (i64, i64)) -> i64 {
    (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
}

fn channels(c: Color32) -> [f32; 4] {
    [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, c.a() as f32 / 255.0]
}

fn shade(v: &[&Vertex; 3], w: [f32; 3], texture: Option<&ColorImage>) -> [f32; 4] {
    let mut color = [0f32; 4];
    let (mut u, mut t) = (0f32, 0f32);
    for i in 0..3 {
        let c = channels(v[i].color);
        for k in 0..4 {
            color[k] += c[k] * w[i];
        }
        u += v[i].uv.x * w[i];
        t += v[i].uv.y * w[i];
    }
    if let Some(texture) = texture {
        let sample = bilinear(texture, u, t);
        for k in 0..4 {
            color[k] *= sample[k];
        }
    }
    color
}

fn bilinear(texture: &ColorImage, u: f32, v: f32) -> [f32; 4] {
    let (w, h) = (texture.width(), texture.height());
    let x = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
    let y = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let px = |x: usize, y: usize| channels(texture.pixels()[y * w + x]);
    let (a, b, c, d) = (px(x0, y0), px(x1, y0), px(x0, y1), px(x1, y1));
    let mut out = [0f32; 4];
    for k in 0..4 {
        out[k] = (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect, Stroke, StrokeKind, epaint, pos2, vec2};

    /// Uma borda translúcida da mesma cor do fundo não aparece: nenhum pixel é pintado duas vezes.
    #[test]
    fn neighbouring_triangles_never_paint_the_same_pixel() {
        let color = Color32::from_rgba_unmultiplied(0x22, 0xD3, 0xEE, 0x26);
        let rect = Rect::from_min_size(pos2(10.0, 10.0), vec2(38.0, 38.0));
        let shape = epaint::RectShape::new(rect, 11.0, color, Stroke::new(1.0, color), StrokeKind::Inside);
        let mut mesh = egui::Mesh::default();
        epaint::Tessellator::new(2.0, Default::default(), [1, 1], vec![]).tessellate_rect(&shape, &mut mesh);
        let primitive = ClippedPrimitive { clip_rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(60.0, 60.0)), primitive: Primitive::Mesh(mesh) };
        let image = SoftRenderer::default().render(&[primitive], 2.0, [120, 120]);
        let most = image.pixels().iter().map(|p| p.a()).max();
        assert_eq!(most, Some(color.a()));
        // E nenhum fica sem pintar no meio.
        assert!((21..95).all(|i| image.pixels()[58 * 120 + i].a() == color.a() && image.pixels()[i * 120 + 58].a() == color.a()));
    }
}
