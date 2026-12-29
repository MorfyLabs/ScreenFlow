//! Dados de demonstração (como `DemoData.cs`): servidores, conversas e você, para as fotos das telas e os testes.

use crate::model::{
    Activity, ChatView, Connection, Delivery, DirectPerson, DirectRow, FriendRow, FriendState, Home, HomeSection, Me, MemberGroup, MemberRow, Message, Model, RailServer, ServerView, StreamRow, Suggestion, TextChannel, VoiceChannel,
    VoiceDock, VoiceMember,
};
use crate::ui::avatar::Status;

pub fn model() -> Model {
    let server = |id: &str, name: &str, color: i32, label: &str, unread: u32, connection: Connection| RailServer {
        id: id.into(),
        name: name.into(),
        color,
        network_label: label.into(),
        unread,
        connection,
        hint: name.into(),
        ..Default::default()
    };
    let direct = |id: &str, name: &str, palette: usize, online: bool, status: &str, unread: u32| DirectRow {
        id: id.into(),
        name: name.into(),
        palette,
        online,
        status_text: status.into(),
        unread,
        ..Default::default()
    };
    Model {
        direct_empty: String::new(),
        version: "v2.0.0".into(),
        page: None,
        call: Default::default(),
        watch: Default::default(),
        me: Me { name: "Gamer do Sofá".into(), palette: 1, status: Status::Online, status_text: "Disponível".into(), ..Default::default() },
        servers: vec![
            server("s1", "Noite de Jogos", 1, "RADMIN", 3, Connection::Online),
            server("s2", "Clube do Filme", 4, "TAILSCALE", 0, Connection::Online),
            server("s3", "Família", 3, "", 0, Connection::Searching),
            server("s4", "Trabalho remoto", 2, "", 0, Connection::Disconnected),
        ],
        direct: vec![
            direct("d1", "Ana", 0, true, "Em voz · Noite de Jogos", 2),
            direct("d2", "Bruno", 2, true, "Jogando Minecraft", 0),
            direct("d3", "Carla", 5, false, "", 0),
        ],
        direct_unread: 2,
        showing_direct: true,
        home_section: HomeSection::Friends,
        direct_search: String::new(),
        notifications_unread: 4,
        home: home(),
        server: server_view(),
        voice: None,
        chat: chat(),
        settings: Default::default(),
        direct_chat: ChatView::default(),
        stickers: Default::default(),
        notices: Default::default(),
        quick_mixer: Default::default(),
        device_menu: Default::default(),
        columns: Default::default(),
    }
}

/// O canal #geral da sala da rede, como na foto "chat da rede" da 1.8.5.
pub fn chat() -> ChatView {
    let message = |id: &str, author: &str, palette: usize, time: &str, body: &str, header: bool| Message {
        id: id.into(),
        author: author.into(),
        palette,
        time_text: time.into(),
        body: body.into(),
        show_header: header,
        ..Default::default()
    };
    let mut first = message("m1", "Ana Lu", 0, "20:02", "Boa noite, gente! Vou abrir a transmissão do jogo daqui a pouco", true);
    first.day_text = "18 de dezembro de 2026".into();
    let mut mine = message("m4", "PC da Sala", 1, "20:05", "Tô entrando. Ana, liga a câmera junto com a tela?", true);
    mine.mine = true;
    let mut picture = message("m7", "Ana Lu", 0, "20:06", "O fundo que eu fiz pra live de hoje", false);
    picture.image = Some((340.0, 191.0));
    let member = |id: &str, name: &str, palette: usize, subtitle: &str| MemberRow {
        id: id.into(),
        name: name.into(),
        palette,
        subtitle: subtitle.into(),
        can_message: true,
        ..Default::default()
    };
    let mut ana = member("ana", "Ana Lu", 0, "Ao vivo · tela, câmera e áudio");
    ana.subtitle_accent = true;
    ChatView {
        title: "geral".into(),
        topic: "Conversa de todo mundo da rede. Quem ainda está numa versão antiga também lê o que for escrito aqui.".into(),
        messages: vec![
            first,
            message("m2", "Bruno", 2, "20:03", "bora! entra na voz que fica mais fácil", true),
            message("m3", "Bruno", 2, "20:03", "o som tá saindo bem aqui", false),
            mine,
            message("m6", "Ana Lu", 0, "20:06", "Liguei! Agora vai tela, câmera e áudio ao mesmo tempo 🎮", true),
            picture,
            message("m8", "Carla-PC", 5, "20:07", "Já estou assistindo, ficou ótimo", true),
        ],
        activity: Some(Activity { id: "ana".into(), name: "Ana Lu".into(), text: "Transmitindo agora".into(), button: "Assistir".into(), ..Default::default() }),
        groups: vec![MemberGroup {
            title: "ONLINE — 5".into(),
            members: vec![
                member("sala", "PC da Sala", 1, "Em voz · Geral"),
                ana,
                member("bruno", "Bruno", 2, "Online · na voz: Geral"),
                member("carla", "Carla-PC", 5, "Assistindo Ana Lu · na voz: Geral, mudo"),
                member("diego", "Diego", 3, "Online · na voz: Valorant"),
            ],
        }],
        ..Default::default()
    }
}

