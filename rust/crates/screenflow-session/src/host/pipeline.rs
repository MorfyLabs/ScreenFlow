//! O pipeline de mídia de quem transmite: a tela (captura → encoder → pacotes), a câmera junto (segunda faixa) e o som.

use super::viewer::RemoteViewer;
use super::{bye, lock, set_target, HostEvent, Inner, ViewerState};
use crate::media::{AudioPacket, CaptureSource};
use screenflow_ffmpeg::video::{EncodedPacket, EncoderSettings, VideoEncoder};
use screenflow_media::adaptive::StreamTarget;
use screenflow_media::app_audio::CaptureKind;
use screenflow_media::capture::CaptureRecoveryPolicy;
use screenflow_media::quality;
use screenflow_protocol::clock::now_us;
use screenflow_protocol::control::Bye;
use screenflow_protocol::media::{audio_pair, packetizer, MediaChunk, MediaHeader, MediaPacketType};
use screenflow_protocol::modes;
use screenflow_protocol::retransmit::RetransmitCache;
use screenflow_room::log;
use screenflow_security::cipher::TAG_SIZE;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn ms() -> i64 {
    crate::tick_ms()
}

/// Entrega um frame codificado a todos: divide em pacotes, monta a paridade que cada um entende (espalhada para 1.1.1,
/// seguida para versões antigas) e põe na fila do ritmo de envio.
fn send_frame(inner: &Inner, kind: MediaPacketType, id: u32, packet: &EncodedPacket, audience: &[Arc<RemoteViewer>], cache: &Mutex<RetransmitCache>) {
    let fec = inner.options().fec_group_size.clamp(0, 64) as usize;
    let sealed = inner.options().seal.as_ref().map(|seal| seal.seal(&packet.data));
    let data = match packetizer::split(kind, id, sealed.as_deref().unwrap_or(&packet.data), packet.timestamp_us, packet.keyframe, packetizer::DEFAULT_PAYLOAD_SIZE, fec) {
        Ok(data) => data,
        Err(error) => {
            log::warn(&format!("Frame {id} descartado ({} bytes): {error:?}", packet.data.len()));
            return;
        }
    };
    lock(cache).store(id, &data);
    let mut spread: Option<Arc<Vec<MediaChunk>>> = None;
    let mut classic: Option<Arc<Vec<MediaChunk>>> = None;
    let sends: Vec<(Arc<RemoteViewer>, Arc<Vec<MediaChunk>>)> = audience
        .iter()
        .map(|viewer| {
            let slot = if viewer.spread_fec { &mut spread } else { &mut classic };
            let chunks = slot.get_or_insert_with(|| Arc::new(packetizer::with_fec(&data, fec, viewer.spread_fec))).clone();
            (viewer.clone(), chunks)
        })
        .collect();
    let pacer = lock(&inner.pacer).clone();
    if let Some(pacer) = pacer {
        pacer.enqueue_frame(&sends);
    }
}

/// Abre o encoder da tela. O escolhido falhou (driver, sessão NVENC esgotada…): os outros que todos decodificam, do mesmo
/// codec primeiro e de hardware antes.
fn open_encoder(inner: &Inner, capture: &dyn CaptureSource, width: i32, height: i32, target: &StreamTarget) -> Result<VideoEncoder, String> {
    let (encoder_name, codec) = {
        let config = lock(&inner.config);
        (config.encoder_name.clone(), config.codec)
    };
    let device = capture.d3d11_device().map(|d| d as screenflow_ffmpeg::sys::Ptr);
    let settings = EncoderSettings { encoder_name: encoder_name.clone(), codec, width, height, fps: target.fps, bitrate_kbps: target.bitrate_kbps };
    let error = match VideoEncoder::open(settings.clone(), device) {
        Ok(encoder) => return Ok(encoder),
        Err(error) => error,
    };
    log::warn(&format!("Encoder {encoder_name} falhou: {error}"));
    let options = inner.options();
    let viewers = inner.viewer_list();
    let mut fallbacks: Vec<_> = options
        .encoders
        .iter()
        .filter(|e| e.ffmpeg_name != encoder_name && viewers.iter().all(|v| v.hello().decoders.contains(&e.codec)))
        .collect();
    // Estável, como o OrderByDescending(...).ThenByDescending(...) do C#.
    fallbacks.sort_by_key(|e| (e.codec != codec, !e.hardware));
    for fallback in fallbacks {
        let settings = EncoderSettings { encoder_name: fallback.ffmpeg_name.clone(), codec: fallback.codec, ..settings.clone() };
        match VideoEncoder::open(settings, device) {
            Ok(encoder) => {
                let mut config = lock(&inner.config);
                config.encoder_name = fallback.ffmpeg_name.clone();
                config.codec = fallback.codec;
                drop(config);
                if !fallback.hardware {
                    inner.status(format!("Usando encoder por software ({}). 4K a 165 FPS não vai rodar assim.", fallback.ffmpeg_name));
                }
                return Ok(encoder);
            }
            Err(inner_error) => log::warn(&format!("Encoder {} também falhou: {inner_error}", fallback.ffmpeg_name)),
        }
    }
    Err(error)
}

