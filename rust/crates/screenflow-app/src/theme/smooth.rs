//! (1.8.4) Degradês do fundo sem quinas e sem faixas, porta de `SmoothGradient.cs`. Um degradê de três pontos tem "dobras"
//! nos pontos; aqui ele vira dezenas de pontos numa curva suave, e por cima vai um brilho de cantos com a cor do tema. O
//! ruído fino do WPF (`Grain.cs`) não é preciso: o egui com wgpu já espalha os degraus de 8 bits (dithering).

use super::{Brush, Shape};

const STEPS: usize = 24;

/// Suavização de 5ª ordem: 0 e 1 nas pontas, sem inclinação nelas.
pub fn smoother(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Mistura de duas cores ARGB pela curva suave (arredonda como o `Math.Round` do .NET: meio para o par).
pub fn mix(a: u32, b: u32, amount: f64) -> u32 {
    let t = smoother(amount);
    let channel = |shift: u32| {
        let x = ((a >> shift) & 0xFF) as f64;
        let y = ((b >> shift) & 0xFF) as f64;
        ((x + (y - x) * t).round_ties_even().clamp(0.0, 255.0) as u32) << shift
    };
    channel(24) | channel(16) | channel(8) | channel(0)
}

/// Refaz um degradê de pontos soltos como um de muitos pontos: entre cada par a cor anda por uma curva suave.
pub fn smooth(stops: &[(u32, f64)], start: (f64, f64), end: (f64, f64)) -> Brush {
    let mut anchors = stops.to_vec();
    anchors.sort_by(|a, b| a.1.total_cmp(&b.1));
    let shape = Shape::Linear { start, end };
    let mut out = Vec::new();
    match anchors.len() {
        0 => {}
        1 => {
            out.push((anchors[0].0, 0.0));
            out.push((anchors[0].0, 1.0));
        }
        _ => {
            for pair in anchors.windows(2) {
                let (from, to) = (pair[0], pair[1]);
                for step in 0..STEPS {
                    let amount = step as f64 / STEPS as f64;
                    out.push((mix(from.0, to.0, amount), from.1 + (to.1 - from.1) * amount));
                }
            }
            let last = anchors[anchors.len() - 1];
            out.push(last);
            if anchors[0].1 > 0.0 {
                out.insert(0, (anchors[0].0, 0.0));
            }
            if last.1 < 1.0 {
                out.push((last.0, 1.0));
            }
        }
    }
    Brush { shape, stops: out }
}

/// Uma mancha de cor que some devagar a partir de um centro.
fn glow(color: u32, peak_alpha: u8, center: (f64, f64), radius: (f64, f64)) -> Brush {
    let rgb = color & 0x00FF_FFFF;
    let stops = (0..=STEPS)
        .map(|step| {
            let t = step as f64 / STEPS as f64;
            let alpha = (peak_alpha as f64 * (1.0 - smoother(t))).round_ties_even() as u32;
            ((alpha << 24) | rgb, t)
        })
        .collect();
    Brush { shape: Shape::Radial { center, radius }, stops }
}

/// O brilho do fundo: a cor de destaque no canto de cima à esquerda (forte) e a vizinha no de baixo à direita (fraca).
pub fn window_glow(accent: u32, neighbor: u32, dark: bool) -> [Brush; 2] {
    [
        glow(accent, if dark { 0x30 } else { 0x3A }, (0.06, 0.02), (0.85, 0.95)),
        glow(neighbor, if dark { 0x22 } else { 0x2C }, (0.98, 1.0), (0.8, 0.9)),
    ]
}
