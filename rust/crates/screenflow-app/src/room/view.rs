//! Do que as salas sabem para o que a janela mostra: a coluna dos servidores, os canais, a conversa, as pessoas e o seu
//! cartão. Roda quando algo mudou, não a cada quadro, e não mexe no que é da tela (o texto sendo escrito, as listas
//! recolhidas, a rolagem de quem está lendo mais acima).

use super::rows::{self, Clock, SelfState};
use super::server::Server;
use super::service::RoomService;
use super::social;
use super::spaces::network_label;
use crate::model::{Blocked, Card, ChatView, Me, MemberRow, Model, RailServer, ServerView, StageSelf, StageSpot, TextChannel, VoiceChannel, VoiceDock};
use screenflow_room::net_time::NetTime;
use screenflow_room::control::ChatActivity;
use screenflow_room::mentions;
use screenflow_room::presence::{ChannelNotifyMode, channel_notifications};
use screenflow_room::typing::TypingTracker;
use screenflow_room::spaces::SpaceKeySource;
use screenflow_room::status;
use screenflow_protocol::control::StreamMode;
use screenflow_settings::settings::AppSettings;

/// O id da sala da rede na coluna dos servidores.
pub const NETWORK_ROOM: &str = "rede";

/// Passa para a janela o que as salas sabem agora.
pub fn fill(rooms: &RoomService, settings: &AppSettings, clock: &Clock, model: &mut Model) {
    let server = rooms.active();
    model.me = me(rooms, settings);
    (model.me.live, model.chat.live) = (rooms.on_air().live, rooms.on_air().live);
    // A sala da rede só aparece enquanto não há nenhum servidor.
    model.servers = if rooms.spaces().is_empty() {
        vec![rail_server(server, true)]
    } else {
        rooms.spaces().iter().map(|space| rail_server(space, space.id() == server.id())).collect()
    };
    channels(server, &mut model.server);
    model.voice = voice_dock(rooms).map(|dock| VoiceDock { noise: settings.voice_noise_suppression, camera_live: dock.camera_live || (dock.screen_live && settings.camera_with_screen), ..dock });
    model.call.channel = call_channel(rooms);
    model.call.stage = stage(rooms);
    conversation(rooms, settings, clock, &mut model.chat);
    model.chat.vps = rooms.server_link();
}

/// O seu cartão: embaixo do nome, o que você escreveu no status ou, sem nada escrito, o status.
fn me(rooms: &RoomService, settings: &AppSettings) -> Me {
    let custom = status::clean_custom(settings.custom_status.as_deref());
    Me {
        name: settings.device_name.clone(),
        palette: rows::palette(rooms.self_id()),
        status: rows::dot(rooms.status()),
        status_text: if custom.is_empty() { rooms.status().label().into() } else { custom },
        muted: rooms.microphone_off(),
        deafened: rooms.deafened(),
        live: false,
    }
}

/// O id de um servidor na coluna.
pub fn rail_id(server: &Server) -> String {
    server.id().map_or_else(|| NETWORK_ROOM.to_owned(), |id| id.to_string())
}

fn label_of(server: &Server) -> String {
    if server.on_screenflow_server() {
        return "SERVIDOR".into();
    }
    server.space().map(|space| network_label(space.info.adapter.as_deref()).to_owned()).unwrap_or_default()
}

