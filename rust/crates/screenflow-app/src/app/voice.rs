//! A voz na janela: entrar e sair de um canal (com o microfone abrindo fora da thread da tela), a tecla de falar e quem
//! está falando agora.

use super::{App, Command};
use crate::model::Page;
use crate::pages::settings::Nav;
use crate::platform::KeyWatch;
use crate::ui::toast::ToastKind;
use egui::Context;
use screenflow_room::log;
use screenflow_room::notifications::{NotificationKind, NotificationRecord, now_ticks};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// De quanto em quanto tempo o anel de quem está falando é conferido.
const SPEAKING_EVERY: Duration = Duration::from_millis(150);

#[derive(Default)]
pub(super) struct VoiceKeys {
    /// A tecla olhada agora e quem olha.
    watching: Option<(String, Option<KeyWatch>)>,
    next_speaking: Option<Instant>,
    /// Desde quando você está na voz.
    since: Option<Instant>,
    /// O canal da última volta: quem entra no Palco entra ouvindo.
    channel: Option<String>,
    /// Você estava numa chamada, e desde quando não está mais.
    on_call: bool,
    left: Option<Instant>,
    /// O microfone escolhido quando a voz abriu.
    microphone: Option<Option<String>>,
}

impl App {
    /// Entra num canal de voz do servidor aberto (ou, já na voz dele, muda para ele). `open`: mostra a chamada em seguida.
    pub(super) fn join_voice(&mut self, ctx: &Context, channel: &str, open: bool) {
        self.join_voice_of(ctx, self.rooms.active().id(), channel, open);
    }

    pub(super) fn join_voice_of(&mut self, ctx: &Context, server: Option<Uuid>, channel: &str, open: bool) {
        let join = match self.rooms.join(&mut self.store, server, channel) {
            Ok(Some(join)) => join,
            Ok(None) => {
                if open {
                    self.open_call(ctx);
                }
                return;
            }
            Err(problem) => return self.voice_problem(ctx, problem),
        };
        self.jobs.run(
            "entrar na voz",
            move || join.run(),
            move |app, ctx, result| {
                app.rooms.joined();
                match result {
                    Ok(()) if open => app.open_call(ctx),
                    Ok(()) => {}
                    Err(problem) => app.voice_problem(ctx, problem),
                }
            },
        );
    }

    /// O microfone mudou nas configurações: troca na hora, sem sair do canal.
    fn sync_microphone(&mut self) {
        let wanted = &self.store.current.microphone_id;
        if self.voice_keys.microphone.get_or_insert_with(|| wanted.clone()) == wanted {
            return;
        }
        let Some(join) = self.rooms.rejoin() else { return };
        self.voice_keys.microphone = Some(wanted.clone());
        self.jobs.run("trocar o microfone", move || join.run(), |app, ctx, result| {
            app.rooms.joined();
            if let Err(problem) = result {
                app.voice_problem(ctx, problem);
            }
        });
    }

    fn voice_problem(&mut self, ctx: &Context, problem: String) {
        log::warn(&format!("Não deu para entrar na voz: {problem}"));
        if self.in_background(ctx) {
            let record = NotificationRecord {
                id: format!("voice:{}", now_ticks()),
                kind: NotificationKind::SYSTEM,
                title: "Não deu para entrar na voz".into(),
                body: problem.clone(),
                ..Default::default()
            };
            let notice = crate::desk::NativeNotice { id: record.id.clone(), title: record.title.clone(), body: problem, quiet: true, ..Default::default() };
            self.notice(ctx, record, Some(("Escolher o microfone", Command::Settings(Nav::Voice))));
            self.platform.notify(notice);
        } else {
            self.toasts.push_with(ToastKind::Warning, problem, "Escolher o microfone", Command::Settings(Nav::Voice));
        }
    }

    pub(super) fn leave_voice(&mut self, ctx: &Context) {
        if let Some(room) = self.rooms.voice_room() {
            room.leave_voice();
        }
        self.stop_with_call(ctx);
        // Sem transmissões abertas, a chamada fecha junto.
        if self.model.page == Some(Page::Call) && self.watching.is_empty() {
            self.model.page = None;
        }
    }