/// A mensagem direta com `row`, como na foto "mensagens diretas" da 1.8.5.
pub fn direct_chat(row: &DirectRow, me: &Me) -> ChatView {
    let message = |id: &str, mine: bool, time: &str, body: &str, header: bool| Message {
        id: id.into(),
        author: if mine { me.name.clone() } else { row.name.clone() },
        palette: if mine { me.palette } else { row.palette },
        mine,
        time_text: time.into(),
        body: body.into(),
        show_header: header,
        ..Default::default()
    };
    let mut first = message("dm1", false, "20:41", "Ei, você vai transmitir a ranqueada hoje?", true);
    first.day_text = "18 de dezembro de 2026".into();
    let mut last = message("dm6", true, "20:47", "Só um minuto que já te passo", false);
    last.delivery = Some(Delivery::Sent);
    ChatView {
        title: row.name.clone(),
        messages: vec![
            first,
            message("dm2", true, "20:43", "Vou sim, lá pelas 21h. Quer entrar na voz junto?", true),
            message("dm3", false, "20:44", "Bora! Me chama quando abrir 🎮", true),
            message("dm4", false, "20:44", "E me passa aquela config do OBS depois", false),
            message("dm5", true, "20:47", "Fechado, mando aqui mesmo", true),
            last,
        ],
        direct: Some(DirectPerson {
            id: row.id.clone(),
            name: row.name.clone(),
            palette: row.palette,
            online: row.online,
            status_text: if row.online { row.status_text.clone() } else { "Offline · a mensagem vai quando ela aparecer".into() },
            has_key: true,
            safety_code: "48213 09377 55120 77301".into(),
        }),
        ..Default::default()
    }
}

/// A sala da rede aberta, como na foto "chat da rede" da 1.8.5: três canais de texto e dois de voz.
pub fn server_view() -> ServerView {
    let text = |id: &str, name: &str, unread: u32, selected: bool| TextChannel {
        id: id.into(),
        name: name.into(),
        topic: if id == "geral" { "Conversa de todo mundo da rede.".into() } else { String::new() },
        unread,
        selected,
        ..Default::default()
    };
    let member = |name: &str, palette: usize| VoiceMember { id: name.into(), name: name.into(), palette, ..Default::default() };
    let mut bruno = member("Bruno", 2);
    bruno.speaking = true;
    let mut carla = member("Carla-PC", 5);
    carla.muted = true;
    let mut sala = member("PC da Sala", 1);
    sala.live = true;
    ServerView {
        name: "Sala da rede".into(),
        network_label: String::new(),
        text: vec![text("geral", "geral", 0, true), text("campeonato", "campeonato", 0, false), text("musica", "música", 1, false)],
        voice: vec![
            VoiceChannel { id: "geral".into(), name: "Geral".into(), members: vec![bruno, carla, sala], current: true, time_text: "0:00:00".into(), hint: "Você está no canal Geral".into() },
            VoiceChannel { id: "valorant".into(), name: "Valorant".into(), members: vec![member("Diego", 3)], ..Default::default() },
            VoiceChannel { id: "musica".into(), name: "Música".into(), ..Default::default() },
        ],
        ..Default::default()
    }
}

/// A voz conectada no canal Geral da sala da rede.
pub fn voice_dock() -> VoiceDock {
    VoiceDock { text: "Geral · Sala da rede".into(), ping: Some(42.0), ..Default::default() }
}

