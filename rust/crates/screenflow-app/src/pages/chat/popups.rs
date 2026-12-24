//! O que abre em cima da caixa de escrever: a lista de quem dá para chamar com @ e os emojis do servidor.

use crate::i18n::ResponseTr as _;
use crate::model::{ChatView, EmojiChoice};
use crate::theme::Theme;
use crate::ui::fonts::{Weight, font};
use crate::ui::paint::{Gradients, Look};
use crate::ui::widgets::{self, solid};
use egui::text::{CCursor, CCursorRange};
use egui::{Align2, Color32, Id, Key, Modifiers, Rect, Sense, Stroke, Ui, pos2, vec2};
use screenflow_room::{culture, mentions, text};

const MAX_CHOICES: usize = 8;
const ROW: f32 = 30.0;
const CELL: f32 = 40.0;

/// O campo de escrever: o id dele fica guardado para mexer no cursor.
fn field(ui: &Ui) -> Id {
    ui.scope_id().with("escrever")
}

/// Onde o cursor está, em letras.
fn caret(ui: &Ui, id: Id) -> Option<usize> {
    let state = egui::text_edit::TextEditState::load(ui.ctx(), id)?;
    state.cursor.char_range().map(|range| range.primary.index.into())
}

fn set_caret(ui: &Ui, id: Id, at: usize) {
    let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(at))));
    state.store(ui.ctx(), id);
    ui.memory_mut(|m| m.request_focus(id));
}

/// Põe um texto onde está o cursor (no fim, se a caixa nunca teve um).
pub(super) fn insert(ui: &Ui, id: Id, value: &mut String, text: &str, max: usize) {
    let length = value.chars().count();
    if length + text.chars().count() > max {
        return;
    }
    let at = caret(ui, id).unwrap_or(length).min(length);
    let byte = value.char_indices().nth(at).map_or(value.len(), |(i, _)| i);
    value.insert_str(byte, text);
    set_caret(ui, id, at + text.chars().count());
}

/// Troca as letras `from..to` por `value` e deixa o cursor depois dele.
fn replace(ui: &Ui, id: Id, value: &mut String, (from, to): (usize, usize), with: &str) {
    let byte = |at: usize| value.char_indices().nth(at).map_or(value.len(), |(i, _)| i);
    let (start, end) = (byte(from), byte(to));
    value.replace_range(start..end, with);
    set_caret(ui, id, from + with.chars().count());
}

/// O "@" sendo digitado: onde ele está, em letras, e o que vem depois.
fn typed_mention(ui: &Ui, id: Id, value: &str) -> Option<(usize, usize, String)> {
    let caret = caret(ui, id)?;
    let before: String = value.chars().take(caret).collect();
    let (_, typed) = mentions::partial(value, text::utf16_len(&before))?;
    Some((caret - typed.chars().count() - 1, caret, typed))
}

/// O texto ou o cursor mudou: refaz a lista de nomes.
pub(super) fn follow(ui: &Ui, id: Id, chat: &mut ChatView, changed: bool, focused: bool) {
    chat.mention.dismissed &= !changed;
    let typed = if focused && !chat.mention.dismissed && chat.direct.is_none() { typed_mention(ui, id, &chat.composer) } else { None };
    let Some((_, _, typed)) = typed else {
        // Um clique na lista tira o foco do campo: ela só some depois do clique.
        if focused || !ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
            chat.mention.choices.clear();
        }
        return;
    };
    let typed = typed.to_lowercase();
    let mut choices: Vec<String> = Vec::new();
    for name in chat.names.iter().filter(|name| name.to_lowercase().starts_with(&typed)) {
        if choices.len() < MAX_CHOICES && !choices.iter().any(|known| culture::compare_ignore_case(known, name).is_eq()) {
            choices.push(name.clone());
        }
    }
    if choices != chat.mention.choices {
        chat.mention.choices = choices;
        chat.mention.selected = 0;
        ui.ctx().request_repaint();
    }
}

/// As teclas da lista, antes de o campo de escrever as ver.
pub(super) fn keys(ui: &mut Ui, chat: &mut ChatView) {
    let id = field(ui);
    if chat.mention.choices.is_empty() || !ui.memory(|m| m.has_focus(id)) {
        return;
    }
    let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    let last = chat.mention.choices.len() - 1;
    if pressed(Key::ArrowDown) {
        chat.mention.selected = (chat.mention.selected + 1).min(last);
    } else if pressed(Key::ArrowUp) {
        chat.mention.selected = chat.mention.selected.saturating_sub(1);
    } else if pressed(Key::Tab) || pressed(Key::Enter) {
        accept(ui, id, chat);
    } else if pressed(Key::Escape) {
        chat.mention.choices.clear();
        chat.mention.dismissed = true;
    }
}

fn accept(ui: &Ui, id: Id, chat: &mut ChatView) {
    let choices = std::mem::take(&mut chat.mention.choices);
    let Some(name) = choices.get(chat.mention.selected) else { return };
    if let Some((from, to, _)) = typed_mention(ui, id, &chat.composer) {
        replace(ui, id, &mut chat.composer, (from, to), &format!("@{name} "));
    }
}

