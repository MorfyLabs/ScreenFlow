//! A central de notificações na janela (`MainWindow.Notices.cs`): o que aconteceu vira um registro no sininho, e a
//! política (Não perturbar, as preferências, o limite, o que está na frente) decide se também toca som e aparece na tela.

use super::{App, Command};
use crate::desk::NativeNotice;
use crate::room::rows::Person;
use crate::room::server::Arrived;
use crate::sounds::AppSound;
use crate::ui::toast::ToastKind;
use egui::Context;
use screenflow_room::channels;
use screenflow_room::log;
use screenflow_room::notifications::{
    HIDDEN_PREVIEW, NotificationKind, NotificationRecord, NotificationTargetType, PopupChannel, now_ticks, preview,
};
use screenflow_room::presence::{NotificationPreferences, decide, source_of};
use uuid::Uuid;

/// Quantos botões próprios ficam guardados (os dos avisos mais antigos deixam de existir).
const MAX_BUTTONS: usize = 200;

impl App {
    /// Põe um aviso no sininho e, conforme a política, toca o som e mostra na tela.
    pub(super) fn notice(&mut self, ctx: &Context, record: NotificationRecord, button: Option<(&'static str, Command)>) {
        let id = record.id.clone();
        if let Some(button) = button {
            if self.notice_buttons.len() >= MAX_BUTTONS {
                let center = &self.center;
                self.notice_buttons.retain(|id, _| center.contains(id));
            }
            self.notice_buttons.insert(id, button);
        }
        let posted = match self.center.post(record) {
            Ok(posted) if posted.is_new() => posted.record,
            Ok(_) => return,
            Err(problem) => return log::warn(&format!("Aviso não guardado: {problem}")),
        };
        if let Some(record) = posted {
            self.pop_up(ctx, &record);
        }
    }

    /// Som e aviso na tela de um registro que acabou de entrar (ele já está no sininho, haja o que houver).
    fn pop_up(&mut self, ctx: &Context, record: &NotificationRecord) {
        // Versão nova, firewall…: só o sininho.
        let Some(source) = source_of(record.kind) else { return };
        let settings = &self.store.current;
        let preferences = NotificationPreferences {
            direct: settings.notify_direct_messages,
            channel: settings.notify_channel_messages,
            live: settings.notify_person_live,
            friends: settings.notify_friends,
            message_sounds: settings.message_sounds,
            friend_sounds: settings.sound_friend_requests,
            critical_sounds: settings.sound_critical,
        };
        // A prévia de uma mensagem é texto de alguém: não se traduz (na tela, no balão e na central).
        if matches!(record.kind, NotificationKind::CHANNEL_MESSAGE | NotificationKind::MENTION | NotificationKind::DIRECT_MESSAGE) {
            crate::i18n::keep(&record.body);
        }
        let decision = decide(source, self.desk.status, preferences);
        let (critical, now) = (record.critical, now_ticks());
        if decision.sound && !decision.quiet && self.popups.allow(PopupChannel::Sound, critical, now) {
            self.sounds.play(AppSound::of(record.kind));
        }
        if !decision.toast {
            return;
        }
        if self.in_background(ctx) {
            // Com outro programa em tela cheia (jogo, vídeo) nada aparece por cima; um pedido que espera resposta aparece.
            if !critical && self.platform.watch().covered {
                return;
            }
            if self.popups.allow(PopupChannel::Native, critical, now) {
                self.platform.notify(NativeNotice {
                    id: record.id.clone(),
                    title: record.title.clone(),
                    // O Windows guarda o texto na central dele: o de uma mensagem direta não vai para lá.
                    body: match record.kind {
                        NotificationKind::DIRECT_MESSAGE => "Mensagem direta nova. Abra o ScreenFlow para ler.".into(),
                        _ if record.body.is_empty() => "Clique para abrir.".into(),
                        _ => record.body.clone(),
                    },
                    count: record.count,
                    critical,
                    quiet: true,
                });
            }
            return;
        }
        if !self.popups.allow(PopupChannel::InApp, critical, now) {
            return;
        }
        let text = if record.body.is_empty() { record.title.clone() } else { format!("{}: {}", record.title, record.body) };
        let kind = match record.kind {
            _ if critical => ToastKind::Warning,
            NotificationKind::FRIEND_ACCEPTED | NotificationKind::FILE_RECEIVED => ToastKind::Success,
            _ => ToastKind::Info,
        };
        let label = self.notice_buttons.get(&record.id).map(|(text, _)| *text).or(match record.kind {
            NotificationKind::DIRECT_MESSAGE
            | NotificationKind::CHANNEL_MESSAGE
            | NotificationKind::MENTION
            | NotificationKind::REMOTE_CONTROL_REQUEST => Some("Responder"),
            NotificationKind::FRIEND_REQUEST => Some("Ver pedido"),
            NotificationKind::FRIEND_ACCEPTED => Some("Ver amigos"),
            NotificationKind::INCOMING_CALL => Some("Atender"),
            _ => None,
        });
        match label {
            Some(label) => self.toasts.push_with(kind, text, label, Command::Notice(record.id.clone())),
            None => self.toasts.push(kind, text),
        }
    }

    /// Tira um aviso do sininho e da central do Windows.
    pub(super) fn remove_notice(&mut self, id: &str) {
        self.notice_buttons.remove(id);
        self.center.remove(id);
        self.platform.withdraw(id);
    }

    /// Clicar num aviso (no sininho, na tela ou na central do Windows): marca como lido e faz o que o botão dele diz ou,
    /// sem botão, abre o destino dele.
    pub(super) fn open_notice(&mut self, ctx: &Context, id: &str) {
        let Some(record) = self.center.get(id) else { return };
        self.center.mark_read(id);
        self.platform.withdraw(id);
        self.model.notices.open = false;
        if let Some((_, command)) = self.notice_buttons.get(id) {
            let command = command.clone();
            return self.run(ctx, command);
        }
        match record.target_type {
            NotificationTargetType::DIRECT => {
                if let Some(peer) = record.peer_id {
                    self.open_conversation(ctx, peer);
                }
            }
            NotificationTargetType::CHANNEL => self.open_channel(ctx, record.server_id, record.channel.as_deref()),
            NotificationTargetType::FRIENDS => self.open_friends(record.kind == NotificationKind::FRIEND_ACCEPTED),
            NotificationTargetType::REMOTE_CONTROL => self.open_remote_control(ctx),
            NotificationTargetType::CALL => self.open_call(ctx),
            NotificationTargetType::UPDATES => self.run(ctx, Command::OpenUpdates),
            _ => {}
        }
        if matches!(record.target_type, NotificationTargetType::DIRECT | NotificationTargetType::CHANNEL) {
            self.center.mark_read_by_target(&record.target());
        }
    }

    /// Uma mensagem nova de canal (a de um canal silenciado nem chega aqui). `server`: o servidor dela, com o nome (nada:
    /// a sala da rede).
    pub(super) fn channel_message(&mut self, ctx: &Context, server: Option<(Uuid, String)>, arrived: &Arrived) {
        // Com a conversa na frente, a bolinha do canal já avisa e nada é registrado.
        // A sala da rede não vai à tela: avisar de uma mensagem dela levaria a lugar nenhum.
        if self.chat_in_front || (self.hide_network_room && server.is_none()) {
            return;
        }
        let message = &arrived.message;
        let text = message.caption();
        let has_text = !text.trim().is_empty();
        let shown = if let Some(file) = &message.file {
            if has_text { format!("📎 {}", preview(Some(text), 100)) } else { format!("📎 mandou {} ({})", file.name, file.size_text()) }
        } else if message.image.is_some() {
            if has_text { format!("📷 {}", preview(Some(text), 100)) } else { "📷 mandou uma imagem".into() }
        } else if message.voice.is_some() {
            "🎤 mandou uma mensagem de voz".into()
        } else if message.sticker.is_some() {
            "mandou uma figurinha".into()
        } else {
            preview(Some(text), 110)
        };
        let author = &message.author_name;
        let (server_id, server_name) = server.unzip();
        let channel = (!channels::is_default_text(Some(&arrived.channel))).then(|| format!("#{}", arrived.channel_name));
        let place = match (channel, server_name) {
            (None, None) => None,
            (Some(channel), None) => Some(channel),
            (None, Some(server)) => Some(server),
            (Some(channel), Some(server)) => Some(format!("{channel} · {server}")),
        };
        let scope = format!("{}:{}", server_id.map(|id| id.simple().to_string()).unwrap_or_default(), arrived.channel);
        let mention = arrived.mentions_me;
        let record = NotificationRecord {
            id: format!("ch:{scope}:{}:{}", message.author_id.simple(), message.message_id),
            kind: if mention { NotificationKind::MENTION } else { NotificationKind::CHANNEL_MESSAGE },
            title: match &place {
                _ if mention => format!("{author} mencionou você em {}", place.as_deref().unwrap_or("na sala da rede")),
                None => format!("{author} na sala da rede"),
                Some(place) => format!("{author} em {place}"),
            },
            body: if self.store.current.notify_show_preview { shown } else { HIDDEN_PREVIEW.into() },
            sender_name: Some(author.clone()),
            sender_id: Some(message.author_id),
            target_type: NotificationTargetType::CHANNEL,
            server_id,
            channel: Some(arrived.channel.clone()),
            group_key: Some(format!("{}:{scope}", if mention { "mention" } else { "ch" })),
            ..Default::default()
        };
        self.notice(ctx, record, None);
    }

    /// Alguém começou a transmitir.
    pub(super) fn went_live(&mut self, ctx: &Context, person: &Person) {
        let record = NotificationRecord {
            id: format!("live:{}:{}", person.id.simple(), now_ticks()),
            kind: NotificationKind::PERSON_LIVE,
            title: format!("{} está ao vivo", person.name),
            body: format!("Transmitindo {}.", person.live_description),
            sender_name: Some(person.name.clone()),
            sender_id: Some(person.id),
            group_key: Some(format!("live:{}", person.id.simple())),
            ..Default::default()
        };
        self.notice(ctx, record, Some((person.action_text(), Command::Watch(person.id))));
    }
}
