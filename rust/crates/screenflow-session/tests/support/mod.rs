//! O lado de quem assiste, mínimo, para os testes da sessão de quem transmite: o handshake da 1.8.5 (Hello, Challenge,
//! Auth, Welcome), o cifrador da mídia e a leitura dos datagramas. Enquanto a sessão de quem assiste não existe em Rust,
//! é este cliente que confere o que o host manda.

#![allow(dead_code)]

use screenflow_control::area::RemoteInputArea;
use screenflow_ffmpeg::video::{EncodedPacket, VideoEncoder};
use screenflow_media::app_audio::CaptureKind;
use screenflow_media::audio::AudioProfile;
use screenflow_media::display::{CaptureTarget, DisplayMonitor};
use screenflow_media::layout::CaptureArea;
use screenflow_media::quality::{EncoderVendor, VideoCodec};
use screenflow_net::sender;
use screenflow_protocol::clock::now_us;
use screenflow_protocol::control::{framing, Auth, ControlMessage, Hello, Received};
use screenflow_protocol::media::MediaHeader;
use screenflow_protocol::modes;
use screenflow_security::cipher::PacketCipher;
use screenflow_security::key_exchange::KeyExchange;
use screenflow_security::{b64, session, PROTOCOL_VERSION};
use screenflow_session::media::{AudioSource, CameraOverlay, CaptureSource, MediaBackend};
use screenflow_settings::auto_config::EncoderInfo;
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Liga o FFmpeg dos testes. Sem `SCREENFLOW_FFMPEG_DIR` o teste é pulado (no CI, falha).
pub fn ffmpeg_ready() -> bool {
    if std::env::var_os("SCREENFLOW_FFMPEG_DIR").is_none() {
        assert!(std::env::var_os("CI").is_none(), "SCREENFLOW_FFMPEG_DIR não definido no CI");
        eprintln!("SCREENFLOW_FFMPEG_DIR não definido: teste pulado.");
        return false;
    }
    screenflow_ffmpeg::ensure_loaded().expect("FFmpeg carregado");
    true
}

/// O H.264 por software desta build do FFmpeg: libx264 (GPL, Linux dos testes) ou libopenh264 (LGPL, Windows do CI).
pub fn software_h264() -> EncoderInfo {
    for name in ["libx264", "libopenh264"] {
        let probe = screenflow_ffmpeg::video::EncoderSettings {
            encoder_name: name.into(),
            codec: VideoCodec::H264,
            width: 64,
            height: 64,
            fps: 30,
            bitrate_kbps: 500,
        };
        if VideoEncoder::open(probe, None).is_ok() {
            return EncoderInfo { ffmpeg_name: name.into(), codec: VideoCodec::H264, vendor: EncoderVendor::Software, hardware: false, max_width: 4096, max_height: 2304 };
        }
    }
    panic!("nenhum encoder H.264 por software nesta build do FFmpeg");
}

pub fn screen_target(width: i32, height: i32) -> CaptureTarget {
    CaptureTarget { kind: CaptureKind::Monitor, id: "\\\\.\\DISPLAY1".into(), label: "Monitor de teste".into(), width, height, refresh_rate_hz: 60, handle: 0 }
}

/// Uma "tela" sintética: um quadro NV12 avermelhado (V acima de U), com a luminância andando a cada quadro.
pub struct FakeCapture {
    width: i32,
    height: i32,
    out: (usize, usize),
    frame: usize,
    next: Instant,
    fps: i32,
}

impl CaptureSource for FakeCapture {
    fn backend(&self) -> String {
        "teste".into()
    }
    fn width(&self) -> i32 {
        self.width
    }
    fn height(&self) -> i32 {
        self.height
    }
    fn wait_for_frame(&mut self, timeout: Duration) -> Option<i64> {
        let now = Instant::now();
        if now < self.next {
            let wait = self.next - now;
            if wait > timeout {
                std::thread::sleep(timeout);
                return None;
            }
            std::thread::sleep(wait);
        }
        self.next = Instant::now() + Duration::from_micros(1_000_000 / self.fps.max(1) as u64);
        Some(now_us())
    }
    fn configure_output(&mut self, width: i32, height: i32, fps: i32) -> Result<(), String> {
        self.out = (width as usize, height as usize);
        self.fps = fps;
        Ok(())
    }
    fn encode(&mut self, encoder: &mut VideoEncoder, timestamp_us: i64) -> Result<Vec<EncodedPacket>, String> {
        let (width, height) = self.out;
        let t = self.frame;
        self.frame += 1;
        let y: Vec<u8> = (0..width * height).map(|i| ((i % width + i / width + t * 3) % 120 + 60) as u8).collect();
        let uv: Vec<u8> = (0..width * height / 2).map(|i| if i % 2 == 0 { 90 } else { 200 }).collect();
        encoder.encode_nv12(&y, width, &uv, width, timestamp_us)
    }
}

