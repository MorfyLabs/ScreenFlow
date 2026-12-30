//! Uma conexão viva de quem assiste (o `ActiveConnection` do C#): threads de recepção UDP, remontagem, decodificação da
//! tela e da câmera, o relógio (ping, estatísticas, NACK) e a leitura do canal de controle.

use super::{lock, mark_session_thread, ConnectionState, Failure, Inner, VideoStall, ViewerEvent, ViewerStatistics};
use screenflow_ffmpeg::video::{DecodeOutcome, VideoDecoder};
use screenflow_media::audio::{AudioProfile, MAX_MUSIC_KBPS, MAX_VOICE_KBPS};
use screenflow_media::link::JitterEstimator;
use screenflow_media::quality;
use screenflow_net::conn::{Conn, Reader};
use screenflow_net::media_socket;
use screenflow_net::sender;
use screenflow_protocol::keyframe_gate::KeyframeGate;
use screenflow_protocol::clock::{now_us, ClockSync, RateMeter};
use screenflow_protocol::control::{
    framing, BandwidthTestRequest, BandwidthTestResult, ControlMessage, KeyframeRequest, Nack, Ping, Received, StreamConfig, Stats,
};
use screenflow_protocol::endpoints;
use screenflow_protocol::media::{flags, packetizer, video_track, MediaHeader, MediaPacketType};
use screenflow_security::frame_seal::FrameSeal;
use std::borrow::Cow;
use screenflow_protocol::reassembler::{AssembledFrame, FrameReassembler};
use screenflow_room::log;
use screenflow_security::cipher::PacketCipher;
use screenflow_security::path_probe::{self, PathProbeKey};
use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Fila curta de quadros para o decoder: cheia, descarta o mais antigo (vale mais o quadro novo que todos os quadros).
struct FrameQueue {
    items: Mutex<(VecDeque<AssembledFrame>, bool)>,
    ready: Condvar,
    capacity: usize,
}

impl FrameQueue {
    fn new(capacity: usize) -> Self {
        Self { items: Mutex::new((VecDeque::with_capacity(capacity), false)), ready: Condvar::new(), capacity }
    }

    /// Acrescenta. Com a fila cheia o decoder está atrasado: os quadros parados saem todos (sem o mais antigo os outros
    /// saem estragados) e o novo só entra se for um quadro-chave. Verdadeiro se descartou.
    fn push(&self, frame: AssembledFrame) -> bool {
        let mut items = lock(&self.items);
        if items.1 {
            return false;
        }
        let dropped = items.0.len() >= self.capacity;
        if dropped {
            items.0.clear();
            if !frame.keyframe {
                return true;
            }
        }
        items.0.push_back(frame);
        self.ready.notify_one();
        dropped
    }

