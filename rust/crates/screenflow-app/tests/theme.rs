use screenflow_app::theme::{Mode, Shape, Theme, smooth};
use std::path::Path;

fn data(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(name)).unwrap()
}

#[test]
fn window_gradient_matches_csharp() {
    // O degradê do fundo escuro (menta) suavizado, como o SmoothGradient.Smooth do C# monta.
    let theme = Theme::new(Mode::Dark, None);
    let brush = theme.brush("WindowGradient").unwrap();
    let ours: Vec<String> = brush.stops.iter().map(|(c, o)| format!("{c:08X}@{o}")).collect();
    assert_eq!(ours.join(" "), data("csharp_window_gradient.txt").trim());
    assert_eq!(brush.shape, Shape::Linear { start: (0.0, 0.0), end: (1.0, 1.0) });
}

#[test]
fn glow_alphas_match_csharp() {
    let theme = Theme::new(Mode::Dark, None);
    let ours: Vec<String> = theme.glow[0].stops.iter().map(|(c, _)| (c >> 24).to_string()).collect();
    assert_eq!(ours.join(" "), data("csharp_glow_dark.txt").trim());
    // A cor da mancha é a de destaque; a segunda é o violeta do tema.
    assert_eq!(theme.glow[0].stops[0].0 & 0xFFFFFF, 0x2EE6A6);
    assert_eq!(theme.glow[1].stops[0].0 & 0xFFFFFF, 0x9D84FF);
}

#[test]
fn mint_keeps_the_dictionary_colors() {
    let dark = Theme::new(Mode::Dark, Some("menta"));
    assert_eq!(dark.solid("Background"), 0xFF090E1C);
    assert_eq!(dark.solid("Accent"), 0xFF2EE6A6);
    assert_eq!(dark.solid("AccentColor"), 0xFF2EE6A6);
    assert_eq!(dark.solid("ChatGlass"), 0xB0090E1C);
    assert_eq!(dark.solid("RailGlass"), 0xC80A1128);
    let light = Theme::new(Mode::Light, Some("desconhecido"));
    assert_eq!(light.solid("Background"), 0xFFE8EDF5);
    assert_eq!(light.solid("ChatGlass"), 0xC4E8EDF5);
    assert_eq!(light.solid("RailGlass"), 0xD2E6EBF4);
    assert_eq!(light.color.id, "menta");
}

#[test]
fn color_theme_paints_solids_and_gradients() {
    let theme = Theme::new(Mode::Dark, Some("rosa"));
    let palette = screenflow_settings::color_themes::palette(theme.color, true);
    for (key, argb) in &palette.solids {
        assert_eq!(theme.solid(key), *argb, "{key}");
    }
    assert_eq!(theme.solid("AccentColor"), 0xFFFF4D8D);
    let brand = theme.brush("BrandGradient").unwrap();
    let colors: Vec<u32> = brand.stops.iter().map(|s| s.0).collect();
    assert_eq!(colors, palette.gradient("BrandGradient").unwrap());
    // As cores que o tema não troca ficam como no dicionário.
    assert_eq!(theme.solid("Danger"), 0xFFFF5C7A);
    // O degradê do fundo é o do tema, suavizado: começa e termina nas cores dele.
    let window = theme.brush("WindowGradient").unwrap();
    let wanted = palette.gradient("WindowGradient").unwrap();
    assert_eq!(window.stops.first().unwrap().0, wanted[0]);
    assert_eq!(window.stops.last().unwrap().0, wanted[2]);
}

#[test]
fn brush_positions_and_colors() {
    let theme = Theme::new(Mode::Dark, None);
    let accent = theme.brush("AccentGradient").unwrap();
    assert_eq!(accent.position(0.0, 0.0), 0.0);
    assert_eq!(accent.position(1.0, 1.0), 1.0);
    assert_eq!(accent.position(1.0, 0.0), 0.5);
    assert_eq!(accent.at(0.0), 0xFF3DF5B4);
    assert_eq!(accent.at(1.0), 0xFF22D3EE);
    let glow = theme.brush("PageGlow").unwrap();
    assert_eq!(glow.position(0.85, 0.0), 0.0);
    assert_eq!(glow.position(0.0, 1.0), 1.0);
    assert_eq!(smooth::smoother(0.5), 0.5);
}

#[test]
fn unknown_key_is_visible() {
    let theme = Theme::new(Mode::Light, None);
    assert_eq!(theme.solid("NaoExiste"), 0xFFFF00FF);
    assert!(theme.brush("NaoExiste").is_none());
}

/// As cores têm que continuar iguais às da 1.8.5 (os XAML dela ficam guardados em tests/data/themes).
#[test]
fn xaml_parity() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/themes");
    for (file, base) in [("Dark.xaml", &screenflow_app::theme::DARK), ("Light.xaml", &screenflow_app::theme::LIGHT)] {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        let mut solids = 0;
        for line in text.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("<SolidColorBrush x:Key=\"") {
                let key = &rest[..rest.find('"').unwrap()];
                let color = &rest[rest.find("Color=\"#").unwrap() + 8..];
                let hex = &color[..color.find('"').unwrap()];
                let full = if hex.len() == 6 { format!("FF{hex}") } else { hex.to_string() };
                let argb = u32::from_str_radix(&full, 16).unwrap();
                let ours = base.solids.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
                assert_eq!(ours, Some(argb), "{file} {key}");
                solids += 1;
            }
        }
        assert_eq!(solids, base.solids.len(), "{file}");
    }
}