    /// Quem sai da chamada para de transmitir.
    fn stop_with_call(&mut self, ctx: &Context) {
        self.voice_keys.left = None;
        // Uma transmissão feita fora de chamada não é da chamada.
        if !std::mem::take(&mut self.voice_keys.on_call) {
            return;
        }
        let live = self.transmit.is_live();
        if live || self.transmit.abandon() {
            if live {
                self.stop_broadcast(ctx);
            }
            self.toasts.push(ToastKind::Info, "Você saiu da chamada: a transmissão foi encerrada.");
        }
    }

    /// Saiu da chamada sem pedir (foi tirado, o servidor fechou, a outra pessoa desligou). Trocar o microfone ou de canal
    /// sai e volta em seguida: por isso a espera.
    fn sync_call_end(&mut self, ctx: &Context) {
        const WAIT: Duration = Duration::from_secs(4);
        if self.rooms.in_voice() {
            (self.voice_keys.on_call, self.voice_keys.left) = (true, None);
        } else if self.voice_keys.on_call && !self.rooms.joining() && !self.calls.joining {
            let left = *self.voice_keys.left.get_or_insert_with(Instant::now);
            if left.elapsed() >= WAIT {
                self.stop_with_call(ctx);
            } else {
                ctx.request_repaint_after(WAIT);
            }
        }
    }

    /// No Palco: quem entra começa ouvindo, e quem não pode falar fica com o microfone desligado (os outros nem tocariam a
    /// voz).
    fn sync_stage(&mut self) {
        let Some(server) = self.rooms.voice_server() else { return };
        let channel = server.voice_channel();
        let arrived = channel != self.voice_keys.channel;
        let listener = server.on_stage() && (arrived || server.room().is_some_and(|room| !room.can_be_heard(self.rooms.self_id())));
        self.voice_keys.channel = channel;
        if listener && !self.rooms.microphone_off() {
            self.rooms.set_muted(&mut self.store, true);
        }
    }

    /// Levanta (ou baixa) a mão no Palco.
    pub(super) fn toggle_hand(&mut self) {
        let Some(room) = self.rooms.voice_room() else { return };
        if let Some(problem) = room.set_hand(!room.hand_raised()) {
            self.toasts.push(ToastKind::Info, problem);
        }
        self.rooms.touch();
    }

    /// Dá (ou tira) a palavra de alguém no Palco.
    pub(super) fn give_floor(&mut self, person: Uuid) {
        let Some(room) = self.rooms.voice_room() else { return };
        if let Some(problem) = room.grant_floor(person, !room.has_stage_floor(person)) {
            self.toasts.push(ToastKind::Info, problem);
        }
        self.rooms.touch();
    }

    /// A cada volta: a tecla de falar só é olhada na voz, e o anel de quem fala segue o som.
    pub(super) fn sync_voice(&mut self, ctx: &Context) {
        let settings = &self.store.current;
        let wanted = (settings.push_to_talk && self.rooms.in_voice()).then(|| settings.push_to_talk_key.clone());
        if self.voice_keys.watching.as_ref().map(|(key, _)| key) != wanted.as_ref() {
            self.voice_keys.watching = None;
            if let Some(key) = wanted {
                let watch = crate::keys::virtual_key(&key).zip(self.rooms.voice_room()).and_then(|(code, room)| {
                    self.platform.watch_key(code, Arc::new(move |held| room.set_talk_key(held)))
                });
                self.voice_keys.watching = Some((key, watch));
            }
        }
        self.sync_call_end(ctx);
        self.model.call.in_voice = self.rooms.in_voice();
        self.model.call.camera_effect = matches!(self.store.current.camera_effect.as_str(), "blur" | "image");
        self.model.call.suggested = {
            let server = self.rooms.call_server();
            server.voice_name(server.suggested_voice_channel())
        };
        if !self.rooms.in_voice() {
            self.voice_keys.since = None;
            self.voice_keys.next_speaking = None;
            self.voice_keys.channel = None;
            self.voice_keys.microphone = None;
            return;
        }
        self.sync_microphone();
        self.sync_stage();
        let now = Instant::now();
        let seconds = (now - *self.voice_keys.since.get_or_insert(now)).as_secs();
        let time = format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60);
        if let Some(channel) = self.model.server.voice.iter_mut().find(|channel| channel.current) {
            channel.time_text.clone_from(&time);
        }
        self.model.call.time_text = time;
        if self.voice_keys.next_speaking.is_none_or(|at| now >= at) {
            self.voice_keys.next_speaking = Some(now + SPEAKING_EVERY);
            self.rooms.update_speaking();
        }
        ctx.request_repaint_after(SPEAKING_EVERY);
    }
}
