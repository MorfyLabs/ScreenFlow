//! A barra de controles do player: some sozinha com o mouse parado, encolhe para caber num quadro estreito e some se nem
//! encolhida couber. Cada parte tem largura fixa, menos o nome da música, que usa o espaço que sobra.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use super::popups::{Apps, Quality};
use super::{HIDE_AFTER, HINT_STAYS, MENU_STAYS, Place, Player, PlayerAction, Popup};
use crate::theme::Theme;
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form;
use crate::ui::paint::{Gradients, color};
use crate::ui::widgets::{self, solid};
use chrono::TimeDelta;
use screenflow_control::gate::RemoteControlScope;
use egui::{Align2, CursorIcon, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2};
use screenflow_media::media_apps::format_time;
use screenflow_protocol::control::MediaCommand;
use screenflow_protocol::seek::{self, SeekPhase};

const HEIGHT: f32 = 40.0;
const TIMELINE: f32 = 34.0;

/// Uma parte da barra: a largura e as margens dos lados.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Title,
    Previous,
    PlayPause,
    Next,
    Media,
    Divider,
    Mute,
    Volume,
    Quality,
    Apps,
    ControlLabel,
    Control,
    PcMouse,
    PcKeys,
    Camera,
    Stats,
    Fullscreen,
    PopOut,
    Minimize,
    Close,
}

/// O texto de um ponto do vídeo ("1:23").
pub(super) fn clock(seconds: f64) -> String {
    format_time(TimeDelta::milliseconds((seconds * 1000.0) as i64))
}

/// Um botão redondo de ícone no tamanho da barra.
pub(super) fn button(ui: &Ui, theme: &Theme, rect: Rect, (glyph, size): (&str, f32), tip: &str, ink: Option<&str>, on: bool) -> bool {
    let response = widgets::hit(ui, rect).hint(tip);
    if response.hovered() && on {
        ui.painter().rect_filled(rect, 10.0, solid(theme, "SurfaceHover"));
    }
    let ink = solid(theme, ink.unwrap_or(if response.hovered() { "Text" } else { "TextMuted" }));
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, glyph, icon(size), if on { ink } else { ink.gamma_multiply(0.45) });
    on && response.clicked()
}

/// Um interruptor com nome, do menu do controle: "Mouse: sim" / "Mouse: não".
fn switch(ui: &Ui, theme: &Theme, rect: Rect, name: &str, on: bool, scale: f32, tip: &str) -> bool {
    let r = Rect::from_center_size(rect.center(), vec2(rect.width(), 30.0 * scale));
    let response = widgets::hit(ui, r).hint(tip);
    let fill = if response.hovered() { "SurfaceHover" } else { "SurfaceRaised" };
    ui.painter().rect(r, 15.0 * scale, solid(theme, fill), Stroke::new(1.0, solid(theme, "Border")), StrokeKind::Inside);
    let text = format!("{name}: {}", if on { "sim" } else { "não" });
    let ink = solid(theme, if on { "AccentText" } else { "Amber" });
    ui.painter().label(r.center(), Align2::CENTER_CENTER, text, font(12.0 * scale, Weight::SemiBold), ink);
    response.clicked()
}

/// Fica no canto, quase transparente, enquanto controla: como abrir o menu e como sair. Só desenho: não pega cliques.
fn control_reminder(ui: &Ui, rect: Rect) {
    if rect.width() < 320.0 || rect.height() < 180.0 {
        return;
    }
    let text = "Ctrl+Alt+M menu · Ctrl+Alt+Home sair";
    let f = font(11.0, Weight::Regular);
    let size = vec2(widgets::text_width(ui, text, f.clone()) + 18.0, 22.0);
    let card = Rect::from_min_size(rect.max - size - vec2(10.0, 10.0), size);
    ui.painter().rect_filled(card, 11.0, color(0x470B1224));
    ui.painter().label(card.center(), Align2::CENTER_CENTER, text, f, color(0x8CFFFFFF));
}

/// "−10" e "+10".
fn skip_button(ui: &Ui, theme: &Theme, rect: Rect, label: &str, tip: &str, on: bool, size: f32) -> bool {
    let response = widgets::hit(ui, rect).hint(tip);
    if response.hovered() && on {
        ui.painter().rect_filled(rect, 10.0, solid(theme, "SurfaceHover"));
    }
    let ink = solid(theme, if response.hovered() { "Text" } else { "TextMuted" });
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, label, font(size, Weight::SemiBold), if on { ink } else { ink.gamma_multiply(0.45) });
    on && response.clicked()
}

