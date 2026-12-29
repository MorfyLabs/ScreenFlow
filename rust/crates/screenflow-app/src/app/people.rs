//! O cartão de perfil, o menu do seu status, o volume de alguém e as opções de presença (`PresenceWindows.cs` e
//! `VoiceMemberMenu.cs`).

use crate::i18n::ResponseTr as _;
use super::App;
use super::menus::MenuRows;
use super::windows::Window;
use crate::desk::HotkeyAction;
use crate::pages::settings::Nav;
use crate::room::rows::Person;
use crate::theme::Theme;
use crate::ui::avatar::{self, Avatar};
use crate::ui::dialog::{self, Head};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form::{self, Tile};
use crate::ui::paint::Gradients;
use crate::ui::popover::{Popover, Side};
use crate::ui::toast::ToastKind;
use crate::ui::widgets::{self, Lines, Wrap, glyph, solid};
use egui::{Align2, Context, Key, Rect, Sense, Ui, pos2, vec2};
use screenflow_room::archive::LocalTime;
use screenflow_room::net_time::NetTime;
use screenflow_room::presence::HotkeySpec;
use screenflow_room::status::{self, UserStatus};
use uuid::Uuid;

const QUICK: [&str; 8] = ["🎮", "🎧", "💻", "📚", "🍕", "😴", "🔥", "🎬"];
const IDLE: [(i32, &str); 6] = [(0, "Nunca"), (5, "5 minutos"), (10, "10 minutos"), (15, "15 minutos"), (30, "30 minutos"), (60, "1 hora")];

use crate::pages::device_menu::{self, DeviceMenuAction};
use crate::pages::settings::SettingsAction;

impl App {
    // ───────────────────────── Pessoas ─────────────────────────

    /// O botão direito em alguém da lista.
    pub(super) fn person_menu(&mut self, ctx: &Context, id: Uuid) {
        let Some(person) = self.rooms.person(id) else { return };
        let (name, live, watch) = (person.name.clone(), person.live, if person.party { "Ouvir junto" } else { "Assistir" });
        let about = name.clone();
        let mut menu = MenuRows::default();
        let text = if person.can_message { "Mandar mensagem" } else { "Mandar mensagem (precisa do ScreenFlow 1.5.0)" };
        menu.item_if(person.can_message, text, "\u{E8BD}", move |app, ctx| app.open_direct(ctx, id, &name));
        if live {
            menu.item(watch, "\u{E768}", move |app, ctx| app.watch_person(ctx, id));
        }
        if !self.in_direct() && id != self.rooms.self_id() && self.can_start_poll() {
            menu.danger("Abrir enquete sobre essa pessoa…", "\u{E7BA}", move |app, _| app.start_person_poll(id, about));
        }
        self.open_menu(ctx, menu);
    }

    /// O cartão de alguém (ou o seu), no ponteiro.
    pub(super) fn open_profile(&mut self, ctx: &Context, id: Uuid) {
        let me = id == self.rooms.self_id();
        let person = self.rooms.person(id).cloned();
        if !me && person.is_none() {
            return;
        }
        let mut card = Popover::at_pointer(ctx, 340.0, 18.0);
        // À esquerda de quem foi clicado, para não cobrir a lista.
        card.at.x -= 356.0;
        self.open_window(Profile { card, id, me, person });
    }

    /// O botão direito em alguém na voz.
    pub(super) fn voice_member_menu(&mut self, ctx: &Context, id: Uuid) {
        if id == self.rooms.self_id() {
            let mut menu = MenuRows::default();
            menu.choice(self.rooms.microphone_off(), "Microfone desligado", "", |app, _| app.rooms.toggle_microphone(&mut app.store))
                .choice(self.rooms.deafened(), "Som desligado", "", |app, _| app.rooms.set_deafened(&mut app.store, !app.rooms.deafened()))
                .item("Configurações da voz", "", |app, _| app.open_settings(Nav::Voice));
            if self.rooms.in_voice() {
                menu.separator().danger("Sair da voz", "", |app, ctx| app.leave_voice(ctx));
            }
            return self.open_menu(ctx, menu);
        }
        let Some(name) = self.rooms.person(id).map(|person| person.name.clone()) else { return };
        let volume = crate::room::server::peer_volume(&self.store.current, id);
        self.open_window(MemberVolume { card: Popover::at_pointer(ctx, 286.0, 12.0), id, name, volume });
    }