fn frame(ui: &Ui, theme: &Theme, rect: Rect, radius: f32) {
    let shadow = egui::epaint::RectShape::filled(rect.translate(vec2(0.0, 5.0)), radius, Color32::from_black_alpha(100)).with_blur_width(24.0);
    ui.painter().add(egui::Shape::Rect(shadow));
    ui.painter().rect(rect, radius, solid(theme, "SurfaceRaised"), Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);
}

pub(super) fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, chat: &mut ChatView) {
    let Some(row) = chat.composer_row else { return };
    let id = field(ui);
    if !chat.mention.choices.is_empty() {
        let height = chat.mention.choices.len() as f32 * ROW + 8.0;
        let rect = Rect::from_min_size(pos2(row.min.x, row.min.y - 10.0 - height), vec2(260.0, height));
        let mut clicked = None;
        egui::Area::new(Id::unique("mencoes")).order(egui::Order::Foreground).fade_in(false).fixed_pos(rect.min).show(ui.ctx(), |ui| {
            frame(ui, theme, rect, 12.0);
            for (index, name) in chat.mention.choices.iter().enumerate() {
                let line = Rect::from_min_size(rect.min + vec2(4.0, 4.0 + index as f32 * ROW), vec2(252.0, ROW));
                let response = ui.interact(line, ui.scope_id().with(index), Sense::click());
                if index == chat.mention.selected || response.hovered() {
                    ui.painter().rect_filled(line, 8.0, solid(theme, if index == chat.mention.selected { "AccentSoft" } else { "SurfaceHover" }));
                }
                widgets::raw_text(ui, pos2(line.min.x + 10.0, line.center().y), Align2::LEFT_CENTER, &format!("@{name}"), font(14.0, Weight::Regular), solid(theme, "Text"));
                if response.clicked() {
                    clicked = Some(index);
                }
            }
        });
        if let Some(index) = clicked {
            chat.mention.selected = index;
            accept(ui, id, chat);
        }
    }
    if chat.emojis_open {
        let columns = 7;
        let rows = chat.emojis.len().div_ceil(columns).max(1);
        let size = vec2(300.0, rows.min(6) as f32 * CELL + 16.0);
        let rect = Rect::from_min_size(pos2((row.max.x - size.x).max(row.min.x), row.min.y - 10.0 - size.y), size);
        let mut chosen = None;
        egui::Area::new(Id::unique("emojis-do-servidor")).order(egui::Order::Foreground).fade_in(false).fixed_pos(rect.min).show(ui.ctx(), |ui| {
            ui.allocate_exact_size(rect.size(), Sense::click());
            frame(ui, theme, rect, 14.0);
            let inner = rect.shrink(8.0);
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                ui.set_clip_rect(inner);
                widgets::scroll(ui, "emojis").show(ui, |ui| {
                    let (grid, _) = ui.allocate_exact_size(vec2(inner.width(), rows as f32 * CELL), Sense::hover());
                    for (index, emoji) in chat.emojis.iter().enumerate() {
                        let at = grid.min + vec2((index % columns) as f32 * CELL, (index / columns) as f32 * CELL);
                        if emoji_button(ui, theme, gradients, Rect::from_min_size(at, vec2(CELL, CELL)), emoji) {
                            chosen = Some(emoji.code.clone());
                        }
                    }
                });
            });
        });
        let outside = ui.input(|i| i.pointer.any_pressed() && i.pointer.latest_pos().is_some_and(|p| !rect.contains(p) && !row.contains(p)));
        if outside || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            chat.emojis_open = false;
        }
        if let Some(code) = chosen {
            chat.emojis_open = false;
            let value = format!("{code} ");
            if text::utf16_len(&chat.composer) + text::utf16_len(&value) <= super::MAX_LENGTH {
                let at = caret(ui, id).unwrap_or(usize::MAX).min(chat.composer.chars().count());
                replace(ui, id, &mut chat.composer, (at, at), &value);
            }
        }
    }
}

/// Um emoji do servidor numa grade: a imagem ou, enquanto ela não chega, o nome.
pub(crate) fn emoji_button(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, emoji: &EmojiChoice) -> bool {
    let response = widgets::hit(ui, rect).hint(&emoji.code);
    if response.hovered() {
        ui.painter().rect_filled(rect, 10.0, solid(theme, "SurfaceHover"));
    }
    match gradients.picture(&emoji.blob) {
        Look::Ready(texture, size) => Gradients::contain(ui.painter(), texture, size, Rect::from_center_size(rect.center(), vec2(28.0, 28.0))),
        _ => {
            widgets::text_trimmed(ui, pos2(rect.min.x + 2.0, rect.center().y - 6.0), &emoji.code, font(10.0, Weight::Regular), solid(theme, "TextMuted"), rect.width() - 4.0);
        }
    }
    response.clicked()
}