    /// O próximo quadro; nada quando a fila foi fechada.
    fn take(&self) -> Option<AssembledFrame> {
        let mut items = lock(&self.items);
        loop {
            if items.1 {
                return None;
            }
            if let Some(frame) = items.0.pop_front() {
                return Some(frame);
            }
            items = self.ready.wait_timeout(items, Duration::from_millis(250)).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    fn close(&self) {
        let mut items = lock(&self.items);
        items.1 = true;
        items.0.clear();
        self.ready.notify_all();
    }
}

/// A contagem de pacotes para a perda do último segundo e a total.
#[derive(Default)]
struct PacketCount {
    highest: u64,
    window_start: u64,
    first: u64,
}

/// O jitter de chegada e a hora do último pacote de som que entrou na conta.
#[derive(Default)]
struct Jitter {
    estimator: JitterEstimator,
    last_audio_us: i64,
}

pub(crate) struct Active {
    inner: Arc<Inner>,
    pub(super) conn: Arc<Conn>,
    udp: UdpSocket,
    host_media: SocketAddr,
    cipher: PacketCipher,
    probe_key: PathProbeKey,
    probe_sequence: AtomicU64,
    /// Quando a conexão começou e quando chegaram o último pacote, o último quadro inteiro e a última imagem da tela.
    started_us: i64,
    video_packet_us: AtomicI64,
    packet_us: AtomicI64,
    frame_us: AtomicI64,
    image_us: AtomicI64,
    stall: Mutex<Option<VideoStall>>,
    config: Mutex<StreamConfig>,
    reassembler: Mutex<FrameReassembler>,
    camera_reassembler: Mutex<FrameReassembler>,
    decode_queue: FrameQueue,
    seal: Mutex<Option<FrameSeal>>,
    unlocking: AtomicBool,
    gate: Mutex<KeyframeGate>,
    camera_gate: Mutex<KeyframeGate>,
    camera_queue: FrameQueue,
    clock: Mutex<ClockSync>,
    bytes: RateMeter,
    decoded: RateMeter,
    camera_decoded: RateMeter,
    stop: AtomicBool,
    decoder_label: Mutex<String>,
    last_video_timestamp_viewer_us: AtomicI64,
    last_keyframe_request_us: AtomicI64,
    last_camera_keyframe_request_us: AtomicI64,
    camera_seen: AtomicBool,
    camera_size: Mutex<(i32, i32)>,
    count: Mutex<PacketCount>,
    window_received: AtomicI64,
    total_received: AtomicI64,
    jitter: Mutex<Jitter>,
    decoder_late: AtomicI64,
    latency_ms: Mutex<f64>,
    codec_changed: AtomicBool,
    probe_bytes: AtomicI64,
    probe_count: AtomicI64,
}

const MAIN_QUEUE: usize = 8;
const CAMERA_QUEUE: usize = 4;
const TICK: Duration = Duration::from_millis(4);
const TIMER: Duration = Duration::from_millis(250);

fn now() -> Duration {
    Duration::from_micros(now_us().max(0) as u64)
}

impl Active {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        inner: Arc<Inner>, conn: Arc<Conn>, udp: UdpSocket, host_media: SocketAddr, cipher: PacketCipher, probe_key: PathProbeKey,
        config: StreamConfig, whole_frame_nack: bool,
    ) -> Arc<Self> {
        let mut reassembler = FrameReassembler::new(None, None, MediaPacketType::Video);
        let mut camera_reassembler = FrameReassembler::new(None, None, MediaPacketType::CameraVideo);
        // Hosts 1.1.1 reenviam um frame que sumiu inteiro: ele é pedido de novo em vez de pulado.
        reassembler.whole_frame_nack = whole_frame_nack;
        camera_reassembler.whole_frame_nack = whole_frame_nack;
        let ipv6 = udp.local_addr().is_ok_and(|a| a.is_ipv6());
        // A chave do servidor ou, direto no host, a do PIN que já foi digitado.
        let typed = lock(&inner.pin).clone().filter(|pin| !pin.is_empty() && !inner.options.via_server);
        let unlocked = lock(&inner.unlocked).clone();
        let seal = unlocked.or_else(|| inner.options.seal.clone()).or_else(|| typed.as_deref().map(FrameSeal::from_password));
        Arc::new(Self {
            inner,
            conn,
            udp,
            host_media: endpoints::for_socket(host_media, ipv6),
            cipher,
            probe_key,
            probe_sequence: AtomicU64::new(0),
            started_us: now_us(),
            video_packet_us: AtomicI64::new(0),
            packet_us: AtomicI64::new(0),
            frame_us: AtomicI64::new(0),
            image_us: AtomicI64::new(0),
            stall: Mutex::new(None),
            config: Mutex::new(config),
            reassembler: Mutex::new(reassembler),
            camera_reassembler: Mutex::new(camera_reassembler),
            decode_queue: FrameQueue::new(MAIN_QUEUE),
            seal: Mutex::new(seal),
            unlocking: AtomicBool::new(false),
            gate: Mutex::default(),
            camera_gate: Mutex::default(),
            camera_queue: FrameQueue::new(CAMERA_QUEUE),
            clock: Mutex::new(ClockSync::default()),
            bytes: RateMeter::default(),
            decoded: RateMeter::default(),
            camera_decoded: RateMeter::default(),
            stop: AtomicBool::new(false),
            decoder_label: Mutex::new("—".into()),
            last_video_timestamp_viewer_us: AtomicI64::new(0),
            last_keyframe_request_us: AtomicI64::new(0),
            last_camera_keyframe_request_us: AtomicI64::new(0),
            camera_seen: AtomicBool::new(false),
            camera_size: Mutex::new((0, 0)),
            count: Mutex::new(PacketCount::default()),
            window_received: AtomicI64::new(0),
            total_received: AtomicI64::new(0),
            jitter: Mutex::new(Jitter::default()),
            decoder_late: AtomicI64::new(0),
            latency_ms: Mutex::new(0.0),
            codec_changed: AtomicBool::new(false),
            probe_bytes: AtomicI64::new(0),
            probe_count: AtomicI64::new(0),
        })
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Encerra a conexão: as threads saem e a leitura do controle solta.
    fn shut_down(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.decode_queue.close();
        self.camera_queue.close();
        self.conn.close_now();
    }

    fn spawn(self: &Arc<Self>, name: &str, body: fn(&Arc<Self>)) -> std::thread::JoinHandle<()> {
        let me = self.clone();
        std::thread::Builder::new().name(name.into()).spawn(move || {
            mark_session_thread();
            body(&me)
        })
        .expect("thread da conexão")
    }

    pub(crate) fn run(self: &Arc<Self>, mut reader: Reader) -> Result<(), Failure> {
        let (video, audio) = {
            let config = lock(&self.config);
            (config.video_enabled, config.audio_enabled)
        };
        let mut threads = vec![self.spawn("ScreenFlow UDP", Self::receive_loop)];
        if video {
            threads.push(self.spawn("ScreenFlow decoder", Self::decode_loop));
            threads.push(self.spawn("ScreenFlow decoder da câmera", Self::camera_decode_loop));
        }
        if audio {
            self.start_audio();
        }
        threads.push(self.spawn("ScreenFlow NACK", Self::tick_loop));
        threads.push(self.spawn("ScreenFlow relógio", Self::timer_loop));
        let _performance = self.inner.hooks.playback.as_ref().map(|playback| playback.performance());
        self.send(&ControlMessage::KeyframeRequest(KeyframeRequest { reason: "entrada".into(), track: video_track::MAIN }));
        let result = self.control_loop(&mut reader);
        self.shut_down();
        for thread in threads {
            let _ = thread.join();
        }
        result
    }

    fn start_audio(&self) {
        let Some(playback) = self.inner.hooks.playback.clone() else { return };
        let mode = lock(&self.config).mode;
        let profile = AudioProfile::for_mode(mode, MAX_VOICE_KBPS, MAX_MUSIC_KBPS);
        let mut audio = lock(&self.inner.audio);
        if audio.as_ref().is_some_and(|current| current.is_music() != profile.music) {
            audio.take();
        }
        if let Some(reused) = audio.as_mut() {
            reused.new_stream();
            return;
        }
        let volume = *lock(&self.inner.volume);
        let speaker = lock(&self.inner.speaker_id).clone();
        match playback.open_player(volume, &profile, self.inner.options.audio_output, speaker.as_deref(), self.inner.notice()) {
            Ok(player) => *audio = Some(player),
            Err(error) => log::warn(&format!("Saída de áudio indisponível: {error}")),
        }
    }

    fn control_loop(self: &Arc<Self>, reader: &mut Reader) -> Result<(), Failure> {
        loop {
            if self.stopped() {
                return Err(std::io::Error::from(std::io::ErrorKind::ConnectionAborted).into());
            }
            let message = match reader.read(framing::MAXIMUM_MESSAGE_BYTES)? {
                Received::Message(message) => message,
                Received::Unknown(kind) => {
                    log::debug(&format!("Mensagem do host que esta versão não conhece: {kind}"));
                    continue;
                }
            };
            match message {
                ControlMessage::Pong(pong) => lock(&self.clock).add_sample(pong.viewer_time_us, pong.host_time_us, now_us()),
                ControlMessage::StreamConfig(config) => {
                    let start_audio = {
                        let mut current = lock(&self.config);
                        if config.codec != current.codec {
                            self.codec_changed.store(true, Ordering::SeqCst);
                        }
                        let start = config.audio_enabled && !current.audio_enabled;
                        *current = config.clone();
                        start
                    };
                    if start_audio {
                        self.start_audio();
                    }
                    log::info(&format!(
                        "Novo perfil do host: {}x{} {} FPS {} kbps ({})",
                        config.width, config.height, config.fps, config.bitrate_kbps, config.reason
                    ));
                    self.inner.set_config(config);
                }
                ControlMessage::BandwidthTestRequest(test) => {
                    let me = self.clone();
                    std::thread::spawn(move || {
                        mark_session_thread();
                        me.run_bandwidth_test(test)
                    });
                }
                ControlMessage::RemoteState(remote) => self.inner.set_remote(Some(remote), None, None),
                ControlMessage::MediaState(media) => self.inner.set_remote(None, Some(media), None),
                ControlMessage::AudioApps(apps) => self.inner.set_remote(None, None, Some(apps)),
                ControlMessage::MediaCommandResult(result) => self.inner.emit(ViewerEvent::MediaResult(result)),
                ControlMessage::ControlGrant(grant) if !self.inner.options.via_server => self.inner.set_control_grant(&grant),
                ControlMessage::Tunnel(tunnel) => self.inner.on_tunnel(&self.conn, tunnel),
                ControlMessage::Rumble(rumble) if !self.inner.options.via_server => self.inner.set_rumble(rumble),
                ControlMessage::Bye(bye) if bye.can_resume() => return Err(Failure::HostLeft(bye)),
                ControlMessage::Bye(bye) => return Err(Failure::Rejected { code: "bye".into(), message: bye.reason }),
                _ => {}
            }
        }
    }

    fn run_bandwidth_test(&self, test: BandwidthTestRequest) {
        self.probe_bytes.store(0, Ordering::SeqCst);
        self.probe_count.store(0, Ordering::SeqCst);
        let until = Instant::now() + Duration::from_secs_f64(f64::from(test.seconds.max(0)) + 0.5);
        while Instant::now() < until {
            if self.stopped() {
                return;
            }
            std::thread::sleep(until.saturating_duration_since(Instant::now()).min(Duration::from_millis(100)));
        }
        let bytes = self.probe_bytes.load(Ordering::SeqCst) as f64;
        let count = self.probe_count.load(Ordering::SeqCst) as f64;
        let seconds = f64::from(test.seconds);
        let mbps = bytes * 8.0 / 1_000_000.0 / seconds;
        let expected = f64::from(test.target_mbps) * 1_000_000.0 / 8.0 * seconds / (packetizer::DEFAULT_PAYLOAD_SIZE + MediaHeader::SIZE) as f64;
        let loss = if expected <= 0.0 { 0.0 } else { (1.0 - count / expected).max(0.0) };
        self.send(&ControlMessage::BandwidthTestResult(BandwidthTestResult { received_mbps: mbps, loss_rate: loss, seconds: test.seconds }));
    }

    fn receive_loop(self: &Arc<Self>) {
        let mut buffer = vec![0u8; 16 * 1024];
        let mut plain = vec![0u8; 16 * 1024];
        while !self.stopped() {
            let Ok((length, _)) = self.udp.recv_from(&mut buffer) else { continue };
            let Some((header, size)) = sender::open(&self.cipher, &buffer[..length], &mut plain) else { continue };
            let now_us = now_us();
            self.packet_us.store(now_us, Ordering::SeqCst);
            self.bytes.add(length as i64, now_us);
            self.count_packet(header.packet_number);
            let payload = &plain[..size];
            // O som vai cifrado pacote a pacote; o vídeo, por quadro (aberto no decoder).
            let audio_payload = matches!(header.kind, MediaPacketType::Audio | MediaPacketType::AudioPair)
                .then(|| self.open_frame(payload).map(Cow::into_owned))
                .flatten();
            self.measure_jitter(&header, now_us);
            match header.kind {
                MediaPacketType::Video | MediaPacketType::VideoFec => {
                    self.video_packet_us.store(now_us, Ordering::SeqCst);
                    let ready = lock(&self.reassembler).add(&header, payload, now());
                    self.enqueue(ready);
                }
                MediaPacketType::CameraVideo | MediaPacketType::CameraFec => {
                    let ready = lock(&self.camera_reassembler).add(&header, payload, now());
                    self.camera_seen.store(true, Ordering::SeqCst);
                    self.enqueue_camera(ready);
                }
                MediaPacketType::Audio => {
                    if self.inner.receive_audio.load(Ordering::SeqCst) {
                        let mut audio = lock(&self.inner.audio);
                        if let Some(audio) = audio.as_mut() {
                            let audio_viewer_us = lock(&self.clock).host_to_viewer_us(header.timestamp_us);
                            let last_video = self.last_video_timestamp_viewer_us.load(Ordering::SeqCst);
                            let lag_ms = if last_video == 0 { 0.0 } else { (last_video - audio_viewer_us) as f64 / 1000.0 };
                            if let Some(payload) = &audio_payload {
                                audio.play(payload, lag_ms);
                            }
                        }
                    }
                }
                MediaPacketType::AudioPair => {
                    if self.inner.receive_audio.load(Ordering::SeqCst)
                        && let Some(audio) = lock(&self.inner.audio).as_mut()
                        && let Some(payload) = &audio_payload
                    {
                        audio.play_pair(header.frame_id, payload);
                    }
                }
                MediaPacketType::Probe => {
                    self.probe_bytes.fetch_add(length as i64, Ordering::SeqCst);
                    self.probe_count.fetch_add(1, Ordering::SeqCst);
                }
            }
        }
    }

    /// Jitter de chegada (RFC 3550). O som sai do host sem ritmo próprio, então é a medida limpa; sem som usa o primeiro
    /// pacote de cada quadro. Retransmissão chega atrasada por definição e fica de fora.
    fn measure_jitter(&self, header: &MediaHeader, now_us: i64) {
        if header.flags & flags::RETRANSMIT != 0 {
            return;
        }
        let mut jitter = lock(&self.jitter);
        if matches!(header.kind, MediaPacketType::Audio | MediaPacketType::AudioPair) {
            jitter.last_audio_us = now_us;
            jitter.estimator.add(now_us, header.timestamp_us);
        } else if header.kind == MediaPacketType::Video && header.index == 0 && now_us - jitter.last_audio_us > 1_000_000 {
            jitter.estimator.add(now_us, header.timestamp_us);
        }
    }

    fn count_packet(&self, number: u64) {
        self.window_received.fetch_add(1, Ordering::SeqCst);
        self.total_received.fetch_add(1, Ordering::SeqCst);
        let mut count = lock(&self.count);
        if number > count.highest {
            count.highest = number;
        }
        if count.window_start == 0 {
            count.window_start = number;
        }
        if count.first == 0 {
            count.first = number;
        }
    }

    fn enqueue(&self, frames: Vec<AssembledFrame>) {
        if !frames.is_empty() {
            self.frame_us.store(now_us(), Ordering::SeqCst);
        }
        for frame in frames {
            let now = now_us();
            if !lock(&self.gate).admit(frame.keyframe, frame.after_gap, now) {
                // Sem o quadro anterior este sairia estragado: fica a última imagem boa até o quadro-chave.
                self.request_keyframe("perda de frame", video_track::MAIN);
                continue;
            }
            let keyframe = frame.keyframe;
            if self.decode_queue.push(frame) {
                // Decoder atrasado: a fila foi esvaziada para não acumular latência.
                self.decoder_late.fetch_add(1, Ordering::SeqCst);
                if !keyframe {
                    lock(&self.gate).broken(now);
                }
                self.request_keyframe("decoder atrasado", video_track::MAIN);
            }
        }
    }

    /// Quadros da câmera: fila curta, porque no quadrinho vale mais o quadro novo que todos os quadros.
    fn enqueue_camera(&self, frames: Vec<AssembledFrame>) {
        for frame in frames {
            let now = now_us();
            if !lock(&self.camera_gate).admit(frame.keyframe, frame.after_gap, now) {
                self.request_keyframe("perda de frame da câmera", video_track::CAMERA);
                continue;
            }
            let keyframe = frame.keyframe;
            if self.camera_queue.push(frame) {
                if !keyframe {
                    lock(&self.camera_gate).broken(now);
                }
                self.request_keyframe("decoder da câmera atrasado", video_track::CAMERA);
            }
        }
    }

    fn request_keyframe(&self, reason: &str, track: i32) {
        let now = now_us();
        let last = if track == video_track::CAMERA { &self.last_camera_keyframe_request_us } else { &self.last_keyframe_request_us };
        if now - last.load(Ordering::SeqCst) < 300_000 {
            return;
        }
        last.store(now, Ordering::SeqCst);
        self.send(&ControlMessage::KeyframeRequest(KeyframeRequest { reason: reason.into(), track }));
    }

    /// Abre um quadro. Cifrado sem a chave certa: pede a senha (uma vez, sem parar a rede) e devolve nada.
    fn open_frame<'a>(self: &Arc<Self>, data: &'a [u8]) -> Option<Cow<'a, [u8]>> {
        let mut opened = FrameSeal::open(lock(&self.seal).as_ref(), data);
        if opened.is_none()
            && let Some(seal) = self.inner.options.server_keys.iter().map(|key| FrameSeal::new(key)).find(|seal| FrameSeal::open(Some(seal), data).is_some())
        {
            opened = FrameSeal::open(Some(&seal), data);
            *lock(&self.seal) = Some(seal);
        }
        if opened.is_none() && self.inner.hooks.password_provider.is_some() && !self.unlocking.swap(true, Ordering::SeqCst) {
            let (me, sample) = (self.clone(), data.to_vec());
            let _ = std::thread::Builder::new().name("ScreenFlow senha".into()).spawn(move || {
                let mut wrong = false;
                // Desistiu (nada): não pergunta de novo nesta conexão.
                while let Some(password) = me.inner.hooks.password_provider.as_ref().and_then(|ask| ask(wrong)) {
                    let seal = FrameSeal::from_password(&password);
                    if FrameSeal::open(Some(&seal), &sample).is_some() {
                        *lock(&me.inner.unlocked) = Some(seal.clone());
                        *lock(&me.seal) = Some(seal);
                        me.unlocking.store(false, Ordering::SeqCst);
                        me.request_keyframe("senha certa", video_track::MAIN);
                        break;
                    }
                    wrong = true;
                }
            });
        }
        opened
    }