fn rail_server(server: &Server, selected: bool) -> RailServer {
    let (connection, unread, in_voice) = (server.connection(), server.unread(), server.in_voice());
    let space = server.space();
    let chosen = space.is_some_and(|space| space.info.adapter.as_deref().is_some_and(|name| name != "*" && name != screenflow_net::local_networks::RELAY_ONLY));
    let status = rows::connection_text(connection, server.online_count(), chosen);
    RailServer {
        id: rail_id(server),
        name: server.title().to_owned(),
        color: space.map_or(0, |space| space.rules.profile.as_ref().map_or(space.info.color, |profile| profile.color)),
        network_room: space.is_none(),
        network_label: label_of(server),
        unread,
        selected,
        in_voice,
        connection,
        hint: rows::rail_hint(server.title(), &status, in_voice, unread),
        calls: server
            .voice_channels()
            .iter()
            .filter(|row| !row.members.is_empty())
            .map(|row| (server.display_name(&row.channel), row.members.iter().map(|member| member.row("")).collect()))
            .collect(),
        live: server.people().iter().filter(|person| person.live || person.party).map(|person| (person.id.to_string(), person.name.clone(), rows::palette(person.id))).collect(),
        online: server.online_count(),
    }
}

fn channels(server: &Server, view: &mut ServerView) {
    let via_server = server.via_server();
    view.name = server.title().to_owned();
    view.network_label = label_of(server);
    view.text = server
        .text_channels()
        .map(|row| TextChannel {
            id: row.channel.key(),
            name: server.display_name(&row.channel),
            topic: rows::topic(&row.channel, &row.source, via_server),
            unread: row.unread,
            selected: server.is_current(row),
            announcements: rows::is_announcements(&server.display_name(&row.channel)),
            notify_badge: match row.notify {
                ChannelNotifyMode::All => "",
                ChannelNotifyMode::MentionsOnly => "@",
                ChannelNotifyMode::Muted => "🔕",
            }
            .into(),
        })
        .collect();
    view.voice = server
        .voice_channels()
        .iter()
        .map(|row| VoiceChannel {
            id: row.channel.key(),
            name: server.display_name(&row.channel),
            members: row.members.iter().map(|member| member.row("")).collect(),
            current: row.current,
            time_text: String::new(),
            hint: rows::voice_hint(&server.display_name(&row.channel), row.current, row.members.len(), &row.source),
        })
        .collect();
}

/// O canal de voz em que você está, com quem está nele (de qualquer servidor, e não só do aberto).
fn call_channel(rooms: &RoomService) -> Option<VoiceChannel> {
    let server = rooms.voice_server()?;
    let row = server.voice_channels().iter().find(|row| row.current)?;
    let on_stage = server.on_stage();
    let members = row.members.iter().map(|member| {
        let mut shown = member.row("");
        let on_air = rooms.on_air();
        if member.me && on_air.live {
            shown.party = on_air.mode == StreamMode::AudioOnly;
            shown.live = !shown.party;
            shown.preview = on_air.preview.as_ref().map(|preview| preview.id.clone());
        }
        if let Some(room) = server.room().filter(|_| on_stage) {
            let (heard, floor) = (room.can_be_heard(member.id), room.has_stage_floor(member.id));
            shown.stage = Some(if heard && !member.muted && !member.deafened {
                StageSpot::Speaking
            } else if room.stage_hands().contains(&member.id) {
                StageSpot::Hand
            } else {
                StageSpot::Listening
            });
            shown.floor = (!member.me && room.can_give_stage_floor() && (floor || !heard)).then_some(floor);
        }
        shown
    });
    let mut name = rooms.voice_name()?;
    if server.is_space() {
        name = format!("{name} · {}", server.title());
    }
    Some(VoiceChannel { id: row.channel.key(), name, members: members.collect(), current: true, ..Default::default() })
}

fn stage(rooms: &RoomService) -> Option<StageSelf> {
    let server = rooms.voice_server().filter(|server| server.on_stage())?;
    let room = server.room()?;
    let can_speak = room.can_be_heard(rooms.self_id());
    Some(StageSelf { can_speak, can_ask: !can_speak && server.is_space(), hand: room.hand_raised() })
}

