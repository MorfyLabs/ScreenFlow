//! As mensagens de voz na conversa: o player de cada uma e a barra de gravar no lugar da caixa de escrever.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use super::{ChatAction, VoiceAct, strips};
use crate::model::{Transcript, VoiceBar, VoiceCard, VoiceState};
use crate::theme::Theme;
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, solid};
use egui::{Align2, Color32, CursorIcon, EventFilter, Galley, Key, Modifiers, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use std::sync::Arc;

/// O player: a onda (26), o tempo e as margens.
pub(super) const HEIGHT: f32 = 62.0;
const MAX_WIDTH: f32 = 340.0;
const BAR_WIDTH: f32 = 3.0;
const BAR_GAP: f32 = 2.0;
/// A barra com a gravação andando e com a prévia.
const RECORDING: f32 = 54.0;
const PREVIEWING: f32 = HEIGHT + 14.0;

/// O texto embaixo do player, já quebrado em linhas.
pub(super) fn transcript(ui: &Ui, theme: &Theme, width: f32, card: &VoiceCard) -> Option<Arc<Galley>> {
    let (text, color) = match card.transcript.as_ref()? {
        Transcript::Done(text) => (text, "Text"),
        Transcript::Working(status) => (status, "TextMuted"),
        Transcript::Failed(problem) => (problem, "TextMuted"),
    };
    Some(ui.painter().layout(text.clone(), font(13.0, Weight::Regular), solid(theme, color), width.min(460.0) - 4.0))
}

/// O player de uma mensagem de voz.
pub(super) fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, at: Pos2, width: f32, card: &VoiceCard, actions: &mut Vec<ChatAction>) {
    let rect = Rect::from_min_size(at, vec2(width.min(MAX_WIDTH), HEIGHT));
    let id = if card.key.is_empty() { &card.voice.id } else { &card.key };
    let mut act = |act| actions.push(ChatAction::Voice(id.clone(), act));
    if widgets::hit(ui, rect).secondary_clicked() {
        act(VoiceAct::Menu);
    }
    strips::card(ui, theme, rect, "Border");
    let ready = card.state == VoiceState::Ready;
    let button = Rect::from_min_size(pos2(rect.min.x + 9.0, rect.center().y - 19.0), vec2(38.0, 38.0));
    let tip = match card.state {
        VoiceState::Waiting => "Ainda chegando (clique para pedir de novo)",
        VoiceState::Failed => "Pedir de novo",
        VoiceState::Broken => "Esta mensagem de voz não abre",
        VoiceState::Ready if card.playing => "Pausar",
        VoiceState::Ready if card.started => "Continuar de onde parou",
        VoiceState::Ready => "Ouvir",
    };
    let press = widgets::hit(ui, button).hint(tip);
    let fade = if card.state == VoiceState::Broken { 0.45 } else if press.hovered() { 0.88 } else { 1.0 };
    let ink = if ready {
        gradients.fill(ui.painter(), theme, "AccentGradient", button, 19.0);
        solid(theme, "OnAccent")
    } else {
        ui.painter().rect(button, 19.0, solid(theme, "SurfaceRaised"), Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);
        solid(theme, "TextMuted")
    };
    if card.loading {
        spinner(ui, button.center(), ink);
    } else {
        let glyph = match card.state {
            VoiceState::Waiting => "\u{E896}",
            VoiceState::Failed => "\u{E72C}",
            VoiceState::Broken => "\u{E7BA}",
            VoiceState::Ready if card.playing => "\u{E769}",
            VoiceState::Ready => "\u{E768}",
        };
        ui.painter().label(button.center(), Align2::CENTER_CENTER, glyph, icon(14.0), ink.gamma_multiply(fade));
    }
    if press.clicked() && card.state != VoiceState::Broken {
        press.request_focus();
        act(VoiceAct::Toggle);
    }
    // As setas no botão do player andam 5 segundos para trás ou para frente.
    if ready && press.has_focus() {
        let filter = EventFilter { horizontal_arrows: true, ..Default::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(press.id, filter));
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowLeft)) {
            act(VoiceAct::Back);
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowRight)) {
            act(VoiceAct::Forward);
        }
    }
    let speed = Rect::from_min_size(pos2(rect.max.x - 11.0 - 42.0, rect.min.y + 10.0), vec2(42.0, 24.0));
    let chip = widgets::hit(ui, speed).hint("Velocidade (sem mudar o tom da voz)");
    ui.painter().rect(speed, 12.0, solid(theme, if chip.hovered() { "SurfaceHover" } else { "Surface" }), Stroke::new(1.0, solid(theme, "Border")), egui::StrokeKind::Inside);
    ui.painter().label(speed.center(), Align2::CENTER_CENTER, &card.speed, font(11.5, Weight::SemiBold), solid(theme, "TextMuted"));
    if chip.clicked() {
        act(VoiceAct::Speed);
    }
    let wave = Rect::from_min_max(pos2(button.max.x + 10.0, rect.min.y + 9.0), pos2(speed.min.x - 8.0, rect.min.y + 9.0 + 26.0));
    ui.add_enabled_ui(ready, |ui| {
        let response = ui.interact(wave, ui.scope_id().with(("onda", id, at.y as i32)), Sense::click_and_drag());
        let response = response.hint("Clique ou arraste para pular").on_hover_cursor(CursorIcon::PointingHand);
        if (response.clicked() || response.dragged()) && let Some(pointer) = response.interact_pointer_pos() {
            act(VoiceAct::Seek((((pointer.x - wave.min.x) / wave.width()).clamp(0.0, 1.0) * 1000.0) as u16));
        }
    });
    bars(ui, theme, wave, &card.voice.waveform, card.progress);
    let cy = wave.max.y + 3.0 + 8.0;
    let small = font(11.5, Weight::Regular);
    let time = widgets::text(ui, pos2(wave.min.x, cy), Align2::LEFT_CENTER, &card.time, small.clone(), solid(theme, "TextSubtle"));
    let status = match card.state {
        VoiceState::Waiting => "chegando…",
        VoiceState::Failed => "não chegou: peça de novo",
        VoiceState::Broken => "não abriu",
        VoiceState::Ready => "",
    };
    let ink = solid(theme, if matches!(card.state, VoiceState::Failed | VoiceState::Broken) { "Amber" } else { "TextSubtle" });
    widgets::text_trimmed(ui, pos2(time.max.x + 8.0, cy - 7.5), status, small, ink, (rect.max.x - 30.0 - time.max.x).max(0.0));
    if card.unplayed {
        let dot = pos2(rect.max.x - 17.0, cy);
        ui.painter().circle_filled(dot, 4.0, solid(theme, "AccentText"));
        widgets::hit(ui, Rect::from_center_size(dot, vec2(14.0, 14.0))).hint("Você ainda não ouviu");
    }
}

