//! Confere o controle do chat com a versão em C# (ScreenFlow 1.8.5): os pacotes de cada aviso (e quais a versão em C#
//! recusa), a leitura de pacotes estragados, o que se assina, as ações de administrador e o nível do sinal.

mod common;

use common::{b, hex, lines, s, text_of, unhex};
use screenflow_room::admin::AdminActionSpec;
use screenflow_room::call;
use screenflow_room::control::{self, ChatActivity, ChatControlMessage};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-control-1.8.5.txt");

fn g(id: Uuid) -> String {
    id.simple().to_string()
}

fn guid(text: &str) -> Uuid {
    text.parse().unwrap()
}

fn desc(m: &ChatControlMessage) -> String {
    use ChatControlMessage::*;
    match m {
        Typing { activity, channel } => format!("T:{}:{}", *activity as u8, s(channel.as_deref())),
        Edit { message_id, time, text, signature } => format!("E:{}:{}:{}:{}", message_id, time, s(Some(text)), hex(signature)),
        Delete { author, message_id, signature } => format!("D:{}:{}:{}", g(*author), message_id, hex(signature)),
        PollStart { poll_id, target, started, eligible, signature } => {
            format!("PS:{}:{}:{}:{}:{}", g(*poll_id), g(*target), started, eligible, hex(signature))
        }
        PollVote { poll_id, target, started, yes, key, signature } => {
            format!("PV:{}:{}:{}:{}:{}:{}", g(*poll_id), g(*target), started, b(*yes), hex(key), hex(signature))
        }
        AdminPollStart { poll_id, spec, started, eligible, start_signature, vote_signature, text } => format!(
            "AS:{}:{}:{}:{}:{}:{}:{}",
            g(*poll_id),
            hex(&spec.to_bytes()),
            started,
            eligible,
            hex(start_signature),
            hex(vote_signature),
            s(Some(text))
        ),
        AdminPollVote { poll_id, started, yes, signature } => format!("AV:{}:{}:{}:{}", g(*poll_id), started, b(*yes), hex(signature)),
        Reaction { author, message_id, emoji, add, time, signature } => {
            format!("R:{}:{}:{}:{}:{}:{}", g(*author), message_id, emoji, b(*add), time, hex(signature))
        }
        StageHand { channel, raised, time, signature } => format!("H:{}:{}:{}:{}", s(Some(channel)), b(*raised), time, hex(signature)),
        StageGrant { speaker, channel, allowed, time, signature } => {
            format!("G:{}:{}:{}:{}:{}", g(*speaker), s(Some(channel)), b(*allowed), time, hex(signature))
        }
        Ping { reply, stamp } => format!("P:{}:{}", b(*reply), stamp),
    }
}

fn parse(text: &str) -> ChatControlMessage {
    use ChatControlMessage::*;
    let p: Vec<&str> = text.split(':').collect();
    let t = |i: usize| text_of(p[i]).unwrap();
    let n = |i: usize| p[i].parse::<i64>().unwrap();
    let u = |i: usize| p[i].parse::<u64>().unwrap();
    let y = |i: usize| p[i] == "1";
    match p[0] {
        "T" => Typing { activity: ChatActivity::from_byte(p[1].parse().unwrap()).unwrap(), channel: text_of(p[2]) },
        "D" => Delete { author: guid(p[1]), message_id: u(2), signature: unhex(p[3]) },
        "PS" => PollStart { poll_id: guid(p[1]), target: guid(p[2]), started: n(3), eligible: n(4) as i32, signature: unhex(p[5]) },
        "PV" => PollVote { poll_id: guid(p[1]), target: guid(p[2]), started: n(3), yes: y(4), key: unhex(p[5]), signature: unhex(p[6]) },
        "AS" => AdminPollStart {
            poll_id: guid(p[1]),
            spec: AdminActionSpec::read(&unhex(p[2])).unwrap(),
            started: n(3),
            eligible: n(4) as i32,
            start_signature: unhex(p[5]),
            vote_signature: unhex(p[6]),
            text: t(7),
        },
        "AV" => AdminPollVote { poll_id: guid(p[1]), started: n(2), yes: y(3), signature: unhex(p[4]) },
        "R" => Reaction { author: guid(p[1]), message_id: u(2), emoji: p[3].parse().unwrap(), add: y(4), time: n(5), signature: unhex(p[6]) },
        "H" => StageHand { channel: t(1), raised: y(2), time: n(3), signature: unhex(p[4]) },
        "G" => StageGrant { speaker: guid(p[1]), channel: t(2), allowed: y(3), time: n(4), signature: unhex(p[5]) },
        "P" => Ping { reply: y(1), stamp: n(2) },
        other => panic!("tipo {other}"),
    }
}

#[test]
fn control_packets_match_csharp() {
    for f in lines(VECTORS, "ctl") {
        let message = parse(f[1]);
        assert_eq!(desc(&message), f[1], "a descrição precisa voltar igual");
        let packet = control::chat_control(guid(f[0]), &message);
        assert_eq!(packet.map_or("!".into(), |p| hex(&p)), f[2], "{}", f[1]);
    }
}

#[test]
fn control_reading_matches_csharp() {
    for f in lines(VECTORS, "ctlread") {
        let read = control::read_chat_control(&unhex(f[0]));
        assert_eq!((b(read.is_some()), read.as_ref().map_or("-".into(), desc)), (f[1], f[2].to_string()), "{}", f[0]);
    }
}

#[test]
fn admin_specs_match_csharp() {
    for f in lines(VECTORS, "spec") {
        let spec = AdminActionSpec::read(&unhex(f[0])).unwrap();
        assert_eq!(g(spec.subject()), f[1]);
        let read = AdminActionSpec::read(&unhex(f[2]));
        assert_eq!(read.map_or("-".into(), |r| hex(&r.to_bytes())), f[3]);
    }
}

#[test]
fn statements_match_csharp() {
    for f in lines(VECTORS, "stmt") {
        let (a, other) = (guid(f[0]), guid(f[1]));
        let (id, emoji, flag, time) = (f[2].parse().unwrap(), f[3].parse().unwrap(), f[4] == "1", f[5].parse().unwrap());
        let channel = text_of(f[6]).unwrap();
        assert_eq!(hex(&control::delete_statement(a, other, id)), f[7]);
        assert_eq!(hex(&control::stage_hand_statement(a, &channel, flag, time)), f[8]);
        assert_eq!(hex(&control::stage_grant_statement(a, other, &channel, flag, time)), f[9]);
        assert_eq!(hex(&control::reaction_statement(a, other, id, emoji, flag, time)), f[10]);
    }
}

#[test]
fn reactions_and_signal_match_csharp() {
    for f in lines(VECTORS, "reactvalid") {
        assert_eq!(b(control::is_valid_reaction(f[0].parse().unwrap())), f[1], "{}", f[0]);
    }
    for f in lines(VECTORS, "signal") {
        let ping = (f[0] != "-").then(|| f[0].parse::<f64>().unwrap());
        let (bars, brush, label) = call::signal_level(ping);
        assert_eq!((bars.to_string(), brush, s(Some(label))), (f[1].to_string(), f[2], f[3].to_string()), "{}", f[0]);
    }
}