/// Espera `duration`, acordando cedo quando a sessão para.
fn sleep_unless_stopping(inner: &Inner, duration: Duration) {
    let deadline = std::time::Instant::now() + duration;
    while !inner.stopping.load(Ordering::SeqCst) {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

struct VideoState {
    capture: Option<Box<dyn CaptureSource>>,
    encoder: Option<VideoEncoder>,
    active: Option<StreamTarget>,
    active_encoder: Option<String>,
    capture_target: Option<screenflow_media::display::CaptureTarget>,
    capture_fps: i32,
    capture_area: u64,
    recovery: Option<CaptureRecoveryPolicy>,
    gave_up: bool,
}

impl VideoState {
    /// Solta a captura e o encoder (o device da GPU é da captura, no Windows; nos testes não há).
    fn tear_down(&mut self) {
        self.encoder = None;
        self.capture = None;
        self.active = None;
    }
}

pub(crate) fn video_loop(inner: &Arc<Inner>) {
    let mut state = VideoState {
        capture: None,
        encoder: None,
        active: None,
        active_encoder: None,
        capture_target: None,
        capture_fps: 0,
        capture_area: 0,
        recovery: None,
        gave_up: false,
    };
    let mut frame_id: u32 = 0;
    let mut last_encode_us: i64 = 0;
    let mut last_keyframe_us: i64 = 0;

    // Uma falha da captura. Verdadeiro se desistiu (quem assiste avisado, captura parada); senão já esperou.
    let capture_failed = |state: &mut VideoState, reason: &str| -> bool {
        let window = inner.options().target.kind == CaptureKind::Window;
        let recovery = state.recovery.get_or_insert_with(|| CaptureRecoveryPolicy::for_target(window));
        let step = recovery.failed(ms());
        let max = recovery.max_failures();
        state.tear_down();
        if step.give_up {
            state.recovery = None;
            state.gave_up = true;
            give_up_capture(inner, reason);
            return true;
        }
        inner.status(format!("{reason} Tentando de novo ({} de {})…", step.failures, max - 1));
        sleep_unless_stopping(inner, step.wait);
        false
    };

    while !inner.stopping.load(Ordering::SeqCst) {
        let audience = inner.watching();
        if audience.is_empty() {
            if state.capture.is_some() {
                state.tear_down();
                log::info("Ninguém assistindo: captura e encoder pausados.");
            }
            // Quem estava aqui foi embora (avisado da captura perdida): quem entrar agora começa do zero.
            state.gave_up = false;
            state.recovery = None;
            inner.wake.wait(Duration::from_millis(250));
            continue;
        }
        if state.gave_up {
            // Desistiu e quem assiste ainda está saindo: não recria a captura.
            inner.wake.wait(Duration::from_millis(100));
            continue;
        }

        let result = (|| -> Result<(), String> {
            let options = inner.options();
            let target = lock(&inner.config).target.clone();
            let (area_version, area) = {
                let current = lock(&inner.capture_area);
                (current.0, current.1.clone())
            };
            if state.capture.is_none() {
                let capture = inner.backend.open_capture(&options.target, options.monitor.as_ref(), target.fps, &area)?;
                state.capture_target = Some(options.target.clone());
                state.capture_fps = target.fps;
                state.capture_area = area_version;
                *lock(&inner.capture_backend) = capture.backend();
                *lock(&inner.source_size) = (capture.width(), capture.height());
                let window = options.target.kind == CaptureKind::Window;
                state.recovery.get_or_insert_with(|| CaptureRecoveryPolicy::for_target(window)).started(ms());
                state.capture = Some(capture);
            }
            let capture = state.capture.as_mut().expect("aberta acima");
            if capture.lost() {
                // Janela fechada ou monitor desligado: recriar de imediato só repete a falha.
                log::warn("A origem da captura foi fechada (Item.Closed).");
                let reason = if options.target.kind == CaptureKind::Window { "A janela capturada foi fechada." } else { "A tela capturada ficou indisponível." };
                capture_failed(&mut state, reason);
                return Ok(());
            }
            if capture.size_changed() {
                log::info("Tamanho da origem mudou: recriando captura.");
                state.tear_down();
                return Ok(());
            }
            // Qualidade trocada ao vivo: a câmera muda de formato, e a captura da tela foi aberta com um limite de FPS.
            if state.capture_target.as_ref() != Some(&options.target) || target.fps > state.capture_fps || state.capture_area != area_version {
                log::info("Qualidade nova pede outra captura: recriando.");
                if state.capture_target.as_ref() != Some(&options.target) {
                    state.recovery = None;
                }
                state.tear_down();
                return Ok(());
            }

            let encoder_name = lock(&inner.config).encoder_name.clone();
            if state.active.as_ref() != Some(&target) || state.active_encoder.as_deref() != Some(encoder_name.as_str()) {
                let only_bitrate = match (&state.active, state.encoder.as_mut()) {
                    (Some(active), Some(encoder)) => {
                        state.active_encoder.as_deref() == Some(encoder_name.as_str())
                            && active.fps == target.fps
                            && active.resolution == target.resolution
                            && encoder.try_update_bitrate(target.bitrate_kbps)
                    }
                    _ => false,
                };
                if !only_bitrate {
                    state.encoder = None;
                    let capture = state.capture.as_mut().expect("aberta acima");
                    let (width, height) = inner.fit_output(&target.resolution, capture.width(), capture.height());
                    capture.configure_output(width, height, target.fps)?;
                    state.encoder = Some(open_encoder(inner, capture.as_ref(), width, height, &target)?);
                    inner.keyframe_requested.store(true, Ordering::SeqCst);
                }
                state.active = Some(target.clone());
                state.active_encoder = Some(lock(&inner.config).encoder_name.clone());
                let reason = if only_bitrate { "bitrate".to_string() } else { lock(&inner.config).reason.clone() };
                inner.broadcast_config(&reason);
            }

            let capture = state.capture.as_mut().expect("aberta acima");
            let encoder = state.encoder.as_mut().expect("aberto acima");
            let interval = 1_000_000 / i64::from(target.fps.max(1));
            let got = capture.wait_for_frame(Duration::from_millis((interval / 1000).max(1) as u64));
            let now = now_us();
            let since = now - last_encode_us;
            let keyframe = inner.keyframe_requested.load(Ordering::SeqCst);
            // Tela parada: reenvia a cada 100 ms para manter o intra-refresh e quem assiste vivos.
            if got.is_none() && since < 100_000 && !keyframe {
                return Ok(());
            }
            if got.is_some() && (since as f64) < interval as f64 * 0.85 && !keyframe {
                return Ok(());
            }
            let timestamp = got.unwrap_or(now);
            last_encode_us = now;
            if keyframe && now - last_keyframe_us > 200_000 {
                encoder.request_keyframe();
                last_keyframe_us = now;
                inner.keyframe_requested.store(false, Ordering::SeqCst);
            }
            for packet in capture.encode(encoder, timestamp)? {
                inner.encoded_frames.add(1, now);
                inner.encoded_bytes.add(packet.data.len() as i64, now);
                send_frame(inner, MediaPacketType::Video, frame_id, &packet, &audience, &inner.retransmit);
                frame_id = frame_id.wrapping_add(1);
            }
            Ok(())
        })();
        if let Err(error) = result
            && !inner.stopping.load(Ordering::SeqCst)
        {
            log::error(&format!("Falha no pipeline de vídeo: {error}"));
            capture_failed(&mut state, &format!("Erro na captura ou no encoder: {error}."));
        }
    }
    state.tear_down();
}

/// A captura falhou vezes demais seguidas. Em vez de recriar para sempre com a imagem congelada, avisa todos
/// (despedida sem volta), avisa a interface e deixa o pipeline parado.
fn give_up_capture(inner: &Inner, reason: &str) {
    let message = if inner.options().target.kind == CaptureKind::Window {
        format!("{reason} A transmissão da janela foi encerrada.")
    } else {
        format!("{reason} A transmissão foi encerrada porque a captura não voltou.")
    };
    log::warn(&format!("Captura perdida, encerrando para os viewers: {message}"));
    let farewell = bye(&message, Bye::ENDED, 0);
    for viewer in inner.viewer_list() {
        viewer.kick(farewell.clone());
    }
    inner.status(message.clone());
    inner.emit(HostEvent::CaptureLost(message));
}

// ───────────────────────── Câmera junto com a tela ─────────────────────────

/// Quem recebe a câmera: está assistindo e tem uma versão que mostra o quadrinho (1.1.0 ou mais nova).
fn camera_audience(inner: &Inner) -> Vec<Arc<RemoteViewer>> {
    inner.watching().into_iter().filter(|v| v.supports(modes::FEATURE_CAMERA_OVERLAY)).collect()
}

/// Abre o encoder da câmera: o mesmo da tela e, se ele recusar uma segunda sessão, outro do mesmo codec.
fn open_camera_encoder(inner: &Inner, device: Option<usize>, settings: EncoderSettings) -> Result<VideoEncoder, String> {
    let device = device.map(|d| d as screenflow_ffmpeg::sys::Ptr);
    let error = match VideoEncoder::open(settings.clone(), device) {
        Ok(encoder) => return Ok(encoder),
        Err(error) => error,
    };
    log::warn(&format!("Encoder {} recusou a câmera: {error}", settings.encoder_name));
    let options = inner.options();
    let mut fallbacks: Vec<_> = options.encoders.iter().filter(|e| e.codec == settings.codec && e.ffmpeg_name != settings.encoder_name).collect();
    fallbacks.sort_by_key(|e| !e.hardware);
    for fallback in fallbacks {
        match VideoEncoder::open(EncoderSettings { encoder_name: fallback.ffmpeg_name.clone(), ..settings.clone() }, device) {
            Ok(encoder) => return Ok(encoder),
            Err(inner_error) => log::warn(&format!("Encoder {} também recusou a câmera: {inner_error}", fallback.ffmpeg_name)),
        }
    }
    Err(format!("Nenhum encoder {} aceitou a câmera junto com a tela.", quality::codec_label(settings.codec)))
}

/// A segunda faixa de vídeo: a câmera, no mesmo codec da tela e num tamanho de quadrinho (até 720p). Tem captura e
/// encoder próprios, então a tela não espera a câmera. Se a câmera falhar (em uso, desligada, bloqueada pela privacidade
/// do Windows), a tela continua e a câmera tenta de novo com espera crescente.
pub(crate) fn camera_loop(inner: &Arc<Inner>) {
    let Some(camera) = inner.options().overlay_camera.clone() else { return };
    let fps = camera.fps.clamp(5, 60);
    let interval = 1_000_000 / i64::from(fps);
    let mut capture: Option<Box<dyn CaptureSource>> = None;
    let mut encoder: Option<VideoEncoder> = None;
    let mut active_encoder: Option<String> = None;
    let mut frame_id: u32 = 0;
    let mut last_encode_us: i64 = 0;
    let mut last_keyframe_us: i64 = 0;
    let mut failures: u32 = 0;

    let tear_down = |capture: &mut Option<Box<dyn CaptureSource>>, encoder: &mut Option<VideoEncoder>, active: &mut Option<String>| {
        *encoder = None;
        *capture = None;
        *active = None;
        lock(&inner.camera_format).clear();
    };

    while !inner.stopping.load(Ordering::SeqCst) {
        let audience = camera_audience(inner);
        let (encoder_name, codec) = {
            let config = lock(&inner.config);
            (config.encoder_name.clone(), config.codec)
        };
        if audience.is_empty() || encoder_name.is_empty() {
            if capture.is_some() {
                tear_down(&mut capture, &mut encoder, &mut active_encoder);
                log::info("Ninguém recebendo a câmera: câmera desligada.");
            }
            inner.camera_wake.wait(Duration::from_millis(250));
            continue;
        }

        let result = (|| -> Result<(), String> {
            if capture.is_none() {
                capture = Some(inner.backend.open_camera(&camera, fps)?);
            }
            let source = capture.as_mut().expect("aberta acima");
            if source.size_changed() {
                log::info("A câmera mudou de formato: recriando.");
                tear_down(&mut capture, &mut encoder, &mut active_encoder);
                return Ok(());
            }
            // Mesmo codec da tela: quando a tela troca de encoder (alguém entrou ou saiu), a câmera acompanha.
            if encoder.is_none() || active_encoder.as_deref() != Some(encoder_name.as_str()) {
                encoder = None;
                let (width, height) = quality::fit_within(source.width(), source.height(), camera.width, camera.height);
                let kbps = quality::camera_overlay_bitrate_kbps(width, height, fps, codec);
                source.configure_output(width, height, fps)?;
                let settings = EncoderSettings { encoder_name: encoder_name.clone(), codec, width, height, fps, bitrate_kbps: kbps };
                encoder = Some(open_camera_encoder(inner, source.d3d11_device(), settings)?);
                active_encoder = Some(encoder_name.clone());
                *lock(&inner.camera_format) = format!("{width}×{height}");
                let options = inner.options();
                if inner.camera_kbps.swap(kbps, Ordering::SeqCst) != kbps && options.upload_mbps > 0.0 {
                    let mut config = lock(&inner.config);
                    let base = config.adaptive.as_ref().map_or_else(|| config.profile.clone(), |a| a.current().clone());
                    let reason = config.reason.clone();
                    let budget = inner.apply_upload_budget(&options, base);
                    set_target(&mut config, budget, &reason);
                }
                inner.camera_keyframe_requested.store(true, Ordering::SeqCst);
                if lock(&inner.camera_problem).take().is_some() {
                    inner.status("A câmera voltou e está indo junto com a tela.".into());
                }
                failures = 0;
            }

            let source = capture.as_mut().expect("aberta acima");
            let encoder = encoder.as_mut().expect("aberto acima");
            let got = source.wait_for_frame(Duration::from_millis((interval / 1000).max(1) as u64));
            let now = now_us();
            let since = now - last_encode_us;
            let keyframe = inner.camera_keyframe_requested.load(Ordering::SeqCst);
            // Sem frame novo (câmera travou ou foi tampada): reenvia de vez em quando para quem acabou de entrar.
            if got.is_none() && since < 500_000 && !keyframe {
                return Ok(());
            }
            if got.is_some() && (since as f64) < interval as f64 * 0.85 && !keyframe {
                return Ok(());
            }
            let timestamp = got.unwrap_or(now);
            last_encode_us = now;
            if keyframe && now - last_keyframe_us > 200_000 {
                encoder.request_keyframe();
                last_keyframe_us = now;
                inner.camera_keyframe_requested.store(false, Ordering::SeqCst);
            }
            for packet in source.encode(encoder, timestamp)? {
                inner.camera_frames.add(1, now);
                inner.camera_bytes.add(packet.data.len() as i64, now);
                send_frame(inner, MediaPacketType::CameraVideo, frame_id, &packet, &audience, &inner.camera_retransmit);
                frame_id = frame_id.wrapping_add(1);
            }
            Ok(())
        })();
        if let Err(problem) = result
            && !inner.stopping.load(Ordering::SeqCst)
        {
            failures += 1;
            tear_down(&mut capture, &mut encoder, &mut active_encoder);
            let changed = lock(&inner.camera_problem).as_deref() != Some(problem.as_str());
            if changed {
                log::error(&format!("A câmera junto com a tela falhou: {problem}"));
                inner.status(format!("A câmera não foi junto: {problem} A tela continua normal; a câmera tenta de novo sozinha."));
            }
            *lock(&inner.camera_problem) = Some(problem);
            // 2 s, 4 s, 8 s, 16 s e depois a cada 30 s; alguém entrando tenta na hora.
            let wait = Duration::from_secs(30.min(2u64 << (failures - 1).min(4)));
            inner.camera_wake.wait(wait);
        }
    }
    tear_down(&mut capture, &mut encoder, &mut active_encoder);
}

/// Uma linha sobre a câmera junto para a tela Transmissão (vazio sem câmera).
pub(crate) fn camera_summary(inner: &Inner, streaming: &[Arc<RemoteViewer>], now: i64) -> String {
    if !inner.has_camera_overlay() {
        return String::new();
    }
    if let Some(problem) = lock(&inner.camera_problem).as_ref() {
        return format!("Câmera com problema: {problem}");
    }
    if streaming.is_empty() {
        return "Câmera junto: liga quando alguém entrar.".into();
    }
    if !streaming.iter().any(|v| v.supports(modes::FEATURE_CAMERA_OVERLAY)) {
        return "Câmera junto: quem está assistindo usa uma versão antiga do ScreenFlow, que não mostra a câmera.".into();
    }
    let frames = inner.camera_frames.per_second(now);
    if frames == 0 {
        return "Câmera junto: ligando…".into();
    }
    let mbps = inner.camera_bytes.per_second(now) as f64 * 8.0 / 1_000_000.0;
    // Formato "0.0" (o C# sempre mostra a casa decimal).
    let mbps = match screenflow_media::fmt::one_decimal(mbps) {
        text if text.contains(',') => text,
        text => format!("{text},0"),
    };
    format!("Câmera junto: {} · {frames} FPS · {} Mbps", lock(&inner.camera_format), mbps)
}

// ───────────────────────── Som ─────────────────────────

/// Liga a captura do som já no início (pausada até alguém entrar): o medidor de quem transmite funciona antes de ter
/// alguém assistindo e não há atraso quando a primeira pessoa chega.
pub(crate) fn start_audio(inner: &Arc<Inner>) {
    if !inner.audio_enabled() || lock(&inner.audio).is_some() {
        return;
    }
    let mut source = match inner.backend.open_audio(&inner.audio_profile) {
        Ok(source) => source,
        Err(error) => {
            log::error(&format!("Áudio do sistema indisponível: {error}"));
            inner.status(format!("Áudio do sistema indisponível: {error}"));
            return;
        }
    };
    source.set_paused(true);
    let weak = Arc::downgrade(inner);
    let started = source.start(Box::new(move |packet| {
        if let Some(inner) = weak.upgrade() {
            on_audio_packet(&inner, packet);
        }
    }));
    if let Err(error) = started {
        log::error(&format!("Áudio do sistema indisponível: {error}"));
        inner.status(format!("Áudio do sistema indisponível: {error}"));
        return;
    }
    for notice in source.take_notices() {
        inner.status(notice);
    }
    *lock(&inner.audio) = Some(source);
    inner.update_audio_pause();
}

fn on_audio_packet(inner: &Inner, packet: AudioPacket) {
    let Some(fallback) = lock(&inner.sender).clone() else { return };
    let chunk = {
        let mut sequence = lock(&inner.audio_sequence);
        let frame_id = sequence.0;
        sequence.0 = sequence.0.wrapping_add(1);
        let (kind, payload) = if inner.audio_profile.redundant() {
            // Festa de música: cada datagrama leva o quadro atual e o anterior.
            let payload = audio_pair::pack(&packet.data, &sequence.1);
            sequence.1 = packet.data;
            (MediaPacketType::AudioPair, payload)
        } else {
            (MediaPacketType::Audio, packet.data)
        };
        let payload = match &inner.options().seal {
            Some(seal) => seal.seal(&payload),
            None => payload,
        };
        MediaChunk {
            header: MediaHeader {
                kind,
                packet_number: 0,
                frame_id,
                index: 0,
                count: 1,
                fec_group_size: 0,
                flags: 0,
                timestamp_us: packet.timestamp_us,
                payload_length: payload.len() as u16,
            },
            payload,
        }
    };
    let now = now_us();
    for viewer in inner.viewer_list().iter().filter(|v| v.is_watching() && v.state() == ViewerState::Streaming) {
        viewer.send_chunk(&fallback, &chunk, false);
        inner.audio_bytes.add((chunk.payload.len() + MediaHeader::SIZE + TAG_SIZE) as i64, now);
    }
}