/// O círculo tracejado que gira enquanto o áudio abre.
pub(super) fn spinner(ui: &Ui, center: Pos2, ink: Color32) {
    let turn = ui.input(|i| i.time) as f32 / 0.9 * std::f32::consts::TAU;
    for part in 0..6 {
        let from = turn + part as f32 * std::f32::consts::TAU / 6.0;
        let points = (0..=4).map(|step| center + 8.0 * egui::Vec2::angled(from + step as f32 * 0.16)).collect();
        ui.painter().add(egui::Shape::line(points, Stroke::new(2.0, ink)));
    }
    ui.ctx().request_repaint();
}

/// A onda inteira da gravação, com a parte que já tocou colorida.
fn bars(ui: &Ui, theme: &Theme, rect: Rect, levels: &[u8], progress: f32) {
    let count = levels.len().min(capacity(rect.width()));
    if count == 0 {
        return;
    }
    let step = (rect.width() + BAR_GAP) / count as f32;
    let width = (step - BAR_GAP).clamp(1.5, BAR_WIDTH);
    for index in 0..count {
        let level = levels[(index * levels.len() / count).min(levels.len() - 1)];
        let key = if (index as f32 + 0.5) / count as f32 <= progress { "AccentText" } else { "TextSubtle" };
        bar(ui, rect, rect.min.x + index as f32 * step, width, level, solid(theme, key));
    }
}