    /// As setinhas do seu cartão: o menu do microfone ou o da saída de som (clicar de novo fecha).
    pub(super) fn device_menu(&mut self, ctx: &Context, microphone: bool) {
        let button = if microphone { self.shell.mic_button } else { self.shell.sound_button };
        let Some(button) = button else { return };
        if !self.model.device_menu.toggle(ctx, button, microphone) {
            return;
        }
        let devices = if microphone { self.platform.microphones() } else { self.platform.speakers() };
        let settings = &self.store.current;
        let menu = &mut self.model.device_menu;
        menu.devices = devices;
        menu.current = if microphone { settings.microphone_id.clone() } else { settings.speaker_id.clone() };
        menu.noise = settings.voice_noise_suppression;
        menu.volume = if microphone { settings.mic_gain_db } else { f64::from(settings.mixer.voip_percent) };
    }

    pub(super) fn show_device_menu(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        if !self.model.device_menu.open {
            return;
        }
        let panel = &mut self.model.device_menu;
        let microphone = panel.microphone;
        for action in self.shell.overlay(ui, |ui, theme, gradients| device_menu::show(ui, theme, gradients, panel)) {
            match action {
                DeviceMenuAction::Device(id) if microphone => self.store.current.microphone_id = id,
                DeviceMenuAction::Device(id) => self.store.current.speaker_id = id,
                DeviceMenuAction::Noise(on) => self.store.current.voice_noise_suppression = on,
                DeviceMenuAction::Volume(value) if microphone => self.store.current.mic_gain_db = value,
                DeviceMenuAction::Volume(value) => {
                    let mixer = screenflow_settings::settings::AudioMixerSettings { voip_percent: value as i32, voip_muted: false, ..self.store.current.mixer.clone() };
                    self.settings_action(ctx, SettingsAction::Mixer(mixer));
                    continue;
                }
                DeviceMenuAction::Mixer => {
                    if let Some(button) = self.shell.mixer_button {
                        self.model.quick_mixer.toggle(ctx, button, &self.store.current.mixer);
                    }
                    continue;
                }
                DeviceMenuAction::VoiceSettings => {
                    self.open_settings(Nav::Voice);
                    continue;
                }
            }
            self.save("o som da voz");
            self.rooms.settings_saved(&self.store.current);
        }
    }

    /// Nada desta pessoa chega mais até você.
    fn block(&mut self, id: Uuid, name: &str) {
        self.rooms.set_blocked(&mut self.store, id, true);
        self.toasts.push(ToastKind::Info, format!("{name} foi bloqueado: nada dessa pessoa chega mais até você. Desbloqueie em Configurações › Voz e sala."));
    }

    // ───────────────────────── Você ─────────────────────────

    /// O menu do seu cartão, em cima dele.
    pub(super) fn status_menu(&mut self, ctx: &Context) {
        let bottom = ctx.content_rect().max.y;
        let at = pos2(ctx.pointer_latest_pos().map_or(14.0, |p| p.x - 40.0), bottom - 108.0);
        self.open_window(StatusMenu { card: Popover::new(ctx, at, Side::Above, 320.0, 12.0) });
    }

    fn save_custom_status(&mut self, text: &str) {
        let text = status::clean_custom(Some(text));
        if self.store.current.custom_status.as_deref().unwrap_or_default() == text {
            return;
        }
        self.store.current.custom_status = Some(text);
        self.save("o status personalizado");
        self.presence_settings_saved();
    }

    pub(super) fn open_presence_settings(&mut self) {
        self.open_window(PresenceSettings::default());
    }
}

/// Uma linha clicável na largura toda (`GhostButton` esticado).
fn row(ui: &mut Ui, theme: &Theme, height: f32) -> (Rect, egui::Response) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 10.0, solid(theme, "SurfaceHover"));
    }
    ui.add_space(2.0);
    (rect, response)
}

