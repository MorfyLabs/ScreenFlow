//! As chamadas privadas 1:1 e as salas privadas de voz (`CallService.cs` e `MainWindow.Calls.cs`). Os estados, os sinais e
//! os convites são do [`CallController`]; aqui eles são ligados ao chat privado, à voz, aos sons, aos avisos e à janela da
//! chamada. Só funcionam entre quem está numa sala em comum: não existe servidor de sinalização global.

use super::App;
use super::menus::MenuRows;
use crate::pages::call_window::{self, CallWindow, CallWindowAction, Mode};
use crate::room::direct::{DirectService, Routes};
use crate::room::rows::VoiceState;
use crate::sounds::AppSound;
use crate::ui::avatar;
use crate::ui::paint::Gradients;
use crate::ui::toast::ToastKind;
use egui::{Context, ViewportBuilder, ViewportId, pos2, vec2};
use screenflow_netroom::room::NetworkRoom;
use screenflow_room::call::CallSignal;
use screenflow_room::call_controller::{
    CallController, CallDirection, CallEvent, CallEventKind, CallKind, CallLocation, CallParticipantState, CallResult, CallSession, CallStartResult,
    CallState, DirectCallSignaling,
};
use screenflow_room::channels;
use screenflow_room::log;
use screenflow_room::net_time::NetTime;
use screenflow_room::notifications::{NotificationKind, NotificationRecord, NotificationTargetType};
use screenflow_room::presence::{NoticeSource, NotificationPreferences, decide};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

const NOT_WORKING: &str = "As chamadas não estão funcionando neste PC.";
/// A minha foto, como as telas a chamam.
const ME: &str = "eu";
const RING_EVERY: Duration = Duration::from_millis(3200);
const TICK: Duration = Duration::from_secs(1);
/// Quanto tempo o resultado fica na janela depois que a chamada acaba.
const ENDED_STAYS: Duration = Duration::from_secs(5);
const MAX_ROOM_PEOPLE: usize = screenflow_room::call_controller::MAX_ROOM_PEOPLE;

#[derive(Default)]
pub(super) struct PrivateCalls {
    controller: Option<CallController>,
    /// Quando o toque soa de novo.
    next_ring: Option<Instant>,
    silenced: bool,
    next_tick: Option<Instant>,
    /// Onde a voz da chamada está.
    media: Option<Arc<NetworkRoom>>,
    /// Entrando na voz da chamada.
    pub(super) joining: bool,
    /// O canal em que você estava antes da chamada.
    before: Option<(Option<Uuid>, String)>,
    /// A chamada recebida com um aviso esperando no sininho.
    ringing: Option<Uuid>,
    failure: Option<String>,
    /// O que a janela mostra de uma chamada que acabou, e até quando.
    ended: Option<(CallWindow, Instant)>,
    height: f32,
    pub gradients: Gradients,
}

impl PrivateCalls {
    pub fn new(self_id: Uuid, direct: &DirectService) -> Self {
        Self { controller: direct.is_available().then(|| CallController::new(self_id)), height: 200.0, ..Default::default() }
    }

    pub fn is_available(&self) -> bool {
        self.controller.is_some()
    }

    fn current(&self) -> Option<&CallSession> {
        self.controller.as_ref()?.current().filter(|session| session.machine.is_live())
    }

    pub fn in_call(&self) -> bool {
        self.current().is_some()
    }

    /// Você criou a sala privada de agora: dá para convidar.
    pub fn hosting(&self) -> bool {
        self.current().is_some_and(|session| session.kind == CallKind::Room && session.is_host)
    }
}

/// "03:21" ou "1:03:21".
fn clock(ticks: i64) -> String {
    let seconds = ticks / 10_000_000;
    match seconds / 3600 {
        0 => format!("{:02}:{:02}", seconds / 60, seconds % 60),
        hours => format!("{hours}:{:02}:{:02}", seconds / 60 % 60, seconds % 60),
    }
}

fn title_of(session: &CallSession) -> &str {
    session.title.as_deref().filter(|title| !title.is_empty()).unwrap_or("sala privada")
}

