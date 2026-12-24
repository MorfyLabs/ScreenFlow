//! Os termos de uso: aceitos na instalação (o instalador deixa um aviso) ou aqui, ao abrir depois de uma atualização.

use super::App;
use crate::theme::Theme;
use crate::ui::dialog;
use crate::ui::fonts::{Weight, font};
use crate::ui::form::{self, Tile};
use crate::ui::widgets::solid;
use std::path::Path;

/// Aumente quando o texto mudar: o app pede o aceite de novo. O instalador grava o mesmo número.
pub(crate) const TERMS_VERSION: i32 = 1;
pub const TERMS_URL: &str = "https://github.com/MorfyLabs/ScreenFlow/blob/main/TERMOS.md";
const TEXT: &str = include_str!("../../../../../TERMOS.md");
const TEXT_EN: &str = include_str!("../../../../../TERMS.md");

/// O aceite feito no instalador (o arquivo é apagado depois de lido).
pub(crate) fn accepted_in_installer(data: &Path) -> i32 {
    let path = data.join("termos.txt");
    let accepted = std::fs::read_to_string(&path).ok().and_then(|text| text.trim().parse().ok()).unwrap_or(0);
    let _ = std::fs::remove_file(path);
    accepted
}

impl App {
    pub(super) fn show_terms(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.store.current.accepted_terms >= TERMS_VERSION {
            return;
        }
        let head = dialog::Head {
            tile: Tile::Pink,
            glyph: "\u{E8A5}",
            title: "Termos de uso e privacidade",
            message: "Leia antes de continuar.",
            confirm: "Li e aceito",
            cancel: "Sair do ScreenFlow",
            width: 640.0,
        };
        let answer = self.shell.overlay(ui, |ui, theme: &Theme, gradients| {
            dialog::window(ui, theme, gradients, &head, true, |ui, _| {
                let text = if crate::i18n::english() { TEXT_EN } else { TEXT };
                for paragraph in text.trim_start_matches('\u{feff}').replace("\r\n", "\n").split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
                    form::paragraph(ui, paragraph, font(13.0, Weight::Regular), solid(theme, "Text"), 19.0);
                    ui.add_space(10.0);
                }
            })
        });
        match answer {
            Some(true) => {
                self.store.current.accepted_terms = TERMS_VERSION;
                self.save("o aceite dos termos");
                ctx.request_repaint();
            }
            Some(false) => self.exit(ctx),
            None => {}
        }
    }
}
