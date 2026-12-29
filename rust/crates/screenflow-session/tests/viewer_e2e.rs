//! Quem assiste (a sessão em Rust) contra quem transmite (também em Rust) no mesmo PC (127.0.0.1), com o FFmpeg de
//! verdade: a identidade do host fixada na primeira vez, o PIN pedido (e pedido de novo quando errado), a aprovação, o
//! vídeo decodificado com a cor certa, as estatísticas, a remoção, a espera pelo host que encerrou e a chave trocada que
//! para antes do PIN. Precisa de `SCREENFLOW_FFMPEG_DIR` (no CI, obrigatório).

mod support;

use screenflow_media::quality::VideoCodec;
use screenflow_security::host_auth::{HostIdentityCheck, HostKeyStore, HostTrustDecision};
use screenflow_security::signer::SpaceSigner;
use screenflow_media::audio::AudioProfile;
use screenflow_session::host::{HostOptions, HostSession};
use screenflow_session::media::{AudioPlayer, NoticeSink, PlaybackBackend};
use screenflow_session::stream_audio::{DecodingPlayback, PlaybackSource, SpeakerOutput};
use screenflow_session::viewer::{ConnectionState, ViewerEvent, ViewerHooks, ViewerOptions, ViewerSession, ViewerStatistics};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use support::{event_log, screen_target, software_h264, FakeBackend};

const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const WIDTH: i32 = 320;
const HEIGHT: i32 = 192;

fn host(pin: Option<&str>, approve: bool, signer: Option<Arc<SpaceSigner>>) -> HostSession {
    host_on(0, pin, approve, signer)
}

/// Um host na porta de controle dada (0: a que o sistema escolher).
fn host_on(control_port: u16, pin: Option<&str>, approve: bool, signer: Option<Arc<SpaceSigner>>) -> HostSession {
    host_with(control_port, pin, approve, signer, false)
}

fn host_with(control_port: u16, pin: Option<&str>, approve: bool, signer: Option<Arc<SpaceSigner>>, audio: bool) -> HostSession {
    let mut options = HostOptions::new("PC de teste", LOCALHOST, screen_target(WIDTH, HEIGHT), vec![software_h264()]);
    options.broadcast_address = LOCALHOST;
    options.media_port = 0;
    options.control_port = control_port;
    options.discovery_port = 0;
    options.pin = pin.map(str::to_string);
    options.approve_each_viewer = approve;
    options.fps = 30;
    options.bitrate_kbps = 2000;
    options.preferred_codec = Some(VideoCodec::H264);
    let (sink, _) = event_log();
    options.audio_enabled = audio;
    let host = HostSession::new(options, Arc::new(FakeBackend { audio, ..Default::default() }), sink, signer, None);
    host.start().expect("host iniciado");
    host
}

/// As chaves de host fixadas, na memória (no app, nas configurações).
#[derive(Clone, Default)]
struct Pins(Arc<Mutex<HashMap<String, Vec<u8>>>>);

impl HostKeyStore for Pins {
    fn find(&self, key: &str) -> Option<Vec<u8>> {
        self.0.lock().unwrap().get(key).cloned()
    }
    fn pin(&mut self, key: &str, public_key: &[u8]) {
        self.0.lock().unwrap().insert(key.to_string(), public_key.to_vec());
    }
}

/// O que a sessão avisou.
#[derive(Default)]
struct Seen {
    states: Vec<(ConnectionState, String)>,
    frames: usize,
    last_frame: Option<screenflow_ffmpeg::video::SharedFrame>,
    stats: Vec<ViewerStatistics>,
}

struct Viewer {
    session: ViewerSession,
    seen: Arc<Mutex<Seen>>,
    pins: Pins,
    pin_asks: Arc<Mutex<Vec<bool>>>,
    checks: Arc<Mutex<Vec<HostIdentityCheck>>>,
}

fn viewer(address: SocketAddr, name: &str, pins: Pins, pins_answers: Vec<&'static str>, trust: bool) -> Viewer {
    viewer_with(address, name, pins, pins_answers, trust, None)
}