/// O sistema de mentira: a tela sintética, sem câmera e, com `audio`, um tom em Opus.
#[derive(Default)]
pub struct FakeBackend {
    pub captures: AtomicUsize,
    pub audio: bool,
}

/// O som de mentira: um tom de 440 Hz em Opus, no ritmo de verdade (um quadro a cada `frame_ms`), só sem pausa.
pub struct FakeAudio {
    profile: AudioProfile,
    paused: Arc<std::sync::atomic::AtomicBool>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl AudioSource for FakeAudio {
    fn description(&self) -> String {
        "Tom de teste".into()
    }
    fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
    }
    fn start(&mut self, sink: screenflow_session::media::AudioSink) -> Result<(), String> {
        let mut encoder = screenflow_ffmpeg::audio::OpusEncoder::for_stream(&self.profile)?;
        let (paused, stop) = (self.paused.clone(), self.stop.clone());
        let frame = encoder.frame_samples() as usize;
        let period = Duration::from_micros((frame as u64) * 1_000_000 / 48_000);
        std::thread::spawn(move || {
            let mut phase = 0f32;
            let mut next = Instant::now();
            while !stop.load(Ordering::SeqCst) {
                next += period;
                if let Some(wait) = next.checked_duration_since(Instant::now()) {
                    std::thread::sleep(wait);
                }
                if paused.load(Ordering::SeqCst) {
                    continue;
                }
                let samples: Vec<f32> = (0..frame * 2)
                    .map(|i| {
                        if i % 2 == 0 {
                            phase += 2.0 * std::f32::consts::PI * 440.0 / 48_000.0;
                        }
                        0.5 * phase.sin()
                    })
                    .collect();
                if let Some(data) = encoder.encode(&samples) {
                    sink(screenflow_session::media::AudioPacket { data, timestamp_us: now_us() });
                }
            }
        });
        Ok(())
    }
}

impl Drop for FakeAudio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl MediaBackend for FakeBackend {
    fn open_capture(&self, target: &CaptureTarget, _: Option<&DisplayMonitor>, fps: i32, _: &CaptureArea) -> Result<Box<dyn CaptureSource>, String> {
        self.captures.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(FakeCapture { width: target.width, height: target.height, out: (0, 0), frame: 0, next: Instant::now(), fps }))
    }
    fn open_camera(&self, _: &CameraOverlay, _: i32) -> Result<Box<dyn CaptureSource>, String> {
        Err("sem câmera no teste".into())
    }
    fn open_audio(&self, profile: &AudioProfile) -> Result<Box<dyn AudioSource>, String> {
        if !self.audio {
            return Err("sem som no teste".into());
        }
        Ok(Box::new(FakeAudio { profile: *profile, paused: Default::default(), stop: Default::default() }))
    }
    fn input_area(&self, _: &CaptureTarget, _: Option<&DisplayMonitor>, _: &CaptureArea) -> Option<RemoteInputArea> {
        None
    }
    fn performance(&self) -> Box<dyn std::any::Any + Send> {
        Box::new(())
    }
}

/// Quem assiste, do jeito da 1.8.5.
pub struct TestViewer {
    pub control: TcpStream,
    pub messages: Receiver<ControlMessage>,
    pub udp: UdpSocket,
    pub cipher: Option<PacketCipher>,
    exchange: KeyExchange,
    secret: Vec<u8>,
    transcript: Vec<u8>,
}

pub enum Outcome {
    Welcome(screenflow_protocol::control::Welcome),
    Rejected(screenflow_protocol::control::Rejected),
}

