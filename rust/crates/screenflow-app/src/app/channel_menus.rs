//! Os menus e as janelas dos canais (`ChatPage.xaml.cs` e `ChannelDialog`).

use super::App;
use super::menus::MenuRows;
use super::windows::Window;
use crate::pages::settings::Nav;
use crate::ui::dialog::{self, Dialog, Head};
use crate::ui::form::{self, Tile};
use crate::ui::toast::ToastKind;
use egui::{Context, Key, Ui};
use screenflow_room::channels::{self, RoomChannel, RoomChannelKind};
use screenflow_room::presence::{ChannelNotifyMode, channel_notifications};

impl App {
    pub(super) fn text_channel_menu(&mut self, ctx: &Context, key: &str) {
        let Some(row) = self.rooms.active().text_by_key(key) else { return };
        let (channel, unread, notify) = (row.channel.clone(), row.unread > 0, row.notify);
        let (shown, can_edit) = (self.rooms.active().display_name(&channel), self.rooms.active().can_edit(&channel));
        let mut menu = MenuRows::default();
        let open = key.to_owned();
        menu.item("Abrir o canal", "\u{E8BD}", move |app, ctx| app.channel_action(ctx, crate::channels::ChannelAction::OpenText(open)));
        if unread {
            let key = key.to_owned();
            menu.item("Marcar como lido", "\u{E73E}", move |app, _| app.rooms.active_mut().mark_channel_read(&key));
        }
        menu.separator().title("Avisos deste canal");
        for mode in [ChannelNotifyMode::All, ChannelNotifyMode::MentionsOnly, ChannelNotifyMode::Muted] {
            let name = channel.name.clone();
            menu.choice(notify == mode, channel_notifications::label(mode), "", move |app, _| {
                app.rooms.active_mut().set_channel_notify(&mut app.store, &name, mode);
            });
        }
        self.edit_rows(&mut menu, channel, shown, can_edit);
        self.open_menu(ctx, menu);
    }

    pub(super) fn voice_channel_menu(&mut self, ctx: &Context, key: &str) {
        let Some(row) = self.rooms.active().voice_channels().iter().find(|row| row.channel.key() == key) else { return };
        let (channel, current) = (row.channel.clone(), row.current);
        let (shown, can_edit) = (self.rooms.active().display_name(&channel), self.rooms.active().can_edit(&channel));
        let mut menu = MenuRows::default();
        if current {
            menu.item("Sair da voz", "\u{E778}", |app, ctx| app.leave_voice(ctx));
        } else {
            let name = channel.name.clone();
            let text = if self.rooms.in_voice() { "Mudar para este canal" } else { "Entrar no canal" };
            menu.item(text, "\u{E767}", move |app, ctx| app.join_voice(ctx, &name, true));
        }
        self.edit_rows(&mut menu, channel, shown, can_edit);
        self.open_menu(ctx, menu);
    }

    fn edit_rows(&self, menu: &mut MenuRows, channel: RoomChannel, shown: String, can_edit: bool) {
        if !can_edit {
            return;
        }
        let (renamed, name) = (channel.clone(), shown.clone());
        menu.separator().item("Mudar o nome", "\u{E8AC}", move |app, _| {
            app.open_window(ChannelName { kind: renamed.kind, text: name.clone(), rename: Some((renamed, name)), server: false, fresh: true });
        });
        menu.danger("Apagar o canal", "\u{E74D}", move |app, _| app.delete_channel(channel, &shown));
    }

    pub(super) fn create_channel(&mut self, kind: RoomChannelKind) {
        let server = self.rooms.active().via_server() || self.rooms.active().is_space();
        self.open_window(ChannelName { kind, text: String::new(), rename: None, server, fresh: true });
    }

    fn delete_channel(&mut self, channel: RoomChannel, shown: &str) {
        let name = if channel.kind == RoomChannelKind::Text { format!("#{shown}") } else { shown.to_owned() };
        let server = self.rooms.active();
        let message = if server.is_space() {
            "Ele some da lista de todo mundo do servidor, e a conversa dele deixa de aparecer."
        } else if server.via_server() {
            "Ele sai do servidor e some da lista de todo mundo. Quem já conversou nele continua vendo as mensagens até fechar o ScreenFlow."
        } else {
            "Ele some da lista de todo mundo. Quem já conversou nele continua vendo as mensagens até fechar o ScreenFlow."
        };
        self.confirm(Dialog::confirm(format!("Apagar o canal {name}?"), message, "Apagar", true), move |app, _| {
            if let Err(problem) = app.rooms.active_mut().delete_channel(&mut app.store, &channel, true) {
                app.toasts.push(ToastKind::Warning, problem);
            }
        });
    }

    /// "Configurações da rede" e o que mais vale para a sala da rede.
    pub(super) fn network_room_menu(&mut self, ctx: &Context) {
        let mut menu = MenuRows::default();
        menu.item_if(self.rooms.active().unread() > 0, "Marcar tudo como lido", "\u{E8FB}", |app, _| app.rooms.active_mut().mark_all_read());
        menu.item("Configurações da rede", "\u{E713}", |app, _| app.open_settings(Nav::Network));
        menu.item("Adicionar alguém pelo IP…", "\u{E8FA}", |app, _| app.ask_peer());
        menu.separator()
            .item("Adicionar um servidor…", "\u{E710}", |app, _| app.add_server())
            .item("Descobrir servidores na rede…", "\u{E774}", |app, _| app.discover_servers());
        self.open_menu(ctx, menu);
    }