/// A linha de estado ("Chamando Ana…", "Em chamada · 03:21"…).
fn state_text(session: &CallSession) -> String {
    let who = if session.kind == CallKind::Room { title_of(session) } else { &session.peer_name };
    match session.state() {
        CallState::Initializing => "Iniciando…".into(),
        CallState::Calling => format!("Chamando {who}…"),
        CallState::Ringing if session.machine.direction() == CallDirection::Incoming => match session.kind {
            CallKind::Room => format!("{} convidou você para a sala {who}", session.peer_name),
            CallKind::Direct => format!("{} está ligando", session.peer_name),
        },
        CallState::Ringing => format!("Tocando em {who}…"),
        CallState::Accepted | CallState::Connecting => "Conectando a voz…".into(),
        CallState::Connected => format!("Em chamada · {}", clock(session.machine.duration_ticks(NetTime::now()))),
        CallState::Reconnecting => "Reconectando… a outra pessoa saiu da sala".into(),
        _ => "Chamada encerrada".into(),
    }
}

/// "Chamada perdida de Ana", "Chamada para Ana · 03:21"…
fn summary(session: &CallSession) -> String {
    let who = match session.kind {
        CallKind::Room => format!("a sala {}", session.title.as_deref().filter(|title| !title.is_empty()).unwrap_or("privada")),
        CallKind::Direct => session.peer_name.clone(),
    };
    let outgoing = session.machine.direction() == CallDirection::Outgoing;
    match session.result() {
        CallResult::Completed => {
            let time = clock(session.machine.duration_ticks(NetTime::now()));
            format!("{} {who} · {time}", if outgoing { "Chamada para" } else { "Chamada de" })
        }
        CallResult::Missed => format!("Chamada perdida de {who}"),
        CallResult::Declined if outgoing => format!("{who} recusou a chamada"),
        CallResult::Declined => format!("Você recusou a chamada de {who}"),
        CallResult::Busy => format!("{who} estava ocupado(a)"),
        CallResult::NoAnswer => format!("{who} não atendeu"),
        CallResult::Canceled => format!("Você cancelou a chamada para {who}"),
        CallResult::Failed => format!("A chamada com {who} falhou"),
    }
}

fn describe(result: CallStartResult, name: &str) -> Result<(), String> {
    Err(match result {
        CallStartResult::Started => return Ok(()),
        CallStartResult::AlreadyInCall => "Você já está numa chamada.".into(),
        CallStartResult::NotReachable if name.is_empty() => "A pessoa não está numa sala ou servidor em comum com você.".into(),
        CallStartResult::NotReachable => {
            format!("{name} não está numa sala ou servidor em comum com você. As chamadas só funcionam entre quem está na mesma sala ou servidor.")
        }
        CallStartResult::TooManyParticipants => format!("A sala privada comporta até {MAX_ROOM_PEOPLE} pessoas."),
        CallStartResult::NotTheHost => "Só quem criou a sala privada pode convidar.".into(),
        CallStartResult::AlreadyInvited => format!("{name} já está na sala ou foi convidado(a)."),
    })
}

/// Em que servidor (ou na sala da rede) a pessoa está agora, anunciando a chave que você conhece.
fn locate(routes: &Routes, key: Option<&str>, peer: Uuid) -> Option<CallLocation> {
    let key = key?;
    let room = routes.rooms().into_iter().find(|room| room.identity_key_of(peer).as_deref() == Some(key))?;
    Some(location_of(&room))
}

fn location_of(room: &NetworkRoom) -> CallLocation {
    CallLocation { space: room.space_tag().filter(|tag| !tag.is_empty()).map(|tag| CallLocation::space_id(&tag)) }
}

