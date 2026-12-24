//! Uma figurinha na conversa (`StickerTemplate`): sem balão, no tamanho dela (até 160). Com som, a barrinha de tocar fica
//! por cima, embaixo, e o som e a animação começam juntos.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use super::{ChatAction, StickerAct};
use crate::model::{StickerCard, VoiceState};
use crate::pages::stickers::sound_button;
use crate::sticker_art::ArtLook;
use crate::theme::Theme;
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, solid};
use egui::{Align2, Color32, Rect, Stroke, Ui, Vec2, pos2, vec2};
use screenflow_media::voice_note;

/// O lado da caixa em que ela cabe.
const BOX: f32 = 160.0;

pub(super) fn size(card: &StickerCard) -> Vec2 {
    let (w, h) = (card.sticker.width.max(1) as f32, card.sticker.height.max(1) as f32);
    let scale = (BOX / w).min(BOX / h);
    vec2((w * scale).round().max(48.0), (h * scale).round().max(48.0))
}

/// Desenha a figurinha no meio da caixa. `elapsed_ms`: há quanto tempo a animação roda (nada: parada no começo).
/// `Some(false)`: ela não abre.
pub(super) fn draw(ui: &Ui, gradients: &mut Gradients, id: &str, rect: Rect, elapsed_ms: Option<i64>) -> Option<bool> {
    match gradients.stickers.get(id) {
        ArtLook::Loading => None,
        ArtLook::Broken => Some(false),
        ArtLook::Ready(art) => {
            let texture = art.frame(elapsed_ms.unwrap_or(0));
            if art.animated() && elapsed_ms.is_some() {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(20));
            }
            let (id, size) = (texture.id(), texture.resolution_vec2());
            Gradients::contain(ui.painter(), id, size, rect);
            Some(true)
        }
    }
}

pub(super) fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, card: &StickerCard, actions: &mut Vec<ChatAction>) {
    let sticker = &card.sticker;
    let push = |actions: &mut Vec<ChatAction>, act| actions.push(ChatAction::Sticker(sticker.id.clone(), act));
    let name = if sticker.name.is_empty() { "Figurinha" } else { &sticker.name };
    let response = widgets::hit(ui, rect).hint(format!("{name} · {}", sticker.description()));
    if response.secondary_clicked() {
        push(actions, StickerAct::Menu);
    }
    let over = ui.rect_contains_pointer(rect);
    let time = ui.input(|i| i.time);
    // Com o mouse em cima, a animação começa do começo.
    let hover_id = ui.scope_id().with(("figurinha", rect.min.x as i32, (rect.min.y * 2.0) as i32));
    let since = ui.data_mut(|data| {
        let since = data.get_temp_mut_or_insert_with(hover_id, || time);
        if !over {
            *since = time;
        }
        *since
    });
    let elapsed = match card.playing {
        Some(Some(ms)) => Some(ms),
        _ if card.animate => Some((time * 1000.0) as i64),
        _ if over => Some(((time - since) * 1000.0) as i64),
        _ => None,
    };
    let broken = card.state == VoiceState::Ready && draw(ui, gradients, &sticker.id, rect, elapsed) == Some(false);
    let status = match card.state {
        VoiceState::Waiting => "chegando…",
        VoiceState::Failed => "não chegou",
        VoiceState::Broken => "não abriu",
        VoiceState::Ready if broken => "não abriu",
        VoiceState::Ready => "",
    };
    if !status.is_empty() {
        ui.painter().rect(rect, 14.0, solid(theme, "SurfaceSunken"), Stroke::new(1.0, solid(theme, "Border")), egui::StrokeKind::Inside);
        let retry = card.state == VoiceState::Failed;
        let top = rect.center().y - if retry { 38.0 } else { 23.0 };
        ui.painter().label(pos2(rect.center().x, top + 11.0), Align2::CENTER_CENTER, "\u{E76E}", icon(22.0), solid(theme, "TextSubtle"));
        let ink = solid(theme, if card.state == VoiceState::Waiting { "TextSubtle" } else { "Amber" });
        ui.painter().label(pos2(rect.center().x, top + 36.0), Align2::CENTER_CENTER, status, font(12.0, Weight::Regular), ink);
        if retry {
            let w = widgets::button_width(ui, "Tentar de novo", 12.5, 12.0);
            if widgets::button(ui, theme, Rect::from_min_size(pos2(rect.center().x - w / 2.0, top + 50.0), vec2(w, 28.0)), "Tentar de novo", 12.5).clicked() {
                push(actions, StickerAct::Retry);
            }
        }
    }
    if sticker.has_audio() {
        sound_bar(ui, theme, rect, card, actions);
    }
}

/// Tocar e pausar, o tempo, repetir e o progresso.
fn sound_bar(ui: &mut Ui, theme: &Theme, rect: Rect, card: &StickerCard, actions: &mut Vec<ChatAction>) {
    let sticker = &card.sticker;
    let text = voice_note::clock(sticker.audio_ms);
    let f = font(11.0, Weight::Regular);
    let text_width = widgets::text_width(ui, &text, f.clone());
    let height = 30.0 + if card.playing.is_some() { 4.0 } else { 0.0 };
    let bar = Rect::from_min_size(pos2(rect.min.x + 4.0, rect.max.y - 4.0 - height), vec2(2.0 + 26.0 + 6.0 + text_width + 4.0 + 24.0 + 3.0, height));
    ui.painter().rect_filled(bar, 15.0, Color32::from_black_alpha(200));
    let button = Rect::from_min_size(bar.min + vec2(2.0, 2.0), vec2(26.0, 26.0));
    let (glyph, tip) = match (card.playing.is_some(), card.sound_problem) {
        (true, _) => ("\u{E769}", "Pausar o som".to_owned()),
        (false, "") => ("\u{E768}", format!("Tocar o som ({text})")),
        (false, problem) => ("\u{E7BA}", problem.to_owned()),
    };
    let ready = card.state == VoiceState::Ready;
    if ui.add_enabled_ui(ready, |ui| sound_button(ui, theme, button, glyph).hint(tip)).inner.clicked() {
        actions.push(ChatAction::Sticker(sticker.id.clone(), StickerAct::Sound));
    }
    widgets::text(ui, pos2(button.max.x + 6.0, button.center().y), Align2::LEFT_CENTER, &text, f, Color32::WHITE);
    let repeat = Rect::from_min_size(pos2(bar.max.x - 3.0 - 24.0, button.center().y - 12.0), vec2(24.0, 24.0));
    let response = widgets::hit(ui, repeat).hint("Repetir o som (e a animação junto)");
    let ink = if card.repeat { solid(theme, "Accent") } else { Color32::from_white_alpha(if response.hovered() { 255 } else { 150 }) };
    ui.painter().label(repeat.center(), Align2::CENTER_CENTER, "\u{E8EE}", icon(11.0), ink);
    if response.clicked() {
        actions.push(ChatAction::Sticker(sticker.id.clone(), StickerAct::Repeat));
    }
    if let Some(elapsed) = card.playing {
        let track = Rect::from_min_size(pos2(bar.min.x + 6.0, button.max.y + 2.0), vec2(bar.width() - 13.0, 2.0));
        ui.painter().rect_filled(track, 1.0, Color32::from_white_alpha(60));
        let part = (elapsed.unwrap_or(0) as f32 / sticker.audio_ms.max(1) as f32).clamp(0.0, 1.0);
        ui.painter().rect_filled(Rect::from_min_size(track.min, vec2(track.width() * part, 2.0)), 1.0, solid(theme, "Accent"));
    }
}
