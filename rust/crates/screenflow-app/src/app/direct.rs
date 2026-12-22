//! As mensagens diretas e os amigos na janela.

use super::App;
use super::menus::MenuRows;
use crate::model::{Center, HomeTab};
use crate::pages::home::{self, HomeAction};
use crate::room::direct::{DirectNews, FriendChange};
use crate::ui::dialog::Dialog;
use crate::ui::toast::ToastKind;
use egui::Context;
use screenflow_room::direct::DirectPayload;
use screenflow_room::log;
use screenflow_room::notifications::{HIDDEN_PREVIEW, NotificationKind, NotificationRecord, NotificationTarget, NotificationTargetType, now_ticks};
use uuid::Uuid;

/// Quantas pessoas cabem no menu do + das mensagens diretas.
const NEW_CONVERSATION_PEOPLE: usize = 30;

fn request_notice(peer: Uuid) -> String {
    format!("friend-req:{}", peer.simple())
}

impl App {
    /// O que aconteceu no chat privado: os avisos, o que foi lido e o que esperava alguém aparecer.
    pub(super) fn sync_direct(&mut self, ctx: &Context, rooms_changed: bool) {
        if !self.direct.exists() {
            return;
        }
        if rooms_changed {
            self.direct.rooms_changed();
        }
        if let Some(wait) = self.direct.tick() {
            ctx.request_repaint_after(wait);
        }
        let showing = self.model.center() == Center::Direct && super::rooms::in_front(ctx);
        for news in self.direct.poll(showing) {
            self.direct_news(ctx, news);
        }
        if showing && let Some(peer) = self.direct.mark_read() {
            self.center.mark_read_by_target(&NotificationTarget::direct(peer));
            self.direct.poll(true);
        }
    }

    fn direct_news(&mut self, ctx: &Context, news: DirectNews) {
        match news {
            DirectNews::Message { peer, name, id, preview } => {
                let text = screenflow_room::notifications::preview(Some(&preview), 110);
                let record = NotificationRecord {
                    id: format!("dm:{}:{id}", peer.simple()),
                    kind: NotificationKind::DIRECT_MESSAGE,
                    title: format!("{name} · mensagem direta"),
                    body: if self.store.current.notify_show_preview { text } else { HIDDEN_PREVIEW.into() },
                    sender_name: Some(name),
                    sender_id: Some(peer),
                    target_type: NotificationTargetType::DIRECT,
                    peer_id: Some(peer),
                    group_key: Some(format!("dm:{}", peer.simple())),
                    ..Default::default()
                };
                self.notice(ctx, record, None);
            }
            DirectNews::Request { peer, name } => {
                let record = NotificationRecord {
                    id: request_notice(peer),
                    kind: NotificationKind::FRIEND_REQUEST,
                    title: format!("{name} quer ser seu amigo"),
                    body: "Abra para aceitar ou recusar.".into(),
                    sender_name: Some(name),
                    sender_id: Some(peer),
                    target_type: NotificationTargetType::FRIENDS,
                    peer_id: Some(peer),
                    ..Default::default()
                };
                self.notice(ctx, record, None);
            }
            DirectNews::Accepted { peer, name } => {
                let record = NotificationRecord {
                    id: format!("friend-ok:{}:{}", peer.simple(), now_ticks()),
                    kind: NotificationKind::FRIEND_ACCEPTED,
                    title: format!("{name} aceitou seu pedido de amizade"),
                    body: "Vocês agora são amigos.".into(),
                    sender_name: Some(name),
                    sender_id: Some(peer),
                    target_type: NotificationTargetType::FRIENDS,
                    peer_id: Some(peer),
                    ..Default::default()
                };
                self.notice(ctx, record, None);
            }
            DirectNews::RequestGone(peer) => self.remove_notice(&request_notice(peer)),
            DirectNews::Call(peer, signal) => self.call_signal(ctx, peer, &signal),
        }
    }

    // ───────────────────────── Conversas ─────────────────────────

    /// Abre uma conversa que já existe.
    pub(super) fn open_conversation(&mut self, ctx: &Context, peer: Uuid) {
        self.show_conversation(Some(peer));
        self.bring_direct(ctx);
    }

