//! As fontes da 1.8.5: a Inter embutida (texto e títulos, `ThemeManager.RegisterFonts`) e os ícones do Windows (Segoe
//! Fluent Icons no Windows 11, Segoe MDL2 Assets no 10), lidos da pasta de fontes do sistema. Sem a fonte de ícones, os
//! ícones viram quadradinhos, mas o resto funciona.

use egui::{FontData, FontDefinitions, FontFamily, FontId};
use std::sync::Arc;

const INTER_REGULAR: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular.otf");
const INTER_MEDIUM: &[u8] = include_bytes!("../../assets/fonts/Inter-Medium.otf");
const INTER_SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/Inter-SemiBold.otf");
const INTER_BOLD: &[u8] = include_bytes!("../../assets/fonts/Inter-Bold.otf");
const DISPLAY_SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/InterDisplay-SemiBold.otf");
const DISPLAY_BOLD: &[u8] = include_bytes!("../../assets/fonts/InterDisplay-Bold.otf");

/// O peso do texto (o WPF usa `FontWeight`; aqui cada peso é uma família).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Medium,
    SemiBold,
    Bold,
    /// Inter Display (títulos grandes, `FontDisplay`), seminegrito.
    Display,
    /// Inter Display negrito.
    DisplayBold,
}

impl Weight {
    fn family_name(self) -> &'static str {
        match self {
            Weight::Regular => "inter",
            Weight::Medium => "inter-medium",
            Weight::SemiBold => "inter-semibold",
            Weight::Bold => "inter-bold",
            Weight::Display => "inter-display",
            Weight::DisplayBold => "inter-display-bold",
        }
    }
}

/// A família dos ícones (`FontIcons`).
pub const ICONS: &str = "icons";

/// Uma letra do tamanho e peso pedidos.
pub fn font(size: f32, weight: Weight) -> FontId {
    if weight == Weight::Regular {
        return FontId::new(size, FontFamily::Proportional);
    }
    FontId::new(size, FontFamily::Name(weight.family_name().into()))
}

/// Um ícone do tamanho pedido.
pub fn icon(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(ICONS.into()))
}

/// As fontes do app. `icons`: os bytes da fonte de ícones do sistema, se houver.
pub fn definitions(icons: Option<Vec<u8>>) -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    let fallbacks = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut add = |name: &str, bytes: &'static [u8]| {
        defs.font_data.insert(name.to_string(), Arc::new(FontData::from_static(bytes)));
    };
    add("inter", INTER_REGULAR);
    add("inter-medium", INTER_MEDIUM);
    add("inter-semibold", INTER_SEMIBOLD);
    add("inter-bold", INTER_BOLD);
    add("inter-display", DISPLAY_SEMIBOLD);
    add("inter-display-bold", DISPLAY_BOLD);
    let has_icons = icons.is_some();
    if let Some(bytes) = icons {
        defs.font_data.insert(ICONS.to_string(), Arc::new(FontData::from_owned(bytes)));
    }
    // Os emojis do texto (🎮 no chat): a Segoe UI Emoji do Windows, como reserva depois da Inter, com as cores dela
    // (a opção "color_fonts" do epaint).
    let has_emoji = match system_emoji() {
        Some(bytes) => {
            defs.font_data.insert(EMOJI.to_string(), Arc::new(FontData::from_owned(bytes)));
            true
        }
        None => false,
    };
    let chain = |first: &str| {
        let mut list = vec![first.to_string()];
        if has_icons {
            list.push(ICONS.to_string());
        }
        if has_emoji {
            list.push(EMOJI.to_string());
        }
        list.extend(fallbacks.iter().cloned());
        list
    };
    defs.families.insert(FontFamily::Proportional, chain("inter"));
    for weight in [Weight::Medium, Weight::SemiBold, Weight::Bold, Weight::Display, Weight::DisplayBold] {
        defs.families.insert(FontFamily::Name(weight.family_name().into()), chain(weight.family_name()));
    }
    let mut icon_chain = Vec::new();
    if has_icons {
        icon_chain.push(ICONS.to_string());
    }
    icon_chain.extend(fallbacks.iter().cloned());
    defs.families.insert(FontFamily::Name(ICONS.into()), icon_chain);
    defs
}

/// A fonte de ícones do Windows (Fluent no 11, MDL2 no 10).
#[cfg(windows)]
pub fn system_icons() -> Option<Vec<u8>> {
    let windir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
    let fonts = std::path::Path::new(&windir).join("Fonts");
    ["SegoeIcons.ttf", "segmdl2.ttf"].iter().find_map(|name| std::fs::read(fonts.join(name)).ok())
}

#[cfg(not(windows))]
pub fn system_icons() -> Option<Vec<u8>> {
    None
}

const EMOJI: &str = "emoji";

/// A fonte de emojis do Windows.
#[cfg(windows)]
fn system_emoji() -> Option<Vec<u8>> {
    let windir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
    std::fs::read(std::path::Path::new(&windir).join("Fonts").join("seguiemj.ttf")).ok()
}

#[cfg(not(windows))]
fn system_emoji() -> Option<Vec<u8>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Com uma fonte de emojis colorida instalada, o emoji sai colorido (e não só o contorno).
    #[test]
    fn emoji_keeps_the_colors_of_the_font() {
        let windows = "C:\\Windows\\Fonts\\seguiemj.ttf";
        let linux = "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf";
        let Ok(bytes) = std::fs::read(windows).or_else(|_| std::fs::read(linux)) else { return };
        let mut defs = FontDefinitions::empty();
        defs.font_data.insert(EMOJI.to_string(), Arc::new(FontData::from_owned(bytes)));
        defs.families.insert(FontFamily::Proportional, vec![EMOJI.to_string()]);
        defs.families.insert(FontFamily::Monospace, vec![EMOJI.to_string()]);
        let context = egui::Context::default();
        context.set_fonts(defs);
        let mut colored = false;
        for _ in 0..2 {
            let output = context.run_ui(egui::RawInput::default(), |ui| {
                ui.painter().text(egui::pos2(40.0, 40.0), egui::Align2::CENTER_CENTER, "😀", FontId::proportional(32.0), egui::Color32::WHITE);
            });
            for delta in output.textures_delta.set.values() {
                for update in delta {
                    let egui::ImageData::Color(image) = &update.image;
                    colored |= image.pixels().iter().any(|p| p.a() > 200 && p.r() > 180 && p.b() < 100);
                }
            }
        }
        assert!(colored, "o emoji saiu sem cor");
    }
}
