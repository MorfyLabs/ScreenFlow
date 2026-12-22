//! O tema da 1.8.5 (`Themes/*.xaml` + `ThemeManager.cs` + `SmoothGradient.cs`): as cores de cada chave no modo escuro ou
//! claro, pintadas por cima com a cor do tema escolhida, o degradê do fundo suavizado e o brilho dos cantos. Sem egui: o
//! resultado são cores 0xAARRGGBB e degradês em coordenadas relativas (0 a 1), como no WPF.

mod base;
pub mod smooth;
pub mod tokens;

use screenflow_settings::color_themes::{self, ColorTheme};
use std::collections::HashMap;

/// Modo do tema (as configurações guardam `Dark` ou `Light`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Dark,
    Light,
}

/// Forma do degradê em coordenadas relativas à caixa (0,0 = canto de cima à esquerda; 1,1 = de baixo à direita).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Linear { start: (f64, f64), end: (f64, f64) },
    Radial { center: (f64, f64), radius: (f64, f64) },
}

/// Um degradê como está nos dicionários (pontos fixos).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gradient {
    pub shape: Shape,
    pub stops: &'static [(u32, f64)],
}

/// Um degradê montado: a forma e os pontos (cor 0xAARRGGBB, posição de 0 a 1), em ordem.
#[derive(Clone, Debug, PartialEq)]
pub struct Brush {
    pub shape: Shape,
    pub stops: Vec<(u32, f64)>,
}

impl Brush {
    /// A cor na posição `t` (0 a 1), interpolada em linha reta entre os pontos (como o WPF com `SRgbLinearInterpolation`).
    pub fn at(&self, t: f64) -> u32 {
        let Some(first) = self.stops.first() else { return 0 };
        if t <= first.1 {
            return first.0;
        }
        for pair in self.stops.windows(2) {
            let ((a, ta), (b, tb)) = (pair[0], pair[1]);
            if t <= tb {
                let span = tb - ta;
                let k = if span <= 0.0 { 1.0 } else { (t - ta) / span };
                return lerp(a, b, k);
            }
        }
        self.stops[self.stops.len() - 1].0
    }

    /// A posição (0 a 1) de um ponto relativo da caixa neste degradê.
    pub fn position(&self, x: f64, y: f64) -> f64 {
        match self.shape {
            Shape::Linear { start, end } => {
                let (dx, dy) = (end.0 - start.0, end.1 - start.1);
                let length = dx * dx + dy * dy;
                if length <= 0.0 {
                    return 0.0;
                }
                (((x - start.0) * dx + (y - start.1) * dy) / length).clamp(0.0, 1.0)
            }
            Shape::Radial { center, radius } => {
                let rx = if radius.0 <= 0.0 { 1e-9 } else { radius.0 };
                let ry = if radius.1 <= 0.0 { 1e-9 } else { radius.1 };
                (((x - center.0) / rx).powi(2) + ((y - center.1) / ry).powi(2)).sqrt().min(1.0)
            }
        }
    }
}

/// Mistura linear de duas cores ARGB.
pub fn lerp(a: u32, b: u32, t: f64) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |shift: u32| {
        let x = ((a >> shift) & 0xFF) as f64;
        let y = ((b >> shift) & 0xFF) as f64;
        ((x + (y - x) * t).round().clamp(0.0, 255.0) as u32) << shift
    };
    channel(24) | channel(16) | channel(8) | channel(0)
}

/// As cores de uma chave num dicionário-base.
pub struct Base {
    pub colors: &'static [(&'static str, u32)],
    pub solids: &'static [(&'static str, u32)],
    pub gradients: &'static [(&'static str, Gradient)],
}

pub use base::{DARK, LIGHT};

/// O tema em uso: o que o `ThemeManager.Apply` deixa no dicionário 0.
#[derive(Clone, Debug)]
pub struct Theme {
    pub mode: Mode,
    pub color: ColorTheme,
    solids: HashMap<&'static str, u32>,
    colors: HashMap<&'static str, u32>,
    brushes: HashMap<&'static str, Brush>,
    /// O brilho dos cantos (`WindowGlow`): duas manchas radiais, por cima do degradê do fundo.
    pub glow: [Brush; 2],
}

impl Theme {
    /// O modo e a cor do tema (id das configurações; desconhecido = menta).
    pub fn new(mode: Mode, color_theme: Option<&str>) -> Self {
        let dark = mode == Mode::Dark;
        let base = if dark { &DARK } else { &LIGHT };
        let mut solids: HashMap<&'static str, u32> = base.solids.iter().copied().collect();
        let mut colors: HashMap<&'static str, u32> = base.colors.iter().copied().collect();
        let mut brushes: HashMap<&'static str, Brush> =
            base.gradients.iter().map(|(k, g)| (*k, Brush { shape: g.shape, stops: g.stops.to_vec() })).collect();
        let color = color_themes::resolve(color_theme);
        // A menta é o tema dos arquivos; as outras cores trocam o fundo, o texto e o destaque por cima deles.
        if color != color_themes::DEFAULT {
            let palette = color_themes::palette(color, dark);
            for (key, argb) in &palette.solids {
                solids.insert(key, *argb);
            }
            if let Some(accent) = palette.solid("Accent") {
                colors.insert("AccentColor", accent);
            }
            for (key, list) in &palette.gradients {
                if let Some(brush) = brushes.get_mut(key)
                    && brush.stops.len() == list.len()
                {
                    for (stop, argb) in brush.stops.iter_mut().zip(list) {
                        stop.0 = *argb;
                    }
                }
            }
        }
        // Smooth (1.8.4): degradê do fundo em muitos pontos, brilho dos cantos e as superfícies translúcidas.
        if let Some(window) = brushes.get("WindowGradient") {
            let smoothed = smooth::smooth(&window.stops, (0.0, 0.0), (1.0, 1.0));
            brushes.insert("WindowGradient", smoothed);
        }
        let accent = solids.get("Accent").copied().unwrap_or(0xFF2E8B57);
        let neighbor = solids.get("Violet").copied().unwrap_or(0xFF9370DB);
        let glow = smooth::window_glow(accent, neighbor, dark);
        let soft = |key: &str, alpha: u8, fallback: u32| color_themes::with_alpha(solids.get(key).copied().unwrap_or(fallback), alpha);
        let chat = soft("Background", if dark { 0xB0 } else { 0xC4 }, 0xFF000000);
        let rail = soft("SurfaceSunken", if dark { 0xC8 } else { 0xD2 }, 0xFF000000);
        solids.insert("ChatGlass", chat);
        solids.insert("RailGlass", rail);
        Theme { mode, color, solids, colors, brushes, glow }
    }

    pub fn dark(&self) -> bool {
        self.mode == Mode::Dark
    }

    /// A cor sólida de uma chave (pincel ou `Color`), ou rosa-choque se a chave não existe (para ver o erro na tela).
    pub fn solid(&self, key: &str) -> u32 {
        self.try_solid(key).unwrap_or(0xFFFF00FF)
    }

    pub fn try_solid(&self, key: &str) -> Option<u32> {
        self.solids.get(key).or_else(|| self.colors.get(key)).copied()
    }

    /// Um degradê pela chave.
    pub fn brush(&self, key: &str) -> Option<&Brush> {
        self.brushes.get(key)
    }
}
