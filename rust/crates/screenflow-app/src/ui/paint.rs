//! Cores e degradês do tema no egui. Um degradê vira uma textura pequena esticada sobre a caixa (o WPF mede o degradê
//! relativo à caixa, então esticar dá o mesmo desenho), guardada até o tema mudar.

use crate::theme::{Brush, Theme};
use egui::{Color32, ColorImage, CornerRadius, Painter, Rect, Shape, TextureHandle, TextureOptions, epaint::RectShape, pos2};
use std::collections::HashMap;

/// 0xAARRGGBB → cor do egui.
pub fn color(argb: u32) -> Color32 {
    Color32::from_rgba_unmultiplied((argb >> 16) as u8, (argb >> 8) as u8, argb as u8, (argb >> 24) as u8)
}

/// A mesma cor com outra opacidade (0 a 1, multiplicada pela que ela já tem).
pub fn fade(argb: u32, opacity: f32) -> Color32 {
    let alpha = ((argb >> 24) as f32 * opacity.clamp(0.0, 1.0)).round() as u32;
    color((argb & 0x00FF_FFFF) | (alpha << 24))
}

/// Lado da textura de um degradê. Linear: a cor muda devagar e a GPU interpola entre os pontos.
const SIDE: usize = 96;

/// As pixels de um degradê numa caixa de `side`×`side` (cada pixel lido no centro dele).
pub fn rasterize(brush: &Brush, side: usize) -> ColorImage {
    let mut pixels = Vec::with_capacity(side * side);
    for y in 0..side {
        for x in 0..side {
            let (u, v) = ((x as f64 + 0.5) / side as f64, (y as f64 + 0.5) / side as f64);
            pixels.push(color(brush.at(brush.position(u, v))));
        }
    }
    ColorImage::new([side, side], pixels)
}

/// As texturas dos degradês do tema em uso.
#[derive(Default)]
pub struct Gradients {
    textures: HashMap<String, TextureHandle>,
    /// A foto de cada pessoa, pelo id dela.
    photos: HashMap<String, TextureHandle>,
}

/// O id de uma pessoa como as fotos o guardam: aceita com ou sem traços, e o id de uma mensagem ("pessoa:número").
fn person_key(id: &str) -> String {
    id.split(':').next().unwrap_or_default().replace('-', "")
}

impl Gradients {
    /// Esquece as texturas (o tema mudou).
    pub fn clear(&mut self) {
        self.textures.clear();
    }

    /// Troca a foto de alguém (nada: volta a inicial do nome).
    pub fn set_photo(&mut self, person: &str, photo: Option<TextureHandle>) {
        match photo {
            Some(photo) => self.photos.insert(person_key(person), photo),
            None => self.photos.remove(&person_key(person)),
        };
    }

    pub fn photo(&self, person: &str) -> Option<egui::TextureId> {
        self.photos.get(&person_key(person)).map(TextureHandle::id)
    }

    fn texture(&mut self, ctx: &egui::Context, name: &str, brush: &Brush) -> &TextureHandle {
        self.textures
            .entry(name.to_string())
            .or_insert_with(|| ctx.load_texture(format!("degrade-{name}"), rasterize(brush, SIDE), TextureOptions::LINEAR))
    }

    /// Pinta um degradê do tema na caixa, com os cantos arredondados. Chave desconhecida: não pinta nada.
    pub fn fill(&mut self, painter: &Painter, theme: &Theme, key: &str, rect: Rect, radius: impl Into<CornerRadius>) {
        let Some(brush) = theme.brush(key) else { return };
        let id = self.texture(painter.ctx(), key, brush).id();
        painter.add(textured(rect, radius.into(), id));
    }

    /// Pinta um degradê qualquer (guardado pelo nome, que tem que ser único para aquele degradê).
    pub fn fill_brush(&mut self, painter: &Painter, name: &str, brush: &Brush, rect: Rect, radius: impl Into<CornerRadius>) {
        let id = self.texture(painter.ctx(), name, brush).id();
        painter.add(textured(rect, radius.into(), id));
    }

    /// O brilho dos cantos do fundo (`WindowGlow`).
    pub fn glow(&mut self, painter: &Painter, theme: &Theme, rect: Rect) {
        for (i, brush) in theme.glow.iter().enumerate() {
            let id = self.texture(painter.ctx(), &format!("WindowGlow{i}"), brush).id();
            painter.add(textured(rect, CornerRadius::ZERO, id));
        }
    }
}

fn textured(rect: Rect, radius: CornerRadius, texture: egui::TextureId) -> Shape {
    let shape = RectShape::filled(rect, radius, Color32::WHITE).with_texture(texture, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
    Shape::Rect(shape)
}

/// Sombra suave embaixo de um cartão (`DropShadowEffect` do WPF: desfoque, deslocamento para baixo e opacidade).
pub fn shadow(painter: &Painter, rect: Rect, radius: f32, blur: f32, depth: f32, opacity: f32) {
    let rect = rect.translate(egui::vec2(0.0, depth));
    let shape = RectShape::filled(rect, radius, Color32::from_black_alpha((255.0 * opacity) as u8)).with_blur_width(blur);
    painter.add(Shape::Rect(shape));
}
