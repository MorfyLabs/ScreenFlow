//! Os 10 temas de cor (1.4.1), um de cada cor, escolhidos por cada pessoa no próprio PC (não vão para a sala). Cada um
//! pinta o destaque (botões, seleção, degradês) e tinge o fundo com a mesma cor, no modo escuro e no claro. A menta é a
//! de sempre: com ela o app fica igual às versões antigas. Porta de `ColorThemes.cs`.

use screenflow_media::fmt;
use screenflow_room::text;

/// Uma cor do tema: o id guardado nas configurações, o nome na tela e a cor de destaque (0xAARRGGBB).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorTheme {
    pub id: &'static str,
    pub name: &'static str,
    pub accent: u32,
}

pub const DEFAULT: ColorTheme = ColorTheme { id: "menta", name: "Menta", accent: 0xFF2EE6A6 };

pub const ALL: [ColorTheme; 10] = [
    DEFAULT,
    ColorTheme { id: "ciano", name: "Ciano", accent: 0xFF22D3EE },
    ColorTheme { id: "azul", name: "Azul", accent: 0xFF4F8DFF },
    ColorTheme { id: "violeta", name: "Violeta", accent: 0xFF8B6CFF },
    ColorTheme { id: "roxo", name: "Roxo", accent: 0xFFC062FF },
    ColorTheme { id: "rosa", name: "Rosa", accent: 0xFFFF4D8D },
    ColorTheme { id: "vermelho", name: "Vermelho", accent: 0xFFFF5A5A },
    ColorTheme { id: "laranja", name: "Laranja", accent: 0xFFFF7F3A },
    ColorTheme { id: "amarelo", name: "Amarelo", accent: 0xFFFFD43B },
    ColorTheme { id: "verde", name: "Verde", accent: 0xFF7AD94A },
];

/// As chaves de cor sólida que um tema troca (as outras, como as de estado e do player, ficam como estão).
pub const SOLID_KEYS: [&str; 23] = [
    "Background", "Sidebar", "Surface", "SurfaceRaised", "SurfaceHover", "SurfaceSunken", "Border", "BorderStrong", "Divider",
    "Text", "TextMuted", "TextSubtle",
    "Accent", "AccentHover", "AccentPressed", "AccentText", "OnAccent", "AccentSoft", "AccentBorder", "Overlay",
    "PanelGlass", "CardGlass", "CardGlassRaised",
];

/// Os degradês que um tema troca, com quantos pontos cada um tem nos dicionários de tema.
pub const GRADIENT_STOPS: [(&str, usize); 7] = [
    ("AccentGradient", 2),
    ("AccentGradientHover", 2),
    ("BrandGradient", 3),
    ("PageGlow", 3),
    ("WindowGradient", 3),
    ("CardEdge", 2),
    ("NeonBorder", 2),
];

/// O tema com este id (`None`: id desconhecido ou vazio).
pub fn find(id: Option<&str>) -> Option<ColorTheme> {
    if text::is_null_or_white_space(id) {
        return None;
    }
    let wanted = fmt::ordinal_upper(text::trim(id?));
    ALL.into_iter().find(|t| fmt::ordinal_upper(t.id) == wanted)
}

/// O tema com este id, ou a menta.
pub fn resolve(id: Option<&str>) -> ColorTheme {
    find(id).unwrap_or(DEFAULT)
}

/// As cores de um tema já montadas: as superfícies, o texto e o destaque (0xAARRGGBB). Os degradês têm uma cor por
/// ponto, na ordem dos pontos do degradê que elas substituem. As listas seguem a ordem em que o C# monta o dicionário.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemePalette {
    pub solids: Vec<(&'static str, u32)>,
    pub gradients: Vec<(&'static str, Vec<u32>)>,
}

impl ThemePalette {
    pub fn solid(&self, key: &str) -> Option<u32> {
        self.solids.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }

    pub fn gradient(&self, key: &str) -> Option<&[u32]> {
        self.gradients.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_slice())
    }
}