fn voice_dock(rooms: &RoomService) -> Option<VoiceDock> {
    let server = rooms.voice_server()?;
    if rooms.joining() {
        let text = format!("{} · {}", server.voice_name(server.suggested_voice_channel()), server.title());
        return Some(VoiceDock { connecting: true, text, ..Default::default() });
    }
    let channel = rooms.voice_name()?;
    let on_air = rooms.on_air();
    let live = |mode| on_air.live && on_air.mode == mode;
    Some(VoiceDock {
        text: format!("{channel} · {}", server.title()),
        ping: server.voice_ping(),
        screen_live: live(StreamMode::Screen),
        camera_live: live(StreamMode::Camera),
        party_live: live(StreamMode::AudioOnly),
        ..Default::default()
    })
}

/// O canal aberto e, à direita, quem está na sala.
fn conversation(rooms: &RoomService, settings: &AppSettings, clock: &Clock, chat: &mut ChatView) {
    let (server, me) = (rooms.active(), rooms.self_id());
    let row = server.current();
    let name = server.display_name(&row.channel);
    let nowhere = server.has_no_text_channel();
    chat.topic = if nowhere { String::new() } else { rows::topic(&row.channel, &row.source, server.via_server()) };
    chat.show_messages(
        format!("{}/{}", rail_id(server), row.channel.key()),
        rows::message_rows(row.talk.messages(), me, &settings.device_name, clock),
    );
    if let Some(rules) = server.rules() {
        for (row, message) in chat.messages.iter_mut().zip(row.talk.messages()) {
            if let Some((color, tag)) = rows::role_of(rules, message.author_id) {
                (row.name_color, row.role_tag) = (Some(color), tag);
            }
        }
    }
    social::decorate(server, rooms.pins(), clock.now_ms, &mut chat.messages, row.talk.messages());
    let channel = (!row.channel.is_default()).then_some(row.channel.name.as_str());
    chat.typing = server.room().map(|room| room.typing(channel)).filter(|typing| !typing.is_empty()).map(|typing| {
        let recording = typing.iter().any(|(_, _, activity)| *activity == ChatActivity::Recording);
        (TypingTracker::describe(&typing), recording)
    });
    chat.restriction = social::restriction(server, me, clock.now_ms);
    chat.polls = super::polls::cards(server, me, clock.now_ms);
    chat.emojis = social::emojis(server);
    chat.names = server.people().iter().map(|person| person.name.clone()).chain([mentions::EVERYONE.to_owned()]).filter(|name| !name.is_empty()).collect();
    chat.space = server.is_space();
    chat.silent = row.notify == ChannelNotifyMode::Muted;
    chat.notify_tip = format!("Avisos deste canal: {}", channel_notifications::label(row.notify));
    chat.empty = Some(if nowhere {
        Card {
            title: "Este servidor ainda não tem canal de texto".into(),
            text: "Crie um canal de texto no botão + ao lado de \"Canais de texto\" na lista da esquerda. As conversas do servidor acontecem nos canais que você criar.".into(),
        }
    } else {
        let (title, text) = rows::empty_channel(&name, server.is_space());
        Card { title, text: text.into() }
    });
    chat.closed = nowhere.then(|| "Crie um canal de texto para conversar".into());
    chat.title = if nowhere { "Sem canal de texto".into() } else { name };
    chat.blocked = blocked(server, settings);
    // Num canal criado, quem está numa versão antiga não vê (eles só têm o #geral).
    chat.hint = old_version_hint(if row.channel.is_default() || server.is_space() { 0 } else { server.old_version_count() });
    let on_air = rooms.on_air();
    let state = SelfState { status: rooms.status(), voice: server.voice_channel().map(|channel| server.voice_name(&channel)), muted: rooms.microphone_off(), deafened: rooms.deafened(), live_summary: on_air.live.then(|| on_air.summary.clone()), watching: on_air.watching };
    let mine = MemberRow {
        id: me.to_string(),
        name: settings.device_name.clone(),
        palette: rows::palette(me),
        status: rows::dot(rooms.status()),
        subtitle: state.text(),
        ..Default::default()
    };
    chat.activity = rows::activity(server.people());
    chat.groups = match server.space() {
        Some(space) => {
            let known = super::space::lock(&space.members).all();
            rows::space_members(mine, server.people(), &space.rules, &known, NetTime::now().to_unix_ms())
        }
        None => rows::network_members(mine, server.people()),
    };
}