fn line(ui: &mut Ui, theme: &Theme) {
    ui.add_space(8.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    widgets::divider(ui, theme, rect);
    ui.add_space(8.0);
}

/// "Rótulo      valor".
fn fact(ui: &mut Ui, theme: &Theme, label: &str, value: &str) {
    ui.add_space(10.0);
    let width = ui.available_width();
    let lines = Lines::new(ui, value, Wrap::left(width - 110.0, font(13.0, Weight::Regular), solid(theme, "Text"), 20.0));
    let (rect, _) = ui.allocate_exact_size(vec2(width, lines.height()), Sense::hover());
    widgets::text(ui, rect.min + vec2(0.0, 1.0), Align2::LEFT_TOP, label, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
    lines.paint(ui.painter(), rect.min + vec2(110.0, 0.0));
}

// ───────────────────────── O cartão de perfil ─────────────────────────

struct Profile {
    card: Popover,
    id: Uuid,
    me: bool,
    person: Option<Person>,
}

impl Window for Profile {
    fn show(&mut self, app: &mut App, ui: &mut Ui, ctx: &Context) -> bool {
        if let Some(now) = app.rooms.person(self.id) {
            self.person = Some(now.clone());
        }
        let name = if self.me { app.store.current.device_name.clone() } else { self.person.as_ref().map(|p| p.name.clone()).unwrap_or_default() };
        let presence = if self.me { app.rooms.status() } else { self.person.as_ref().map_or(UserStatus::Available, |p| p.presence) };
        let custom = if self.me { app.store.current.custom_status.clone() } else { self.person.as_ref().and_then(|p| p.custom_status.clone()) };
        let activity = if self.me { app.rooms.activity().map(str::to_owned) } else { self.person.as_ref().and_then(|p| p.activity.clone()) };
        let voice = if self.me { app.rooms.voice_name() } else { self.person.as_ref().and_then(|p| p.voice_channel.clone()) };
        let role = app.rooms.active().role_title(self.id);
        let live = self.person.as_ref().filter(|p| p.live).map(|p| p.live_description.clone());
        let since = self.person.as_ref().map(|p| since_text(p.since));
        let message = self.person.as_ref().is_some_and(|p| p.can_message);
        let (me, id, card) = (self.me, self.id, &mut self.card);
        let mut picked = 0;
        let closed = app.shell.overlay(ui, |ui, theme, gradients| {
            card.show(ui, theme, gradients, |ui, gradients| {
                let extra = if custom.as_deref().is_some_and(|c| !c.is_empty()) { 22.0 } else { 0.0 };
                let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0f32.max(46.0 + extra)), Sense::hover());
                let face = Rect::from_min_size(head.min, vec2(64.0, 64.0));
                let photo = gradients.photo(&if me { "eu".to_owned() } else { id.to_string() });
                avatar::paint(ui.painter(), gradients, face, &Avatar { name: &name, palette: avatar::palette_index(&id.to_bytes_le()), photo, font_size: 24.0 });
                avatar::status_dot(ui.painter(), theme, face, crate::room::rows::dot(presence), "SurfaceRaised", 16.0, 3.0);
                if photo.is_some() && widgets::hit(ui, face).hint("Ampliar a foto").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    picked = 4;
                }
                let x = face.max.x + 16.0;
                let y = head.center().y - (46.0 + extra) / 2.0;
                let title = if me { format!("{name} (você)") } else { name.clone() };
                widgets::text_trimmed(ui, pos2(x, y), &title, font(18.0, Weight::Display), solid(theme, "Text"), head.max.x - x);
                dot(ui, theme, pos2(x + 4.5, y + 36.0), presence, 9.0);
                widgets::text(ui, pos2(x + 16.0, y + 36.0), Align2::LEFT_CENTER, presence.label(), font(12.0, Weight::Regular), solid(theme, "TextMuted"));
                if let Some(custom) = custom.as_deref().filter(|c| !c.is_empty()) {
                    widgets::text_trimmed(ui, pos2(x, y + 48.0), custom, font(13.0, Weight::Regular), solid(theme, "Text"), head.max.x - x);
                }
                for (label, value) in [
                    ("Cargo", role),
                    ("Ao vivo", live.clone()),
                    (if me { "Mostrando" } else { "Usando agora" }, activity),
                    ("Na voz", voice),
                    ("Na sala desde", since),
                ] {
                    if let Some(value) = value.filter(|value| !value.is_empty()) {
                        fact(ui, theme, label, &value);
                    }
                }
                ui.add_space(16.0);
                let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
                let mut x = bar.min.x;
                let mut place = |width: f32| {
                    let rect = Rect::from_min_size(pos2(x, bar.min.y), vec2(width, 42.0));
                    x += width + 8.0;
                    rect
                };
                if !me && message && widgets::primary_button(ui, theme, gradients, place(112.0), "Mensagem", 14.0).clicked() {
                    picked = 1;
                }
                if live.is_some() && widgets::button(ui, theme, place(100.0), "Assistir", 14.0).clicked() {
                    picked = 2;
                }
                if widgets::button(ui, theme, place(80.0), "Fechar", 14.0).clicked() {
                    picked = 3;
                }
            })
        });
        match picked {
            1 => app.open_direct(ctx, id, &name),
            2 => app.watch_person(ctx, id),
            4 => app.enlarge_photo(id, &name),
            _ => {}
        }
        !closed && picked == 0
    }
}