fn viewer_with(
    address: SocketAddr, name: &str, pins: Pins, pins_answers: Vec<&'static str>, trust: bool, playback: Option<Arc<dyn PlaybackBackend>>,
) -> Viewer {
    let mut options = ViewerOptions::new("127.0.0.1", name);
    options.control_port = i32::from(address.port());
    options.decoders = vec![VideoCodec::H264];
    let seen = Arc::new(Mutex::new(Seen::default()));
    let pin_asks = Arc::new(Mutex::new(Vec::new()));
    let checks = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let hooks = ViewerHooks {
        password_provider: None,
        events: Some({
            let seen = seen.clone();
            Arc::new(move |event| {
                let mut seen = seen.lock().unwrap();
                match event {
                    ViewerEvent::State(state, text) => seen.states.push((state, text)),
                    ViewerEvent::Frame(frame) => {
                        seen.frames += 1;
                        seen.last_frame = Some(frame);
                    }
                    ViewerEvent::Statistics(stats) => seen.stats.push(stats),
                    _ => {}
                }
            })
        }),
        pin_provider: Some({
            let pin_asks = pin_asks.clone();
            Arc::new(move |again| {
                pin_asks.lock().unwrap().push(again);
                let call = calls.fetch_add(1, Ordering::SeqCst);
                pins_answers.get(call.min(pins_answers.len().saturating_sub(1))).map(|p| p.to_string())
            })
        }),
        host_identity: Some({
            let checks = checks.clone();
            Arc::new(move |check: &HostIdentityCheck| {
                checks.lock().unwrap().push(check.clone());
                trust
            })
        }),
        host_keys: Some(Box::new(pins.clone())),
        expected_host_key: None,
        playback,
    };
    let session = ViewerSession::new(options, hooks);
    session.start();
    Viewer { session, seen, pins, pin_asks, checks }
}

fn wait_until(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !done() {
        assert!(Instant::now() < deadline, "esperando {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn rust_viewer_watches_rust_host_and_follows_it_when_it_ends() {
    if !support::ffmpeg_ready() {
        return;
    }
    let signer = Arc::new(SpaceSigner::create());
    let host = host(Some("4321"), true, Some(signer.clone()));
    let approved = Arc::new(Mutex::new(Vec::new()));
    {
        let approved = approved.clone();
        host.set_approval_handler(Some(Arc::new(move |request, answer| {
            approved.lock().unwrap().push(request.name.clone());
            let _ = answer.send(true);
        })));
    }
    let address = host.listening_addresses()[0];
    let v = viewer(address, "Bruno", Pins::default(), vec!["4321"], true);

    // Conecta, passa pela aprovação e o vídeo decodifica na cor certa.
    wait_until("vídeo decodificado", Duration::from_secs(20), || v.seen.lock().unwrap().frames >= 5);
    assert_eq!(v.session.state(), ConnectionState::Connected);
    assert_eq!(v.session.host_name(), "PC de teste");
    {
        let seen = v.seen.lock().unwrap();
        let states: Vec<ConnectionState> = seen.states.iter().map(|s| s.0).collect();
        assert_eq!(states.first(), Some(&ConnectionState::Connecting));
        assert!(states.contains(&ConnectionState::WaitingApproval), "{states:?}");
        assert!(seen.states.iter().any(|(s, t)| *s == ConnectionState::Connected && t == "Conectado a PC de teste."), "{:?}", seen.states);
        let frame = seen.last_frame.clone().unwrap();
        let frame = frame.lock().unwrap();
        assert_eq!((frame.width, frame.height), (WIDTH, HEIGHT));
        for (x, y) in [(10usize, 10usize), (160, 96), (300, 180)] {
            let at = y * frame.stride as usize + x * 4;
            let (b, r) = (i32::from(frame.pixels[at]), i32::from(frame.pixels[at + 2]));
            assert!(r > b + 40, "pixel {x},{y}: r={r} b={b}");
        }
    }
    assert_eq!(approved.lock().unwrap().as_slice(), ["Bruno"]);
    assert_eq!(host.viewers().len(), 1);
    // O PIN foi pedido uma vez (não estava nas opções), sem dizer que estava errado.
    assert_eq!(v.pin_asks.lock().unwrap().as_slice(), [false]);

    // A identidade do host: primeira vez, chave fixada para o endereço, a mesma que o host assina.
    {
        let checks = v.checks.lock().unwrap();
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].decision, HostTrustDecision::New);
        assert!(checks[0].pin_required);
        assert_eq!(v.session.host_fingerprint(), checks[0].fingerprint);
    }
    let pinned = v.pins.find(&format!("127.0.0.1:{}", address.port())).expect("chave fixada");
    assert_eq!(pinned, signer.public_key().to_vec());

    // As estatísticas de cada segundo: quadros decodificados, o codec e o decoder.
    wait_until("estatísticas", Duration::from_secs(10), || v.seen.lock().unwrap().stats.iter().any(|s| s.fps > 0.0));
    {
        let seen = v.seen.lock().unwrap();
        let stats = seen.stats.iter().rev().find(|s| s.fps > 0.0).unwrap();
        assert_eq!((stats.width, stats.height), (WIDTH, HEIGHT));
        assert_eq!(stats.codec, "H.264");
        assert!(stats.decoder.starts_with("H.264 · "), "{}", stats.decoder);
        assert!(stats.bitrate_mbps > 0.0);
        assert!(!stats.gpu_rendering);
    }
    assert!(v.session.last_statistics().is_some());

    // O host encerra avisando que pode voltar: quem assiste espera por ele em vez de desistir.
    host.stop();
    wait_until("a espera pelo host", Duration::from_secs(10), || v.session.waiting_for_host());
    assert_eq!(v.session.state(), ConnectionState::Reconnecting);
    assert!(v.seen.lock().unwrap().states.iter().any(|(_, t)| t.contains("PC de teste encerrou a transmissão")), "{:?}", v.seen.lock().unwrap().states);

    // O host começa outra transmissão (mesmo PC, mesma porta): quem assiste entra sozinho, sem pedir o PIN de novo e
    // sem perguntar da chave (é a mesma, já fixada).
    let frames_before = v.seen.lock().unwrap().frames;
    let again = host_on(address.port(), Some("4321"), true, Some(signer.clone()));
    again.set_approval_handler(Some(Arc::new(|_, answer| {
        let _ = answer.send(true);
    })));
    wait_until("voltar sozinho", Duration::from_secs(20), || v.session.state() == ConnectionState::Connected && !v.session.waiting_for_host());
    wait_until("o vídeo de novo", Duration::from_secs(20), || v.seen.lock().unwrap().frames >= frames_before + 5);
    assert_eq!(v.pin_asks.lock().unwrap().len(), 1, "o PIN não foi pedido de novo");
    assert_eq!(v.checks.lock().unwrap().len(), 1, "a mesma chave não pergunta nada");
    assert_eq!(again.viewers().len(), 1);

    v.session.stop();
    again.stop();
    assert_eq!(v.session.state(), ConnectionState::Closed);
    assert_eq!(v.seen.lock().unwrap().states.last().map(|s| s.1.as_str()), Some("Desconectado."));
}