/// O cartão no lugar de um servidor que não está funcionando.
fn blocked(server: &Server, settings: &AppSettings) -> Option<Blocked> {
    let error = server.error()?;
    let Some(space) = server.space() else {
        let text = format!(
            "{error} Feche o programa que está usando a porta UDP {} (ou mude a porta de descoberta em Configurações) e abra o ScreenFlow de novo.",
            settings.discovery_port
        );
        return Some(Blocked { card: Card { title: "A sala da rede está desligada".into(), text }, ..Default::default() });
    };
    let name = server.title();
    if !space.info.connected {
        let text = "Desconectado, você não aparece para ninguém do servidor e não recebe nada dele. A conversa guardada neste PC continua aqui para quando conectar de novo.";
        return Some(Blocked { card: Card { title: format!("{name} está desconectado"), text: text.into() }, connect: true, edit: Some("Editar o servidor"), remove: true });
    }
    if space.info.secret.is_none() {
        let start = "A chave do servidor fica protegida pela sua conta do Windows e não abriu aqui (outra conta ou outro PC).";
        let network = space.info.key_source == SpaceKeySource::Network;
        let text = if network { format!("{start} Digite a senha da rede de novo para abrir.") } else { format!("{start} Cole o convite do servidor de novo para abrir.") };
        let edit = if network { "Digitar a senha de novo" } else { "Colar o convite de novo" };
        return Some(Blocked { card: Card { title: format!("A chave de {name} não abriu neste PC"), text }, connect: false, edit: Some(edit), remove: true });
    }
    Some(Blocked { card: Card { title: format!("{name} não abriu"), text: error }, connect: false, edit: Some("Editar o servidor"), remove: true })
}