    fn decode_loop(self: &Arc<Self>) {
        let mut decoder: Option<VideoDecoder> = None;
        while let Some(frame) = self.decode_queue.take() {
            if decoder.is_none() || self.codec_changed.swap(false, Ordering::SeqCst) {
                // Codec novo: o decoder é refeito.
                let codec = lock(&self.config).codec;
                match VideoDecoder::new(codec, std::ptr::null_mut()) {
                    Ok(created) => {
                        *lock(&self.decoder_label) = created.description();
                        decoder = Some(created);
                    }
                    Err(error) => {
                        log::error(&format!("Falha no decoder: {error}"));
                        self.inner.set_state(ConnectionState::Error, format!("Falha ao decodificar o vídeo: {error}"));
                        self.shut_down();
                        return;
                    }
                }
                if !frame.keyframe {
                    self.request_keyframe("decoder novo", video_track::MAIN);
                }
            }
            let Some(active) = decoder.as_mut() else { continue };
            let Some(data) = self.open_frame(&frame.data) else { continue };
            let outcome = active.decode(&data, frame.timestamp_us, None);
            let image = match outcome {
                DecodeOutcome::None => continue,
                DecodeOutcome::Cpu(image) => Some(image),
                DecodeOutcome::Gpu => None,
            };
            let now = now_us();
            self.image_us.store(now, Ordering::SeqCst);
            self.decoded.add(1, now);
            let (viewer_ts, has_estimate) = {
                let clock = lock(&self.clock);
                (clock.host_to_viewer_us(frame.timestamp_us), clock.has_estimate())
            };
            self.last_video_timestamp_viewer_us.store(viewer_ts, Ordering::SeqCst);
            if has_estimate {
                let mut latency = lock(&self.latency_ms);
                *latency = *latency * 0.9 + (now - viewer_ts) as f64 / 1000.0 * 0.1;
            }
            self.inner.set_render_path(image.is_none());
            if let Some(image) = image {
                self.inner.emit(ViewerEvent::Frame(image));
            }
        }
    }