fn since_text(ms: i64) -> String {
    let (then, now) = (LocalTime::local(ms), LocalTime::local(NetTime::now().to_unix_ms()));
    if (then.year, then.month, then.day) == (now.year, now.month, now.day) {
        format!("hoje, {:02}:{:02}", then.hour, then.minute)
    } else {
        format!("{:02}/{:02} {:02}:{:02}", then.day, then.month, then.hour, then.minute)
    }
}

/// A bolinha do status sozinha.
fn dot(ui: &Ui, theme: &Theme, center: egui::Pos2, status: UserStatus, size: f32) {
    let key = match status {
        UserStatus::Available => "Success",
        UserStatus::Idle => "Amber",
        UserStatus::DoNotDisturb => "Danger",
        UserStatus::Invisible => "TextSubtle",
    };
    ui.painter().circle_filled(center, size / 2.0, solid(theme, key));
}

// ───────────────────────── O volume de alguém ─────────────────────────

struct MemberVolume {
    card: Popover,
    id: Uuid,
    name: String,
    volume: f64,
}

impl Window for MemberVolume {
    fn show(&mut self, app: &mut App, ui: &mut Ui, ctx: &Context) -> bool {
        #[derive(PartialEq)]
        enum Do {
            Message,
            Mute,
            Normal,
            Block,
            Floor,
            Remove,
        }
        let floor = app.rooms.voice_room().filter(|_| app.rooms.voice_server().is_some_and(|server| server.on_stage())).and_then(|room| {
            let floor = room.has_stage_floor(self.id);
            (room.can_give_stage_floor() && (floor || !room.can_be_heard(self.id))).then_some(floor)
        });
        let owner = app.rooms.owns_private_room(&app.store.current);
        let (name, volume, card) = (&self.name, &mut self.volume, &mut self.card);
        let before = *volume;
        let mut act = None;
        let closed = app.shell.overlay(ui, |ui, theme, gradients| {
            card.show(ui, theme, gradients, |ui, gradients| {
                let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 21.0), Sense::hover());
                widgets::text_trimmed(ui, head.min + vec2(6.0, 0.0), name, font(14.0, Weight::SemiBold), solid(theme, "Text"), head.width() - 12.0);
                ui.add_space(2.0);
                form::caption(ui, theme, "Volume só para você: os outros continuam ouvindo normal.", 10.0);
                let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                let track = Rect::from_min_max(bar.min, pos2(bar.max.x - 46.0, bar.max.y));
                form::slider_at(ui, theme, gradients, track, volume, (0.0, 2.0, 0.05), 1.0).hint("0% (silenciado) até 200%");
                let percent = format!("{:.0}%", *volume * 100.0);
                widgets::text(ui, pos2(bar.max.x - 4.0, bar.center().y), Align2::RIGHT_CENTER, &percent, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
                line(ui, theme);
                let mut rows = Vec::new();
                if let Some(floor) = floor {
                    rows.push((if floor { "Tirar do palco" } else { "Dar a palavra" }, "\u{E720}", false, Do::Floor));
                }
                rows.extend([
                    ("Mandar mensagem", "\u{E8BD}", false, Do::Message),
                    ("Silenciar para mim", "", *volume <= 0.001, Do::Mute),
                    ("Volume normal (100%)", "", false, Do::Normal),
                    ("Bloquear para mim", "\u{E8F8}", false, Do::Block),
                ]);
                if owner {
                    rows.push(("Remover da sala privada", "\u{E8F8}", false, Do::Remove));
                }
                for (text, mark, checked, what) in rows {
                    if what == Do::Block {
                        line(ui, theme);
                    }
                    let (rect, response) = row(ui, theme, 34.0);
                    let cy = rect.center().y;
                    widgets::text(ui, pos2(rect.min.x + 10.0, cy), Align2::LEFT_CENTER, mark, icon(14.0), solid(theme, "TextMuted"));
                    widgets::text(ui, pos2(rect.min.x + 40.0, cy), Align2::LEFT_CENTER, text, font(13.5, Weight::Regular), solid(theme, "Text"));
                    if checked {
                        widgets::text(ui, pos2(rect.max.x - 10.0, cy), Align2::RIGHT_CENTER, glyph::CHECK, icon(12.0), solid(theme, "AccentText"));
                    }
                    if what == Do::Floor {
                        line(ui, theme);
                    }
                    if response.clicked() {
                        act = Some(what);
                    }
                }
            })
        });
        match act {
            Some(Do::Mute) => *volume = if *volume <= 0.001 { 1.0 } else { 0.0 },
            Some(Do::Normal) => *volume = 1.0,
            Some(Do::Message) => app.open_direct(ctx, self.id, &self.name),
            Some(Do::Block) => app.block(self.id, &self.name),
            Some(Do::Floor) => app.give_floor(self.id),
            Some(Do::Remove) => app.remove_from_private_room(self.id),
            None => {}
        }
        if (self.volume - before).abs() > 0.0001 {
            app.rooms.set_peer_volume(&mut app.store, self.id, self.volume);
        }
        !closed && !matches!(act, Some(Do::Message | Do::Block | Do::Floor | Do::Remove))
    }
}