impl TestViewer {
    /// Conecta e manda o Hello (só H.264, com os recursos da 1.8.5).
    pub fn connect(host: SocketAddr, name: &str) -> Self {
        let udp = UdpSocket::bind("127.0.0.1:0").expect("UDP de quem assiste");
        udp.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let control = TcpStream::connect_timeout(&host, Duration::from_secs(5)).expect("conectou no host");
        control.set_nodelay(true).unwrap();
        let exchange = KeyExchange::new();
        let hello = Hello {
            protocol: PROTOCOL_VERSION,
            app_version: "1.8.5".into(),
            viewer_name: name.into(),
            decoders: vec![VideoCodec::H264],
            max_width: 1920,
            max_height: 1080,
            max_fps: 60,
            udp_port: i32::from(udp.local_addr().unwrap().port()),
            public_key: exchange.public_key().into(),
            features: Some(modes::viewer_features()),
            stream_id: None,
        };
        framing::write(&mut &control, &ControlMessage::Hello(hello)).unwrap();
        let (sink, messages) = mpsc::channel();
        let mut reader = control.try_clone().unwrap();
        std::thread::spawn(move || {
            while let Ok(Received::Message(message)) = framing::read(&mut reader, framing::MAXIMUM_MESSAGE_BYTES) {
                if sink.send(message).is_err() {
                    return;
                }
            }
        });
        Self { control, messages, udp, cipher: None, exchange, secret: Vec::new(), transcript: Vec::new() }
    }

    pub fn send(&self, message: &ControlMessage) {
        framing::write(&mut &self.control, message).unwrap();
    }

    /// A próxima mensagem que atende `pick`, pulando as outras (estado dos controles, configuração…).
    pub fn wait_for<T>(&self, timeout: Duration, mut pick: impl FnMut(ControlMessage) -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.checked_duration_since(Instant::now())?;
            match self.messages.recv_timeout(left) {
                Ok(message) => {
                    if let Some(found) = pick(message) {
                        return Some(found);
                    }
                }
                Err(_) => return None,
            }
        }
    }

    /// Responde o Challenge com o PIN e espera o Welcome (passando pela aprovação) ou a recusa.
    pub fn authenticate(&mut self, pin: Option<&str>) -> Outcome {
        // Um IP bloqueado recebe a recusa logo ao conectar, sem Challenge.
        let first = self
            .wait_for(Duration::from_secs(10), |m| match m {
                ControlMessage::Challenge(c) => Some(Ok(c)),
                ControlMessage::Rejected(r) => Some(Err(r)),
                _ => None,
            })
            .expect("Challenge ou recusa");
        let challenge = match first {
            Ok(challenge) => challenge,
            Err(rejected) => return Outcome::Rejected(rejected),
        };
        let secret = self.exchange.derive_shared_secret(&challenge.public_key).expect("segredo");
        self.transcript = session::transcript(self.exchange.public_key(), &challenge.public_key, &challenge.nonce);
        self.secret = secret.to_vec();
        let proof = session::create_proof(&self.secret, pin, &self.transcript);
        self.send(&ControlMessage::Auth(Auth { proof, ..Auth::default() }));
        let outcome = self
            .wait_for(Duration::from_secs(10), |m| match m {
                ControlMessage::Welcome(w) => Some(Outcome::Welcome(w)),
                ControlMessage::Rejected(r) => Some(Outcome::Rejected(r)),
                _ => None,
            })
            .expect("Welcome ou recusa");
        if let Outcome::Welcome(welcome) = &outcome {
            let key = session::derive_media_key(&self.secret, &self.transcript);
            let salt = b64::decode(&welcome.session_salt).expect("sal em base64");
            self.cipher = Some(PacketCipher::new(&key[..], &salt).expect("cifrador"));
        }
        outcome
    }

    /// O próximo datagrama de mídia que abre com a chave da sessão (cabeçalho e conteúdo decifrado).
    pub fn receive(&self, timeout: Duration) -> Option<(MediaHeader, Vec<u8>)> {
        let cipher = self.cipher.as_ref().expect("autenticado");
        let deadline = Instant::now() + timeout;
        let mut buffer = [0u8; 9000];
        let mut plain = [0u8; 9000];
        while Instant::now() < deadline {
            let Ok((length, _)) = self.udp.recv_from(&mut buffer) else { continue };
            if let Some((header, size)) = sender::open(cipher, &buffer[..length], &mut plain) {
                return Some((header, plain[..size].to_vec()));
            }
        }
        None
    }
}

/// Junta as mensagens da sessão (para conferir o que ela avisou).
pub fn event_log() -> (screenflow_session::host::EventSink, Arc<std::sync::Mutex<Vec<screenflow_session::host::HostEvent>>>) {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = log.clone();
    (Arc::new(move |event| sink.lock().unwrap().push(event)), log)
}
