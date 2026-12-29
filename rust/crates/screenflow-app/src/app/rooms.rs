//! As salas na janela: o que chega delas vai para as telas, e o que as telas pedem vai para elas.

use super::App;
use crate::channels::{ChannelAction, DockAction};
use crate::model::Center;
use crate::pages::chat::ChatAction;
use crate::room::rows::Clock;
use crate::room::service::News;
use crate::room::view;
use egui::Context;
use screenflow_media::stream_mode::StreamMode;
use screenflow_room::channels::RoomChannelKind;
use screenflow_room::notifications::NotificationTarget;
use std::time::{Duration, Instant};

/// De quanto em quanto tempo o aviso de um castigo é refeito.
const RESTRICTION_STEP: Duration = Duration::from_secs(2);
const POLL_STEP: Duration = Duration::from_secs(1);

impl App {
    /// Sem nenhum servidor criado ou aceito por convite, não sobra sala para mostrar: fica a lista de conversas diretas.
    pub(super) fn hide_general(&mut self) {
        if self.hide_network_room && self.rooms.spaces().is_empty() {
            self.model.servers.clear();
            self.model.showing_direct = true;
        }
    }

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
                News::Message(server, arrived) => self.channel_message(ctx, server, &arrived),
                News::WentLive(person) => self.went_live(ctx, &person),
                News::Direct(packet, room) => self.direct.receive(&packet, &room),
                other => self.server_news(ctx, other),
            }
        }
        self.sync_photos(ctx);
        // Um castigo por enquete acaba sozinho: a contagem do aviso anda de 2 em 2 segundos.
        let punished = self.model.chat.restriction.is_some() && self.restriction_at.is_none_or(|at| at.elapsed() >= RESTRICTION_STEP);
        if self.model.chat.restriction.is_some() {
            ctx.request_repaint_after(RESTRICTION_STEP);
        }
        // O tempo das enquetes anda de segundo em segundo (e as que acabaram saem da tela).
        if !self.model.chat.polls.is_empty() {
            ctx.request_repaint_after(POLL_STEP);
            if self.polls_at.is_none_or(|at| at.elapsed() >= POLL_STEP) {
                self.polls_at = Some(Instant::now());
                self.model.chat.polls = crate::room::polls::cards(self.rooms.active(), self.rooms.self_id(), Clock::local().now_ms);
            }
        }
        let archive = self.archive_pill();
        if self.model.chat.archive != archive {
            self.model.chat.archive = archive;
        }
        let changed = self.rooms.take_changed() || punished;
        if punished {
            self.restriction_at = Some(Instant::now());
        }
        self.sync_direct(ctx, changed);
        if changed {
            view::fill(&self.rooms, &self.store.current, &Clock::local(), &mut self.model);
            self.hide_general();
        }
        let direct_changed = self.direct.take_changed();
        self.sync_pictures(changed || direct_changed);
        self.sync_gifs(ctx);
        let files_changed = self.files.take_changed();
        if direct_changed && self.direct.exists() {
            let name = &self.store.current.device_name;
            crate::room::direct::fill(&self.direct, &self.rooms, name, &Clock::local(), &mut self.model);
        }
        if changed || direct_changed || files_changed {
            self.fill_files();
        }
        // Depois de as mensagens novas aparecerem: é aí que os arquivos delas são pedidos.
        if self.sync_voices(ctx, changed || direct_changed) || changed || direct_changed || files_changed {
            self.fill_voices();
            ctx.request_repaint();
        }
        for direct in [false, true] {
            if self.model.center() == if direct { Center::Direct } else { Center::Channel } && self.preparing_files(direct) {
                // A porcentagem de cada um anda na tela.
                self.show_compose(direct);
            }
        }
    }

    /// Os avisos do canal aberto saem das não lidas do sininho junto com as mensagens dele.
    fn channel_notices_seen(&self) {
        let server = self.rooms.active();
        let channel = &server.current().channel.name;
        self.center.mark_read_by_target(&NotificationTarget::channel_of(server.id(), Some(channel)));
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
            ChannelAction::TextMenu(id) => self.text_channel_menu(ctx, &id),
            ChannelAction::VoiceMenu(id) => self.voice_channel_menu(ctx, &id),
            ChannelAction::MemberMenu(id) => {
                if let Ok(id) = id.parse() {
                    self.voice_member_menu(ctx, id);
                }
            }
            ChannelAction::CreateText => self.create_channel(RoomChannelKind::Text),
            ChannelAction::CreateVoice => self.create_channel(RoomChannelKind::Voice),
            ChannelAction::ServerMenu => self.server_menu(ctx, self.rooms.active().id()),
        }
    }

    /// O que foi pedido no painel da voz, embaixo dos canais.
    pub(super) fn dock_action(&mut self, ctx: &Context, action: DockAction) {
        match action {
            DockAction::Leave => self.leave_voice(ctx),
            DockAction::Mixer => {
                if let Some(button) = self.shell.mixer_button {
                    self.model.quick_mixer.toggle(ctx, button, &self.store.current.mixer);
                }
            }
            DockAction::Noise => {
                self.store.current.voice_noise_suppression ^= true;
                self.save("a supressão de ruído");
                self.rooms.settings_saved(&self.store.current);
            }
            DockAction::OpenCall => self.open_call(ctx),
            DockAction::Remote => self.toggle_control(ctx),
            DockAction::Screen => self.quick_broadcast(ctx, StreamMode::Screen),
            DockAction::Camera => self.quick_broadcast(ctx, StreamMode::Camera),
            DockAction::Party => self.quick_broadcast(ctx, StreamMode::AudioOnly),
        }
    }

    /// Mostra um canal de texto de um servidor (nada: a sala da rede), o destino de um aviso.
    pub(super) fn open_channel(&mut self, _ctx: &Context, server: Option<uuid::Uuid>, channel: Option<&str>) {
        // Um servidor que já saiu da lista: mostra o que está aberto.
        if self.rooms.server(server).is_none() || (server.is_none() && !self.rooms.spaces().is_empty()) {
            return self.show_server(self.rooms.active().id());
        }
        self.show_server(server);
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
            ChatAction::AcceptKey => self.accept_key(),
            ChatAction::KeepKey => self.direct.keep_key(),
            ChatAction::Dial => self.dial(ctx),
            ChatAction::PrivateRoom => self.private_room(ctx),
            ChatAction::RemoveConversation => {
                if let Some(peer) = self.direct.current() {
                    self.remove_conversation(peer);
                }
            }
            ChatAction::MessageMember(id) => {
                if let Some(person) = id.parse().ok().and_then(|id| self.rooms.person(id)) {
                    let (id, name) = (person.id, person.name.clone());
                    self.open_direct(ctx, id, &name);
                }
            }
            ChatAction::ConnectServer => {
                if let Some(id) = self.rooms.active().id() {
                    self.rooms.set_server_connected(&mut self.store, id, true);
                }
            }
            ChatAction::EditServer => {
                if let Some(id) = self.rooms.active().id() {
                    self.edit_server(id);
                }
            }
            ChatAction::RemoveServer => {
                if let Some(id) = self.rooms.active().id() {
                    self.remove_server(id);
                }
            }
            ChatAction::Stickers => self.open_web_picker(ctx, super::web_media::Tab::Emojis),
            ChatAction::Gifs => self.open_web_picker(ctx, super::web_media::Tab::Gifs),
            ChatAction::OpenProfile(id) => {
                if let Ok(id) = id.parse() {
                    self.open_profile(ctx, id);
                }
            }
            ChatAction::PersonMenu(id) => {
                if let Ok(id) = id.parse() {
                    self.person_menu(ctx, id);
                }
            }
            ChatAction::Notifications => {
                let key = self.rooms.active().current().channel.key();
                self.text_channel_menu(ctx, &key);
            }
            ChatAction::WatchActivity => {
                if let Some(person) = chat.activity.as_ref().and_then(|a| a.id.parse().ok()) {
                    self.watch_person(ctx, person);
                }
            }
            ChatAction::TogglePeople => self.model.columns.people = Some(chat.people_width == 0.0),
            action => self.content_action(ctx, action),
        }
    }
}

/// A janela está na frente de quem usa: com o foco e sem estar minimizada.
pub(super) fn in_front(ctx: &Context) -> bool {
    ctx.input(|i| i.focused && i.viewport().minimized != Some(true))
}