// ───────────────────────── O menu do seu status ─────────────────────────

struct StatusMenu {
    card: Popover,
}

impl Window for StatusMenu {
    fn show(&mut self, app: &mut App, ui: &mut Ui, _ctx: &Context) -> bool {
        enum Do {
            Status(UserStatus),
            Custom,
            Profile,
            Presence,
        }
        let settings = &app.store.current;
        let (name, chosen, now) = (settings.device_name.clone(), settings.status, app.rooms.status());
        let custom = settings.custom_status.clone().unwrap_or_default();
        let summary = app.model.me.status_text.clone();
        let palette = avatar::palette_index(&app.rooms.self_id().to_bytes_le());
        let card = &mut self.card;
        let mut act = None;
        let closed = app.shell.overlay(ui, |ui, theme, gradients| {
            card.show(ui, theme, gradients, |ui, gradients| {
                let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
                let face = Rect::from_min_size(head.min + vec2(4.0, 0.0), vec2(40.0, 40.0));
                let photo = gradients.photo("eu");
                avatar::paint(ui.painter(), gradients, face, &Avatar { name: &name, palette, photo, font_size: 16.0 });
                avatar::status_dot(ui.painter(), theme, face, crate::room::rows::dot(now), "SurfaceRaised", 12.0, 2.5);
                let x = face.max.x + 12.0;
                widgets::text_trimmed(ui, pos2(x, head.min.y + 1.0), &name, font(14.5, Weight::SemiBold), solid(theme, "Text"), head.max.x - x);
                widgets::text_trimmed(ui, pos2(x, head.min.y + 21.0), &summary, font(12.0, Weight::Regular), solid(theme, "TextMuted"), head.max.x - x);
                line(ui, theme);
                for status in [UserStatus::Available, UserStatus::Idle, UserStatus::DoNotDisturb, UserStatus::Invisible] {
                    let (rect, response) = row(ui, theme, 52.0);
                    dot(ui, theme, pos2(rect.min.x + 16.0, rect.center().y), status, 12.0);
                    let x = rect.min.x + 34.0;
                    widgets::text(ui, pos2(x, rect.min.y + 8.0), Align2::LEFT_TOP, status.label(), font(13.5, Weight::SemiBold), solid(theme, "Text"));
                    widgets::text_trimmed(ui, pos2(x, rect.min.y + 27.0), status.description(), font(12.0, Weight::Regular), solid(theme, "TextSubtle"), rect.max.x - 30.0 - x);
                    if status == chosen {
                        widgets::text(ui, pos2(rect.max.x - 10.0, rect.center().y), Align2::RIGHT_CENTER, glyph::CHECK, icon(13.0), solid(theme, "Accent"));
                    }
                    if response.clicked() {
                        act = Some(Do::Status(status));
                    }
                }
                line(ui, theme);
                let mine = if custom.is_empty() { "Definir um status personalizado…".to_owned() } else { format!("Status: {custom}") };
                for (index, text) in [mine.as_str(), "Editar nome e foto", "Atividade, atalhos e avisos…"].into_iter().enumerate() {
                    let (rect, response) = row(ui, theme, 36.0);
                    widgets::text_trimmed(ui, pos2(rect.min.x + 10.0, rect.center().y - 9.5), text, font(14.0, Weight::SemiBold), solid(theme, "Text"), rect.width() - 20.0);
                    if response.clicked() {
                        act = Some(match index {
                            0 => Do::Custom,
                            1 => Do::Profile,
                            _ => Do::Presence,
                        });
                    }
                }
            })
        });
        let Some(act) = act else { return !closed };
        match act {
            Do::Status(status) => app.set_status(status),
            Do::Custom => app.open_window(CustomStatus { text: custom }),
            Do::Profile => app.open_settings(Nav::Profile),
            Do::Presence => app.open_presence_settings(),
        }
        false
    }
}