#[test]
fn wrong_pin_is_asked_again_and_removal_ends_without_retry() {
    if !support::ffmpeg_ready() {
        return;
    }
    let host = host(Some("4321"), false, None);
    let address = host.listening_addresses()[0];
    // Host sem assinatura (versão antiga): quem assiste aceitou seguir assim.
    let v = viewer(address, "Caio", Pins::default(), vec!["0000", "4321"], true);
    wait_until("conectar", Duration::from_secs(20), || v.session.state() == ConnectionState::Connected);
    assert_eq!(v.pin_asks.lock().unwrap().as_slice(), [false, true], "o segundo pedido avisa que o PIN estava errado");
    {
        let checks = v.checks.lock().unwrap();
        // Uma pergunta só: aceito uma vez, vale para a reconexão do PIN.
        assert_eq!(checks.iter().map(|c| c.decision).collect::<Vec<_>>(), [HostTrustDecision::Legacy]);
    }
    assert_eq!(v.session.host_fingerprint(), None);
    assert!(v.pins.0.lock().unwrap().is_empty(), "sem assinatura, nada é fixado");

    // Removido: a despedida não tem volta, a sessão para com o motivo e não tenta de novo.
    wait_until("o host ver quem entrou", Duration::from_secs(5), || host.viewers().len() == 1);
    let before = v.seen.lock().unwrap().states.len();
    host.kick(host.viewers()[0].id);
    wait_until("o erro", Duration::from_secs(10), || v.session.state() == ConnectionState::Error);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(v.session.state(), ConnectionState::Error, "não tenta de novo depois de removido");
    let after: Vec<(ConnectionState, String)> = v.seen.lock().unwrap().states[before..].to_vec();
    assert_eq!(after.len(), 1, "direto para o erro, sem esperar nem reconectar: {after:?}");
    assert!(!v.session.waiting_for_host());
    assert!(host.viewers().is_empty());
    host.stop();
}

