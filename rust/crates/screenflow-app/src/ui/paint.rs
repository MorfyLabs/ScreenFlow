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
    pictures: Pictures,
    /// As figurinhas das conversas.
    pub stickers: crate::sticker_art::ChatArt,
    /// Os GIFs das conversas, animados, pelo arquivo de cada um.
    pub gifs: crate::sticker_art::ChatArt,
}

/// As imagens do chat (e os emojis dos servidores), pelo arquivo de cada uma. A tela pede o que vai mostrar; as que não
/// aparecem há mais tempo saem quando passam do limite.
#[derive(Default)]
struct Pictures {
    known: HashMap<String, (Slot, u64)>,
    wanted: Vec<String>,
    tick: u64,
}

enum Slot {
    Ready(TextureHandle),
    Failed,
}

/// O que há para mostrar de uma imagem.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Look {
    Loading,
    Failed,
    Ready(egui::TextureId, egui::Vec2),
}

/// Quanto as imagens abertas podem ocupar na memória de vídeo.
const MAX_PICTURE_BYTES: usize = 192 * 1024 * 1024;

impl Pictures {
    fn trim(&mut self) {
        let bytes = |slot: &Slot| if let Slot::Ready(texture) = slot { texture.byte_size() } else { 0 };
        let mut total: usize = self.known.values().map(|(slot, _)| bytes(slot)).sum();
        while total > MAX_PICTURE_BYTES {
            let Some(oldest) = self.known.iter().min_by_key(|(_, (_, used))| *used).map(|(id, _)| id.clone()) else { return };
            total -= self.known.remove(&oldest).map_or(0, |(slot, _)| bytes(&slot));
        }
    }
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

    /// A imagem de um arquivo. Se ainda não está aberta, fica pedida (veja [`Self::take_wanted`]).
    pub fn picture(&mut self, id: &str) -> Look {
        self.pictures.tick += 1;
        match self.pictures.known.get_mut(id) {
            Some((slot, used)) => {
                *used = self.pictures.tick;
                match slot {
                    Slot::Ready(texture) => Look::Ready(texture.id(), texture.resolution_vec2()),
                    Slot::Failed => Look::Failed,
                }
            }
            None => {
                self.pictures.wanted.push(id.to_owned());
                Look::Loading
            }
        }
    }

    /// A imagem, só se já está aberta (não pede).
    pub fn known_picture(&self, id: &str) -> Look {
        match self.pictures.known.get(id) {
            Some((Slot::Ready(texture), _)) => Look::Ready(texture.id(), texture.resolution_vec2()),
            _ => Look::Loading,
        }
    }

    /// As imagens que a tela quis mostrar e não tinha.
    pub fn take_wanted(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pictures.wanted)
    }

    /// A imagem abriu (nada: não abriu ou não chegou).
    pub fn set_picture(&mut self, id: &str, texture: Option<TextureHandle>) {
        self.pictures.tick += 1;
        self.pictures.known.insert(id.to_owned(), (texture.map_or(Slot::Failed, Slot::Ready), self.pictures.tick));
        self.pictures.trim();
    }

    /// Esquece a imagem: ela é pedida de novo.
    pub fn forget_picture(&mut self, id: &str) {
        self.pictures.known.remove(id);
    }

    /// Pinta uma imagem cobrindo a caixa toda (`UniformToFill`: o que sobra de um lado fica de fora).
    pub fn cover(painter: &Painter, texture: egui::TextureId, size: egui::Vec2, rect: Rect, radius: impl Into<CornerRadius>) {
        let scale = (rect.width() / size.x.max(1.0)).max(rect.height() / size.y.max(1.0));
        let used = rect.size() / (size * scale).max(egui::vec2(1.0, 1.0));
        let uv = Rect::from_center_size(pos2(0.5, 0.5), used.min(egui::vec2(1.0, 1.0)));
        painter.add(RectShape::filled(rect, radius, Color32::WHITE).with_texture(texture, uv));
    }

    /// Pinta uma imagem inteira dentro da caixa, no meio.
    pub fn contain(painter: &Painter, texture: egui::TextureId, size: egui::Vec2, rect: Rect) {
        let scale = (rect.width() / size.x.max(1.0)).min(rect.height() / size.y.max(1.0));
        painter.add(textured(Rect::from_center_size(rect.center(), size * scale), CornerRadius::ZERO, texture));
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