impl App {
    /// Faz algo no controlador das chamadas com a sinalização pelo chat privado, e trata o que aconteceu.
    fn with_calls<T>(&mut self, ctx: &Context, act: impl FnOnce(&mut CallController, &mut DirectCallSignaling<'_, Routes>) -> T) -> Option<T> {
        let controller = self.calls.controller.as_mut()?;
        let routes = self.direct.routes().clone();
        let chat = self.direct.chat_mut()?;
        // As chaves conhecidas, lidas antes: o chat fica emprestado à sinalização.
        let keys: std::collections::HashMap<Uuid, String> = chat.store().all().filter_map(|c| Some((c.id, c.identity_key.clone()?))).collect();
        let find = |peer: Uuid| locate(&routes, keys.get(&peer).map(String::as_str), peer);
        let result = act(controller, &mut DirectCallSignaling { chat, locate: &find });
        for event in controller.take_events() {
            self.call_event(ctx, event);
        }
        Some(result)
    }

    pub(super) fn call_signal(&mut self, ctx: &Context, peer: Uuid, signal: &CallSignal) {
        self.with_calls(ctx, |calls, by| calls.on_signal(by, peer, signal, NetTime::now()));
    }

    // ───────────────────────── O que a interface pede ─────────────────────────

    /// "📞 Ligar" na conversa aberta.
    pub(super) fn dial(&mut self, ctx: &Context) {
        let Some(peer) = self.direct.current() else { return };
        let name = self.direct.name_of(peer);
        let result = if self.direct.chat().is_some_and(|chat| !chat.allows_calls(peer)) {
            Err("Só dá para ligar para amigos ou para quem você já conversou.".into())
        } else {
            match self.with_calls(ctx, |calls, by| calls.dial(by, peer, NetTime::now())) {
                Some(result) => describe(result, &name),
                None => Err(NOT_WORKING.into()),
            }
        };
        self.warn(result);
    }

    /// "👥 Criar sala privada" (com a pessoa da conversa) ou, já com a sala criada, "👥 Convidar para a sala".
    pub(super) fn private_room(&mut self, ctx: &Context) {
        let Some(peer) = self.direct.current() else { return };
        if !self.calls.hosting() {
            let key = self.direct.contact(peer).and_then(|contact| contact.identity_key.clone());
            // A sala nasce no servidor que vocês têm em comum.
            let Some(at) = locate(self.direct.routes(), key.as_deref(), peer) else {
                return self.warn(Err("A pessoa não está numa sala ou servidor em comum com você.".into()));
            };
            let title = format!("Sala de {}", self.store.current.device_name);
            let result = self.with_calls(ctx, |calls, _| calls.start_room(Some(&title), at.space, NetTime::now()));
            if let Err(problem) = result.map_or_else(|| Err(NOT_WORKING.into()), |result| describe(result, "")) {
                return self.warn(Err(problem));
            }
        }
        self.invite(ctx, peer);
    }

    fn invite(&mut self, ctx: &Context, peer: Uuid) {
        let name = self.direct.name_of(peer);
        let result = self.with_calls(ctx, |calls, by| calls.invite(by, peer, NetTime::now()));
        self.warn(result.map_or_else(|| Err(NOT_WORKING.into()), |result| describe(result, &name)));
    }

    fn warn(&mut self, result: Result<(), String>) {
        if let Err(problem) = result {
            self.toasts.push(ToastKind::Warning, problem);
        }
    }

    fn hang_up(&mut self, ctx: &Context) {
        self.with_calls(ctx, |calls, by| calls.hangup(by, NetTime::now()));
    }

    /// O app está fechando: quem está do outro lado fica sabendo.
    pub(super) fn end_calls(&mut self) {
        if self.calls.in_call()
            && let (Some(controller), Some(chat)) = (self.calls.controller.as_mut(), self.direct.chat_mut())
        {
            controller.hangup(&mut DirectCallSignaling { chat, locate: &|_| None }, NetTime::now());
        }
    }

    // ───────────────────────── O que acontece na chamada ─────────────────────────

    fn call_event(&mut self, ctx: &Context, event: CallEvent) {
        ctx.request_repaint();
        let session = event.session;
        match event.kind {
            CallEventKind::Incoming => self.call_incoming(ctx, &session),
            CallEventKind::Changed => {
                let ringing = matches!(session.state(), CallState::Calling | CallState::Ringing);
                let outgoing = session.machine.direction() == CallDirection::Outgoing;
                if !ringing {
                    self.calls.next_ring = None;
                    if self.calls.ringing == Some(session.id) {
                        self.call_answered(session.id, false);
                    }
                } else if outgoing && session.kind == CallKind::Direct && self.calls.next_ring.is_none() {
                    self.calls.next_ring = Some(Instant::now());
                }
            }
            CallEventKind::Finished => self.call_finished(ctx, &session),
            CallEventKind::MediaJoinRequested => self.join_call(ctx, &session),
            CallEventKind::MediaLeaveRequested => self.leave_call(ctx, &session),
            CallEventKind::SecretChanged => {
                if let Some(room) = &self.calls.media {
                    room.set_call_key(session.id, &session.secret);
                }
            }
        }
    }

    fn call_incoming(&mut self, ctx: &Context, session: &CallSession) {
        self.calls.silenced = false;
        let settings = &self.store.current;
        // O toque segue a política da central: com Não perturbar, a chamada aparece sem tocar.
        let preferences = NotificationPreferences {
            direct: settings.notify_direct_messages,
            channel: settings.notify_channel_messages,
            live: settings.notify_person_live,
            friends: settings.notify_friends,
            message_sounds: settings.message_sounds,
            friend_sounds: settings.sound_friend_requests,
            critical_sounds: settings.sound_critical,
        };
        let decision = decide(NoticeSource::Call, self.desk.status, preferences);
        if !settings.calls_ringtone_muted && decision.sound && !decision.quiet {
            self.calls.next_ring = Some(Instant::now());
        }
        self.calls.ringing = Some(session.id);
        let body = match (session.kind, session.title.as_deref().filter(|title| !title.is_empty())) {
            (CallKind::Direct, _) => "Chamada privada.".to_owned(),
            (CallKind::Room, Some(title)) => format!("Convite para a sala privada “{title}”."),
            (CallKind::Room, None) => "Convite para a sala privada.".to_owned(),
        };
        let record = NotificationRecord {
            id: format!("call:{}", session.id.simple()),
            kind: NotificationKind::INCOMING_CALL,
            critical: true,
            title: format!("{} está chamando", session.peer_name),
            body,
            sender_name: Some(session.peer_name.clone()),
            sender_id: Some(session.peer),
            target_type: NotificationTargetType::CALL,
            ..Default::default()
        };
        self.notice(ctx, record, None);
    }

    /// A chamada recebida deixou de tocar: o aviso dela não espera mais resposta.
    fn call_answered(&mut self, id: Uuid, missed: bool) {
        let notice = format!("call:{}", id.simple());
        self.center.resolve(&notice, Some(if missed { "Não atendida." } else { "Chamada encerrada." }));
        self.platform.withdraw(&notice);
        self.calls.ringing = None;
    }

    fn call_finished(&mut self, ctx: &Context, session: &CallSession) {
        self.calls.next_ring = None;
        self.calls.silenced = false;
        self.sounds.play(AppSound::CallEnded);
        let missed = session.result() == CallResult::Missed;
        if self.calls.ringing == Some(session.id) {
            self.call_answered(session.id, missed);
        }
        if missed {
            let record = NotificationRecord {
                id: format!("missed:{}", session.id.simple()),
                kind: NotificationKind::MISSED_CALL,
                title: format!("Chamada perdida de {}", session.peer_name),
                sender_name: Some(session.peer_name.clone()),
                sender_id: Some(session.peer),
                group_key: Some(format!("missed:{}", session.peer.simple())),
                ..Default::default()
            };
            self.notice(ctx, record, None);
        }
        if session.result() == CallResult::Failed
            && let Some(why) = self.calls.failure.take()
        {
            self.toasts.push(ToastKind::Warning, format!("A chamada falhou: {why}"));
        }
        let view = self.call_view(session);
        let window = CallWindow { state: summary(session), people: Vec::new(), mode: Mode::Ended, ..view };
        self.calls.ended = Some((window, Instant::now() + ENDED_STAYS));
    }

    // ───────────────────────── A voz da chamada ─────────────────────────

    fn join_call(&mut self, ctx: &Context, session: &CallSession) {
        self.calls.failure = None;
        // Se você já estava numa voz pública, a chamada leva você para o canal dela e, no fim, você volta.
        if let Some(channel) = self.rooms.voice_channel().filter(|c| !screenflow_room::call::is_call_channel(Some(c))) {
            self.calls.before = Some((self.rooms.voice_server().and_then(|server| server.id()), channel));
        }
        let found = self.rooms.servers().filter_map(|server| Some((server.id(), server.room()?))).find(|(_, room)| location_of(room).space == session.space);
        let Some((server, room)) = found.map(|(id, room)| (id, room.clone())) else {
            return self.call_failed(ctx, session.id, "O servidor da chamada não está aberto neste PC.".into());
        };
        room.set_call_key(session.id, &session.secret);
        self.calls.media = Some(room);
        let id = session.id;
        match self.rooms.join(&mut self.store, server, &session.channel()) {
            Err(problem) => self.call_failed(ctx, id, problem),
            Ok(None) => {
                self.with_calls(ctx, |calls, _| calls.media_joined(NetTime::now()));
            }
            Ok(Some(join)) => {
                let room = join.room.clone();
                self.calls.joining = true;
                self.jobs.run(
                    "entrar na voz da chamada",
                    move || {
                        let result = join.run();
                        (room, result)
                    },
                    move |app, ctx, (room, result)| {
                        app.rooms.joined();
                        app.calls.joining = false;
                        // Desligou enquanto o microfone abria: sai do canal que acabou de abrir.
                        if app.calls.current().is_none_or(|session| session.id != id) {
                            if result.is_ok() {
                                room.leave_voice();
                            }
                            return;
                        }
                        match result {
                            Ok(()) => {
                                app.with_calls(ctx, |calls, _| calls.media_joined(NetTime::now()));
                            }
                            Err(problem) => app.call_failed(ctx, id, problem),
                        }
                    },
                );
            }
        }
    }

    fn call_failed(&mut self, ctx: &Context, id: Uuid, problem: String) {
        log::warn(&format!("A voz da chamada não abriu: {problem}"));
        if let Some(room) = self.calls.media.take() {
            room.clear_call_key(id);
        }
        self.calls.failure = Some(problem);
        self.with_calls(ctx, |calls, by| calls.media_failed(by, NetTime::now()));
    }

    fn leave_call(&mut self, ctx: &Context, session: &CallSession) {
        let Some(room) = self.calls.media.take() else { return };
        room.clear_call_key(session.id);
        let before = self.calls.before.take();
        if room.voice_channel().is_none_or(|channel| !channels::same_name(Some(&channel), Some(&session.channel()))) {
            return;
        }
        match before {
            Some((server, channel)) => self.join_voice_of(ctx, server, &channel, false),
            None => self.leave_voice(ctx),
        }
    }

    // ───────────────────────── A cada volta ─────────────────────────

    pub(super) fn sync_calls(&mut self, ctx: &Context) {
        if !self.calls.is_available() {
            return;
        }
        let now = Instant::now();
        if self.calls.next_tick.is_none_or(|at| now >= at) {
            self.calls.next_tick = Some(now + TICK);
            self.call_tick(ctx);
        }
        if let Some(at) = self.calls.next_ring {
            if now >= at {
                self.calls.next_ring = Some(now + RING_EVERY);
                if !self.calls.silenced {
                    self.sounds.play(AppSound::Ringing);
                }
            }
            ctx.request_repaint_after(RING_EVERY);
        }
        if self.calls.ended.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.calls.ended = None;
        }
        if self.calls.in_call() || self.calls.ended.is_some() {
            ctx.request_repaint_after(TICK);
        }
        let chat = &mut self.model.direct_chat;
        let calls = &self.calls;
        chat.call = Some(crate::model::CallButtons { busy: calls.in_call(), hosting: calls.hosting() });
    }