#[test]
fn changed_host_key_stops_before_the_pin() {
    if !support::ffmpeg_ready() {
        return;
    }
    let host = host(Some("4321"), false, Some(Arc::new(SpaceSigner::create())));
    let address = host.listening_addresses()[0];
    // Este PC já viu outra chave neste endereço.
    let pins = Pins::default();
    let other = SpaceSigner::create();
    pins.0.lock().unwrap().insert(format!("127.0.0.1:{}", address.port()), other.public_key().to_vec());
    let v = viewer(address, "Duda", pins, vec!["4321"], false);
    wait_until("a recusa", Duration::from_secs(10), || v.session.state() == ConnectionState::Error);
    let (_, message) = v.seen.lock().unwrap().states.last().cloned().unwrap();
    assert!(message.contains("mudou") && message.contains("Paramos antes do PIN"), "{message}");
    assert!(v.pin_asks.lock().unwrap().is_empty(), "o PIN não foi pedido");
    let checks = v.checks.lock().unwrap();
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].decision, HostTrustDecision::Changed);
    assert!(checks[0].previous_fingerprint.is_some() && checks[0].fingerprint != checks[0].previous_fingerprint);
    // A chave fixada continua a antiga.
    assert_eq!(v.pins.find(&format!("127.0.0.1:{}", address.port())), Some(other.public_key().to_vec()));
    assert!(host.viewers().is_empty());
    host.stop();
}

/// A reprodução de verdade (Opus do FFmpeg, buffer de jitter) com uma saída de mentira que guarda a fonte, contando os
/// pacotes que chegam ao player.
#[derive(Default)]
struct CountingPlayback {
    packets: Arc<AtomicI64>,
    opened: Arc<AtomicUsize>,
    source: Arc<Mutex<Option<PlaybackSource>>>,
}

struct NoSpeaker;

impl SpeakerOutput for NoSpeaker {
    fn set_speaker(&mut self, _: Option<&str>) {}
}

struct Counting(Box<dyn AudioPlayer>, Arc<AtomicI64>);

impl AudioPlayer for Counting {
    fn is_music(&self) -> bool {
        self.0.is_music()
    }
    fn new_stream(&mut self) {
        self.0.new_stream();
    }
    fn play(&mut self, opus: &[u8], lag_ms: f64) {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.play(opus, lag_ms);
    }
    fn play_pair(&mut self, sequence: u32, payload: &[u8]) {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.play_pair(sequence, payload);
    }
    fn set_volume(&mut self, volume: f32) {
        self.0.set_volume(volume);
    }
    fn set_speaker(&mut self, speaker_id: Option<&str>) {
        self.0.set_speaker(speaker_id);
    }
    fn buffered_ms(&self) -> f64 {
        self.0.buffered_ms()
    }
    fn packets_recovered(&self) -> i64 {
        self.0.packets_recovered()
    }
}

impl PlaybackBackend for CountingPlayback {
    fn open_player(&self, volume: f32, profile: &AudioProfile, output: bool, speaker_id: Option<&str>, notice: NoticeSink)
        -> Result<Box<dyn AudioPlayer>, String> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        let slot = self.source.clone();
        let real = DecodingPlayback::new(Arc::new(move |source, _, _| {
            *slot.lock().unwrap() = Some(source);
            Ok(Box::new(NoSpeaker) as Box<dyn SpeakerOutput>)
        }));
        let player = real.open_player(volume, profile, output, speaker_id, notice)?;
        Ok(Box::new(Counting(player, self.packets.clone())))
    }
}

#[test]
fn viewer_plays_the_host_sound_and_can_turn_it_off() {
    if !support::ffmpeg_ready() {
        return;
    }
    let host = host_with(0, None, false, None, true);
    let address = host.listening_addresses()[0];
    let playback = Arc::new(CountingPlayback::default());
    let v = viewer_with(address, "Carla", Pins::default(), vec![], true, Some(playback.clone()));

    wait_until("vídeo", Duration::from_secs(20), || v.seen.lock().unwrap().frames >= 3);
    assert_eq!(playback.opened.load(Ordering::SeqCst), 1);
    // O som chega, decodifica e a placa (de mentira) lê o tom.
    wait_until("som", Duration::from_secs(10), || playback.packets.load(Ordering::SeqCst) >= 25);
    let source = playback.source.lock().unwrap().clone().expect("saída aberta");
    let mut heard = 0f32;
    let deadline = Instant::now() + Duration::from_secs(5);
    while heard < 0.001 && Instant::now() < deadline {
        let mut out = vec![0f32; 960];
        source.read(&mut out);
        heard = heard.max(out.iter().map(|s| s * s).sum::<f32>() / out.len() as f32);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(heard >= 0.001, "o tom não tocou (energia {heard})");

    // Som desligado por quem assiste: os pacotes param de chegar ao player (o host continua mandando).
    v.session.set_receive_audio(false);
    std::thread::sleep(Duration::from_millis(200));
    let before = playback.packets.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(playback.packets.load(Ordering::SeqCst), before);
    v.session.set_receive_audio(true);
    wait_until("som de volta", Duration::from_secs(5), || playback.packets.load(Ordering::SeqCst) >= before + 10);
    v.session.stop();
    host.stop();
}
