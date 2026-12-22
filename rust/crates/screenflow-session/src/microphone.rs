//! O microfone da voz (o `MicrophoneInput` da 1.8.5): o som do microfone convertido para 48 kHz mono com o swresample,
//! com um filtro que tira o ronco grave (vento, mesa), em quadros de 20 ms. Sem um microfone escolhido, segue o padrão do
//! Windows e troca sozinho quando ele muda; se o microfone para com erro, reabre. Abrir de verdade fica com um
//! [`MicPlatform`] (o WASAPI no Windows).

use crate::system_audio::{PcmCapture, PcmFormat, widen};
use crate::voice_engine::{FrameSink, VoiceInput};
use screenflow_ffmpeg::audio::{Resampler, SampleFormat, voice_format};
use screenflow_room::log;
use std::any::Any;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// O sistema por trás do microfone.
pub trait MicPlatform: Send + Sync + 'static {
    /// Abre o microfone `device_id` (nada, ou um que não existe mais: o padrão do Windows). Devolve a captura e o nome
    /// do microfone.
    fn open(&self, device_id: Option<&str>) -> Result<(Box<dyn PcmCapture>, String), String>;
    /// Avisa quando o microfone padrão muda (enquanto o valor devolvido existir).
    fn watch_default_input(&self, changed: Box<dyn Fn() + Send + Sync>) -> Box<dyn Any + Send>;
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Core {
    capture: Option<Box<dyn PcmCapture>>,
    /// Muda a cada microfone aberto: um bloco de um microfone antigo é ignorado.
    capture_id: u64,
    next_id: u64,
    format: PcmFormat,
    resampler: Option<Resampler>,
    description: String,
    frame: Vec<f32>,
    fill: usize,
    high_pass_in: f32,
    high_pass_out: f32,
    frames: Option<FrameSink>,
    started: bool,
    disposed: bool,
}

struct Shared<P: MicPlatform> {
    platform: Arc<P>,
    device_id: Option<String>,
    core: Mutex<Core>,
}

/// O microfone (para a voz da sala e da chamada).
pub struct MicrophoneInput<P: MicPlatform> {
    shared: Arc<Shared<P>>,
    watcher: Option<Box<dyn Any + Send>>,
}

impl<P: MicPlatform> MicrophoneInput<P> {
    pub fn new(platform: Arc<P>, device_id: Option<&str>) -> Result<Self, String> {
        let core = Core {
            capture: None,
            capture_id: 0,
            next_id: 1,
            format: PcmFormat { sample_rate: voice_format::SAMPLE_RATE, channels: 1, bits: 32, float: true },
            resampler: None,
            description: String::new(),
            frame: vec![0.0; voice_format::FRAME_SAMPLES as usize],
            fill: 0,
            high_pass_in: 0.0,
            high_pass_out: 0.0,
            frames: None,
            started: false,
            disposed: false,
        };
        let shared = Arc::new(Shared { platform, device_id: device_id.map(str::to_string), core: Mutex::new(core) });
        Shared::open(&shared, &mut lock(&shared.core))?;
        let watcher = device_id.is_none().then(|| {
            let weak = Arc::downgrade(&shared);
            shared.platform.watch_default_input(Box::new(move || {
                if let Some(shared) = weak.upgrade() {
                    Shared::restart(&shared, "microfone padrão mudou");
                }
            }))
        });
        Ok(Self { shared, watcher })
    }
}

impl<P: MicPlatform> VoiceInput for MicrophoneInput<P> {
    fn description(&self) -> String {
        lock(&self.shared.core).description.clone()
    }

    fn start(&mut self, frames: FrameSink) {
        let mut core = lock(&self.shared.core);
        core.frames = Some(frames);
        core.started = true;
        if let Err(error) = Shared::start_capture(&self.shared, &mut core) {
            log::warn(&format!("O microfone não ligou: {error}"));
        }
    }
}