// ───────────────────────── O status personalizado ─────────────────────────

struct CustomStatus {
    text: String,
}

impl Window for CustomStatus {
    fn show(&mut self, app: &mut App, ui: &mut Ui, _ctx: &Context) -> bool {
        let head = Head {
            tile: Tile::Cyan,
            glyph: "\u{E70F}",
            title: "Status personalizado",
            message: "Conte o que você está fazendo ou como está.",
            confirm: "Salvar",
            cancel: "Cancelar",
            width: 520.0,
        };
        let text = &mut self.text;
        let mut clear = false;
        let answer = app.shell.overlay(ui, |ui, theme, gradients| {
            dialog::window(ui, theme, gradients, &head, true, |ui, _| {
                form::text_field(ui, theme, text, "", 10.0);
                if text.chars().count() > status::MAX_CUSTOM_LENGTH * 2 {
                    *text = text.chars().take(status::MAX_CUSTOM_LENGTH * 2).collect();
                }
                let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
                for (index, emoji) in QUICK.into_iter().enumerate() {
                    let rect = Rect::from_min_size(bar.min + vec2(index as f32 * 42.0, 0.0), vec2(38.0, 34.0));
                    if widgets::ghost_button(ui, theme, rect, emoji, 16.0).clicked() {
                        let rest = text.trim().to_owned();
                        *text = if rest.is_empty() { emoji.to_owned() } else { format!("{emoji} {rest}") };
                    }
                }
                ui.add_space(10.0);
                let hint = format!("Até {} letras. Aparece ao lado do seu nome para quem está nas suas salas e servidores. Some com o status Invisível.", status::MAX_CUSTOM_LENGTH);
                form::caption(ui, theme, &hint, 8.0);
                let (rect, _) = ui.allocate_exact_size(vec2(140.0, 36.0), Sense::hover());
                clear = widgets::ghost_button(ui, theme, rect, "Limpar o status", 14.0).clicked();
            })
        });
        let enter = ui.input(|i| i.key_pressed(Key::Enter));
        if clear {
            app.save_custom_status("");
        } else if answer == Some(true) || (enter && answer.is_none()) {
            app.save_custom_status(&self.text);
        }
        answer.is_none() && !clear && !enter
    }
}

// ───────────────────────── Status, atividade e avisos ─────────────────────────

#[derive(Default)]
struct PresenceSettings {
    /// O atalho que está esperando a combinação, e o que saiu errado nele.
    capturing: Option<(HotkeyAction, bool)>,
}

