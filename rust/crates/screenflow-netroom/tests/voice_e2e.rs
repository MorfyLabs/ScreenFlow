//! A voz da sala de ponta a ponta com o Opus de verdade (o FFmpeg dos testes), em 127.0.0.1: duas salas entram na voz,
//! a fala de uma toca na outra; trocar de canal, ensurdecer e a chamada cifrada (com o segredo certo e com outro).

use screenflow_netroom::{NetworkRoom, RoomEvent, RoomLocalState, RoomOptions};
use screenflow_session::media::NoticeSink;
use screenflow_session::stream_audio::{OutputOpener, PlaybackSource, SpeakerOutput};
use screenflow_session::voice_engine::{FrameSink, ToneVoiceInput, VoiceInput};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn ffmpeg_ready() -> bool {
    if std::env::var_os("SCREENFLOW_FFMPEG_DIR").is_none() {
        assert!(std::env::var_os("CI").is_none(), "SCREENFLOW_FFMPEG_DIR não definido no CI");
        eprintln!("SCREENFLOW_FFMPEG_DIR não definido: teste pulado.");
        return false;
    }
    screenflow_ffmpeg::ensure_loaded().expect("FFmpeg carregado");
    true
}

#[derive(Clone, Default)]
struct ManualInput(Arc<Mutex<Option<FrameSink>>>);

impl ManualInput {
    fn push(&self, frame: &[f32]) {
        if let Some(sink) = self.0.lock().unwrap().as_mut() {
            sink(frame);
        }
    }
}

impl VoiceInput for ManualInput {
    fn description(&self) -> String {
        "microfone de teste".into()
    }

    fn start(&mut self, frames: FrameSink) {
        *self.0.lock().unwrap() = Some(frames);
    }
}

struct FakeSpeaker;

impl SpeakerOutput for FakeSpeaker {
    fn set_speaker(&mut self, _: Option<&str>) {}
}

struct Room {
    room: NetworkRoom,
    events: Arc<Mutex<Vec<RoomEvent>>>,
    speaker: Arc<Mutex<Option<PlaybackSource>>>,
    mic: ManualInput,
}

impl Room {
    fn open(name: &str) -> Room {
        let events = Arc::new(Mutex::new(Vec::new()));
        let speaker = Arc::new(Mutex::new(None));
        let mut options = RoomOptions::new(Uuid::new_v4(), 0);
        options.broadcast_targets = Arc::new(Vec::new);
        let keep = events.clone();
        options.events = Some(Arc::new(move |event| keep.lock().unwrap().push(event)));
        let keep = speaker.clone();
        let opener: OutputOpener = Arc::new(move |source: PlaybackSource, _: Option<&str>, _: NoticeSink| {
            *keep.lock().unwrap() = Some(source);
            Ok(Box::new(FakeSpeaker) as Box<dyn SpeakerOutput>)
        });
        options.voice_output = Some(opener);
        let room = NetworkRoom::new(options, RoomLocalState::new(name));
        room.start();
        assert!(room.is_running());
        Room { room, events, speaker, mic: ManualInput::default() }
    }

    fn join(&self, channel: Option<&str>) {
        self.room.join_voice(Some(Box::new(self.mic.clone())), channel).unwrap();
    }

    fn decoded(&self) -> i64 {
        self.room.voice().map_or(0, |v| v.frames_decoded())
    }