    /// Decodifica a câmera que vai junto com a tela, sempre para a CPU (BGRA). Um problema aqui não derruba a tela: o
    /// decoder é refeito depois de alguns segundos.
    fn camera_decode_loop(self: &Arc<Self>) {
        let mut decoder: Option<VideoDecoder> = None;
        let mut retry_after_us = 0i64;
        while let Some(frame) = self.camera_queue.take() {
            if now_us() < retry_after_us {
                continue;
            }
            let codec = lock(&self.config).codec;
            if decoder.as_ref().is_none_or(|d| d.codec() != codec) {
                decoder = None;
                match VideoDecoder::new(codec, std::ptr::null_mut()) {
                    Ok(created) => decoder = Some(created),
                    Err(error) => {
                        log::warn(&format!("Câmera junto com a tela: {error}. Tentando de novo em 3 segundos."));
                        retry_after_us = now_us() + 3_000_000;
                        continue;
                    }
                }
                if !frame.keyframe {
                    self.request_keyframe("decoder da câmera novo", video_track::CAMERA);
                }
            }
            let Some(active) = decoder.as_mut() else { continue };
            let Some(data) = self.open_frame(&frame.data) else { continue };
            let DecodeOutcome::Cpu(image) = active.decode(&data, frame.timestamp_us, None) else { continue };
            self.camera_decoded.add(1, now_us());
            {
                let picture = lock(&image);
                *lock(&self.camera_size) = (picture.width, picture.height);
            }
            self.inner.emit(ViewerEvent::CameraFrame(image));
        }
    }