impl Player {
    pub(super) fn control_bar(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, place: Place, actions: &mut Vec<PlayerAction>) {
        let (time, pointer, moved) = ui.input(|i| (i.time, i.pointer.latest_pos(), i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_down()));
        let over = pointer.is_some_and(|p| rect.contains(p));
        if over && moved && !self.controlling {
            self.last_move = time;
        }
        if self.last_move == 0.0 {
            self.last_move = time;
        }
        // Controlando o PC do host, nada flutua por cima da imagem até a pessoa pedir.
        let mut asked = false;
        if self.controlling && self.connected() {
            self.game_mode &= !self.pc_scope().is_none();
            if self.game_mode {
                ui.ctx().set_cursor_icon(CursorIcon::None);
            }
            let since = *self.control_since.get_or_insert(time);
            let near = pointer.is_some_and(|p| over && p.y >= rect.max.y - 140.0);
            if self.control_menu {
                let seen = self.menu_seen.get_or_insert(time);
                if near || !matches!(self.popup, Popup::None) || self.seeking.is_some() {
                    *seen = time;
                }
                self.control_menu = time - *seen < MENU_STAYS;
            }
            if !self.control_menu {
                self.popup = Popup::None;
                control_reminder(ui, rect);
                if time - since < HINT_STAYS {
                    let text = if self.session.relative_mouse_available() && self.pc_scope().has(RemoteControlScope::MOUSE) {
                        "Ctrl+Alt+G modo de jogo · Ctrl+Alt+M menu · Ctrl+Alt+Home sair"
                    } else {
                        "Ctrl+Alt+M mostra o menu · Ctrl+Alt+Home para sair"
                    };
                    let size = vec2(widgets::text_width(ui, text, font(12.0, Weight::Regular)) + 24.0, 28.0);
                    let card = Rect::from_center_size(pos2(rect.center().x, rect.min.y + 26.0), size);
                    ui.painter().rect_filled(card, 14.0, color(0x8C0B1224));
                    ui.painter().label(card.center(), egui::Align2::CENTER_CENTER, text, font(12.0, Weight::Regular), egui::Color32::WHITE);
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(HINT_STAYS - (time - since)));
                } else if place.fullscreen && over {
                    ui.ctx().set_cursor_icon(CursorIcon::None);
                }
                return;
            }
            asked = true;
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(MENU_STAYS));
        } else {
            self.game_mode = false;
            self.control_menu = false;
            (self.pc_mouse_off, self.pc_keys_off) = (false, false);
            self.menu_seen = None;
            self.control_since = None;
        }

        if self.minimized && !asked {
            return self.small_bar(ui, theme, rect, place, over, time);
        }
        let (playing, hold) = self.media_shown();
        let controls = playing && self.remote.can_control_media;
        self.bar_media = controls || (hold && self.remote.can_control_media && self.bar_media);
        let video = !self.is_party();
        let timeline = self.bar_media && video;

        let title = if self.label.is_empty() { "Ao vivo".to_owned() } else { self.label.clone() };
        let title_font = |s: f32| font(12.0 * s, Weight::SemiBold);
        let title_w = widgets::text_width(ui, &title, title_font(1.0)).min(190.0 - 39.0) + 39.0;
        let (control_label, control_tip) = self.control_text();
        let can_control = self.can_control();
        let label_w = control_label.as_ref().map_or(0.0, |text| widgets::text_width(ui, text, font(12.0, Weight::Regular)));

        let mut parts: Vec<(Part, f32, f32, f32)> = vec![(Part::Title, title_w, 4.0, 10.0)];
        if self.bar_media {
            parts.extend([(Part::Previous, 38.0, 0.0, 0.0), (Part::PlayPause, 38.0, 0.0, 0.0), (Part::Next, 38.0, 0.0, 0.0), (Part::Media, 0.0, 0.0, 0.0), (Part::Divider, 1.0, 6.0, 8.0)]);
        }
        parts.extend([(Part::Mute, 38.0, 0.0, 0.0), (Part::Volume, 120.0, 6.0, 10.0), (Part::Divider, 1.0, 4.0, 8.0)]);
        if self.remote_on && self.remote.can_change_quality && video {
            parts.push((Part::Quality, 150.0, 0.0, 6.0));
        }
        if self.remote_on && self.remote.can_choose_apps {
            parts.push((Part::Apps, 38.0, 0.0, 4.0));
        }
        if can_control {
            if control_label.is_some() {
                parts.push((Part::ControlLabel, label_w, 0.0, 6.0));
            }
            parts.push((Part::Control, 38.0, 0.0, 4.0));
            if self.controlling && self.pc_scope().has(RemoteControlScope::MOUSE) {
                parts.push((Part::PcMouse, 92.0, 0.0, 4.0));
            }
            if self.controlling && self.pc_scope().has(RemoteControlScope::KEYBOARD) {
                parts.push((Part::PcKeys, 104.0, 0.0, 4.0));
            }
        }
        if self.camera_expected() {
            parts.push((Part::Camera, 38.0, 0.0, 4.0));
        }
        parts.extend([(Part::Stats, 38.0, 0.0, 0.0), (Part::Fullscreen, 38.0, 4.0, 0.0)]);
        if place.embedded {
            parts.push((Part::PopOut, 38.0, 4.0, 0.0));
        }
        parts.extend([(Part::Divider, 1.0, 8.0, 8.0), (Part::Minimize, 38.0, 0.0, 4.0), (Part::Close, 38.0, 0.0, 0.0)]);

        let fixed = parts.iter().map(|(_, w, l, r)| w + l + r).sum::<f32>() + 22.0;
        let room = rect.width() - 24.0;
        let scale = if fixed <= room { 1.0 } else { (room / fixed).max(0.6) };
        if room < fixed * 0.6 || rect.height() < 150.0 {
            self.popup = Popup::None;
            return;
        }
        let spare = (rect.width() - 48.0 - fixed - 14.0).floor();
        if self.bar_media
            && spare >= 110.0
            && let Some(media) = parts.iter_mut().find(|(part, ..)| *part == Part::Media)
        {
            (media.1, media.2, media.3) = (spare.min(260.0), 8.0, 6.0);
        }
        let width = (parts.iter().map(|(_, w, l, r)| w + l + r).sum::<f32>() + 22.0) * scale;
        let height = (HEIGHT + 18.0 + if timeline { TIMELINE } else { 0.0 }) * scale;
        let bottom = if rect.height() < 260.0 { 10.0 } else { 26.0 };
        let bar = Rect::from_min_size(pos2(rect.center().x - width / 2.0, rect.max.y - bottom - height), vec2(width, height));

        let hovered = pointer.is_some_and(|p| bar.contains(p)) && over;
        let open = !matches!(self.popup, Popup::None) || self.seeking.is_some();
        let shown = time - self.last_move < HIDE_AFTER || hovered || open || !self.connected();
        // Num quadro da chamada, a barra de cada transmissão só aparece com o mouse nela.
        let shown = asked || (shown && (!place.embedded || over || open));
        let opacity = ui.ctx().animate_bool_with_time(ui.scope_id().with("barra"), shown, if shown { 0.16 } else { 0.26 });
        if shown {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(HIDE_AFTER));
        } else if place.fullscreen && over {
            ui.ctx().set_cursor_icon(CursorIcon::None);
        }
        if opacity <= 0.01 {
            return;
        }
        if shown {
            self.own_areas.push(bar);
        }
        let mut child = ui.new_child(UiBuilder::new().id_salt("barra").max_rect(bar));
        let ui = &mut child;
        ui.set_opacity(opacity);
        if !shown {
            ui.disable();
        }
        // Clicar na barra não é clicar na imagem.
        ui.interact(bar, ui.scope_id().with("fundo da barra"), Sense::click_and_drag());
        ui.painter().rect(bar, 18.0 * scale, color(0xA60B1224), Stroke::new(1.0, color(0x24FFFFFF)), StrokeKind::Inside);
        let mut top = bar.min.y + 9.0 * scale;
        if timeline {
            let row = Rect::from_min_size(pos2(bar.min.x + 13.0 * scale, top), vec2(bar.width() - 26.0 * scale, 30.0 * scale));
            self.timeline(ui, theme, gradients, row, scale);
            top += TIMELINE * scale;
        }
        let middle = top + HEIGHT * scale / 2.0;
        let mut x = bar.min.x + 11.0 * scale;
        for (part, w, left, right) in parts {
            x += left * scale;
            let square = Rect::from_min_size(pos2(x, middle - 19.0 * scale), vec2(w * scale, 38.0 * scale));
            let glyph_size = 16.0 * scale;
            match part {
                Part::Title => {
                    let pill = Rect::from_center_size(pos2(x + w * scale / 2.0, middle), vec2(w * scale, 26.0 * scale));
                    ui.painter().rect_filled(pill, 13.0 * scale, solid(theme, "PinkSoft"));
                    ui.painter().circle_filled(pos2(pill.min.x + 15.5 * scale, middle), 3.5 * scale, solid(theme, "Pink"));
                    widgets::text_trimmed(ui, pos2(pill.min.x + 27.0 * scale, middle - 8.5 * scale), &title, title_font(scale), solid(theme, "Pink"), pill.width() - 38.0 * scale);
                }
                Part::Previous => {
                    if button(ui, theme, square, ("\u{E892}", glyph_size), "Voltar (vale para todo mundo)", None, controls && self.media.can_previous) {
                        self.media_command(MediaCommand::PREVIOUS);
                    }
                }
                Part::PlayPause => {
                    let (glyph, tip) = self.play_look();
                    if button(ui, theme, square, (glyph, glyph_size), tip, None, controls && self.media.can_play_pause) {
                        self.media_command(MediaCommand::PLAY_PAUSE);
                    }
                }
                Part::Next => {
                    if button(ui, theme, square, ("\u{E893}", glyph_size), "Pular (vale para todo mundo)", None, controls && self.media.can_next) {
                        self.media_command(MediaCommand::NEXT);
                    }
                }
                Part::Media => {
                    if w > 0.0 {
                        let artist = if self.media.artist.is_empty() { &self.media.app_name } else { &self.media.artist };
                        widgets::text_trimmed(ui, pos2(x, middle - 17.0 * scale), self.media_title(), font(12.5 * scale, Weight::SemiBold), solid(theme, "Text"), w * scale);
                        widgets::text_trimmed(ui, pos2(x, middle + 1.0 * scale), artist, font(11.5 * scale, Weight::Regular), solid(theme, "TextMuted"), w * scale);
                    }
                }
                Part::Divider => {
                    ui.painter().rect_filled(Rect::from_center_size(pos2(x, middle), vec2(1.0, 22.0 * scale)), 0.0, color(0x26FFFFFF));
                }
                Part::Mute => {
                    let volume = if self.silent { 0.0 } else { self.volume };
                    let glyph = match volume {
                        v if v <= 0.001 => "\u{E74F}",
                        v if v < 0.34 => "\u{E993}",
                        v if v < 0.67 => "\u{E994}",
                        _ => "\u{E767}",
                    };
                    if button(ui, theme, square, (glyph, glyph_size), "Mudo (M)", None, true) {
                        self.toggle_mute(actions);
                    }
                }
                Part::Volume => {
                    let mut volume = self.volume;
                    form::slider_at(ui, theme, gradients, square, &mut volume, (0.0, 1.0, 0.0), if self.silent { 0.45 } else { 1.0 });
                    if volume != self.volume {
                        self.change_volume(volume, actions);
                    }
                }
                Part::Quality => {
                    let r = Rect::from_center_size(square.center(), vec2(square.width(), 32.0 * scale));
                    let response = widgets::hit(ui, r).hint("Trocar a qualidade da transmissão (vale para todo mundo)");
                    let fill = if response.hovered() { "SurfaceHover" } else { "SurfaceRaised" };
                    ui.painter().rect(r, 15.0 * scale, solid(theme, fill), Stroke::new(1.0, solid(theme, "Border")), StrokeKind::Inside);
                    ui.painter().label(pos2(r.min.x + 19.0 * scale, middle), Align2::CENTER_CENTER, "\u{E7F4}", icon(13.0 * scale), solid(theme, "TextMuted"));
                    let text = self.quality_text();
                    widgets::text_trimmed(ui, pos2(r.min.x + 33.0 * scale, middle - 9.0 * scale), &text, font(12.5 * scale, Weight::Medium), solid(theme, "Text"), 104.0 * scale);
                    if response.clicked() {
                        self.popup = Popup::Quality(Quality::new(&self.remote));
                        self.popup_pass = ui.ctx().cumulative_pass_nr();
                    }
                }
                Part::Apps => {
                    if button(ui, theme, square, ("\u{E71D}", glyph_size), "Tirar apps do som da transmissão", None, true) {
                        self.popup = Popup::Apps(Apps::new(&self.apps));
                        self.popup_pass = ui.ctx().cumulative_pass_nr();
                    }
                }
                Part::ControlLabel => {
                    if let Some(text) = &control_label {
                        widgets::text(ui, pos2(x, middle), Align2::LEFT_CENTER, text, font(12.0 * scale, Weight::Regular), solid(theme, "TextSubtle"));
                    }
                }
                Part::Control => {
                    let ink = if self.controlling { Some("Danger") } else { (!self.pc_scope().is_none()).then_some("AccentText") };
                    if button(ui, theme, square, ("\u{E7FC}", glyph_size), control_tip, ink, true) {
                        actions.push(PlayerAction::Control);
                    }
                }
                Part::PcMouse => {
                    let tip = "Ligar ou desligar o seu mouse no PC de quem transmite";
                    if switch(ui, theme, square, "Mouse", !self.pc_mouse_off, scale, tip) {
                        self.pc_mouse_off = !self.pc_mouse_off;
                        self.game_mode &= !self.pc_mouse_off;
                    }
                }
                Part::PcKeys => {
                    let tip = "Ligar ou desligar o seu teclado no PC de quem transmite";
                    if switch(ui, theme, square, "Teclado", !self.pc_keys_off, scale, tip) {
                        self.pc_keys_off = !self.pc_keys_off;
                    }
                }
                Part::Camera => {
                    let visible = self.camera_visible();
                    let tip = if visible {
                        "Esconder a câmera (C)"
                    } else if self.camera_hidden {
                        "Mostrar a câmera (C)"
                    } else {
                        "A câmera de quem transmite ainda não chegou (C esconde)"
                    };
                    if button(ui, theme, square, ("\u{E8B8}", glyph_size), tip, visible.then_some("AccentText"), true) {
                        self.camera_hidden = !self.camera_hidden;
                    }
                }
                Part::Stats => {
                    if button(ui, theme, square, ("\u{E9D9}", glyph_size), "Estatísticas (F3)", self.stats_shown.then_some("AccentText"), true) {
                        self.toggle_stats(actions);
                    }
                }
                Part::Fullscreen => {
                    let glyph = if place.fullscreen { "\u{E73F}" } else { "\u{E740}" };
                    if button(ui, theme, square, (glyph, glyph_size), "Tela cheia (F ou duplo clique)", None, true) {
                        actions.push(PlayerAction::Fullscreen);
                    }
                }
                Part::PopOut => {
                    if button(ui, theme, square, ("\u{E8A7}", glyph_size), "Abrir numa janela separada", None, true) {
                        actions.push(PlayerAction::PopOut);
                    }
                }
                Part::Minimize => {
                    if button(ui, theme, square, ("\u{E921}", glyph_size), "Esconder os controles (a transmissão continua)", None, true) {
                        // Controlando, esconder é só tirar o menu chamado; fora do controle, fica o botãozinho.
                        if self.controlling {
                            self.control_menu = false;
                        } else {
                            self.minimized = true;
                        }
                        self.popup = Popup::None;
                    }
                }
                Part::Close => {
                    if button(ui, theme, square, ("\u{E711}", glyph_size), "Sair da transmissão", Some("Danger"), true) {
                        actions.push(PlayerAction::Close);
                    }
                }
            }
            x += (w + right) * scale;
        }
        self.popups(ui, theme, gradients, bar);
    }

    /// Os controles escondidos: sobra um botãozinho para trazer eles de volta.
    fn small_bar(&mut self, ui: &mut Ui, theme: &Theme, rect: Rect, place: Place, over: bool, time: f64) {
        if rect.width() < 60.0 || rect.height() < 60.0 {
            return;
        }
        let shown = time - self.last_move < HIDE_AFTER && (!place.embedded || over);
        let opacity = ui.ctx().animate_bool_with_time(ui.scope_id().with("barra pequena"), shown, if shown { 0.16 } else { 0.26 });
        if shown {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(HIDE_AFTER));
        } else if place.fullscreen && over {
            ui.ctx().set_cursor_icon(CursorIcon::None);
        }
        if opacity <= 0.01 {
            return;
        }
        let pill = Rect::from_center_size(pos2(rect.center().x, rect.max.y - 24.0), vec2(56.0, 28.0));
        if shown {
            self.own_areas.push(pill);
        }
        let mut child = ui.new_child(UiBuilder::new().id_salt("barra pequena").max_rect(pill));
        child.set_opacity(opacity);
        if !shown {
            child.disable();
        }
        child.painter().rect(pill, 14.0, color(0x8C0B1224), Stroke::new(1.0, color(0x24FFFFFF)), StrokeKind::Inside);
        if button(&child, theme, pill, ("\u{E70E}", 13.0), "Mostrar os controles", None, true) {
            self.minimized = false;
        }
    }

    pub(super) fn media_title(&self) -> &str {
        if self.media.title.is_empty() { &self.media.app_name } else { &self.media.title }
    }

    pub(super) fn play_look(&self) -> (&'static str, &'static str) {
        if self.media.playing { ("\u{E769}", "Pausar (vale para todo mundo)") } else { ("\u{E768}", "Tocar (vale para todo mundo)") }
    }

    fn quality_text(&self) -> String {
        if self.changing_quality {
            "Trocando…".into()
        } else if !self.remote.resolution.is_empty() && self.remote.fps > 0 {
            format!("{} · {} FPS{}", self.remote.resolution, self.remote.fps, if self.remote.adaptive { "" } else { " fixa" })
        } else {
            "Qualidade".into()
        }
    }

    /// Por que não dá para buscar um ponto agora (nada: dá).
    pub(super) fn seek_problem(&self) -> Option<&'static str> {
        if !self.remote_on || !self.media.available() {
            None
        } else if !self.remote.can_control_media {
            Some("Só quem transmite mexe no vídeo agora.")
        } else {
            seek::explain(&self.media)
        }
    }

    /// O estado da busca: a palavra curta e a frase inteira.
    pub(super) fn seek_note(&self) -> (&'static str, Option<String>) {
        let outcome = |fallback: &'static str| seek::describe(self.seek.outcome.as_deref().unwrap_or(fallback)).to_owned();
        let (status, note) = match self.seek.phase {
            SeekPhase::Pending => ("Indo…", Some(format!("Indo para {}…", clock(self.seek.target)))),
            SeekPhase::Done => ("Pronto", Some(outcome(seek::OUTCOME_DONE))),
            SeekPhase::Failed => ("Não foi", Some(outcome(seek::OUTCOME_UNAVAILABLE))),
            SeekPhase::Idle => ("", None),
        };
        if note.is_some() || self.seek_problem().is_some() {
            return (status, note);
        }
        let range = self.seek_range();
        let note = if range.is_empty() {
            None
        } else if self.media.live {
            Some(format!("Ao vivo: dá para voltar até {}.", clock(range.length())))
        } else if seek::is_partial(&self.media) {
            Some(format!("Dá para buscar entre {} e {}.", clock(range.start), clock(range.end)))
        } else {
            None
        };
        (status, note)
    }

    /// −10, a posição, a barra (ou por que ela não funciona), a duração, o estado da busca e +10.
    fn timeline(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, row: Rect, scale: f32) {
        let caption = font(11.5 * scale, Weight::Regular);
        let on = !self.seek_range().is_empty() && self.seek.phase != SeekPhase::Pending;
        let back = Rect::from_min_size(row.min, vec2(44.0 * scale, row.height()));
        if skip_button(ui, theme, back, "−10", "Voltar 10 segundos (←, vale para todo mundo)", on, 12.5 * scale) {
            self.skip(-seek::SKIP_SECONDS);
        }
        let forward = Rect::from_min_max(pos2(row.max.x - 44.0 * scale, row.min.y), row.max);
        if skip_button(ui, theme, forward, "+10", "Avançar 10 segundos (→, vale para todo mundo)", on, 12.5 * scale) {
            self.skip(seek::SKIP_SECONDS);
        }
        let (status, note) = self.seek_note();
        let status_left = forward.min.x - 92.0 * scale;
        if !status.is_empty() {
            let ink = if self.seek.phase == SeekPhase::Failed { "Warning" } else { "AccentText" };
            let text = widgets::text(ui, pos2(status_left, row.center().y), Align2::LEFT_CENTER, status, font(11.5 * scale, Weight::SemiBold), solid(theme, ink));
            if let Some(note) = note {
                ui.interact(text, ui.scope_id().with("estado da busca"), Sense::hover()).hint(note);
            }
        }
        let bar = Rect::from_min_max(pos2(back.max.x + 62.0 * scale, row.min.y), pos2(status_left - 62.0 * scale, row.max.y));
        let shown = self.seek_bar(ui, theme, gradients, bar, scale);
        widgets::text(ui, pos2(back.max.x + 52.0 * scale, row.center().y), Align2::RIGHT_CENTER, &clock(shown), caption.clone(), solid(theme, "TextMuted"));
        widgets::text(ui, pos2(bar.max.x + 10.0 * scale, row.center().y), Align2::LEFT_CENTER, &self.duration_text(), caption, solid(theme, "TextMuted"));
    }

    pub(super) fn duration_text(&self) -> String {
        if self.media.live { "ao vivo".into() } else { clock(self.media.duration_seconds) }
    }

    /// A barra da posição: arrastar só mexe na prévia, e o ponto vai para o host ao soltar. Devolve o ponto mostrado.
    pub(super) fn seek_bar(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, scale: f32) -> f64 {
        let position = self.seeking.unwrap_or_else(|| self.position());
        if let Some(why) = self.seek_problem() {
            let y = rect.center().y - 8.0 * scale;
            let text = widgets::text_trimmed(ui, pos2(rect.min.x, y), why, font(11.5 * scale, Weight::Regular), solid(theme, "TextMuted"), rect.width());
            ui.interact(text, ui.scope_id().with("por que não busca"), Sense::hover()).hint(why);
            return position;
        }
        let range = self.seek_range();
        let (min, max) = if range.is_empty() { (0.0, self.media.duration_seconds.max(1.0)) } else { (range.start, range.end) };
        let mut value = position.clamp(min, max);
        if range.is_empty() {
            let mut child = ui.new_child(UiBuilder::new().id_salt("sem busca").max_rect(rect));
            child.disable();
            form::slider_at(&mut child, theme, gradients, rect, &mut value, (min, max, 0.0), 0.45);
            return position;
        }
        let response = form::slider_at(ui, theme, gradients, rect, &mut value, (min, max, 0.0), 1.0);
        if response.dragged() {
            self.seeking = Some(value);
        } else if response.drag_stopped() || response.clicked() {
            let target = self.seeking.take().unwrap_or(value);
            self.seek_to(target);
        } else {
            self.seeking = None;
        }
        self.seeking.unwrap_or(position)
    }

    /// −10 e +10 no cartão da festa.
    pub(super) fn party_skip(&mut self, ui: &Ui, theme: &Theme, back: Rect, forward: Rect) {
        let on = !self.seek_range().is_empty() && self.seek.phase != SeekPhase::Pending;
        if skip_button(ui, theme, back, "−10", "Voltar 10 segundos (vale para todo mundo)", on, 12.5) {
            self.skip(-seek::SKIP_SECONDS);
        }
        if skip_button(ui, theme, forward, "+10", "Avançar 10 segundos (vale para todo mundo)", on, 12.5) {
            self.skip(seek::SKIP_SECONDS);
        }
    }

    /// As caixas da qualidade e dos apps, em cima da barra.
    fn popups(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, bar: Rect) {
        let mut popup = std::mem::take(&mut self.popup);
        let (rect, keep) = match &mut popup {
            Popup::None => return,
            Popup::Quality(quality) => {
                let (rect, apply) = quality.show(ui, theme, gradients, bar);
                let mut keep = true;
                if apply && let Some((resolution, fps, adaptive)) = quality.chosen() {
                    if self.session.request_quality(&resolution, fps, adaptive) {
                        self.changing_quality = true;
                        keep = false;
                    } else {
                        quality.note = "Não deu para pedir agora. A conexão caiu?";
                    }
                }
                (rect, keep)
            }
            Popup::Apps(apps) => {
                let (rect, apply) = apps.show(ui, theme, gradients, bar, &self.apps);
                let mut keep = true;
                if apply {
                    if self.session.request_audio_apps(apps.excluded.iter().map(String::as_str)) {
                        keep = false;
                    } else {
                        apps.note = "Não deu para pedir agora. A conexão caiu?";
                    }
                }
                (rect, keep)
            }
        };
        self.own_areas.push(rect);
        let outside = ui.input(|i| i.pointer.any_click() && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p)));
        let fresh = self.popup_pass == ui.ctx().cumulative_pass_nr();
        if keep && !(outside && !fresh) && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.popup = popup;
        } else {
            self.last_move = ui.input(|i| i.time);
        }
    }
}