    /// Chama alguém pelo IP: para quem não aparece sozinho na lista.
    pub(super) fn ask_peer(&mut self) {
        let space = self.rooms.active().is_space();
        let dialog = Dialog {
            tile: Tile::Cyan,
            glyph: "\u{E8FA}",
            title: "Adicionar alguém pelo IP".into(),
            message: if space {
                "Alguém do servidor não aparece? Digite o IP do Radmin ou do Tailscale dessa pessoa. O IP fica guardado no servidor."
            } else {
                "Não está vendo alguém? Digite o IP do Radmin ou do Tailscale dessa pessoa."
            }
            .into(),
            field: Some(dialog::Field { hint: "ex.: 26.12.34.56".into(), max: 64, ..Default::default() }),
            confirm: "Adicionar".into(),
            cancel: "Cancelar".into(),
            danger: false,
        };
        self.ask(dialog, move |app, _, address| match app.rooms.add_peer(&mut app.store, &address) {
            Ok(()) => {
                let text = if space {
                    format!("Chamando {}. Se a pessoa estiver no servidor, ela aparece em alguns segundos (o IP fica guardado no servidor).", address.trim())
                } else {
                    format!("Chamando {}. Se o ScreenFlow estiver aberto lá, a pessoa aparece na lista em alguns segundos.", address.trim())
                };
                app.toasts.push(ToastKind::Success, text);
            }
            Err(problem) => app.toasts.push(ToastKind::Warning, problem),
        });
    }
}

/// O nome de um canal novo, ou o nome novo de um canal, com a prévia de como ele vai aparecer.
struct ChannelName {
    kind: RoomChannelKind,
    text: String,
    /// O canal e o nome que aparece hoje.
    rename: Option<(RoomChannel, String)>,
    /// O canal fica guardado no servidor.
    server: bool,
    fresh: bool,
}

impl Window for ChannelName {
    fn show(&mut self, app: &mut App, ui: &mut Ui, _ctx: &Context) -> bool {
        let text = self.kind == RoomChannelKind::Text;
        let title = match &self.rename {
            Some((_, shown)) if text => format!("Mudar o nome de #{shown}"),
            Some((_, shown)) => format!("Mudar o nome de {shown}"),
            None if text => "Criar canal de texto".into(),
            None => "Criar canal de voz".into(),
        };
        let message = match (self.rename.is_some(), self.server, text) {
            (true, _, true) => "A conversa do canal vai junto para o nome novo.",
            (true, _, false) => "Quem está no canal continua nele com o nome novo.",
            (false, true, true) => "O canal fica guardado no servidor e aparece para todo mundo nele, mesmo com você fora. Qualquer pessoa no servidor pode mudar o nome ou apagar.",
            (false, true, false) => "Quem está no canal só ouve quem está nele, como no Discord. Ele fica guardado no servidor, e qualquer pessoa nele pode mudar o nome ou apagar.",
            (false, false, true) => "O canal aparece para todo mundo da sala enquanto você estiver nela. Quem está no ScreenFlow 1.2 ou mais antigo só vê o #geral.",
            (false, false, false) => "Quem está no canal só ouve quem está nele, como no Discord. Ele aparece para todo mundo enquanto você estiver na sala (ou enquanto tiver alguém nele).",
        };
        let channel = channels::create(self.kind, Some(&self.text));
        let usable = channel.as_ref().is_some_and(|channel| self.rename.as_ref().is_none_or(|(_, shown)| channel.name != *shown));
        let preview = match &channel {
            None if self.text.trim().is_empty() => format!("Até {} letras.", channels::MAX_NAME_LENGTH),
            None => "Use letras ou números.".into(),
            Some(channel) if text => format!("Vai aparecer como #{}", channel.name),
            Some(channel) => format!("Vai aparecer como o canal de voz {}", channel.name),
        };
        let head = Head {
            tile: Tile::Cyan,
            glyph: if self.rename.is_some() { "\u{E8AC}" } else if text { "\u{E8BD}" } else { "\u{E767}" },
            title: &title,
            message,
            confirm: if self.rename.is_some() { "Mudar o nome" } else { "Criar canal" },
            cancel: "Cancelar",
            width: 520.0,
        };
        let (name, fresh) = (&mut self.text, std::mem::take(&mut self.fresh));
        let mut answer = app.shell.overlay(ui, |ui, theme, gradients| {
            dialog::window(ui, theme, gradients, &head, usable, |ui, _| {
                let response = form::text_field(ui, theme, name, if text { "ex.: campeonato" } else { "ex.: Valorant" }, 8.0);
                if fresh {
                    response.request_focus();
                }
                if name.chars().count() > 40 {
                    *name = name.chars().take(40).collect();
                }
                form::caption(ui, theme, &preview, 0.0);
            })
        });
        if answer.is_none() && usable && ui.input(|i| i.key_pressed(Key::Enter)) {
            answer = Some(true);
        }
        if answer == Some(true) {
            let result = match &self.rename {
                Some((channel, _)) => app.rooms.active_mut().rename_channel(&mut app.store, channel, &self.text),
                None => app.rooms.active_mut().create_channel(&mut app.store, self.kind, &self.text, true),
            };
            match result {
                Err(problem) => app.toasts.push(ToastKind::Warning, problem),
                Ok(()) if self.rename.is_none() && !text => app.toasts.push(ToastKind::Success, "Canal de voz criado. Clique nele para entrar."),
                Ok(()) => app.model.chat.focus = true,
            }
        }
        answer.is_none()
    }
}