    fn call_tick(&mut self, ctx: &Context) {
        let accept = self.store.current.calls_accept_incoming;
        self.with_calls(ctx, |calls, by| {
            calls.accept_incoming = accept;
            calls.tick(by, NetTime::now());
        });
        let Some(session) = self.calls.current() else { return };
        let Some(room) = self.calls.media.as_ref().filter(|_| session.self_in_voice && !self.calls.joining && !self.rooms.joining()) else { return };
        // Saiu da voz da chamada por outro caminho (o botão da voz, trocou de canal): é desligar.
        if room.voice_channel().is_none_or(|channel| !channels::same_name(Some(&channel), Some(&session.channel()))) {
            return self.hang_up(ctx);
        }
        let others: HashSet<Uuid> = self.call_members().into_iter().filter(|member| !member.me).map(|member| member.id).collect();
        self.with_calls(ctx, |calls, _| calls.voice_members(&others, NetTime::now()));
    }

    /// Quem está na voz do canal da chamada.
    fn call_members(&self) -> Vec<VoiceState> {
        let Some(row) = self.rooms.call_server().voice_channels().iter().find(|row| row.current) else { return Vec::new() };
        row.members.clone()
    }

    // ───────────────────────── A janela da chamada ─────────────────────────

    fn call_view(&self, session: &CallSession) -> CallWindow {
        let room = session.kind == CallKind::Room;
        let mut people = Vec::new();
        let ringing = matches!(session.state(), CallState::Calling | CallState::Ringing);
        if room || !ringing {
            self.call_people(session, &mut people);
        }
        let initial = if room { session.title.clone().unwrap_or_else(|| "S".into()) } else { session.peer_name.clone() };
        CallWindow {
            title: match session.title.as_deref().filter(|title| !title.is_empty()) {
                _ if !room => session.peer_name.clone(),
                Some(title) => format!("Sala privada: {title}"),
                None => "Sala privada de voz".into(),
            },
            state: state_text(session),
            initial,
            person: session.peer.to_string(),
            palette: avatar::palette_index(&session.peer.to_bytes_le()),
            people,
            mode: match session.machine.direction() {
                CallDirection::Incoming if session.state() == CallState::Ringing => Mode::Incoming { silenced: self.calls.silenced },
                _ if ringing => Mode::Outgoing,
                _ => Mode::Live { muted: self.rooms.microphone_off(), room, host: session.is_host },
            },
        }
    }

