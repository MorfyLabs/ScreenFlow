//! Compara as chamadas (máquina de estados e controlador) com a versão em C# 1.8.5: os vetores fazem as mesmas operações
//! nas duas e registram o resultado, os sinais mandados (em bytes), os avisos e a chamada atual depois de cada passo.

mod common;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use common::{b, hex, s, text_of, unhex};
use screenflow_room::call::CallSignal;
use screenflow_room::call_controller::{
    CallController, CallDirection, CallEventKind, CallLocation, CallRandom, CallSession, CallSignaling, CallStateMachine,
};
use screenflow_room::net_time::NetTime;
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-calls-1.8.5.txt");

/// Os sorteios que o C# fez (0: id da chamada, 1: segredo, 2: id do convite), na ordem.
type Draws = Arc<Mutex<VecDeque<(u8, Vec<u8>)>>>;

fn id(text: &str) -> Uuid {
    Uuid::parse_str(text).unwrap()
}

fn opt_id(text: &str) -> Option<Uuid> {
    (text != "-").then(|| id(text))
}

fn n(value: Uuid) -> String {
    value.simple().to_string()
}

fn t(value: Option<NetTime>) -> String {
    value.map_or("-".into(), |v| v.to_unix_ms().to_string())
}

fn desc(session: Option<&CallSession>) -> String {
    let Some(s_) = session else { return "-".into() };
    let people: Vec<String> = s_
        .participants
        .iter()
        .map(|p| format!("{},{},{},{},{}", n(p.id), s(Some(&p.name)), n(p.invite_id), p.invited_at.to_unix_ms(), p.state as i32))
        .collect();
    [
        (s_.kind as i32).to_string(),
        n(s_.id),
        n(s_.peer),
        s(Some(&s_.peer_name)),
        s_.space.map_or("-".into(), n),
        s(s_.title.as_deref()),
        b(s_.is_host).into(),
        hex(&s_.secret),
        (s_.state() as i32).to_string(),
        (s_.machine.direction() as i32).to_string(),
        s_.machine.started().to_unix_ms().to_string(),
        t(s_.machine.connected_at()),
        t(s_.machine.ended_at()),
        b(s_.self_in_voice).into(),
        b(s_.removed).into(),
        (s_.result() as i32).to_string(),
        people.join(";"),
    ]
    .join("|")
}

#[test]
fn state_machine_matches_csharp() {
    let mut count = 0;
    for line in VECTORS.lines().filter(|l| l.starts_with("machine\t")) {
        let fields: Vec<&str> = line.split('\t').skip(1).collect();
        let direction = if fields[0] == "0" { CallDirection::Outgoing } else { CallDirection::Incoming };
        let mut machine = CallStateMachine::new(direction, NetTime::from_unix_ms(1_793_000_000_000));
        for step in &fields[1..] {
            let parts: Vec<&str> = step.split(',').collect();
            let now = NetTime::from_unix_ms(parts[1].parse().unwrap());
            let result = match parts[0] {
                "dial" => machine.dial(now),
                "receive" => machine.receive(now),
                "remoteringing" => machine.remote_ringing(now),
                "accept" => machine.accept(now),
                "remoteaccepted" => machine.remote_accepted(now),
                "decline" => machine.decline(now),
                "remotedeclined" => machine.remote_declined(now),
                "remotebusy" => machine.remote_busy(now),
                "cancel" => machine.cancel(now),
                "remotecanceled" => machine.remote_canceled(now),
                "starthosting" => machine.start_hosting(now),
                "mediaconnecting" => machine.media_connecting(now),
                "mediaconnected" => machine.media_connected(now),
                "presencelost" => machine.presence_lost(now),
                "presencerestored" => machine.presence_restored(now),
                "end" => machine.end(now),
                "fail" => machine.fail(now),
                "tick" => machine.tick(now),
                other => panic!("verbo {other}"),
            };
            let got = format!(
                "{},{},{},{},{},{},{},{},{}",
                parts[0],
                parts[1],
                b(result),
                machine.state() as i32,
                b(machine.is_terminal()),
                b(machine.was_answered()),
                t(machine.connected_at()),
                t(machine.ended_at()),
                machine.duration_ticks(now)
            );
            assert_eq!(got, *step, "{line}");
        }
        count += 1;
    }
    assert_eq!(count, 400);
}