    fn tick_loop(self: &Arc<Self>) {
        let mut next = Instant::now() + TICK;
        while !self.stopped() {
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
            next += TICK;
            if next < Instant::now() {
                next = Instant::now() + TICK;
            }
            // Pacotes ainda esperando no socket (o PC ficou ocupado): os que faltam podem estar ali, o prazo dobra.
            let pending = media_socket::pending_bytes(&self.udp) > 0;
            let result = lock(&self.reassembler).tick(now(), pending);
            self.enqueue(result.ready);
            if result.dropped > 0 {
                self.request_keyframe("frames perdidos", video_track::MAIN);
            }
            for nack in result.nacks {
                self.send(&ControlMessage::Nack(Nack { frame_id: nack.frame_id, missing: nack.missing, track: video_track::MAIN }));
            }

            if !self.camera_seen.load(Ordering::SeqCst) {
                continue;
            }
            let result = lock(&self.camera_reassembler).tick(now(), pending);
            self.enqueue_camera(result.ready);
            if result.dropped > 0 {
                self.request_keyframe("frames da câmera perdidos", video_track::CAMERA);
            }
            for nack in result.nacks {
                self.send(&ControlMessage::Nack(Nack { frame_id: nack.frame_id, missing: nack.missing, track: video_track::CAMERA }));
            }
        }
    }