    fn call_people(&self, session: &CallSession, people: &mut Vec<call_window::Person>) {
        let mut add = |id: Uuid, name: &str, state: &str, me: bool, can_remove: bool| {
            people.push(call_window::Person {
                id: if me { ME.to_owned() } else { id.to_string() },
                name: name.to_owned(),
                palette: avatar::palette_index(&id.to_bytes_le()),
                state: state.to_owned(),
                speaking: false,
                muted: me && self.rooms.microphone_off(),
                can_remove,
            });
        };
        let me = self.rooms.self_id();
        let members = if session.self_in_voice { self.call_members() } else { Vec::new() };
        let inside: HashSet<Uuid> = members.iter().map(|member| member.id).collect();
        if !members.iter().any(|member| member.me) {
            add(me, "Você", "Entrando…", true, false);
        }
        for member in &members {
            let name = if member.me { "Você" } else { &member.name };
            add(member.id, name, "Na chamada", member.me, session.is_host && session.kind == CallKind::Room && !member.me);
        }
        if session.kind == CallKind::Direct && !inside.contains(&session.peer) {
            let out = matches!(session.state(), CallState::Connected | CallState::Reconnecting);
            add(session.peer, &session.peer_name, if out { "Fora da sala" } else { "Chamando…" }, false, false);
        }
        for person in session.participants.iter().filter(|person| !inside.contains(&person.id)) {
            let state = match person.state {
                CallParticipantState::Invited => "Convite enviado",
                CallParticipantState::Ringing => "Tocando…",
                CallParticipantState::Joined => "Entrando…",
                CallParticipantState::Declined => "Recusou",
                CallParticipantState::Busy => "Ocupado(a)",
                CallParticipantState::NoAnswer => "Não atendeu",
                CallParticipantState::Left | CallParticipantState::Removed => continue,
            };
            add(person.id, &person.name, state, false, person.is_active());
        }
        for member in members {
            let id = if member.me { ME.to_owned() } else { member.id.to_string() };
            if let Some(row) = people.iter_mut().find(|row| row.id == id) {
                row.speaking = member.speaking;
                row.muted = member.muted || member.deafened;
            }
        }
    }

