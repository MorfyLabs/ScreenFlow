//! Do que as salas sabem para o que a janela mostra: a coluna dos servidores, os canais, a conversa, as pessoas e o seu
//! cartão. Roda quando algo mudou, não a cada quadro, e não mexe no que é da tela (o texto sendo escrito, as listas
//! recolhidas, a rolagem de quem está lendo mais acima).

use super::rows::{self, Clock, SelfState};
use super::server::Server;
use super::service::RoomService;
use crate::model::{Card, ChatView, Me, MemberRow, Model, RailServer, ServerView, TextChannel, VoiceChannel, VoiceDock};
use screenflow_room::presence::ChannelNotifyMode;
use screenflow_room::status;
use screenflow_protocol::control::StreamMode;
use screenflow_settings::settings::AppSettings;

/// O id da sala da rede na coluna dos servidores.
pub const NETWORK_ROOM: &str = "rede";
/// O nome da sala da rede.
pub const NETWORK_ROOM_NAME: &str = "Sala da rede";

/// Passa para a janela o que as salas sabem agora.
pub fn fill(rooms: &RoomService, settings: &AppSettings, clock: &Clock, model: &mut Model) {
    let server = rooms.active();
    model.me = me(rooms, settings);
    model.servers = vec![rail_server(server)];
    channels(server, &mut model.server);
    model.voice = voice_dock(rooms);
    conversation(rooms, settings, clock, &mut model.chat);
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
    }
}

fn rail_server(server: &Server) -> RailServer {
    let (connection, unread, in_voice) = (server.connection(), server.unread(), server.in_voice());
    let status = rows::connection_text(connection, server.online_count(), false);
    RailServer {
        id: NETWORK_ROOM.into(),
        name: NETWORK_ROOM_NAME.into(),
        network_room: true,
        unread,
        selected: true,
        in_voice,
        connection,
        hint: rows::rail_hint(NETWORK_ROOM_NAME, &status, in_voice, unread),
        ..Default::default()
    }
}

fn channels(server: &Server, view: &mut ServerView) {
    let via_server = server.via_server();
    view.name = NETWORK_ROOM_NAME.into();
    view.text = server
        .text_channels()
        .map(|row| TextChannel {
            id: row.channel.key(),
            name: row.channel.name.clone(),
            topic: rows::topic(&row.channel, &row.source, via_server),
            unread: row.unread,
            selected: server.is_current(row),
            announcements: rows::is_announcements(&row.channel.name),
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
            name: row.channel.name.clone(),
            members: row.members.iter().map(|member| member.row("")).collect(),
            current: row.current,
            time_text: String::new(),
            hint: rows::voice_hint(&row.channel.name, row.current, row.members.len(), &row.source),
        })
        .collect();
}

fn voice_dock(rooms: &RoomService) -> Option<VoiceDock> {
    let server = rooms.active();
    if rooms.joining() {
        let text = format!("{} · {NETWORK_ROOM_NAME}", server.suggested_voice_channel());
        return Some(VoiceDock { connecting: true, text, ..Default::default() });
    }
    let channel = server.voice_channel()?;
    let on_air = rooms.on_air();
    let live = |mode| on_air.live && on_air.mode == mode;
    Some(VoiceDock {
        text: format!("{channel} · {NETWORK_ROOM_NAME}"),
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
    let name = &row.channel.name;
    chat.title = name.clone();
    chat.topic = rows::topic(&row.channel, &row.source, server.via_server());
    chat.show_messages(
        format!("{NETWORK_ROOM}/{}", row.channel.key()),
        rows::message_rows(row.talk.messages(), me, &settings.device_name, clock),
    );
    let (title, text) = rows::empty_channel(name, false);
    chat.empty = Some(Card { title, text: text.into() });
    chat.blocked = server.error().map(|error| Card {
        title: "A sala da rede está desligada".into(),
        text: format!(
            "{error} Feche o programa que está usando a porta UDP {} (ou mude a porta de descoberta em Configurações) e abra o ScreenFlow de novo.",
            settings.discovery_port
        ),
    });
    // Num canal criado, quem está numa versão antiga não vê (eles só têm o #geral).
    chat.hint = old_version_hint(if row.channel.is_default() { 0 } else { server.old_version_count() });
    let on_air = rooms.on_air();
    let state = SelfState { status: rooms.status(), voice: server.voice_channel(), muted: rooms.microphone_off(), deafened: rooms.deafened(), live_summary: on_air.live.then(|| on_air.summary.clone()), watching: on_air.watching };
    let mine = MemberRow {
        id: me.to_string(),
        name: settings.device_name.clone(),
        palette: rows::palette(me),
        status: rows::dot(rooms.status()),
        subtitle: state.text(),
        ..Default::default()
    };
    chat.activity = rows::activity(server.people());
    chat.groups = rows::network_members(mine, server.people());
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
        assert_eq!(blocked.title, "A sala da rede está desligada");
        assert!(blocked.text.starts_with("A sala da rede ainda não abriu. Feche o programa que está usando a porta UDP 47802"), "{}", blocked.text);
        assert_eq!(model.servers[0].connection, Connection::Failed);
        assert!(model.is_blocked());
        model.showing_direct = true;
        assert!(!model.is_blocked(), "o Início não depende do servidor aberto");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