    /// Prazo e espera entre NACKs pelo RTT: com o Radmin passando por um relay o RTT chega a 150 ms, e 120 ms de prazo não
    /// davam nem para uma retransmissão.
    fn tune_reassembly(&self, rtt_ms: f64) {
        if rtt_ms <= 0.0 {
            return;
        }
        let deadline = Duration::from_secs_f64((rtt_ms * 3.0 + 50.0).clamp(120.0, 500.0) / 1000.0);
        let retry = Duration::from_secs_f64((rtt_ms * 1.25 + 5.0).clamp(10.0, 150.0) / 1000.0);
        for reassembler in [&self.reassembler, &self.camera_reassembler] {
            let mut reassembler = lock(reassembler);
            reassembler.set_deadline(deadline);
            reassembler.nack_retry_interval = retry;
        }
    }

    /// Os dois datagramas que abrem o caminho: o vazio (o host e servidores antigos) e o sinal assinado, que o servidor
    /// 2.0.1 usa para saber de qual endereço este PC sai de verdade.
    fn punch(&self, punch: &[u8]) {
        let _ = self.udp.send_to(punch, self.host_media);
        let header = MediaHeader {
            kind: MediaPacketType::Probe,
            packet_number: self.probe_sequence.fetch_add(1, Ordering::SeqCst) + 1,
            frame_id: 0,
            index: 0,
            count: 0,
            fec_group_size: 0,
            flags: flags::NONE,
            timestamp_us: 0,
            payload_length: path_probe::TAG_BYTES as u16,
        }
        .to_bytes();
        let mut probe = header.to_vec();
        probe.extend_from_slice(&self.probe_key.sign(&header));
        let _ = self.udp.send_to(&probe, self.host_media);
    }