    /// A janela no canto da tela: aparece quando alguém liga, durante a chamada e alguns segundos depois do fim.
    pub(super) fn show_call_window(&mut self, ctx: &Context) {
        let view = match self.calls.current() {
            Some(session) => self.call_view(session),
            None => match &self.calls.ended {
                Some((view, _)) => view.clone(),
                None => return,
            },
        };
        let screen = match self.platform.screen() {
            Some((width, ..)) => width as f32 / ctx.pixels_per_point(),
            None => ctx.input(|i| i.viewport().monitor_size).map_or(1280.0, |size| size.x),
        };
        let size = vec2(call_window::WIDTH, self.calls.height);
        let builder = ViewportBuilder::default()
            .with_title(crate::i18n::tr("Chamada · ScreenFlow").into_owned())
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_taskbar(false)
            .with_active(false)
            .with_always_on_top()
            .with_position(pos2(screen - call_window::WIDTH - 8.0, 8.0))
            .with_inner_size(size);
        let (theme, gradients) = (&self.shell.theme, &mut self.calls.gradients);
        let (mut actions, mut height) = (Vec::new(), size.y);
        ctx.show_viewport_immediate(ViewportId::from_hash_of("chamada"), builder, |ui, _| {
            height = call_window::show(ui, theme, gradients, &view, &mut actions);
        });
        if (height - self.calls.height).abs() > 0.5 {
            self.calls.height = height;
            ctx.request_repaint();
        }
        for action in actions {
            self.call_window_action(ctx, action);
        }
    }