fn bar(ui: &Ui, rect: Rect, x: f32, width: f32, level: u8, ink: Color32) {
    let height = (f32::from(level) / 255.0 * rect.height()).max(3.0);
    ui.painter().rect_filled(Rect::from_min_size(pos2(x, rect.center().y - height / 2.0), vec2(width, height)), width / 2.0, ink);
}

fn capacity(width: f32) -> usize {
    (((width + BAR_GAP) / (BAR_WIDTH + BAR_GAP)) as usize).max(1)
}

pub(super) fn bar_height(bar: &VoiceBar) -> f32 {
    if bar.preview.is_some() { PREVIEWING } else { RECORDING }
}

/// A barra de gravar, ou a prévia de uma gravação que ainda não foi.
pub(super) fn composer(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, voice: &VoiceBar, actions: &mut Vec<ChatAction>) {
    strips::card(ui, theme, rect, "Border");
    let inner = rect.shrink(7.0);
    let cy = rect.center().y;
    let side = |x: f32| Rect::from_min_size(pos2(x, cy - 20.0), vec2(40.0, 40.0));
    let discard = side(inner.min.x);
    if widgets::icon_button(ui, theme, discard, "\u{E74D}", 14.0, "Descartar a gravação (Esc)").clicked() {
        actions.push(ChatAction::DiscardVoice);
    }
    let send = Rect::from_min_size(pos2(inner.max.x - 46.0, cy - 20.0), vec2(46.0, 40.0));
    let tip = if voice.preview.is_some() { "Mandar a mensagem de voz (Enter)" } else { "Parar e mandar (Enter)" };
    if widgets::primary_button(ui, theme, gradients, send, "", 14.0).hint(tip).clicked() {
        actions.push(ChatAction::SendVoice);
    }
    ui.painter().label(send.center(), Align2::CENTER_CENTER, "\u{E724}", icon(16.0), solid(theme, "OnAccent"));
    let left = discard.max.x + 6.0;
    match &voice.preview {
        Some(card) => show(ui, theme, gradients, pos2(left, cy - HEIGHT / 2.0), send.min.x - 14.0 - left, card, actions),
        None => {
            let stop = side(send.min.x - 8.0 - 40.0);
            let pause = side(stop.min.x - 40.0);
            let (glyph, tip) = if voice.paused { (widgets::glyph::MIC, "Continuar gravando") } else { ("\u{E769}", "Pausar a gravação") };
            if widgets::icon_button(ui, theme, pause, glyph, 14.0, tip).clicked() {
                actions.push(ChatAction::PauseVoice);
            }
            if widgets::icon_button(ui, theme, stop, "\u{E71A}", 14.0, "Parar e ouvir antes de mandar").clicked() {
                actions.push(ChatAction::StopVoice);
            }
            let blink = if voice.paused { 0.35 } else if (ui.input(|i| i.time) * 2.0) as i64 % 2 == 0 { 1.0 } else { 0.3 };
            ui.painter().circle_filled(pos2(left + 7.0, cy), 5.0, solid(theme, "Live").gamma_multiply(blink));
            let ink = solid(theme, if voice.ending { "Amber" } else { "Text" });
            let clock = widgets::text(ui, pos2(left + 21.0, cy), Align2::LEFT_CENTER, &voice.clock, font(14.0, Weight::SemiBold), ink);
            let wave = Rect::from_min_max(pos2(left + 21.0 + clock.width().max(40.0) + 12.0, cy - 14.0), pos2(pause.min.x - 6.0, cy + 14.0));
            // As barras novas entram pela direita.
            let count = voice.levels.len().min(capacity(wave.width().max(0.0)));
            for (index, level) in voice.levels[voice.levels.len() - count..].iter().enumerate() {
                let x = wave.max.x - (count - index) as f32 * (BAR_WIDTH + BAR_GAP) + BAR_GAP;
                bar(ui, wave, x, BAR_WIDTH, *level, solid(theme, "Live"));
            }
        }
    }
    // Com o cursor num campo de texto (a busca), as teclas são dele.
    if !ui.ctx().egui_wants_keyboard_input() {
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            actions.push(ChatAction::DiscardVoice);
        } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
            actions.push(ChatAction::SendVoice);
        }
    }
}