    /// Abre (ou começa) a conversa com alguém que está numa sala.
    pub(super) fn open_direct(&mut self, ctx: &Context, peer: Uuid, name: &str) {
        self.keep_direct_draft();
        match self.direct.open_with(peer, name) {
            Ok(()) => {
                self.load_direct_draft();
                self.bring_direct(ctx);
            }
            Err(problem) => self.toasts.push(ToastKind::Info, problem),
        }
    }

    fn bring_direct(&mut self, ctx: &Context) {
        self.model.showing_direct = true;
        self.model.page = None;
        self.model.settings.open = false;
        self.model.direct_chat.focus = true;
        ctx.request_repaint();
    }

    /// Troca a conversa aberta. O que estava sendo escrito em cada uma continua nela.
    pub(super) fn show_conversation(&mut self, peer: Option<Uuid>) {
        if self.direct.current() == peer {
            return;
        }
        self.keep_direct_draft();
        self.direct.show(peer);
        self.load_direct_draft();
        for row in &mut self.model.direct {
            row.selected = peer.is_some_and(|peer| row.id == peer.to_string());
        }
    }

    fn keep_direct_draft(&mut self) {
        if let Some(peer) = self.direct.current() {
            self.drafts.insert(peer, std::mem::take(&mut self.model.direct_chat.composer));
        }
    }

    fn load_direct_draft(&mut self) {
        self.model.direct_chat.composer = self.direct.current().and_then(|peer| self.drafts.remove(&peer)).unwrap_or_default();
    }

    pub(super) fn send_direct(&mut self, text: &str) {
        match self.direct.send(&DirectPayload::text(text)) {
            Ok(()) => self.model.direct_chat.composer.clear(),
            Err(problem) => self.toasts.push(ToastKind::Warning, problem),
        }
    }

    /// O + de MENSAGENS DIRETAS: alguém das suas salas para conversar.
    pub(super) fn new_conversation(&mut self, ctx: &Context) {
        let mut people: Vec<(Uuid, String)> = Vec::new();
        for person in self.rooms.servers().flat_map(|server| server.people()).filter(|p| p.can_message) {
            if !people.iter().any(|(id, _)| *id == person.id) {
                people.push((person.id, person.name.clone()));
            }
        }
        people.sort_by(|a, b| crate::room::rows::by_name(&a.1, &b.1));
        let mut menu = MenuRows::default();
        if people.is_empty() {
            menu.note("Ninguém online nas suas salas para conversar agora");
        }
        for (id, name) in people.into_iter().take(NEW_CONVERSATION_PEOPLE) {
            menu.item(name.clone(), "\u{E8BD}", move |app, ctx| app.open_direct(ctx, id, &name));
        }
        self.open_menu(ctx, menu);
    }

    pub(super) fn conversation_menu(&mut self, ctx: &Context, peer: Uuid) {
        let mut menu = MenuRows::default();
        menu.item("Abrir a conversa", "\u{E8BD}", move |app, ctx| app.open_conversation(ctx, peer));
        if let Some(code) = self.direct.safety_code(peer) {
            menu.item("Copiar o código de segurança", "\u{E8C8}", move |app, ctx| app.copy_text(ctx, code, "Código de segurança copiado."));
        }
        menu.separator().danger("Apagar a conversa deste PC…", "\u{E74D}", move |app, _| app.remove_conversation(peer));
        self.open_menu(ctx, menu);
    }

    pub(super) fn remove_conversation(&mut self, peer: Uuid) {
        let name = self.direct.name_of(peer);
        let text = "As mensagens somem deste PC (as suas que ainda não tinham chegado não vão mais). A outra pessoa continua com a conversa dela.";
        self.confirm(Dialog::confirm(format!("Apagar a conversa com {name} deste PC?"), text, "Apagar", true), move |app, _| {
            if app.direct.current() == Some(peer) {
                app.show_conversation(None);
            }
            app.drafts.remove(&peer);
            app.direct.remove(peer);
            app.toasts.push(ToastKind::Success, "Conversa apagada deste PC.");
        });
    }

    pub(super) fn accept_key(&mut self) {
        let Some(peer) = self.direct.current() else { return };
        let name = self.direct.name_of(peer);
        let text = "Faça isso só depois de conferir com a pessoa (por voz ou pessoalmente) que o código de segurança novo é o mesmo no PC dela. A partir daqui, o que chegar com a chave nova aparece na conversa.";
        self.confirm(Dialog::confirm(format!("Aceitar a chave nova de {name}?"), text, "Aceitar", false), move |app, _| {
            if app.direct.current() == Some(peer) {
                app.direct.accept_key();
                app.toasts.push(ToastKind::Success, format!("Chave nova de {name} aceita."));
            }
        });
    }

