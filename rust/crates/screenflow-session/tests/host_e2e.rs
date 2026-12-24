//! Quem transmite e quem assiste no mesmo PC (127.0.0.1), com o FFmpeg de verdade: o handshake da 1.8.5, a aprovação,
//! o vídeo cifrado por UDP que decodifica com a cor certa, a retransmissão, o quadro-chave pedido, o teste de banda e a
//! remoção. Precisa de `SCREENFLOW_FFMPEG_DIR` (no CI, obrigatório).

mod support;

use screenflow_media::quality::VideoCodec;
use screenflow_protocol::control::{Bye, ControlMessage, KeyframeRequest, Nack, Rejected};
use screenflow_protocol::media::{flags, video_track, MediaPacketType};
use screenflow_protocol::reassembler::FrameReassembler;
use screenflow_ffmpeg::video::{DecodeOutcome, VideoDecoder};
use screenflow_session::host::{HostEvent, HostOptions, HostSession};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::{event_log, screen_target, software_h264, FakeBackend, Outcome, TestViewer};

const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const WIDTH: i32 = 320;
const HEIGHT: i32 = 192;

fn options(pin: Option<&str>, approve: bool) -> HostOptions {
    let mut options = HostOptions::new("PC de teste", LOCALHOST, screen_target(WIDTH, HEIGHT), vec![software_h264()]);
    options.broadcast_address = LOCALHOST;
    // Portas que o sistema escolhe: os testes rodam em paralelo.
    options.media_port = 0;
    options.control_port = 0;
    options.discovery_port = 0;
    options.pin = pin.map(str::to_string);
    options.approve_each_viewer = approve;
    options.fps = 30;
    options.bitrate_kbps = 2000;
    options.preferred_codec = Some(VideoCodec::H264);
    options
}

fn start(options: HostOptions) -> (HostSession, Arc<std::sync::Mutex<Vec<HostEvent>>>) {
    let (sink, log) = event_log();
    let host = HostSession::new(options, Arc::new(FakeBackend::default()), sink, None, None);
    host.start().expect("host iniciado");
    (host, log)
}

