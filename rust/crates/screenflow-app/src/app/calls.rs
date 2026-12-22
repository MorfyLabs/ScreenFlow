//! A chamada na janela.

use super::App;
use crate::channels::DockAction;
use crate::model::Page;
use crate::pages::call::CallAction;
use crate::ui::toast::ToastKind;
use egui::Context;
use uuid::Uuid;

impl App {
    /// Abre a chamada em que você está (ou as transmissões que você assiste).
    pub(super) fn open_call(&mut self, _ctx: &Context) {
        self.model.page = Some(Page::Call);
        self.model.settings.open = false;
    }

    /// Os pedidos de controle remoto deste PC.
    pub(super) fn open_remote_control(&mut self, _ctx: &Context) {}

    pub(super) fn call_action(&mut self, ctx: &Context, action: CallAction) {
        match action {
            CallAction::Watch(id) => {
                if let Ok(person) = Uuid::parse_str(&id) {
                    self.watch_person(ctx, person);
                }
            }
            CallAction::WatchSelf => self.watch_self(ctx),
            CallAction::MemberMenu(id) => self.channel_action(ctx, crate::channels::ChannelAction::MemberMenu(id)),
            CallAction::ToggleMute => self.rooms.toggle_microphone(&mut self.store),
            CallAction::ToggleDeafen => self.rooms.set_deafened(&mut self.store, !self.rooms.deafened()),
            CallAction::Dock(DockAction::OpenCall) => {}
            CallAction::Dock(action) => self.dock_action(ctx, action),
            CallAction::Join(channel) => self.join_voice(ctx, &channel, true),
            CallAction::Focus(focus) => self.model.call.focus = focus,
            CallAction::Send(text) => match self.rooms.active_mut().send(&text, None, None) {
                Ok(()) => self.model.call.draft.clear(),
                Err(_) => self.toasts.push(ToastKind::Warning, "Não deu para mandar agora: confira se a sala da rede está ligada."),
            },
        }
    }
}