    /// Chamado a cada segundo: se a imagem da tela não vem, diz em que etapa parou, pede outro quadro-chave e avisa o
    /// player. Quem transmite reenvia a tela parada a cada 100 ms, então silêncio por segundos é sempre um problema.
    fn watch_video(&self, now: i64) {
        const PATIENCE_US: i64 = 4_000_000;
        let video = lock(&self.config).video_enabled;
        let quiet = |at: &AtomicI64| {
            let at = at.load(Ordering::SeqCst);
            now - if at == 0 { self.started_us } else { at } >= PATIENCE_US
        };
        let stall = (video && quiet(&self.image_us)).then(|| {
            if quiet(&self.packet_us) {
                VideoStall::NoPackets
            } else if quiet(&self.video_packet_us) {
                VideoStall::NoVideo
            } else if quiet(&self.frame_us) {
                VideoStall::Incomplete
            } else {
                VideoStall::NoImage
            }
        });
        if stall.is_some() {
            self.request_keyframe("sem imagem", video_track::MAIN);
        }
        let changed = std::mem::replace(&mut *lock(&self.stall), stall) != stall;
        if changed {
            if let Some(stall) = stall {
                log::warn(&format!(
                    "Sem vídeo ({stall:?}): {} pacotes recebidos, {} sinais de caminho enviados a {}, decoder {}.",
                    self.total_received.load(Ordering::SeqCst),
                    self.probe_sequence.load(Ordering::SeqCst),
                    self.host_media,
                    lock(&self.decoder_label)
                ));
            } else {
                log::info("O vídeo voltou a chegar.");
            }
            self.inner.emit(ViewerEvent::VideoStall(stall));
        }
    }