#[test]
fn viewer_gets_decodable_video_retransmission_keyframe_probe_and_kick() {
    if !support::ffmpeg_ready() {
        return;
    }
    let (host, log) = start(options(Some("4321"), true));
    let address = host.listening_addresses()[0];
    assert_ne!(address.port(), 0, "a porta de controle é a aberta de verdade");
    // Aprovação: quem transmite aceita (pelo canal, fora da thread da conexão).
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    {
        let asked = asked.clone();
        host.set_approval_handler(Some(Arc::new(move |request, answer| {
            asked.lock().unwrap().push(request.name.clone());
            let _ = answer.send(true);
        })));
    }

    let mut viewer = TestViewer::connect(address, "Ana\u{202E}lia");
    let Outcome::Welcome(welcome) = viewer.authenticate(Some("4321")) else { panic!("recusado") };
    assert_eq!(welcome.host_name, "PC de teste");
    assert_ne!(welcome.media_port, 0, "o Welcome leva a porta de mídia aberta de verdade");
    assert_eq!(welcome.stream.codec, VideoCodec::H264);
    assert_eq!((welcome.stream.width, welcome.stream.height), (WIDTH, HEIGHT));
    assert!(welcome.supports("frame-nack"));
    // O nome que aparece para quem transmite não leva caracteres invisíveis.
    assert_eq!(asked.lock().unwrap().as_slice(), ["Analia"]);
    let viewers = host.viewers();
    assert_eq!(viewers.len(), 1);
    assert_eq!(viewers[0].name, "Analia");
    assert_eq!(host.watching_count(), 1);

    // O vídeo chega cifrado, remonta e decodifica com a cor certa.
    let mut reassembler = FrameReassembler::new(None, None, MediaPacketType::Video);
    let mut decoder = VideoDecoder::new(VideoCodec::H264, std::ptr::null_mut()).expect("decoder");
    let started = Instant::now();
    let mut decoded = None;
    let mut frames = Vec::new();
    while decoded.is_none() || frames.len() < 10 {
        assert!(started.elapsed() < Duration::from_secs(20), "vídeo não chegou ({} quadros)", frames.len());
        let Some((header, payload)) = viewer.receive(Duration::from_millis(500)) else { continue };
        if header.kind != MediaPacketType::Video && header.kind != MediaPacketType::VideoFec {
            continue;
        }
        let now = Duration::from_micros(screenflow_protocol::clock::now_us() as u64);
        for frame in reassembler.add(&header, &payload, now) {
            if let DecodeOutcome::Cpu(picture) = decoder.decode(&frame.data, frame.timestamp_us, None) {
                decoded = Some(picture);
            }
            frames.push((frame.frame_id, frame.keyframe));
        }
    }
    assert!(frames[0].1, "o primeiro quadro é chave");
    let picture = decoded.unwrap();
    let picture = picture.lock().unwrap();
    assert_eq!((picture.width, picture.height), (WIDTH, HEIGHT));
    for (x, y) in [(10, 10), (160, 96), (300, 180)] {
        let at = (y * WIDTH as usize + x) * 4;
        let (b, r) = (picture.pixels[at] as i32, picture.pixels[at + 2] as i32);
        assert!(r > b + 40, "pixel {x},{y}: r={r} b={b}");
    }
    drop(picture);

    // NACK: o pacote pedido volta marcado como retransmissão.
    let (asked_frame, _) = frames[frames.len() - 2];
    viewer.send(&ControlMessage::Nack(Nack { frame_id: asked_frame, missing: vec![0], track: video_track::MAIN }));
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut retransmitted = false;
    while Instant::now() < deadline && !retransmitted {
        if let Some((header, _)) = viewer.receive(Duration::from_millis(200)) {
            retransmitted = header.flags & flags::RETRANSMIT != 0 && header.frame_id == asked_frame && header.index == 0;
        }
    }
    assert!(retransmitted, "a retransmissão do quadro {asked_frame} não chegou");

    // Quadro-chave pedido: um quadro chave novo chega depois do pedido.
    let last_seen = frames.last().unwrap().0;
    viewer.send(&ControlMessage::KeyframeRequest(KeyframeRequest { reason: "teste".into(), track: video_track::MAIN }));
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut keyframe = false;
    while Instant::now() < deadline && !keyframe {
        if let Some((header, _)) = viewer.receive(Duration::from_millis(200)) {
            keyframe = header.kind == MediaPacketType::Video && header.frame_id > last_seen && header.flags & flags::KEYFRAME != 0;
        }
    }
    assert!(keyframe, "o quadro-chave pedido não chegou");

    // Teste de banda: o pedido chega pelo controle e os pacotes de prova abrem com a chave da sessão.
    host.run_bandwidth_test(viewers[0].id, 1, 5);
    assert!(viewer.wait_for(Duration::from_secs(5), |m| matches!(m, ControlMessage::BandwidthTestRequest(_)).then_some(())).is_some());
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut probe = false;
    while Instant::now() < deadline && !probe {
        if let Some((header, payload)) = viewer.receive(Duration::from_millis(200)) {
            probe = header.kind == MediaPacketType::Probe && payload.len() == screenflow_protocol::media::packetizer::DEFAULT_PAYLOAD_SIZE;
        }
    }
    assert!(probe, "os pacotes do teste de banda não abriram");

    // Remoção: quem assiste recebe a despedida sem volta e some da lista; a captura pausa.
    host.kick(viewers[0].id);
    let bye = viewer.wait_for(Duration::from_secs(5), |m| match m {
        ControlMessage::Bye(bye) => Some(bye),
        _ => None,
    });
    assert_eq!(bye.expect("despedida").code.as_deref(), Some(Bye::REMOVED));
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !host.viewers().is_empty() {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(host.viewers().is_empty(), "quem foi removido continua na lista");
    assert_eq!(host.watching_count(), 0);
    // Depois de sair, nada mais de mídia (o que estava na fila do ritmo de envio também não vai).
    std::thread::sleep(Duration::from_millis(300));
    while viewer.receive(Duration::from_millis(50)).is_some() {}
    assert!(viewer.receive(Duration::from_millis(700)).is_none(), "mídia depois da remoção");

    host.stop();
    let events = log.lock().unwrap();
    assert!(events.iter().any(|e| matches!(e, HostEvent::Status(s) if s.contains("Analia começou a assistir"))), "{events:?}");
    assert!(events.iter().any(|e| matches!(e, HostEvent::Status(s) if s == "Transmissão encerrada.")));
}

#[test]
fn wrong_pin_is_rejected_and_throttled() {
    if !support::ffmpeg_ready() {
        return;
    }
    let (host, _) = start(options(Some("4321"), false));
    let address = host.listening_addresses()[0];
    for attempt in 0..8 {
        let mut viewer = TestViewer::connect(address, "Intruso");
        match viewer.authenticate(Some("0000")) {
            Outcome::Rejected(rejected) if rejected.code == Rejected::WRONG_PIN => {}
            Outcome::Rejected(rejected) if rejected.code == Rejected::THROTTLED => {
                // Depois de errar várias vezes, nem chega ao PIN.
                assert!(attempt >= 3, "bloqueado cedo demais ({attempt})");
                assert!(host.viewers().is_empty());
                return;
            }
            Outcome::Rejected(rejected) => panic!("recusa inesperada: {rejected:?}"),
            Outcome::Welcome(_) => panic!("entrou com o PIN errado"),
        }
    }
    panic!("o IP nunca foi bloqueado depois de errar o PIN");
}

#[test]
fn denied_approval_is_rejected() {
    if !support::ffmpeg_ready() {
        return;
    }
    let (host, _) = start(options(None, true));
    host.set_approval_handler(Some(Arc::new(|_, answer| {
        let _ = answer.send(false);
    })));
    let mut viewer = TestViewer::connect(host.listening_addresses()[0], "Bia");
    let Outcome::Rejected(rejected) = viewer.authenticate(None) else { panic!("entrou sem aprovação") };
    assert_eq!(rejected.code, Rejected::DENIED);
    // O host responde e só então tira a pessoa da lista.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !host.viewers().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(host.viewers().is_empty());
}

#[test]
fn start_failure_leaves_nothing_running() {
    // A porta de controle já está em uso: o início falha e um segundo início não finge que está transmitindo.
    let busy = std::net::TcpListener::bind((LOCALHOST, 0)).unwrap();
    let mut options = HostOptions::new("PC de teste", LOCALHOST, screen_target(WIDTH, HEIGHT), Vec::new());
    options.media_port = 0;
    options.control_port = busy.local_addr().unwrap().port();
    let (sink, _) = event_log();
    let host = HostSession::new(options, Arc::new(FakeBackend::default()), sink, None, None);
    assert!(host.start().is_err());
    assert!(host.start().is_err(), "o segundo início também precisa falhar");
    assert!(host.listening_addresses().is_empty());
}