fn old_version_hint(people: usize) -> String {
    match people {
        0 => String::new(),
        1 => "1 pessoa está numa versão antiga do ScreenFlow e só vê o #geral".into(),
        n => format!("{n} pessoas estão numa versão antiga do ScreenFlow e só veem o #geral"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::service::{Network, RoomSetup};
    use super::super::testing::{Pc, meet, until};
    use super::*;
    use crate::model::Connection;
    use screenflow_media::sticker_library::StickerLibrary;
    use screenflow_room::channels::RoomChannelKind;
    use screenflow_settings::settings::SettingsStore;
    use std::sync::Arc;

    fn show(pc: &Pc, model: &mut Model) {
        fill(&pc.service, &pc.store.current, &Clock::local(), model);
    }

    #[test]
    fn the_window_shows_who_is_there_and_what_was_said() {
        let (mut ana, mut bia) = (Pc::open("Ana", |_| {}), Pc::open("Bia", |s| s.custom_status = Some("de férias".into())));
        let mut model = Model::default();
        show(&ana, &mut model);
        assert_eq!((model.me.name.as_str(), model.me.status_text.as_str()), ("Ana", "Disponível"));
        let rail = &model.servers[0];
        assert_eq!((rail.id.as_str(), rail.connection), (NETWORK_ROOM, Connection::Searching));
        assert_eq!(rail.hint, "Sala da rede · Só você por enquanto (procurando quem está na rede)");
        assert_eq!(model.chat.empty.as_ref().unwrap().title, "Ninguém escreveu nada ainda");
        assert!(model.chat.blocked.is_none() && model.voice.is_none());
        assert_eq!(model.chat.groups[0].title, "ONLINE — 1");
        assert_eq!(model.server.voice[0].hint, "Entrar no canal Geral");

        meet(&mut ana, &mut bia);
        ana.front = false;
        bia.server().send("oi, @Ana", None, None).unwrap();
        until("a mensagem", &mut ana, &mut bia, |a, _| !a.texts().is_empty());
        // O que é da tela continua como estava.
        model.chat.composer = "escrevendo…".into();
        model.server.text_collapsed = true;
        model.chat.follow = crate::model::Follow { at_end: false, jump: false, fresh: false };
        show(&ana, &mut model);
        assert_eq!((model.chat.composer.as_str(), model.server.text_collapsed), ("escrevendo…", true));
        assert!(model.chat.follow.fresh, "quem lia mais acima ganha o botão das mensagens novas");
        let message = &model.chat.messages[0];
        assert_eq!((message.author.as_str(), message.body.as_str(), message.mentions_me), ("Bia", "oi, @Ana", true));
        assert_eq!((model.servers[0].connection, model.servers[0].unread, model.server.text[0].unread), (Connection::Online, 1, 1));
        assert_eq!(model.servers[0].hint, "Sala da rede · 2 online · 1 mensagem nova");
        let people: Vec<_> = model.chat.groups[0].members.iter().map(|m| (m.name.as_str(), m.subtitle.as_str())).collect();
        assert_eq!(people, [("Ana", "Disponível"), ("Bia", "de férias")]);
    }

    #[test]
    fn each_channel_has_its_own_title_talk_and_warnings() {
        let mut ana = Pc::open("Ana", |s| s.my_channels = vec![screenflow_room::channels::RoomChannel::new(RoomChannelKind::Text, "avisos")]);
        let mut model = Model::default();
        ana.service.active_mut().select_text(&mut ana.store, Some("avisos"), true);
        ana.service.active_mut().set_channel_notify(&mut ana.store, "geral", ChannelNotifyMode::Muted);
        ana.service.active_mut().set_channel_notify(&mut ana.store, "avisos", ChannelNotifyMode::MentionsOnly);
        show(&ana, &mut model);
        assert_eq!((model.chat.title.as_str(), model.chat.empty.as_ref().unwrap().title.as_str()), ("avisos", "Este é o começo do #avisos"));
        assert!(model.chat.topic.starts_with("Canal criado por você."));
        let rows: Vec<_> = model.server.text.iter().map(|c| (c.name.as_str(), c.selected, c.announcements, c.notify_badge.as_str())).collect();
        assert_eq!(rows, [("geral", false, false, "🔕"), ("avisos", true, true, "@")]);
        assert_eq!((old_version_hint(0).as_str(), old_version_hint(1).as_str()), ("", "1 pessoa está numa versão antiga do ScreenFlow e só vê o #geral"));
        assert_eq!(old_version_hint(2), "2 pessoas estão numa versão antiga do ScreenFlow e só veem o #geral");
    }

    #[test]
    fn a_room_that_did_not_open_explains_itself() {
        let folder = std::env::temp_dir().join(format!("screenflow-tela-{}", std::process::id()));
        let mut store = SettingsStore::open(&folder.join("settings.json"));
        let setup = RoomSetup {
            network: Network::Off,
            version: "2.0.0".into(),
            data: folder.clone(),
            stickers: Arc::new(StickerLibrary::new(folder.join("figurinhas"))),
            identity_key: None,
            routes: Default::default(),
            speaker: None,
            microphone: None,
            wake: Arc::new(|| {}),
        };
        let rooms = RoomService::new(setup, &mut store);
        let mut model = Model::default();
        fill(&rooms, &store.current, &Clock::local(), &mut model);
        let blocked = model.chat.blocked.as_ref().unwrap();
        assert_eq!(blocked.card.title, "A sala da rede está desligada");
        assert!(blocked.card.text.starts_with("A sala da rede ainda não abriu. Feche o programa que está usando a porta UDP 47802"), "{}", blocked.card.text);
        assert_eq!(model.servers[0].connection, Connection::Failed);
        assert!(model.is_blocked());
        model.showing_direct = true;
        assert!(!model.is_blocked(), "o Início não depende do servidor aberto");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