impl<P: MicPlatform> Shared<P> {
    fn open(shared: &Arc<Self>, core: &mut Core) -> Result<(), String> {
        let (capture, name) = shared.platform.open(shared.device_id.as_deref())?;
        let mut format = capture.format();
        format.channels = format.channels.max(1);
        let sample_format = if format.float && format.bits == 32 {
            SampleFormat::F32
        } else {
            match format.bits {
                16 => SampleFormat::S16,
                32 => SampleFormat::S32,
                _ => SampleFormat::F32,
            }
        };
        core.resampler = Some(Resampler::new(format.sample_rate, format.channels, sample_format, voice_format::SAMPLE_RATE, 1)?);
        core.format = format;
        core.capture_id = core.next_id;
        core.next_id += 1;
        core.capture = Some(capture);
        core.description = format!("{name} · {} Hz, {} canais → Opus {} kbps", format.sample_rate, format.channels, voice_format::BITRATE_KBPS);
        log::info(&format!("Microfone da voz: {}", core.description));
        Ok(())
    }

    fn start_capture(shared: &Arc<Self>, core: &mut Core) -> Result<(), String> {
        let id = core.capture_id;
        let Some(capture) = core.capture.as_mut() else { return Ok(()) };
        let (data, stopped) = (Arc::downgrade(shared), Arc::downgrade(shared));
        capture.start(
            Box::new(move |bytes: &[u8]| {
                if let Some(shared) = data.upgrade() {
                    shared.on_data(id, bytes);
                }
            }),
            Box::new(move |error: String| {
                let Some(shared) = stopped.upgrade() else { return };
                {
                    let core = lock(&shared.core);
                    if core.disposed || core.capture_id != id {
                        return;
                    }
                }
                log::warn(&format!("O microfone parou: {error}"));
                Shared::restart(&shared, "o microfone parou");
            }),
        )
    }

    fn on_data(&self, id: u64, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut core = lock(&self.core);
        let core = &mut *core;
        if core.disposed || core.capture_id != id || core.capture.is_none() {
            return;
        }
        let format = core.format;
        let bytes_per_frame = (format.bits / 8 * format.channels).max(1) as usize;
        let frames = bytes.len() / bytes_per_frame;
        if frames == 0 {
            return;
        }
        let widened;
        let input = if format.bits == 24 {
            widened = widen(&bytes[..frames * bytes_per_frame]);
            &widened[..]
        } else {
            bytes
        };
        let Some(resampler) = core.resampler.as_mut() else { return };
        let samples = resampler.convert(input);
        for sample in samples {
            // Passa-altas de 1ª ordem (~90 Hz): tira ronco e "pop" de ar sem mexer na voz.
            let filtered = 0.988 * (core.high_pass_out + sample - core.high_pass_in);
            core.high_pass_in = sample;
            core.high_pass_out = filtered;
            core.frame[core.fill] = filtered;
            core.fill += 1;
            if core.fill < core.frame.len() {
                continue;
            }
            core.fill = 0;
            if let Some(frames) = core.frames.as_mut() {
                frames(&core.frame);
            }
        }
    }

    /// Fecha o microfone atual e abre outro (o padrão do Windows mudou, ou ele parou). O antigo é solto fora da trava: a
    /// thread dele pode estar entregando um bloco e esperando a mesma trava.
    fn restart(shared: &Arc<Self>, reason: &'static str) {
        let weak = Arc::downgrade(shared);
        let spawned = std::thread::Builder::new().name("ScreenFlow reabrir o microfone".into()).spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            let Some(shared) = weak.upgrade() else { return };
            let old = {
                let mut core = lock(&shared.core);
                if core.disposed {
                    return;
                }
                log::info(&format!("Reabrindo o microfone ({reason})."));
                core.capture.take()
            };
            drop(old);
            let mut core = lock(&shared.core);
            if core.disposed || core.capture.is_some() {
                return;
            }
            let opened = Shared::open(&shared, &mut core).and_then(|()| if core.started { Shared::start_capture(&shared, &mut core) } else { Ok(()) });
            if let Err(error) = opened {
                log::warn(&format!("Não deu para reabrir o microfone: {error}"));
            }
        });
        if let Err(error) = spawned {
            log::warn(&format!("Não deu para reabrir o microfone: {error}"));
        }
    }
}

impl<P: MicPlatform> Drop for MicrophoneInput<P> {
    fn drop(&mut self) {
        self.watcher = None;
        let capture = {
            let mut core = lock(&self.shared.core);
            core.disposed = true;
            core.capture.take()
        };
        drop(capture);
    }
}