    fn timer_loop(self: &Arc<Self>) {
        let punch = MediaHeader {
            kind: MediaPacketType::Probe,
            packet_number: 0,
            frame_id: 0,
            index: 0,
            count: 0,
            fec_group_size: 0,
            flags: flags::NONE,
            timestamp_us: 0,
            payload_length: 0,
        }.to_bytes();
        // (Segurança) O primeiro pacote sai logo depois do Welcome: é ele que abre o firewall/NAT deste PC para a mídia
        // do host, sem precisar de regra de entrada numa porta efêmera (docs/SEGURANCA.md).
        self.punch(&punch);
        let mut ticks = 0u64;
        let mut next = Instant::now() + TIMER;
        while !self.stopped() {
            let wait = next.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                std::thread::sleep(wait.min(Duration::from_millis(50)));
                continue;
            }
            next += TIMER;
            ticks += 1;
            self.send(&ControlMessage::Ping(Ping { viewer_time_us: now_us() }));
            self.inner.relay_heartbeat(&self.conn, now_us());
            // Até o primeiro pacote chegar o sinal vai a cada 250 ms (um datagrama pode se perder).
            if self.total_received.load(Ordering::SeqCst) == 0 && !ticks.is_multiple_of(4) {
                self.punch(&punch);
            }
            if !ticks.is_multiple_of(4) {
                continue;
            }
            // Mantém o firewall/NAT aberto para o tráfego UDP do host.
            self.punch(&punch);
            self.report();
            self.watch_video(now_us());
        }
    }

    /// A cada segundo: a perda, as estatísticas para o host e as do player.
    fn report(&self) {
        let now = now_us();
        let received = self.window_received.swap(0, Ordering::SeqCst) as f64;
        let (loss_rate, total_loss) = {
            let mut count = lock(&self.count);
            let expected = count.highest.wrapping_sub(count.window_start) as f64;
            count.window_start = count.highest;
            let loss = if expected <= 0.0 { 0.0 } else { (1.0 - received / expected).clamp(0.0, 1.0) };
            let total_expected = if count.first == 0 { 0.0 } else { (count.highest - count.first + 1) as f64 };
            let total = self.total_received.load(Ordering::SeqCst) as f64;
            let total_loss = if total_expected <= 0.0 { 0.0 } else { (1.0 - total / total_expected).clamp(0.0, 1.0) };
            (loss, total_loss)
        };
        let kbps = self.bytes.per_second(now) as f64 * 8.0 / 1000.0;
        let fps = self.decoded.per_second(now) as f64;
        let rtt = lock(&self.clock).round_trip_ms();
        self.tune_reassembly(rtt);
        let latency = *lock(&self.latency_ms);
        let jitter = lock(&self.jitter).estimator.jitter_ms();
        self.send(&ControlMessage::Stats(Stats {
            loss_rate,
            round_trip_ms: rtt,
            received_kbps: kbps,
            decode_fps: fps,
            latency_ms: latency,
            jitter_ms: jitter,
        }));

        let (expired, missing, superseded, fec, nack) = {
            let r = lock(&self.reassembler);
            (r.frames_expired, r.frames_missing, r.frames_superseded, r.packets_recovered_by_fec, r.packets_recovered_by_nack)
        };
        let (audio_buffer_ms, audio_recovered) =
            lock(&self.inner.audio).as_ref().map_or((0.0, 0), |audio| (audio.buffered_ms(), audio.packets_recovered()));
        let config = lock(&self.config).clone();
        let camera_seen = self.camera_seen.load(Ordering::SeqCst);
        let (camera_width, camera_height) = *lock(&self.camera_size);
        let stats = ViewerStatistics {
            fps,
            bitrate_mbps: kbps / 1000.0,
            latency_ms: latency,
            round_trip_ms: rtt,
            loss_rate,
            codec: if config.video_enabled { quality::codec_label(config.codec).into() } else { "Opus".into() },
            width: config.width,
            height: config.height,
            decoder: if config.video_enabled { lock(&self.decoder_label).clone() } else { "Opus · só áudio".into() },
            frames_dropped: expired + missing + superseded,
            fec_recovered: fec,
            quality_reason: config.reason.clone(),
            mode: config.mode,
            audio_buffer_ms,
            audio_recovered,
            audio_kbps: if config.video_enabled { 0.0 } else { kbps },
            gpu_rendering: *lock(&self.inner.gpu_rendering) == Some(true),
            camera_fps: if camera_seen { self.camera_decoded.per_second(now) as f64 } else { 0.0 },
            camera_width,
            camera_height,
            total_loss_rate: total_loss,
            frames_expired: expired,
            frames_missing: missing,
            frames_superseded: superseded,
            nack_recovered: nack,
            decoder_late: self.decoder_late.load(Ordering::SeqCst),
        };
        *lock(&self.inner.last_stats) = Some(stats.clone());
        self.inner.emit(ViewerEvent::Statistics(stats));
    }

    /// Manda pelo canal de controle. A conexão caiu: a conexão inteira encerra (e quem assiste reconecta).
    fn send(&self, message: &ControlMessage) {
        if !self.conn.send(message) {
            self.shut_down();
        }
    }

    /// Manda um pedido de quem assiste fora dos laços da conexão. false se a conexão já caiu.
    pub(crate) fn try_send(&self, message: &ControlMessage) -> bool {
        !self.stopped() && self.conn.send(message)
    }
}
