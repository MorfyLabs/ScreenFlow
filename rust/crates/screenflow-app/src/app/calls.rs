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
            CallAction::Join(channel) => {
                let server = self.rooms.call_server().id();
                self.join_voice_of(ctx, server, &channel, true);
            }
            CallAction::Hand => self.toggle_hand(),
            CallAction::Floor(id) => {
                if let Ok(person) = Uuid::parse_str(&id) {
                    self.give_floor(person);
                }
            }
            CallAction::Effects => {
                let current = self.store.current.camera_effect.clone();
                let mut menu = super::menus::MenuRows::default();
                for (value, label) in [("none", "Sem efeito"), ("blur", "Desfocar o fundo"), ("image", "Trocar o fundo por uma imagem…")] {
                    menu.choice(current == value, label, "", move |app, _| {
                        let saved = &app.store.current;
                        let again = value == "image" && saved.camera_effect == "image" && saved.camera_background_image.is_some();
                        app.choose_effect(value);
                        if again {
                            app.pick_background();
                        }
                    });
                }
                menu.separator().note("O recorte é feito neste PC e vale para a câmera sozinha e junto da tela");
                self.open_menu(ctx, menu);
            }
            CallAction::Focus(focus) => self.model.call.focus = focus,
            CallAction::LayoutMenu => self.model.call.layout_menu ^= true,
            CallAction::Layout(layout) => {
                (self.model.call.layout, self.model.call.layout_menu) = (layout, false);
                self.store.current.theater_layout = layout as i32;
                self.save("o layout do teatro");
            }
            CallAction::Theater(on) => {
                self.model.call.layout_menu = false;
                self.model.call.layout = crate::pages::call::Layout::from_number(self.store.current.theater_layout);
                (self.model.call.theater, self.model.call.pointer_moved) = (on, 0.0);
            }
            CallAction::Send(text) => match self.rooms.active_mut().send(&text, None, None) {
                Ok(()) => self.model.call.draft.clear(),
                Err(_) => self.toasts.push(ToastKind::Warning, "Não deu para mandar agora: confira se a sala da rede está ligada."),
            },
        }
    }
}
