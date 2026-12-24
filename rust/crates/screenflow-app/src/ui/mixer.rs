//! O mixer do ScreenFlow (`MixerPanel`): três volumes independentes (a voz da sala, as transmissões e os sons do app), cada
//! um com o mudo, o controle deslizante de 0 a 100% e o número. Nas Configurações (com a explicação de cada um) e no
//! painel rápido da voz (compacto).

use crate::i18n::tr;
use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use crate::theme::{Theme, tokens};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form;
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, solid};
use egui::{Align2, Rect, Sense, Stroke, Ui, pos2, vec2};
use screenflow_settings::settings::AudioMixerSettings;

const ROWS: [(&str, &str, &str); 3] = [
    ("\u{E720}", "Voz (VOIP)", "Quem fala nos canais de voz da sala."),
    ("\u{E7F4}", "Transmissões", "O som das telas, câmeras e festas de música que você assiste."),
    ("\u{EA8F}", "Sons do aplicativo", "Avisos, mensagens de voz e figurinhas com som."),
];

/// Desenha as três linhas. Devolve se algo mudou (soltou o controle, clicou no mudo): aí vale e grava na hora.
pub fn rows(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, mixer: &mut AudioMixerSettings, compact: bool) -> bool {
    let mut changed = false;
    for (i, (glyph, name, hint)) in ROWS.iter().enumerate() {
        let m = &mut *mixer;
        let (percent, muted) = match i {
            0 => (&mut m.voip_percent, &mut m.voip_muted),
            1 => (&mut m.streams_percent, &mut m.streams_muted),
            _ => (&mut m.app_sounds_percent, &mut m.app_sounds_muted),
        };
        let width = ui.available_width();
        let middle_w = width - 40.0 - 12.0 - 12.0 - 70.0;
        let hint_g = (!compact).then(|| ui.fonts_mut(|f| f.layout(tr(hint).into_owned(), font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"), middle_w)));
        let height = 16.0 + 2.0 + hint_g.as_ref().map_or(0.0, |g| g.size().y + 4.0) + 24.0;
        let (row, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        // O mudo (`VoiceToggle`): 40 × 36, vermelho com o risco quando está sem som.
        let mute = Rect::from_min_size(pos2(row.min.x, row.center().y - 18.0), vec2(40.0, 36.0));
        let tip = if *muted { format!("{name}: sem som (clique para voltar)") } else { format!("Silenciar: {name}") };
        let response = widgets::hit(ui, mute).hint(tip);
        let (fill, ink) = if *muted {
            (solid(theme, "DangerSoft"), solid(theme, "Danger"))
        } else if response.hovered() {
            (solid(theme, "SurfaceHover"), solid(theme, "Text"))
        } else {
            (solid(theme, "SurfaceRaised"), solid(theme, "TextMuted"))
        };
        ui.painter().rect(mute, 10.0, fill, Stroke::new(1.0, solid(theme, "Border")), egui::StrokeKind::Inside);
        ui.painter().label(mute.center(), Align2::CENTER_CENTER, *glyph, icon(16.0), ink);
        if *muted {
            let c = mute.center();
            ui.painter().line_segment([c + vec2(-6.5, -6.5), c + vec2(6.5, 6.5)], Stroke::new(2.2, solid(theme, "Danger")));
        }
        if response.clicked() {
            *muted = !*muted;
            changed = true;
        }
        let x = mute.max.x + 12.0;
        widgets::text(ui, pos2(x, row.min.y), Align2::LEFT_TOP, name, font(13.0, Weight::SemiBold), solid(theme, "Text"));
        if let Some(hint_g) = hint_g {
        ui.painter().galley(pos2(x, row.min.y + 18.0), hint_g, solid(theme, "TextSubtle"));
    }
        let slider = Rect::from_min_size(pos2(x, row.max.y - 24.0), vec2(middle_w, 24.0));
        let mut value = *percent as f64;
        let r = form::slider_at(ui, theme, gradients, slider, &mut value, (0.0, 100.0, 1.0), if *muted { 0.5 } else { 1.0 });
        *percent = value as i32;
        if r.drag_stopped() || r.clicked() {
            changed = true;
        }
        let number = Rect::from_min_size(pos2(row.max.x - 70.0 + 12.0 - 12.0, row.center().y - 17.0), vec2(52.0, 34.0));
        ui.painter().rect(number, 8.0, solid(theme, "SurfaceSunken"), Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);
        widgets::text(ui, pos2(number.max.x - 10.0, number.center().y), Align2::RIGHT_CENTER, &percent.to_string(), font(14.0, Weight::Regular), solid(theme, "Text"));
        widgets::text(ui, pos2(number.max.x + 6.0, number.center().y), Align2::LEFT_CENTER, "%", font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"));
        if i + 1 < ROWS.len() {
            ui.add_space(if compact { 10.0 } else { 16.0 });
        }
    }
    changed
}