/// A sinalização de mentira dos vetores: quem pode receber, onde cada um está, as chaves, os nomes e o que foi mandado.
#[derive(Default)]
struct Fake {
    self_key: String,
    can: HashSet<Uuid>,
    place: HashMap<Uuid, CallLocation>,
    keys: HashMap<Uuid, String>,
    names: HashMap<Uuid, String>,
    fail: bool,
    sent: Vec<String>,
}

impl CallSignaling for Fake {
    fn can_call(&self, peer: Uuid) -> bool {
        self.can.contains(&peer)
    }

    fn locate(&self, peer: Uuid) -> Option<CallLocation> {
        self.place.get(&peer).copied()
    }

    fn identity_key_of(&self, peer: Uuid) -> Option<String> {
        self.keys.get(&peer).cloned()
    }

    fn self_key(&self) -> String {
        self.self_key.clone()
    }

    fn name_of(&self, peer: Uuid) -> String {
        match self.names.get(&peer) {
            Some(name) if !name.is_empty() => name.clone(),
            _ => "Alguém".into(),
        }
    }

    fn send(&mut self, peer: Uuid, signal: &CallSignal) -> bool {
        let ok = self.can.contains(&peer) && !self.fail;
        self.sent.push(format!("{}\t{}\t{}", n(peer), hex(&signal.encode().unwrap()), b(ok)));
        ok
    }
}

fn event_code(kind: CallEventKind) -> u8 {
    match kind {
        CallEventKind::Incoming => 0,
        CallEventKind::Changed => 1,
        CallEventKind::Finished => 2,
        CallEventKind::MediaJoinRequested => 3,
        CallEventKind::MediaLeaveRequested => 4,
        CallEventKind::SecretChanged => 5,
    }
}