fn section(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.add_space(20.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    widgets::text(ui, rect.min, Align2::LEFT_TOP, text, font(15.0, Weight::SemiBold), solid(theme, "Text"));
}

/// Um interruptor com o título e a explicação.
fn toggle(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, value: &mut bool, title: &str, detail: &str) -> bool {
    ui.add_space(8.0);
    let changed = form::switch(ui, theme, gradients, value, title, 0.0);
    let width = ui.available_width() - 60.0;
    let lines = Lines::new(ui, detail, Wrap::left(width, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), 17.0));
    let (rect, _) = ui.allocate_exact_size(vec2(width, lines.height()), Sense::hover());
    lines.paint(ui.painter(), rect.min);
    changed
}

/// A combinação apertada agora: vazio apaga, nada se ainda falta a tecla.
fn pressed(ui: &Ui) -> Option<Result<String, ()>> {
    ui.input(|i| {
        let (key, modifiers) = i.events.iter().find_map(|event| match event {
            egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
            _ => None,
        })?;
        if matches!(key, Key::Backspace | Key::Delete) && modifiers.is_none() {
            return Some(Ok(String::new()));
        }
        let name = match key {
            Key::ArrowUp => "Up",
            Key::ArrowDown => "Down",
            Key::ArrowLeft => "Left",
            Key::ArrowRight => "Right",
            Key::Backtick => "OemTilde",
            Key::Minus => "OemMinus",
            Key::Plus | Key::Equals => "OemPlus",
            Key::Comma => "OemComma",
            Key::Period => "OemPeriod",
            other => other.name(),
        };
        let mut text = String::new();
        for (on, part) in [(modifiers.ctrl, "Ctrl+"), (modifiers.alt, "Alt+"), (modifiers.shift, "Shift+")] {
            if on {
                text.push_str(part);
            }
        }
        text.push_str(name);
        let text = HotkeySpec::clean(Some(&text));
        Some(if text.is_empty() { Err(()) } else { Ok(text) })
    })
}

