//! A presença em Rust contra a da versão em C# 1.8.5 (vetores de `csharp-presence-1.8.5.txt`).

mod common;

use common::{b, lines, s, text_of};
use screenflow_room::notifications::NotificationKind;
use screenflow_room::presence::{
    self, activity_names, channel_notifications, ChannelNotifyMode, HotkeySpec, NoticeSource, NotificationPreferences,
};
use screenflow_room::status::UserStatus;
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-presence-1.8.5.txt");

const SOURCES: [NoticeSource; 10] = [
    NoticeSource::DirectMessage,
    NoticeSource::ChannelMessage,
    NoticeSource::PersonLive,
    NoticeSource::Mention,
    NoticeSource::FriendRequest,
    NoticeSource::FriendAccepted,
    NoticeSource::RemoteControl,
    NoticeSource::Call,
    NoticeSource::MissedCall,
    NoticeSource::FileReceived,
];

fn status(field: &str) -> UserStatus {
    UserStatus::from_byte(field.parse().unwrap())
}

#[test]
fn atividade_igual_a_do_csharp() {
    for v in lines(VECTORS, "activity") {
        let (exe, product, desc) = (text_of(v[0]), text_of(v[1]), text_of(v[2]));
        assert_eq!(b(activity_names::is_ignored(exe.as_deref())), v[3], "{exe:?}");
        assert_eq!(s(Some(&activity_names::friendly(exe.as_deref(), product.as_deref(), desc.as_deref()))), v[4], "{exe:?} {product:?} {desc:?}");
        assert_eq!(s(Some(&activity_names::clean(product.as_deref()))), v[5], "{product:?}");
    }
}

#[test]
fn aviso_por_canal_igual_ao_do_csharp() {
    for v in lines(VECTORS, "key") {
        let server = (v[0] != "-").then(|| Uuid::parse_str(v[0]).unwrap());
        assert_eq!(s(Some(&channel_notifications::key(server, text_of(v[1]).as_deref()))), v[2]);
    }
    for v in lines(VECTORS, "counts") {
        let mode = v[0].parse::<u8>().unwrap();
        // O C# aceita qualquer número no enum; um que não existe conta como "Tudo".
        let parsed = ChannelNotifyMode::from_byte(mode).unwrap_or_default();
        assert_eq!(b(channel_notifications::counts(parsed, v[1] == "1")), v[2]);
        if let Some(mode) = ChannelNotifyMode::from_byte(mode) {
            assert_eq!(format!("{}:{}", s(Some(channel_notifications::label(mode))), s(Some(channel_notifications::description(mode)))), v[3]);
        }
    }
    let pairs = |field: &str| -> Vec<(String, u8)> {
        field
            .split(',')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once(':').unwrap();
                (text_of(k).unwrap(), v.parse().unwrap())
            })
            .collect()
    };
    for v in lines(VECTORS, "normalize") {
        let input = pairs(v[0]);
        assert_eq!(channel_notifications::normalize(Some(&input)), pairs(v[1]));
        let probe = text_of(v[2]).unwrap();
        assert_eq!((channel_notifications::get(Some(&input), &probe) as u8).to_string(), v[3]);
        assert_eq!((channel_notifications::get(None, &probe) as u8).to_string(), v[4]);
    }
    assert!(channel_notifications::normalize(None).is_empty());
}

#[test]
fn atalhos_iguais_aos_do_csharp() {
    for v in lines(VECTORS, "hotkey") {
        let input = text_of(v[0]);
        let parsed = HotkeySpec::parse(input.as_deref());
        assert_eq!(b(parsed.is_some()), v[1], "{input:?}");
        if let Some(spec) = parsed {
            assert_eq!(format!("{}:{}:{}", spec.modifiers, s(Some(&spec.key)), s(Some(&spec.to_string()))), v[2], "{input:?}");
        }
        assert_eq!(s(Some(&HotkeySpec::clean(input.as_deref()))), v[3], "{input:?}");
    }
}

#[test]
fn status_igual_ao_do_csharp() {
    for v in lines(VECTORS, "idleclean") {
        assert_eq!(presence::clean_idle_minutes(v[0].parse().unwrap()).to_string(), v[1]);
    }
    for v in lines(VECTORS, "effective") {
        let chosen = status(v[0]);
        let got = presence::effective_status(chosen, v[1].parse().unwrap(), v[2].parse().unwrap(), v[3] == "1");
        assert_eq!((got as u8).to_string(), v[4], "{v:?}");
        assert_eq!(b(presence::silences_notifications(chosen)), v[5]);
        let detected = text_of(v[7]);
        assert_eq!(s(presence::published_activity(v[6] == "1", chosen, detected.as_deref())), v[8]);
    }
}

#[test]
fn politica_de_avisos_igual_a_do_csharp() {
    let d = |x: presence::NoticeDecision| format!("{}{}{}", b(x.sound), b(x.toast), b(x.quiet));
    for v in lines(VECTORS, "decide") {
        let source = SOURCES[v[0].parse::<usize>().unwrap()];
        let st = status(v[1]);
        let bits: u32 = v[2].parse().unwrap();
        let bit = |k: u32| bits & (1 << k) != 0;
        let prefs = NotificationPreferences {
            direct: bit(0),
            channel: bit(1),
            live: bit(2),
            friends: bit(3),
            message_sounds: bit(4),
            friend_sounds: bit(5),
            critical_sounds: bit(6),
        };
        assert_eq!(d(presence::decide(source, st, prefs)), v[3], "{v:?}");
        assert_eq!(d(presence::decide_legacy(source, st, bit(0), bit(1), bit(2), bit(4))), v[4], "{v:?}");
        assert_eq!(b(presence::is_critical(source)), v[5]);
    }
    for v in lines(VECTORS, "sourceof") {
        let got = presence::source_of(NotificationKind(v[0].parse().unwrap()));
        let want = (v[1] != "-").then(|| SOURCES[v[1].parse::<usize>().unwrap()]);
        assert_eq!(got, want, "{v:?}");
    }
}