    fn call_window_action(&mut self, ctx: &Context, action: CallWindowAction) {
        match action {
            CallWindowAction::Accept => {
                self.with_calls(ctx, |calls, by| calls.accept(by, NetTime::now()));
            }
            CallWindowAction::Decline => {
                self.with_calls(ctx, |calls, by| calls.decline(by, NetTime::now()));
            }
            CallWindowAction::Silence => {
                self.calls.silenced = true;
                self.calls.next_ring = None;
            }
            CallWindowAction::HangUp => self.hang_up(ctx),
            CallWindowAction::ToggleMute => self.rooms.toggle_microphone(&mut self.store),
            CallWindowAction::Open => {
                self.show_window(ctx);
                self.open_call(ctx);
            }
            CallWindowAction::Remove(id) => {
                if let Ok(peer) = id.parse() {
                    self.with_calls(ctx, |calls, by| calls.remove(by, peer, NetTime::now()));
                }
            }
            CallWindowAction::Invite => self.invite_menu(ctx),
        }
    }

    /// Os amigos online que ainda não estão na sala. O menu abre na janela principal.
    fn invite_menu(&mut self, ctx: &Context) {
        let Some(session) = self.calls.current() else { return };
        let inside: HashSet<Uuid> = session.participants.iter().filter(|person| person.is_active()).map(|person| person.id).collect();
        let friends: Vec<(Uuid, String)> = self
            .rooms
            .servers()
            .flat_map(|server| server.people())
            .filter(|person| self.direct.is_friend(person.id) && !inside.contains(&person.id))
            .map(|person| (person.id, person.name.clone()))
            .collect();
        let mut menu = MenuRows::default();
        let mut seen = HashSet::new();
        for (id, name) in friends.into_iter().filter(|(id, _)| seen.insert(*id)) {
            menu.item(name, "", move |app, ctx| app.invite(ctx, id));
        }
        if seen.is_empty() {
            menu.note("Nenhum amigo online para convidar agora");
        }
        self.show_window(ctx);
        self.open_menu(ctx, menu);
    }
}
