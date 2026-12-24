//! A bolinha de alguém (`AvatarView` + `AvatarColors`): a foto, ou a inicial do nome sobre a cor da pessoa (sempre a
//! mesma para o mesmo PC), com a bolinha do status no canto.

use crate::i18n::PainterTr as _;
use super::fonts::{Weight, font};
use super::paint::{Gradients, color};
use crate::theme::{Brush, Shape, Theme};
use egui::{Align2, Color32, Painter, Pos2, Rect, Stroke, TextureId, pos2, vec2};

/// As seis cores dos avatares (degradê de 45° e a cor da letra), na ordem do C#.
pub const PALETTE: [(u32, u32, u32); 6] = [
    (0xFF2EE6A6, 0xFF22D3EE, 0xFF03231A),
    (0xFF8B6CFF, 0xFFFF4D8D, 0xFFFFFFFF),
    (0xFF22D3EE, 0xFF5B9BFF, 0xFF04202A),
    (0xFFFFB547, 0xFFFF4D8D, 0xFF2A1204),
    (0xFF5B9BFF, 0xFF8B6CFF, 0xFFFFFFFF),
    (0xFFFF4D8D, 0xFFFF7A59, 0xFFFFFFFF),
];

/// A cor de um id: a soma dos 16 bytes do Guid, módulo 6 (a ordem dos bytes não muda a soma).
pub fn palette_index(id: &[u8; 16]) -> usize {
    id.iter().map(|b| *b as usize).sum::<usize>() % PALETTE.len()
}

/// O degradê de uma cor da paleta: `LinearGradientBrush(de, para, 45)` (do canto de cima à esquerda para (cos 45°, sen 45°)).
pub fn brush(index: usize) -> Brush {
    let (from, to, _) = PALETTE[index % PALETTE.len()];
    let end = std::f64::consts::FRAC_1_SQRT_2;
    Brush { shape: Shape::Linear { start: (0.0, 0.0), end: (end, end) }, stops: vec![(from, 0.0), (to, 1.0)] }
}

/// A primeira letra ou número do nome, em maiúscula ("?" sem nenhuma).
pub fn initial(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into())
}

/// O status escolhido pela pessoa (a bolinha no canto).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Online,
    Idle,
    DoNotDisturb,
    Invisible,
}

impl Status {
    /// A chave da cor da bolinha (`AvatarView.StatusBrushKey`).
    pub fn brush_key(self) -> &'static str {
        match self {
            Status::Idle => "Warning",
            Status::DoNotDisturb => "Danger",
            Status::Invisible => "TextSubtle",
            Status::Online => "Success",
        }
    }
}

/// O que desenhar numa bolinha.
pub struct Avatar<'a> {
    pub name: &'a str,
    pub palette: usize,
    pub photo: Option<TextureId>,
    pub font_size: f32,
}

/// Desenha o avatar num círculo inscrito na caixa.
pub fn paint(painter: &Painter, gradients: &mut Gradients, rect: Rect, avatar: &Avatar) {
    let radius = rect.width().min(rect.height()) / 2.0;
    let circle = Rect::from_center_size(rect.center(), vec2(radius * 2.0, radius * 2.0));
    if let Some(photo) = avatar.photo {
        // Foto redonda: o egui recorta pelos cantos arredondados do retângulo com textura.
        let shape = egui::epaint::RectShape::filled(circle, radius, Color32::WHITE)
            .with_texture(photo, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
        painter.add(egui::Shape::Rect(shape));
        return;
    }
    let index = avatar.palette % PALETTE.len();
    gradients.fill_brush(painter, &format!("avatar{index}"), &brush(index), circle, radius);
    let text = color(PALETTE[index].2);
    painter.label(circle.center() + vec2(0.0, 0.5), Align2::CENTER_CENTER, initial(avatar.name), font(avatar.font_size, Weight::Bold), text);
}

/// A bolinha do status no canto de baixo à direita, com a borda na cor do fundo em volta.
pub fn status_dot(painter: &Painter, theme: &Theme, rect: Rect, status: Status, ring: &str, size: f32, border: f32) {
    let center = Pos2::new(rect.max.x - size / 2.0 + 2.0, rect.max.y - size / 2.0 + 2.0);
    painter.circle(center, size / 2.0, color(theme.solid(status.brush_key())), Stroke::new(border, color(theme.solid(ring))));
}