    /// Fala por `frames` quadros de 20 ms, no ritmo real.
    fn talk(&self, frames: i64) {
        let mut frame = vec![0f32; 960];
        for i in 0..frames {
            ToneVoiceInput::frame_at(0.25, i * 960, &mut frame);
            self.mic.push(&frame);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A energia do que a placa tocaria nos próximos `ms`.
    fn hear(&self, ms: usize) -> f32 {
        let source = self.speaker.lock().unwrap().clone().expect("saída aberta");
        let mut all = Vec::new();
        let mut buffer = vec![0f32; 1920];
        for _ in 0..ms / 20 {
            source.read(&mut buffer);
            all.extend_from_slice(&buffer);
        }
        all.iter().map(|s| s * s).sum::<f32>() / all.len().max(1) as f32
    }
}

fn wait_until(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !done() {
        assert!(Instant::now() < deadline, "esperando {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn pair() -> (Room, Room) {
    let ana = Room::open("Ana");
    let bia = Room::open("Bia");
    ana.room.add_manual_peer(LOCALHOST, Some(bia.room.port()));
    wait_until("se verem", Duration::from_secs(5), || {
        ana.room.peers().iter().any(|p| p.id == bia.room.self_id()) && bia.room.peers().iter().any(|p| p.id == ana.room.self_id())
    });
    (ana, bia)
}

fn sees_in_voice(room: &Room, other: &Room, channel: Option<&str>) -> bool {
    room.room.peers().iter().any(|p| p.id == other.room.self_id() && p.presence.in_voice_channel(channel))
}

#[test]
fn voice_reaches_the_same_channel_only_and_stops_when_deafened() {
    if !ffmpeg_ready() {
        return;
    }
    let (ana, bia) = pair();
    ana.join(None);
    bia.join(None);
    assert_eq!(ana.room.voice_channel().as_deref(), Some("Geral"));
    wait_until("os dois na voz", Duration::from_secs(5), || sees_in_voice(&ana, &bia, Some("Geral")) && sees_in_voice(&bia, &ana, Some("Geral")));
    assert!(bia.events.lock().unwrap().iter().any(|e| matches!(e, RoomEvent::PeerJoinedVoice(p) if p.id == ana.room.self_id())));
    bia.hear(400);

    // A Ana fala: toca na Bia (e acende como "falando").
    ana.talk(25);
    wait_until("a voz chegar", Duration::from_secs(3), || bia.decoded() >= 20);
    assert!(bia.hear(300) > 1e-3);
    assert!(bia.room.peers().iter().any(|p| p.id == ana.room.self_id() && p.voice_level > 100));

    // Outro canal: a Bia não ouve mais a Ana.
    bia.room.move_voice(Some("jogos"));
    wait_until("a troca de canal", Duration::from_secs(5), || sees_in_voice(&ana, &bia, Some("jogos")));
    let before = bia.decoded();
    ana.talk(15);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(bia.decoded(), before);
    bia.room.move_voice(None);
    wait_until("a volta", Duration::from_secs(5), || sees_in_voice(&ana, &bia, Some("Geral")));

    // Ensurdecida: a Ana nem manda para ela (e ela também não manda nada).
    bia.room.set_deafened(true);
    assert!(bia.room.voice().unwrap().muted());
    wait_until("o ensurdecer", Duration::from_secs(5), || ana.room.peers().iter().any(|p| p.id == bia.room.self_id() && p.presence.deafened()));
    let before = bia.decoded();
    ana.talk(15);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(bia.decoded(), before);
    bia.room.set_deafened(false);
    wait_until("ouvir de novo", Duration::from_secs(5), || ana.room.peers().iter().any(|p| p.id == bia.room.self_id() && !p.presence.deafened()));
    ana.talk(15);
    wait_until("a voz de novo", Duration::from_secs(3), || bia.decoded() > before);

    // A Ana sai da voz: some do canal da Bia.
    ana.room.leave_voice();
    assert!(!ana.room.in_voice());
    wait_until("a saída da voz", Duration::from_secs(5), || !sees_in_voice(&bia, &ana, Some("Geral")));
    assert!(bia.events.lock().unwrap().iter().any(|e| matches!(e, RoomEvent::PeerLeftVoice(p) if p.id == ana.room.self_id())));
}

#[test]
fn call_voice_only_plays_with_the_call_secret() {
    if !ffmpeg_ready() {
        return;
    }
    let (ana, bia) = pair();
    let call = Uuid::new_v4();
    let channel = screenflow_room::call::channel_for(call);
    let secret = [7u8; 32];
    assert!(ana.room.set_call_key(call, &secret));
    assert!(bia.room.set_call_key(call, &[9u8; 32]));
    assert!(!ana.room.set_call_key(call, &[1u8; 5]));
    ana.join(Some(&channel));
    bia.join(Some(&channel));
    wait_until("os dois na chamada", Duration::from_secs(5), || sees_in_voice(&ana, &bia, Some(&channel)) && sees_in_voice(&bia, &ana, Some(&channel)));
    // Segredo diferente: os quadros chegam mas não abrem.
    ana.talk(15);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(bia.decoded(), 0);
    // Com o mesmo segredo: toca.
    assert!(bia.room.set_call_key(call, &secret));
    ana.talk(25);
    wait_until("a voz da chamada", Duration::from_secs(3), || bia.decoded() >= 20);
    // Sem o segredo, nada sai.
    ana.room.clear_call_key(call);
    let before = bia.decoded();
    ana.talk(10);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(bia.decoded(), before);
}

/// Um par falso, num socket cru: recebe a voz real da Ana e a repassa à Bia com o próprio id. Assim cada lado é conferido
/// sozinho: a Ana só manda para quem está no canal e ouve; a Bia só toca quem está no canal dela, e nada se ensurdecida.
#[test]
fn each_side_checks_channel_and_deafen_on_its_own() {
    use screenflow_room::packet::{self, PresenceFlags, RoomPacketType, RoomPresence};
    if !ffmpeg_ready() {
        return;
    }
    let ana = Room::open("Ana");
    let bia = Room::open("Bia");
    let socket = std::net::UdpSocket::bind((LOCALHOST, 0)).unwrap();
    socket.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    let real = Uuid::new_v4();
    let announce = |channel: &str, deafened: bool| {
        let mut flags = PresenceFlags::CHANNELS | PresenceFlags::IN_VOICE_CHANNEL;
        if deafened {
            flags |= PresenceFlags::DEAFENED;
        }
        let mut presence = RoomPresence::new("Real", "1.8.5", flags);
        presence.voice_channel = Some(channel.into());
        let data = packet::presence(real, &presence);
        socket.send_to(&data, (LOCALHOST, ana.room.port())).unwrap();
        socket.send_to(&data, (LOCALHOST, bia.room.port())).unwrap();
    };
    let sees = |room: &Room, channel: &str, deafened: bool| {
        room.room.peers().iter().any(|p| p.id == real && p.presence.in_voice_channel(Some(channel)) && p.presence.deafened() == deafened)
    };
    ana.join(None);
    bia.join(Some("jogos"));
    announce("Geral", false);
    wait_until("o par falso", Duration::from_secs(5), || sees(&ana, "Geral", false) && sees(&bia, "Geral", false));

    // A Ana fala; o par falso recebe e repassa à Bia. Devolve quantos quadros chegaram dela.
    let relay = |frames: i64| -> usize {
        std::thread::scope(|scope| {
            let talking = scope.spawn(|| ana.talk(frames));
            let mut got = 0;
            let mut buffer = [0u8; 2048];
            let until = Instant::now() + Duration::from_millis(frames as u64 * 20 + 300);
            while Instant::now() < until {
                let Ok((length, _)) = socket.recv_from(&mut buffer) else { continue };
                let data = &buffer[..length];
                if let Some((RoomPacketType::Voice, _)) = packet::read_header(data)
                    && let Some(frame) = packet::read_voice(packet::body(data))
                {
                    got += 1;
                    let again = packet::voice(real, frame.sequence, frame.level, frame.current, frame.previous).unwrap();
                    socket.send_to(&again, (LOCALHOST, bia.room.port())).unwrap();
                }
            }
            talking.join().unwrap();
            got
        })
    };

    // A Bia está em outro canal: recebe os quadros, mas não toca.
    assert!(relay(15) >= 10);
    assert_eq!(bia.decoded(), 0);
    // No mesmo canal, toca.
    bia.room.move_voice(None);
    assert!(relay(25) >= 20);
    wait_until("a voz repassada", Duration::from_secs(3), || bia.decoded() >= 15);
    // Ensurdecida, não toca (mesmo chegando).
    bia.room.set_deafened(true);
    let before = bia.decoded();
    assert!(relay(15) >= 10);
    assert_eq!(bia.decoded(), before);

    // O par falso ensurdecido, ou em outro canal: a Ana não manda para ele. A Ana ensurdecida não manda para ninguém.
    announce("Geral", true);
    wait_until("o par ensurdecido", Duration::from_secs(5), || sees(&ana, "Geral", true));
    assert_eq!(relay(15), 0);
    announce("jogos", false);
    wait_until("o par em outro canal", Duration::from_secs(5), || sees(&ana, "jogos", false));
    assert_eq!(relay(15), 0);
    announce("Geral", false);
    wait_until("o par de volta", Duration::from_secs(5), || sees(&ana, "Geral", false));
    assert!(relay(15) >= 10);
    ana.room.set_deafened(true);
    assert_eq!(relay(15), 0);
}
