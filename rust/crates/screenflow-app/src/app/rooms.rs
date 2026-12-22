//! As salas na janela: o que chega delas vai para as telas, e o que as telas pedem vai para elas.

use super::App;
use crate::channels::{ChannelAction, DockAction};
use crate::model::Center;
use crate::pages::chat::ChatAction;
use crate::pages::stickers;
use crate::room::rows::Clock;
use crate::room::service::News;
use crate::room::view;
use crate::ui::toast::ToastKind;
use egui::Context;
use screenflow_media::stream_mode::StreamMode;
use screenflow_room::log;
use screenflow_room::notifications::NotificationTarget;

impl App {
    /// Trata o que chegou das salas e, se algo mudou, passa para as telas.
    pub(super) fn sync_rooms(&mut self, ctx: &Context) {
        let front = self.model.center() == Center::Channel && in_front(ctx);
        let news = self.rooms.poll(&mut self.store, front);
        if front && !self.chat_in_front {
            self.rooms.active_mut().mark_read();
            self.channel_notices_seen();
        }
        self.chat_in_front = front;
        for item in news {
            match item {
                News::Message(arrived) => self.channel_message(ctx, None, &arrived),
                News::WentLive(person) => self.went_live(ctx, &person),
            }
        }
        self.sync_photos(ctx);
        if self.rooms.take_changed() {
            view::fill(&self.rooms, &self.store.current, &Clock::local(), &mut self.model);
            ctx.request_repaint();
        }
    }

    /// Os avisos do canal aberto saem das não lidas do sininho junto com as mensagens dele.
    fn channel_notices_seen(&self) {
        let channel = &self.rooms.active().current().channel.name;
        self.center.mark_read_by_target(&NotificationTarget::channel_of(None, Some(channel)));
    }

    /// O que foi pedido na coluna dos canais.
    pub(super) fn channel_action(&mut self, ctx: &Context, action: ChannelAction) {
        match action {
            ChannelAction::OpenText(id) => {
                let Some(name) = self.rooms.active().text_by_key(&id).map(|row| row.channel.name.clone()) else { return };
                self.rooms.active_mut().select_text(&mut self.store, Some(&name), self.chat_in_front);
                self.model.page = None;
                self.model.chat.focus = true;
                if self.chat_in_front {
                    self.channel_notices_seen();
                }
            }
            // Clicar no canal em que você já está abre a chamada; em outro, entra nele e abre.
            ChannelAction::JoinVoice(id) => {
                let Some(row) = self.rooms.active().voice_channels().iter().find(|row| row.channel.key() == id) else { return };
                if row.current {
                    return self.open_call(ctx);
                }
                let name = row.channel.name.clone();
                self.join_voice(ctx, &name, true);
            }
            // Os menus e as janelas de criar e mudar canais ainda não foram passados para esta versão.
            _ => log::info("Isso ainda não foi passado para esta versão."),
        }
    }

    /// O que foi pedido no painel da voz, embaixo dos canais.
    pub(super) fn dock_action(&mut self, ctx: &Context, action: DockAction) {
        match action {
            DockAction::Leave => self.leave_voice(ctx),
            DockAction::OpenCall => self.open_call(ctx),
            DockAction::Remote => self.toggle_control(ctx),
            DockAction::Screen => self.quick_broadcast(ctx, StreamMode::Screen),
            DockAction::Camera => self.quick_broadcast(ctx, StreamMode::Camera),
            DockAction::Party => self.quick_broadcast(ctx, StreamMode::AudioOnly),
        }
    }

    /// Mostra um canal de texto de um servidor (nada: a sala da rede), o destino de um aviso.
    pub(super) fn open_channel(&mut self, _ctx: &Context, _server: Option<uuid::Uuid>, channel: Option<&str>) {
        self.model.showing_direct = false;
        self.model.page = None;
        self.rooms.active_mut().select_text(&mut self.store, channel, true);
    }

    /// As redes deste PC mudaram: quem está nas salas é chamado de novo.
    pub(super) fn network_changed(&mut self) {
        self.rooms.network_changed();
    }

    /// O que foi pedido na conversa aberta.
    pub(super) fn chat_action(&mut self, ctx: &Context, action: ChatAction) {
        let direct = self.model.center() == Center::Direct;
        let chat = if direct { &mut self.model.direct_chat } else { &mut self.model.chat };
        match action {
            ChatAction::Send(text) if !direct => match self.rooms.active_mut().send(&text, None, None) {
                Ok(()) => chat.composer.clear(),
                // O texto fica na caixa: nada do que foi escrito se perde.
                Err(problem) => self.toasts.push(ToastKind::Warning, problem),
            },
            // Em cima da caixa de escrever, com a borda direita junto da dela.
            ChatAction::Stickers => {
                if let Some(row) = chat.composer_row {
                    let at = egui::pos2(row.max.x - stickers::WIDTH, row.min.y - 8.0 - stickers::HEIGHT);
                    self.model.stickers.open_at(ctx, at);
                }
            }
            ChatAction::WatchActivity => {
                if let Some(person) = chat.activity.as_ref().and_then(|a| a.id.parse().ok()) {
                    self.watch_person(ctx, person);
                }
            }
            ChatAction::TogglePeople => self.model.columns.people = Some(chat.people_width == 0.0),
            _ => log::info("Isso ainda não foi passado para esta versão."),
        }
    }
}

/// A janela está na frente de quem usa: com o foco e sem estar minimizada.
pub(super) fn in_front(ctx: &Context) -> bool {
    ctx.input(|i| i.focused && i.viewport().minimized != Some(true))
}