/// As cores do tema no modo escuro ou no claro.
pub fn palette(theme: ColorTheme, dark: bool) -> ThemePalette {
    let accent = theme.accent | 0xFF000000;
    let (hue, saturation, _) = to_hsl(accent);
    // Amarelo e verde ficam com cara de oliva quando o fundo é muito tingido: tinge menos.
    let tint = if (40.0..=130.0).contains(&hue) { 0.22 } else { 0.36 };
    let mut solids: Vec<(&'static str, u32)> = Vec::new();
    let mut gradients: Vec<(&'static str, Vec<u32>)> = Vec::new();
    let neighbor = from_hsl(hue + 28.0, fmt::min(1.0, saturation), lightness(accent));
    let far = from_hsl(hue + 85.0, fmt::min(1.0, saturation * 0.9), fmt::clamp(lightness(accent), 0.55, 0.7));
    let get = |solids: &Vec<(&'static str, u32)>, key: &str| solids.iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap_or(0);
    if dark {
        solids.push(("Background", from_hsl(hue, tint, 0.065)));
        solids.push(("Sidebar", from_hsl(hue, tint, 0.085)));
        solids.push(("Surface", from_hsl(hue, tint, 0.125)));
        solids.push(("SurfaceRaised", from_hsl(hue, tint * 0.95, 0.165)));
        solids.push(("SurfaceHover", from_hsl(hue, tint * 0.95, 0.205)));
        solids.push(("SurfaceSunken", from_hsl(hue, tint, 0.095)));
        solids.push(("Border", from_hsl(hue, tint * 0.9, 0.205)));
        solids.push(("BorderStrong", from_hsl(hue, tint * 0.9, 0.29)));
        solids.push(("Divider", from_hsl(hue, tint * 0.95, 0.16)));
        solids.push(("Text", from_hsl(hue, 0.6, 0.97)));
        solids.push(("TextMuted", from_hsl(hue, 0.24, 0.75)));
        solids.push(("TextSubtle", from_hsl(hue, 0.14, 0.55)));
        solids.push(("Accent", accent));
        solids.push(("AccentHover", shift(accent, 0.08)));
        solids.push(("AccentPressed", shift(accent, -0.08)));
        let surface = get(&solids, "Surface");
        solids.push(("AccentText", ensure_contrast(shift(accent, 0.04), surface, 4.5, true)));
        solids.push(("Overlay", with_alpha(from_hsl(hue, tint, 0.04), 0xB3)));
        gradients.push(("AccentGradient", vec![shift(accent, 0.05), neighbor]));
        gradients.push(("AccentGradientHover", vec![shift(accent, 0.13), shift(neighbor, 0.08)]));
        gradients.push(("BrandGradient", vec![accent, neighbor, far]));
        let background = get(&solids, "Background");
        gradients.push(("PageGlow", vec![with_alpha(accent, 0x1A), with_alpha(neighbor, 0x0A), with_alpha(background, 0x00)]));
        // Visual neon (1.7.8): fundo em degradê da cor do tema, cartões translúcidos com borda suave e contorno brilhante.
        gradients.push(("WindowGradient", vec![from_hsl(hue, tint, 0.15), from_hsl(hue, tint, 0.075), from_hsl(hue + 22.0, tint, 0.105)]));
        gradients.push(("CardEdge", vec![with_alpha(shift(accent, 0.1), 0x66), with_alpha(neighbor, 0x26)]));
        gradients.push(("NeonBorder", vec![shift(accent, 0.08), shift(neighbor, 0.04)]));
        solids.push(("PanelGlass", with_alpha(get(&solids, "Sidebar"), 0x8C)));
        solids.push(("CardGlass", with_alpha(get(&solids, "Surface"), 0x99)));
        solids.push(("CardGlassRaised", with_alpha(get(&solids, "SurfaceRaised"), 0xA6)));
    } else {
        solids.push(("Background", from_hsl(hue, tint * 0.9, 0.93)));
        solids.push(("Sidebar", 0xFFFFFFFF));
        solids.push(("Surface", 0xFFFFFFFF));
        solids.push(("SurfaceRaised", from_hsl(hue, tint, 0.965)));
        solids.push(("SurfaceHover", from_hsl(hue, tint, 0.925)));
        solids.push(("SurfaceSunken", from_hsl(hue, tint * 0.9, 0.93)));
        solids.push(("Border", from_hsl(hue, tint * 0.8, 0.85)));
        solids.push(("BorderStrong", from_hsl(hue, tint * 0.7, 0.755)));
        solids.push(("Divider", from_hsl(hue, tint * 0.8, 0.895)));
        solids.push(("Text", from_hsl(hue, 0.5, 0.1)));
        solids.push(("TextMuted", from_hsl(hue, 0.22, 0.34)));
        let raised = get(&solids, "SurfaceRaised");
        solids.push(("TextSubtle", ensure_contrast(from_hsl(hue, 0.14, 0.5), raised, 4.5, false)));
        solids.push(("Accent", accent));
        solids.push(("AccentHover", shift(accent, 0.06)));
        solids.push(("AccentPressed", shift(accent, -0.07)));
        let background = get(&solids, "Background");
        solids.push(("AccentText", ensure_contrast(shift(accent, -0.12), background, 4.5, false)));
        solids.push(("Overlay", with_alpha(background, 0x99)));
        gradients.push(("AccentGradient", vec![accent, neighbor]));
        gradients.push(("AccentGradientHover", vec![shift(accent, 0.07), shift(neighbor, 0.07)]));
        gradients.push(("BrandGradient", vec![shift(accent, -0.08), shift(neighbor, -0.08), shift(far, -0.08)]));
        gradients.push(("PageGlow", vec![with_alpha(accent, 0x26), with_alpha(neighbor, 0x10), with_alpha(background, 0x00)]));
        gradients.push(("WindowGradient", vec![from_hsl(hue, tint, 0.9), from_hsl(hue, tint * 0.9, 0.95), from_hsl(hue + 22.0, tint, 0.92)]));
        gradients.push(("CardEdge", vec![with_alpha(shift(accent, -0.05), 0x66), with_alpha(neighbor, 0x33)]));
        gradients.push(("NeonBorder", vec![shift(accent, -0.05), shift(neighbor, -0.05)]));
        solids.push(("PanelGlass", with_alpha(get(&solids, "Sidebar"), 0xB3)));
        solids.push(("CardGlass", with_alpha(get(&solids, "Surface"), 0xCC)));
        solids.push(("CardGlassRaised", with_alpha(get(&solids, "SurfaceRaised"), 0xD9)));
    }
    // O texto em cima do destaque (botões): escuro no tom do tema ou branco, o que contrastar mais.
    let dark_ink = from_hsl(hue, 0.8, 0.08);
    let on_accent = if contrast(dark_ink, accent) >= contrast(0xFFFFFFFF, accent) { dark_ink } else { 0xFFFFFFFF };
    solids.push(("OnAccent", on_accent));
    solids.push(("AccentSoft", with_alpha(accent, if dark { 0x1F } else { 0x26 })));
    solids.push(("AccentBorder", with_alpha(accent, if dark { 0x66 } else { 0x80 })));
    ThemePalette { solids, gradients }
}

// ───────────────────────── Cores ─────────────────────────

/// Contraste entre duas cores (WCAG 2): 1 (iguais) a 21 (preto e branco). A transparência é ignorada.
pub fn contrast(a: u32, b: u32) -> f64 {
    let la = luminance(a);
    let lb = luminance(b);
    (fmt::max(la, lb) + 0.05) / (fmt::min(la, lb) + 0.05)
}

/// Luminância relativa (WCAG 2), de 0 a 1.
pub fn luminance(argb: u32) -> f64 {
    fn channel(value: u32) -> f64 {
        let c = value as f64 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    }
    0.2126 * channel((argb >> 16) & 0xFF) + 0.7152 * channel((argb >> 8) & 0xFF) + 0.0722 * channel(argb & 0xFF)
}

/// Clareia (ou escurece) a cor até ter o contraste pedido contra o fundo. Mantém o tom.
pub fn ensure_contrast(mut color: u32, background: u32, ratio: f64, lighter: bool) -> u32 {
    let (h, s, mut l) = to_hsl(color);
    let alpha = color & 0xFF000000;
    let mut i = 0;
    while i < 100 && contrast(color, background) < ratio {
        l = fmt::clamp(l + if lighter { 0.01 } else { -0.01 }, 0.0, 1.0);
        color = (from_hsl(h, s, l) & 0x00FFFFFF) | alpha;
        if l == 0.0 || l == 1.0 {
            break;
        }
        i += 1;
    }
    color
}

pub fn with_alpha(argb: u32, alpha: u8) -> u32 {
    (argb & 0x00FFFFFF) | ((alpha as u32) << 24)
}

/// Mais clara (positivo) ou mais escura (negativo), na mesma cor.
pub fn shift(argb: u32, lightness: f64) -> u32 {
    let (h, s, l) = to_hsl(argb);
    (from_hsl(h, s, fmt::clamp(l + lightness, 0.0, 1.0)) & 0x00FFFFFF) | (argb & 0xFF000000)
}

pub fn lightness(argb: u32) -> f64 {
    to_hsl(argb).2
}

pub fn to_hsl(argb: u32) -> (f64, f64, f64) {
    let r = ((argb >> 16) & 0xFF) as f64 / 255.0;
    let g = ((argb >> 8) & 0xFF) as f64 / 255.0;
    let b = (argb & 0xFF) as f64 / 255.0;
    let max = fmt::max(r, fmt::max(g, b));
    let min = fmt::min(r, fmt::min(g, b));
    let l = (max + min) / 2.0;
    if max - min < 1e-9 {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

/// Cor opaca a partir do tom (graus), saturação e luminosidade (0 a 1).
pub fn from_hsl(hue: f64, saturation: f64, lightness: f64) -> u32 {
    let hue = ((hue % 360.0) + 360.0) % 360.0 / 360.0;
    let saturation = fmt::clamp(saturation, 0.0, 1.0);
    let lightness = fmt::clamp(lightness, 0.0, 1.0);
    let (r, g, b) = if saturation < 1e-9 {
        (lightness, lightness, lightness)
    } else {
        let q = if lightness < 0.5 { lightness * (1.0 + saturation) } else { lightness + saturation - lightness * saturation };
        let p = 2.0 * lightness - q;
        (hue_to_rgb(p, q, hue + 1.0 / 3.0), hue_to_rgb(p, q, hue), hue_to_rgb(p, q, hue - 1.0 / 3.0))
    };
    let byte = |v: f64| fmt::clamp(fmt::round(v * 255.0), 0.0, 255.0) as u32;
    0xFF000000 | (byte(r) << 16) | (byte(g) << 8) | byte(b)
}

fn hue_to_rgb(p: f64, q: f64, mut t: f64) -> f64 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    }
    if t < 1.0 / 2.0 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
    }
    p
}