#[test]
fn controller_matches_csharp() {
    let rows: Vec<Vec<&str>> =
        VECTORS.lines().filter(|l| !l.starts_with("machine\t")).map(|l| l.split('\t').collect()).collect();
    let queue: Draws = Arc::default();
    let mut controller: Option<CallController> = None;
    let mut fake = Fake::default();
    let mut now = NetTime::MIN;
    let mut steps = 0;
    let mut scenarios = 0;
    let mut i = 0;
    while i < rows.len() {
        let row = &rows[i];
        i += 1;
        match row[0] {
            "scenario" => {
                let draws = queue.clone();
                controller = Some(CallController::new(id(row[1])).with_random(move |kind| {
                    let (code, value) = draws.lock().unwrap().pop_front().expect("sorteio que o C# não fez");
                    let expected = match kind {
                        CallRandom::CallId => 0,
                        CallRandom::Secret => 1,
                        CallRandom::InviteId => 2,
                    };
                    assert_eq!(code, expected, "sorteio fora de ordem");
                    value
                }));
                fake = Fake { self_key: text_of(row[2]).unwrap(), ..Fake::default() };
                scenarios += 1;
                continue;
            }
            "peer" => {
                let peer = id(row[1]);
                fake.names.insert(peer, text_of(row[2]).unwrap());
                if let Some(key) = text_of(row[3]) {
                    fake.keys.insert(peer, key);
                }
                if row[4] == "1" {
                    fake.can.insert(peer);
                    fake.place.insert(peer, CallLocation { space: opt_id(row[5]) });
                }
                continue;
            }
            "now" => {
                now = NetTime::from_unix_ms(row[1].parse().unwrap());
                continue;
            }
            _ => {}
        }
        // Uma operação: primeiro os sorteios que ela fez no C#, depois o que saiu dela.
        let controller = controller.as_mut().unwrap();
        while i < rows.len() && rows[i][0] == "rand" {
            let (code, value) = rows[i][1].split_once(' ').unwrap();
            let bytes = if code == "1" { unhex(value) } else { id(value).as_bytes().to_vec() };
            queue.lock().unwrap().push_back((code.parse().unwrap(), bytes));
            i += 1;
        }
        fake.sent.clear();
        let result = match row[0] {
            "dial" => Some(format!("{:?}", controller.dial(&mut fake, id(row[1]), now))),
            "room" => Some(format!("{:?}", controller.start_room(text_of(row[1]).as_deref(), opt_id(row[2]), now))),
            "invite" => Some(format!("{:?}", controller.invite(&mut fake, id(row[1]), now))),
            "accept" => Some(b(controller.accept(&mut fake, now)).to_string()),
            "decline" => Some(b(controller.decline(&mut fake, now)).to_string()),
            "hangup" => Some(b(controller.hangup(&mut fake, now)).to_string()),
            "remove" => Some(b(controller.remove(&mut fake, id(row[1]), now)).to_string()),
            "rotate" => {
                controller.rotate(&mut fake, now);
                None
            }
            "joined" => {
                controller.media_joined(now);
                None
            }
            "failed" => {
                controller.media_failed(&mut fake, now);
                None
            }
            "tick" => {
                controller.tick(&mut fake, now);
                None
            }
            "members" => {
                let members: HashSet<Uuid> = row[1].split(',').filter(|m| !m.is_empty()).map(id).collect();
                controller.voice_members(&members, now);
                None
            }
            "cancall" => {
                if row[2] == "1" {
                    fake.can.insert(id(row[1]));
                } else {
                    fake.can.remove(&id(row[1]));
                }
                None
            }
            "locate" => {
                if row[2] == "none" {
                    fake.place.remove(&id(row[1]));
                } else {
                    fake.place.insert(id(row[1]), CallLocation { space: opt_id(row[2]) });
                }
                None
            }
            "fail" => {
                fake.fail = row[1] == "1";
                None
            }
            "acceptincoming" => {
                controller.accept_incoming = row[1] == "1";
                None
            }
            "ready" => {
                fake.can.insert(id(row[1]));
                fake.place.insert(id(row[1]), CallLocation { space: opt_id(row[2]) });
                None
            }
            "signal" => {
                let signal = CallSignal::decode(&unhex(row[2])).expect("sinal dos vetores");
                controller.on_signal(&mut fake, id(row[1]), &signal, now);
                None
            }
            other => panic!("operação {other}"),
        };
        if let Some(result) = result {
            assert_eq!(result, *row.last().unwrap(), "passo {steps}: {}", row.join(" "));
        }
        assert!(queue.lock().unwrap().is_empty(), "passo {steps}: o Rust sorteou menos que o C# ({})", row.join(" "));
        let mut sent = Vec::new();
        let mut events = Vec::new();
        let mut current = None;
        while i < rows.len() && matches!(rows[i][0], "sent" | "event" | "current") {
            match rows[i][0] {
                "sent" => sent.push(rows[i][1..].join("\t")),
                "event" => events.push(rows[i][1].to_string()),
                _ => current = Some(rows[i][1].to_string()),
            }
            i += 1;
            if current.is_some() {
                break;
            }
        }
        let context = format!("passo {steps}: {}", row.join(" "));
        assert_eq!(fake.sent, sent, "sinais, {context}");
        let got: Vec<String> =
            controller.take_events().iter().map(|e| format!("{} {}", event_code(e.kind), desc(Some(&e.session)))).collect();
        assert_eq!(got, events, "avisos, {context}");
        assert_eq!(desc(controller.current()), current.expect("linha current"), "chamada atual, {context}");
        steps += 1;
    }
    assert_eq!(scenarios, 33);
    assert_eq!(steps, 6042);
}