/// Amigos, pedidos, transmissões e sugestões do Início.
pub fn home() -> Home {
    let friend = |id: &str, name: &str, palette: usize, online: bool, activity: &str| FriendRow {
        id: id.into(),
        name: name.into(),
        palette,
        online,
        activity: activity.into(),
        ..Default::default()
    };
    let mut ana = friend("d1", "Ana", 0, true, "Em voz · Noite de Jogos");
    ana.in_voice = true;
    ana.voice_mates = vec![("Ana".into(), 0), ("Bruno".into(), 2), ("Diego".into(), 4)];
    let mut bruno = friend("d2", "Bruno", 2, true, "Transmitindo Minecraft");
    bruno.live = true;
    bruno.action_text = "Assistir".into();
    bruno.network_label = "RADMIN".into();
    let mut duda = friend("f4", "Duda", 3, true, "Festa de música");
    duda.live = true;
    duda.party = true;
    duda.action_text = "Ouvir".into();
    let mut eva = friend("f5", "Eva", 4, false, "");
    eva.state = FriendState::Incoming;
    let mut fabio = friend("f6", "Fábio", 5, false, "");
    fabio.state = FriendState::Outgoing;
    Home {
        friends: vec![ana, bruno, friend("d3", "Carla", 5, false, ""), duda, eva, fabio],
        streams: vec![StreamRow {
            id: "d2".into(),
            name: "Bruno".into(),
            palette: 2,
            detail: "Minecraft · 1080p 60 fps".into(),
            action_text: "Assistir".into(),
            network_label: "RADMIN".into(),
            is_friend: true,
        }],
        suggestions: vec![Suggestion { id: "g1".into(), name: "Gabriel".into(), palette: 1, status_text: "Na Noite de Jogos".into() }],
        ..Default::default()
    }
}

/// As redes da demonstração (as da foto da 1.8.5): o Tailscale e o Radmin VPN ligados.
pub fn networks() -> Vec<screenflow_net::local_networks::LocalNetworkAddress> {
    use screenflow_net::local_networks::{LocalNetworkAddress, NetworkKind};
    use std::net::Ipv4Addr;
    vec![
        LocalNetworkAddress { adapter: "Tailscale".into(), address: Ipv4Addr::new(100, 101, 102, 103), kind: NetworkKind::Tailscale, is_up: true },
        LocalNetworkAddress { adapter: "Radmin VPN".into(), address: Ipv4Addr::new(26, 12, 34, 56), kind: NetworkKind::Radmin, is_up: true },
    ]
}

/// Avisos de exemplo para a foto da central de notificações (`now`: agora em ticks UTC).
pub fn notices(now: i64) -> Vec<screenflow_room::notifications::NotificationRecord> {
    use screenflow_room::notifications::{NotificationKind, NotificationRecord};
    const MINUTE: i64 = 60 * 10_000_000;
    let record = |id: &str, kind: NotificationKind, title: &str, body: &str, minutes: i64, read: bool| NotificationRecord {
        id: id.into(),
        kind,
        title: title.into(),
        body: body.into(),
        time: now - minutes * MINUTE,
        read,
        ..Default::default()
    };
    let mut control = record("controle:1", NotificationKind::REMOTE_CONTROL_REQUEST, "Carla-PC pediu para controlar este PC", "Clique para responder.", 0, false);
    control.critical = true;
    let mut direct = record("dm:ana", NotificationKind::DIRECT_MESSAGE, "Ana Lu", "Bora! Me chama quando abrir 🎮", 3, false);
    direct.count = 2;
    vec![
        control,
        direct,
        record("mencao:1", NotificationKind::MENTION, "Bruno mencionou você em #geral", "o som tá saindo bem aqui, PC da Sala", 15, false),
        record("ao-vivo:ana", NotificationKind::PERSON_LIVE, "Ana Lu está ao vivo", "Transmitindo tela, câmera e áudio na Noite de Jogos.", 42, true),
        record("amigo:diego", NotificationKind::FRIEND_ACCEPTED, "Diego aceitou seu pedido de amizade", "", 180, true),
    ]
}

/// A tela "Atualizações" com uma versão nova de exemplo (como o `ShowDemo` da 1.8.5). `installing`: no meio do download.
pub fn updates(installing: bool) -> crate::pages::updates::UpdatesView {
    use screenflow_update::release::{ReleaseInfo, Version};
    crate::pages::updates::UpdatesView {
        state: crate::updates::UpdateState {
            available: Some(ReleaseInfo {
                version: Version::new(2, 1, 0),
                tag: "v2.1.0".into(),
                name: "ScreenFlow 2.1.0".into(),
                notes: "## Novidades\n- Melhorias de desempenho no player\n- Ajustes no visual\n\n## Correções\n- Correções de estabilidade".into(),
                installer_url: None,
                installer_name: None,
                installer_size: 48_000_000,
                sha256_url: None,
            }),
            installing,
            can_cancel: installing,
            progress: if installing { 0.37 } else { 0.0 },
            ..Default::default()
        },
        version: "2.0.0".into(),
        auto: true,
        skipped: None,
        last_check: "hoje às 12:26".into(),
    }
}
