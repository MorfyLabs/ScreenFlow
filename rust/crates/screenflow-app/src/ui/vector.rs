//! Desenhos vetoriais (a logo, ícones desenhados à mão no XAML): o caminho no formato do WPF/SVG é rasterizado com o
//! tiny-skia numa imagem do tamanho exato em pixels, com antisserrilhado e preenchimento par-ímpar, e vira textura.

use egui::{Color32, ColorImage};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};

/// Lê um caminho com os comandos absolutos M, L, C, Q, H, V e Z (os que o app usa). `None`: comando desconhecido.
pub fn parse(data: &str) -> Option<tiny_skia::Path> {
    let mut builder = PathBuilder::new();
    let mut tokens = Tokens::new(data);
    let mut command = None;
    let mut current = (0.0f32, 0.0f32);
    while let Some(token) = tokens.next() {
        let cmd = match token {
            Token::Command(c) => {
                command = Some(c);
                if c == 'Z' || c == 'z' {
                    builder.close();
                    continue;
                }
                c
            }
            Token::Number(n) => {
                tokens.push_back(n);
                command?
            }
        };
        match cmd {
            'M' => {
                let (x, y) = (tokens.number()?, tokens.number()?);
                builder.move_to(x, y);
                current = (x, y);
                // Números soltos depois de um M são linhas.
                command = Some('L');
            }
            'L' => {
                let (x, y) = (tokens.number()?, tokens.number()?);
                builder.line_to(x, y);
                current = (x, y);
            }
            'H' => {
                let x = tokens.number()?;
                builder.line_to(x, current.1);
                current.0 = x;
            }
            'V' => {
                let y = tokens.number()?;
                builder.line_to(current.0, y);
                current.1 = y;
            }
            'C' => {
                let v: Vec<f32> = (0..6).map(|_| tokens.number()).collect::<Option<_>>()?;
                builder.cubic_to(v[0], v[1], v[2], v[3], v[4], v[5]);
                current = (v[4], v[5]);
            }
            'Q' => {
                let v: Vec<f32> = (0..4).map(|_| tokens.number()).collect::<Option<_>>()?;
                builder.quad_to(v[0], v[1], v[2], v[3]);
                current = (v[2], v[3]);
            }
            _ => return None,
        }
    }
    builder.finish()
}

enum Token {
    Command(char),
    Number(f32),
}

struct Tokens<'a> {
    rest: &'a str,
    pending: Option<f32>,
}

impl<'a> Tokens<'a> {
    fn new(data: &'a str) -> Self {
        Tokens { rest: data, pending: None }
    }

    fn push_back(&mut self, n: f32) {
        self.pending = Some(n);
    }

    fn number(&mut self) -> Option<f32> {
        match self.next()? {
            Token::Number(n) => Some(n),
            Token::Command(_) => None,
        }
    }

    fn next(&mut self) -> Option<Token> {
        if let Some(n) = self.pending.take() {
            return Some(Token::Number(n));
        }
        self.rest = self.rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        let first = self.rest.chars().next()?;
        if first.is_ascii_alphabetic() && first != 'e' && first != 'E' {
            self.rest = &self.rest[1..];
            return Some(Token::Command(first));
        }
        let mut end = 0;
        let bytes = self.rest.as_bytes();
        let mut seen_dot = false;
        while end < bytes.len() {
            let c = bytes[end];
            let ok = c.is_ascii_digit()
                || ((c == b'-' || c == b'+') && (end == 0 || bytes[end - 1] == b'e' || bytes[end - 1] == b'E'))
                || (c == b'.' && !seen_dot)
                || ((c == b'e' || c == b'E') && end > 0);
            if !ok {
                break;
            }
            seen_dot |= c == b'.';
            end += 1;
        }
        if end == 0 {
            return None;
        }
        let number = self.rest[..end].parse().ok()?;
        self.rest = &self.rest[end..];
        Some(Token::Number(number))
    }
}

/// Uma camada do desenho: o caminho e a cor.
pub struct Layer<'a> {
    pub path: &'a tiny_skia::Path,
    pub color: Color32,
}

/// Desenha as camadas (em coordenadas de `source`) centradas numa imagem de `width`×`height` pixels, mantendo a proporção.
pub fn render(layers: &[Layer], source: (f32, f32), width: usize, height: usize) -> ColorImage {
    let Some(mut pixmap) = Pixmap::new(width.max(1) as u32, height.max(1) as u32) else {
        return ColorImage::filled([width.max(1), height.max(1)], Color32::TRANSPARENT);
    };
    let scale = (width as f32 / source.0).min(height as f32 / source.1);
    let dx = (width as f32 - source.0 * scale) / 2.0;
    let dy = (height as f32 - source.1 * scale) / 2.0;
    let transform = Transform::from_row(scale, 0.0, 0.0, scale, dx, dy);
    for layer in layers {
        let mut paint = Paint::default();
        let [r, g, b, a] = layer.color.to_srgba_unmultiplied();
        paint.set_color_rgba8(r, g, b, a);
        paint.anti_alias = true;
        pixmap.fill_path(layer.path, &paint, FillRule::EvenOdd, transform, None);
    }
    ColorImage::from_rgba_premultiplied([pixmap.width() as usize, pixmap.height() as usize], pixmap.data())
}
