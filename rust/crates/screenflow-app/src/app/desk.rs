//! O app fora da janela: o ícone perto do relógio e o menu dele, fechar para a bandeja, os atalhos globais, a presença
//! (Ausente sozinho, o programa em tela cheia) e a moldura no tom do tema.

use screenflow_media::voice_mix::VoiceCue;
use super::{App, Command};
use crate::desk::{DeskEvent, HotkeyAction, Hotkeys, NativeNotice, Tray, TrayCommand, TrayRow};
use crate::pages::settings::Nav;
use crate::platform::Frame;
use crate::theme::Theme;
use crate::ui::app_icon::Badge;
use crate::ui::toast::ToastKind;
use crate::ui::widgets::solid;
use egui::{Context, ViewportCommand};
use screenflow_room::log;
use screenflow_room::notifications::{NotificationKind, NotificationRecord};
use screenflow_room::presence::{HotkeySpec, effective_status, published_activity};
use screenflow_room::status::UserStatus;
use std::time::{Duration, Instant};

/// De quanto em quanto tempo a presença é conferida.
const LOOK_EVERY: Duration = Duration::from_secs(4);
/// Um programa que saiu da frente ainda conta como a atividade por este tempo.
const ACTIVITY_MEMORY: Duration = Duration::from_secs(3 * 60);
/// O aviso dos atalhos que o Windows recusou.
pub(super) const HOTKEYS_NOTICE: &str = "hotkeys";

/// O que o app sabe do que está fora da janela.
pub(super) struct DeskState {
    /// Aberto junto com o Windows: a janela só aparece quando alguém pedir.
    start_in_tray: bool,
    /// Este sistema tem o ícone perto do relógio.
    has_tray: bool,
    /// A janela está escondida na bandeja.
    pub(super) hidden: bool,
    /// A janela nunca apareceu (nasceu fora da tela).
    unseen: bool,
    /// Saindo de verdade: fechar não vai para a bandeja.
    pub(super) leaving: bool,
    /// A janela estava em uso na última volta.
    focused: bool,
    tray: Option<Tray>,
    keys: Hotkeys,
    /// O status que vale agora (o escolhido, ou Ausente por inatividade).
    pub(super) status: UserStatus,
    /// O programa em tela cheia que a presença mostra.
    detected: Option<String>,
    candidate: Option<String>,
    detected_at: Instant,
    next_look: Instant,
}

impl DeskState {
    pub(super) fn new(start_in_tray: bool) -> Self {
        let now = Instant::now();
        DeskState {
            start_in_tray,
            has_tray: false,
            hidden: false,
            unseen: start_in_tray,
            leaving: false,
            focused: false,
            tray: None,
            keys: Vec::new(),
            status: UserStatus::Available,
            detected: None,
            candidate: None,
            detected_at: now,
            next_look: now,
        }
    }
}

impl App {
    /// Liga o que vive fora da janela.
    pub(super) fn start_desk(&mut self) {
        self.apply_frame();
        let tray = self.tray();
        self.desk.has_tray = self.platform.set_tray(Some(tray.clone()));
        self.desk.tray = Some(tray);
        self.desk.status = self.store.current.status;
        self.presence_settings_saved();
    }

    /// Troca o tema da janela, da moldura e dos ícones.
    pub(super) fn set_theme(&mut self, ctx: &Context, theme: Theme) {
        self.watching.set_color(theme.color.id);
        self.shell.set_theme(ctx, theme);
        self.apply_frame();
    }

    fn apply_frame(&self) {
        let theme = &self.shell.theme;
        let border = solid(theme, if theme.dark() { "Border" } else { "BorderStrong" });
        self.platform.set_frame(Frame { dark: theme.dark(), accent: solid(theme, "Accent"), border });
    }