    // ───────────────────────── Início e amigos ─────────────────────────

    /// O Início: a coluna vira a das mensagens diretas e os amigos abrem no centro.
    pub(super) fn show_home(&mut self, tab: HomeTab) {
        self.show_conversation(None);
        self.model.showing_direct = true;
        self.model.page = None;
        home::select_tab(&mut self.model.home, &mut self.model.home_section, tab);
    }

    /// Mostra os amigos disponíveis ou os pedidos.
    pub(super) fn open_friends(&mut self, available: bool) {
        self.model.settings.open = false;
        self.show_home(if available { HomeTab::Available } else { HomeTab::Pending });
    }

    pub(super) fn home_action(&mut self, ctx: &Context, action: HomeAction) {
        let (id, act): (String, fn(&mut App, &Context, Uuid)) = match action {
            HomeAction::Tab(tab) => {
                self.model.home.search.clear();
                return home::select_tab(&mut self.model.home, &mut self.model.home_section, tab);
            }
            HomeAction::Watch(id) => (id, App::watch_person),
            HomeAction::Message(id) => (id, |app, ctx, peer| {
                let name = app.direct.name_of(peer);
                app.open_direct(ctx, peer, &name);
            }),
            HomeAction::More(id) => (id, App::friend_menu),
            HomeAction::Accept(id) => (id, |app, _, peer| app.accept_friend(peer)),
            HomeAction::End(id) => (id, |app, _, peer| app.direct.change_friend(peer, FriendChange::End)),
            HomeAction::Unblock(id) => (id, |app, _, peer| app.direct.change_friend(peer, FriendChange::Unblock)),
            HomeAction::SendRequest(id) => (id, |app, _, peer| app.request_friend(peer)),
        };
        match Uuid::parse_str(&id) {
            Ok(peer) => act(self, ctx, peer),
            Err(_) => log::debug(&format!("Pessoa sem id: {id}")),
        }
    }

    fn accept_friend(&mut self, peer: Uuid) {
        let Some(row) = self.model.home.friends.iter().find(|row| row.id == peer.to_string()) else { return };
        let name = row.name.clone();
        let accept = move |app: &mut App, name: &str| {
            app.direct.change_friend(peer, FriendChange::Accept);
            app.toasts.push(ToastKind::Success, format!("{name} agora é seu amigo."));
        };
        if !row.has_name_warning() {
            return accept(self, &name);
        }
        // Pedido com o nome de alguém que você já conhece: só aceita depois de ver o código de segurança.
        let code = self.direct.safety_code(peer).map(|code| {
            format!(" Confira com a pessoa, por voz ou pessoalmente, se o código de segurança dela é {code} antes de aceitar.")
        });
        let text = format!("{} O nome não prova quem é: qualquer um pode escolher \"{name}\".{}", row.name_warning, code.unwrap_or_default());
        self.confirm(Dialog::confirm("Aceitar este pedido?", text, "Aceitar mesmo assim", true), move |app, _| accept(app, &name));
    }

    pub(super) fn request_friend(&mut self, peer: Uuid) {
        let Some(name) = self.rooms.person(peer).map(|person| person.name.clone()) else { return };
        match self.direct.request_friend(peer, &name) {
            Ok(()) => self.toasts.push(ToastKind::Success, format!("Pedido enviado para {name}. Quando ela aceitar, aparece na sua lista.")),
            Err(problem) => self.toasts.push(ToastKind::Warning, problem),
        }
    }

    fn friend_menu(&mut self, ctx: &Context, peer: Uuid) {
        let mut menu = MenuRows::default();
        if self.direct.is_friend(peer) {
            let name = self.direct.name_of(peer);
            menu.item("Mandar mensagem", "", move |app, ctx| app.open_direct(ctx, peer, &name))
                .separator()
                .danger("Desfazer a amizade", "", move |app, _| app.direct.change_friend(peer, FriendChange::End));
        }
        menu.danger("Bloquear pedidos desta pessoa", "", move |app, _| app.direct.change_friend(peer, FriendChange::Block));
        self.open_menu(ctx, menu);
    }
}