impl Window for PresenceSettings {
    fn show(&mut self, app: &mut App, ui: &mut Ui, _ctx: &Context) -> bool {
        let head = Head {
            tile: Tile::Cyan,
            glyph: "\u{E713}",
            title: "Status, atividade e avisos",
            message: "Escolha o que os outros veem de você e como o ScreenFlow avisa.",
            confirm: "Fechar",
            cancel: "",
            width: 620.0,
        };
        let settings = &mut app.store.current;
        let problem = app.center.get(super::desk::HOTKEYS_NOTICE).map(|record| record.body);
        let capturing = &mut self.capturing;
        let mut changed = false;
        let mut captured = false;
        if let Some((action, wrong)) = capturing {
            match pressed(ui) {
                Some(Ok(text)) => {
                    let field = match action {
                        HotkeyAction::ToggleMute => &mut settings.mute_hotkey,
                        HotkeyAction::ToggleDeafen => &mut settings.deafen_hotkey,
                        HotkeyAction::ToggleDoNotDisturb => &mut settings.do_not_disturb_hotkey,
                        HotkeyAction::ToggleBroadcast => &mut settings.broadcast_hotkey,
                    };
                    *field = text;
                    changed = true;
                    captured = true;
                }
                Some(Err(())) => *wrong = true,
                None => {}
            }
        }
        if captured {
            *capturing = None;
        }
        let waiting = capturing.is_some();
        let answer = app.shell.overlay(ui, |ui, theme, gradients| {
            dialog::window(ui, theme, gradients, &head, true, |ui, gradients| {
                section(ui, theme, "Atividade e ausência");
                changed |= toggle(ui, theme, gradients, &mut settings.show_activity, "Mostrar o que estou usando", "O nome do programa em tela cheia (um jogo ou um vídeo) aparece para os outros. Programas em janela comum e o título da janela nunca aparecem. Some com o status Invisível.");
                ui.add_space(10.0);
                form::caption(ui, theme, "Ficar Ausente sozinho depois de", 6.0);
                let mut options: Vec<String> = IDLE.iter().map(|(_, label)| (*label).to_owned()).collect();
                let known = IDLE.iter().position(|(minutes, _)| *minutes == settings.auto_idle_minutes);
                let selected = known.unwrap_or_else(|| {
                    options.push(format!("{} minutos", settings.auto_idle_minutes));
                    options.len() - 1
                });
                let (rect, _) = ui.allocate_exact_size(vec2(170.0, 42.0), Sense::hover());
                if let Some(index) = form::combo_at(ui, theme, rect, "ausente", selected, &options)
                    && let Some((minutes, _)) = IDLE.get(index)
                {
                    settings.auto_idle_minutes = *minutes;
                    changed = true;
                }

                section(ui, theme, "Atalhos globais");
                changed |= toggle(ui, theme, gradients, &mut settings.global_hotkeys, "Usar atalhos com qualquer programa aberto", "Funcionam até com o ScreenFlow na bandeja. Precisam de Ctrl, Alt, Shift ou Win.");
                let on = settings.global_hotkeys;
                ui.add_enabled_ui(on, |ui| {
                    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                    for (action, value) in [
                        (HotkeyAction::ToggleMute, &settings.mute_hotkey),
                        (HotkeyAction::ToggleDeafen, &settings.deafen_hotkey),
                        (HotkeyAction::ToggleDoNotDisturb, &settings.do_not_disturb_hotkey),
                        (HotkeyAction::ToggleBroadcast, &settings.broadcast_hotkey),
                    ] {
                        ui.add_space(8.0);
                        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
                        widgets::text(ui, pos2(rect.min.x, rect.center().y), Align2::LEFT_CENTER, action.label(), font(13.0, Weight::Regular), solid(theme, "Text"));
                        let field = Rect::from_min_max(pos2(rect.max.x - 230.0, rect.min.y), rect.max);
                        let label = match capturing.as_ref().filter(|(open, _)| *open == action) {
                            Some((_, true)) => "Use Ctrl, Alt ou Shift com uma tecla",
                            Some((_, false)) => "Aperte a combinação…",
                            None if value.is_empty() => "Sem atalho",
                            None => value,
                        };
                        if widgets::button(ui, theme, field, label, 12.5).hint("Clique e aperte a combinação. Backspace apaga.").clicked() {
                            *capturing = Some((action, false));
                        }
                    }
                });
                if let Some(problem) = &problem {
                    ui.add_space(6.0);
                    form::paragraph(ui, problem, font(12.0, Weight::Regular), solid(theme, "Danger"), 17.0);
                }

                section(ui, theme, "Avisos");
                for (value, title, detail) in [
                    (&mut settings.notify_direct_messages, "Mensagens diretas", "Aviso na tela e na bandeja quando alguém manda uma mensagem só para você."),
                    (&mut settings.notify_channel_messages, "Mensagens dos canais", "Aviso quando chega mensagem num canal que você não está vendo."),
                    (&mut settings.notify_person_live, "Quando alguém começa a transmitir", "Aviso com o botão para assistir."),
                    (&mut settings.notify_friends, "Pedidos de amizade", "Aviso quando alguém pede para ser seu amigo ou aceita o seu pedido."),
                    (&mut settings.notify_show_preview, "Mostrar o começo do texto da mensagem", "Desligado, os avisos só dizem quem mandou, e o texto também não fica guardado na central de notificações."),
                ] {
                    changed |= toggle(ui, theme, gradients, value, title, detail);
                }
                section(ui, theme, "Sons dos avisos");
                for (value, title, detail) in [
                    (&mut settings.message_sounds, "Mensagens e menções", "Toca o som quando chega uma mensagem direta, de canal ou uma menção."),
                    (&mut settings.sound_friend_requests, "Pedidos de amizade", "Toca o som quando alguém pede para ser seu amigo ou aceita."),
                    (&mut settings.sound_critical, "Pedido de controle remoto e chamada", "Toca o som quando alguém pede para controlar este PC ou chama você."),
                ] {
                    changed |= toggle(ui, theme, gradients, value, title, detail);
                }
                ui.add_space(8.0);
                form::caption(ui, theme, "Com o status Não perturbar nenhum som nem aviso aparece, menos pedido de controle remoto e chamada, que aparecem sem som. Tudo continua na central de notificações (o sininho) e as mensagens continuam chegando no chat.", 0.0);
            })
        });
        if changed {
            app.save("a presença e os avisos");
            app.presence_settings_saved();
        }
        // Esc só cancela a combinação que estava sendo apertada.
        if waiting && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.capturing = None;
            return true;
        }
        answer.is_none()
    }
}