    /// A cada volta: o que chegou de fora, a janela que quer fechar, a presença e o ícone.
    pub(super) fn sync_desk(&mut self, ctx: &Context) {
        if self.desk.start_in_tray {
            self.desk.start_in_tray = false;
            if self.desk.has_tray {
                self.desk.hidden = true;
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            } else {
                self.show_window(ctx);
            }
        }
        for event in self.platform.events() {
            self.desk_event(ctx, event);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.desk.leaving {
            self.close_requested(ctx);
        }
        // Quem clica em outro programa vai para ele: a janela nunca continua por cima dos outros sem estar em uso.
        let focused = ctx.input_for(egui::ViewportId::ROOT, |i| i.viewport().focused.unwrap_or(true));
        if std::mem::replace(&mut self.desk.focused, focused) && !focused {
            self.platform.leave_top();
        }
        self.look_around(ctx);
        let tray = self.tray();
        if self.desk.tray.as_ref() != Some(&tray) {
            self.platform.set_tray(Some(tray.clone()));
            self.desk.tray = Some(tray);
        }
    }

    // ───────────────────────── A janela ─────────────────────────

    /// Uma transmissão acabou: a janela que estava escondida ou minimizada volta, se a opção está ligada.
    pub(super) fn show_after_session(&mut self, ctx: &Context) {
        let minimized = ctx.input_for(egui::ViewportId::ROOT, |i| i.viewport().minimized.unwrap_or(false));
        if self.store.current.show_window_when_session_ends && (self.desk.hidden || minimized) {
            self.show_window(ctx);
        }
    }

    /// Fechar (X ou Alt+F4) manda para a bandeja, com a opção ligada e o ícone lá. Minimizar fica na barra de tarefas.
    fn close_requested(&mut self, ctx: &Context) {
        if !self.desk.has_tray || !self.store.current.minimize_to_tray {
            self.desk.leaving = true;
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        self.desk.hidden = true;
        self.model.notices.open = false;
        if !self.store.current.tray_hint_shown {
            self.store.current.tray_hint_shown = true;
            self.save("que a dica da bandeja já apareceu");
            self.platform.notify(NativeNotice {
                title: "O ScreenFlow continua aberto aqui".into(),
                body: "Clique no ícone para voltar. Para fechar de vez, clique com o botão direito no ícone e escolha Sair do ScreenFlow.".into(),
                quiet: true,
                ..Default::default()
            });
        }
    }

    /// Volta da bandeja (ou da barra de tarefas) para a frente de tudo.
    pub(super) fn show_window(&mut self, ctx: &Context) {
        if self.desk.leaving {
            return;
        }
        if std::mem::take(&mut self.desk.unseen)
            && let Some(center) = ViewportCommand::center_on_screen(ctx)
        {
            ctx.send_viewport_cmd(center);
        }
        self.desk.hidden = false;
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        self.platform.bring_to_front();
        ctx.request_repaint();
    }

    /// Fecha de verdade.
    pub(super) fn exit(&mut self, ctx: &Context) {
        self.desk.leaving = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    /// A janela está escondida, minimizada ou atrás de outra: quem usa não está vendo o app.
    pub(super) fn in_background(&self, ctx: &Context) -> bool {
        self.desk.hidden || !super::rooms::in_front(ctx)
    }

    fn desk_event(&mut self, ctx: &Context, event: DeskEvent) {
        match event {
            DeskEvent::Show => self.show_window(ctx),
            DeskEvent::Tray(command) => self.tray_command(ctx, command),
            DeskEvent::Notice(id) => {
                self.show_window(ctx);
                if id.is_empty() {
                    if let Some(bell) = self.shell.bell.filter(|_| !self.model.notices.open && !self.center.snapshot().is_empty()) {
                        self.model.notices.toggle(ctx, bell);
                    }
                } else {
                    self.open_notice(ctx, &id);
                }
            }
            DeskEvent::Hotkey(action) => self.hotkey(ctx, action),
            DeskEvent::HotkeysFailed(failed) => self.hotkeys_failed(&failed),
            DeskEvent::NetworkChanged => self.network_changed(),
            DeskEvent::SessionEnding => {
                log::info("O Windows está desligando: encerrando.");
                self.on_exit();
                self.platform.session_done();
                self.exit(ctx);
            }
        }
    }

    // ───────────────────────── O ícone perto do relógio ─────────────────────────

    fn tray_command(&mut self, ctx: &Context, command: TrayCommand) {
        match command {
            TrayCommand::Open => self.show_window(ctx),
            TrayCommand::StopBroadcast => self.stop_broadcast(ctx),
            TrayCommand::Broadcast => {
                self.show_window(ctx);
                self.open_transmit(ctx);
            }
            TrayCommand::ToggleMute => self.rooms.toggle_microphone(&mut self.store),
            TrayCommand::ToggleDeafen => self.rooms.set_deafened(&mut self.store, !self.rooms.deafened()),
            TrayCommand::LeaveVoice => self.leave_voice(ctx),
            TrayCommand::JoinVoice => {
                let server = self.rooms.active();
                let (id, channel) = (server.id(), server.suggested_voice_channel().to_owned());
                self.join_voice_of(ctx, id, &channel, false);
            }
            TrayCommand::OpenRoom => {
                self.model.showing_direct = false;
                self.model.page = None;
                self.show_window(ctx);
            }
            TrayCommand::Exit => self.exit(ctx),
        }
    }

    /// A dica, a bolinha e o menu do ícone.
    fn tray(&self) -> Tray {
        let row = |command, text: &str| TrayRow::Item { command, text: text.into(), checked: false };
        let (live, watching) = (self.live_summary(), self.watching_summary());
        let mut lines = Vec::with_capacity(5);
        let mut badge = Badge::None;
        let status;
        if let Some((summary, viewers)) = &live {
            badge = Badge::Live;
            lines.push("ScreenFlow · AO VIVO".to_owned());
            lines.push(format!("Transmitindo {summary}"));
            lines.push(match viewers {
                0 => "Ninguém assistindo ainda".into(),
                1 => "1 pessoa assistindo".into(),
                n => format!("{n} pessoas assistindo"),
            });
            status = format!("Ao vivo: {summary}");
        } else if let Some(summary) = &watching {
            badge = Badge::Watching;
            lines.push("ScreenFlow · assistindo".into());
            lines.extend((!summary.is_empty()).then(|| summary.clone()));
            status = "Assistindo uma transmissão".into();
        } else {
            lines.push("ScreenFlow · disponível".into());
            lines.push("Não está transmitindo".into());
            status = "Não está transmitindo".into();
        }
        match self.center.unread_count() {
            unread if unread <= 0 => {}
            1 => lines.push("1 notificação não lida".into()),
            unread => lines.push(format!("{unread} notificações não lidas")),
        }
        let room = self.rooms.active();
        let hidden = self.hide_network_room;
        let unread: u32 = self.rooms.servers().filter(|server| !hidden || server.is_space()).map(|server| server.unread()).sum();
        if self.rooms.in_voice() {
            lines.push(self.rooms.voice_line());
            if badge == Badge::None {
                badge = Badge::Voice;
            }
        } else {
            match (self.model.direct_unread, unread) {
                (1, _) => lines.push("1 mensagem direta nova".into()),
                (direct, _) if direct > 1 => lines.push(format!("{direct} mensagens diretas novas")),
                (_, 1) => lines.push("1 mensagem nova na sala".into()),
                (_, unread) if unread > 1 => lines.push(format!("{unread} mensagens novas na sala")),
                _ => {}
            }
        }

        let mut menu = vec![TrayRow::Title("ScreenFlow".into()), TrayRow::Title(status), TrayRow::Divider, row(TrayCommand::Open, "Abrir o ScreenFlow")];
        menu.push(if live.is_some() { row(TrayCommand::StopBroadcast, "Encerrar a transmissão") } else { row(TrayCommand::Broadcast, "Transmitir…") });
        // Em chamada, microfone, som e "Sair da voz" continuam, mesmo sem servidor.
        let has_room = !hidden || room.is_space();
        if room.is_available() && (has_room || self.rooms.in_voice()) {
            menu.push(TrayRow::Divider);
            if self.rooms.in_voice() {
                menu.push(TrayRow::Item { command: TrayCommand::ToggleMute, text: "Microfone desligado".into(), checked: self.rooms.microphone_off() });
                menu.push(TrayRow::Item { command: TrayCommand::ToggleDeafen, text: "Som desligado".into(), checked: self.rooms.deafened() });
                menu.push(row(TrayCommand::LeaveVoice, "Sair da voz"));
            } else if has_room {
                menu.push(row(TrayCommand::JoinVoice, &format!("Entrar na voz ({})", room.voice_name(room.suggested_voice_channel()))));
            }
            if has_room {
            menu.push(row(
                TrayCommand::OpenRoom,
                &match unread {
                    _ if room.is_space() => format!("Abrir {}", room.title()),
                    0 => "Abrir a sala da rede".to_owned(),
                    1 => "Abrir a sala da rede (1 nova)".into(),
                    n => format!("Abrir a sala da rede ({n} novas)"),
                },
            ));
            }
        }
        menu.push(TrayRow::Divider);
        menu.push(row(TrayCommand::Exit, "Sair do ScreenFlow"));
        Tray { tip: lines.join("\n"), badge, accent: solid(&self.shell.theme, "Accent"), menu }
    }

    // ───────────────────────── Atalhos globais ─────────────────────────

    /// O barulhinho do microfone e do fone quando você não está em chamada.
    pub(super) fn mic_cue(&self) {
        if !self.rooms.in_voice() && self.store.current.voice_sounds {
            self.sounds.play_cue(if self.rooms.microphone_off() { VoiceCue::Mute } else { VoiceCue::Unmute });
        }
    }

    fn hotkey(&mut self, ctx: &Context, action: HotkeyAction) {
        let text = match action {
            HotkeyAction::ToggleMute => {
                self.rooms.toggle_microphone(&mut self.store);
                self.mic_cue();
                if self.rooms.microphone_off() { "Microfone desligado." } else { "Microfone ligado." }
            }
            HotkeyAction::ToggleDeafen => {
                self.rooms.set_deafened(&mut self.store, !self.rooms.deafened());
                self.mic_cue();
                if self.rooms.deafened() { "Som desligado (você também fica mudo)." } else { "Som ligado." }
            }
            HotkeyAction::ToggleDoNotDisturb => {
                let on = self.store.current.status != UserStatus::DoNotDisturb;
                self.set_status(if on { UserStatus::DoNotDisturb } else { UserStatus::Available });
                if on { "Não perturbar ligado: sem sons nem avisos." } else { "Não perturbar desligado." }
            }
            HotkeyAction::ToggleBroadcast => return self.toggle_broadcast(ctx),
        };
        self.toasts.push(ToastKind::Info, text);
    }

    /// Registra os atalhos das configurações (nenhum com a opção desligada).
    fn apply_hotkeys(&mut self) {
        let settings = &self.store.current;
        let wanted = [
            (HotkeyAction::ToggleMute, &settings.mute_hotkey),
            (HotkeyAction::ToggleDeafen, &settings.deafen_hotkey),
            (HotkeyAction::ToggleDoNotDisturb, &settings.do_not_disturb_hotkey),
            (HotkeyAction::ToggleBroadcast, &settings.broadcast_hotkey),
        ];
        let keys: Hotkeys =
            if settings.global_hotkeys { wanted.into_iter().filter_map(|(action, text)| Some((action, HotkeySpec::parse(Some(text))?))).collect() } else { Vec::new() };
        if keys != self.desk.keys {
            self.desk.keys = keys.clone();
            self.platform.set_hotkeys(keys);
        }
    }

    fn hotkeys_failed(&mut self, failed: &[HotkeyAction]) {
        if failed.is_empty() {
            self.remove_notice(HOTKEYS_NOTICE);
            return;
        }
        let names: Vec<String> =
            self.desk.keys.iter().filter(|(action, _)| failed.contains(action)).map(|(action, spec)| format!("{} ({spec})", action.label())).collect();
        self.notice_buttons.insert(HOTKEYS_NOTICE.into(), ("Configurações", Command::Settings(Nav::Notifications)));
        let _ = self.center.post(NotificationRecord {
            id: HOTKEYS_NOTICE.into(),
            kind: NotificationKind::SYSTEM,
            title: "Atalho não registrado".into(),
            body: format!("Outro programa já usa: {}. Escolha outra combinação.", names.join(", ")),
            ..Default::default()
        });
    }

    // ───────────────────────── Presença ─────────────────────────

    /// Escolhe o status (o menu do seu cartão, o atalho). Grava e avisa as salas na hora.
    pub(super) fn set_status(&mut self, status: UserStatus) {
        if self.store.current.status != status {
            self.store.current.status = status;
            self.save("o status");
        }
        self.presence_settings_saved();
    }

    /// As opções da presença ou dos atalhos podem ter mudado.
    pub(super) fn presence_settings_saved(&mut self) {
        self.apply_hotkeys();
        self.platform.watch_activity(self.shows_activity());
        self.desk.next_look = Instant::now() + LOOK_EVERY;
        if !self.shows_activity() {
            self.desk.detected = None;
            self.desk.candidate = None;
        }
        self.publish_presence();
    }

    fn shows_activity(&self) -> bool {
        self.store.current.show_activity && self.store.current.status != UserStatus::Invisible
    }

    /// Olha há quanto tempo ninguém mexe no PC e o que está em tela cheia.
    fn look_around(&mut self, ctx: &Context) {
        let now = Instant::now();
        if now < self.desk.next_look {
            return ctx.request_repaint_after(self.desk.next_look - now);
        }
        self.desk.next_look = now + LOOK_EVERY;
        ctx.request_repaint_after(LOOK_EVERY);
        let watch = self.platform.watch();
        let desk = &mut self.desk;
        if !(self.store.current.show_activity && self.store.current.status != UserStatus::Invisible) {
            desk.detected = None;
            desk.candidate = None;
        } else if let Some(seen) = watch.activity {
            // Só vale depois de aparecer duas vezes seguidas: alternar rápido de janela não pisca para os outros.
            if desk.detected.as_ref() == Some(&seen) {
                desk.candidate = None;
                desk.detected_at = now;
            } else if desk.candidate.as_ref() == Some(&seen) {
                desk.detected = Some(seen);
                desk.candidate = None;
                desk.detected_at = now;
            } else {
                desk.candidate = Some(seen);
            }
        } else if watch.known && desk.detected.is_some() && now - desk.detected_at > ACTIVITY_MEMORY {
            desk.detected = None;
        }
        self.publish_presence();
    }

    /// Passa para as salas o status que vale agora e a atividade, se a pessoa deixou.
    fn publish_presence(&mut self) {
        let settings = &self.store.current;
        let idle = i64::from(self.platform.watch().idle_ms) * 10_000;
        // Na voz ou ao vivo a pessoa está usando o PC mesmo sem teclado: não vira Ausente.
        self.desk.status = effective_status(settings.status, idle, settings.auto_idle_minutes, self.rooms.in_voice());
        let activity = published_activity(settings.show_activity, self.desk.status, self.desk.detected.as_deref()).map(str::to_owned);
        self.rooms.set_presence(settings, self.desk.status, activity);
    }
}
