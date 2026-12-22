//! A logo do ScreenFlow (`BrandLogo.cs`): o S na cor de destaque do tema e o triângulo na cor do texto. Rasterizada no
//! tamanho exato em pixels e guardada até mudar o tamanho ou as cores.

use super::logo_paths::{BODY, PLAY, SOURCE};
use super::vector::{self, Layer};
use egui::{Color32, Painter, Rect, TextureHandle, TextureOptions, pos2};
use std::sync::OnceLock;

fn paths() -> &'static (tiny_skia::Path, tiny_skia::Path) {
    static PATHS: OnceLock<(tiny_skia::Path, tiny_skia::Path)> = OnceLock::new();
    PATHS.get_or_init(|| (vector::parse(BODY).expect("logo: S"), vector::parse(PLAY).expect("logo: triângulo")))
}

/// A proporção do desenho (largura / altura).
pub fn aspect() -> f32 {
    SOURCE.0 / SOURCE.1
}

/// A imagem da logo em `width`×`height` pixels.
pub fn image(width: usize, height: usize, body: Color32, play: Color32) -> egui::ColorImage {
    let (s, triangle) = paths();
    vector::render(&[Layer { path: s, color: body }, Layer { path: triangle, color: play }], SOURCE, width, height)
}

/// As logos já desenhadas (tamanho em pixels e cores).
#[derive(Default)]
pub struct Logos {
    cache: Vec<((usize, usize, Color32, Color32), TextureHandle)>,
}

impl Logos {
    /// Desenha a logo centrada na caixa, mantendo a proporção.
    pub fn paint(&mut self, painter: &Painter, rect: Rect, body: Color32, play: Color32) {
        let ppp = painter.ctx().pixels_per_point();
        let (w, h) = ((rect.width() * ppp).round() as usize, (rect.height() * ppp).round() as usize);
        if w == 0 || h == 0 {
            return;
        }
        let key = (w, h, body, play);
        let texture = match self.cache.iter().find(|(k, _)| *k == key) {
            Some((_, t)) => t.clone(),
            None => {
                if self.cache.len() > 16 {
                    drop(self.cache.remove(0));
                }
                let t = painter.ctx().load_texture("logo", image(w, h, body, play), TextureOptions::LINEAR);
                self.cache.push((key, t.clone()));
                t
            }
        };
        painter.image(texture.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
}
