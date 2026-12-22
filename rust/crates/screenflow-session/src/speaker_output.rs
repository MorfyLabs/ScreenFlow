//! A saída de som que segue a saída padrão do Windows (o `AudioOutputs` da 1.8.5 com o que cada dono fazia ao trocar de
//! saída): o som das transmissões reabre com novas tentativas e avisa quem assiste (o `AudioPlayer`); a voz da chamada e o
//! retorno do microfone reabrem uma vez (o `VoiceOutput` e o `MicrophoneMonitor`); os sons do app abrem a cada som e não
//! acompanham nada (o `AppSoundPlayer`). Abrir de verdade fica com um [`RenderPlatform`] (o WASAPI no Windows).

use crate::media::NoticeSink;
use crate::stream_audio::{OutputOpener, PlaybackSource, SpeakerOutput};
use screenflow_media::audio::RetryBackoff;
use screenflow_room::log;
use std::any::Any;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Para que o Windows mostra cada saída do app: uma entrada própria no misturador de volume (1.8.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioRole {
    Voice,
    Notifications,
    Streams,
}

impl AudioRole {
    /// O identificador da sessão de som desta função (o mesmo da 1.8.5: o Windows guarda o volume por ele).
    pub fn session(self) -> u128 {
        match self {
            AudioRole::Voice => 0x5c1f6a52_6d3a_4b6e_9d1c_2f7a0e5b1a01,
            AudioRole::Notifications => 0x5c1f6a52_6d3a_4b6e_9d1c_2f7a0e5b1a02,
            AudioRole::Streams => 0x5c1f6a52_6d3a_4b6e_9d1c_2f7a0e5b1a03,
        }
    }

    /// O nome no misturador de volume do Windows.
    pub fn name(self) -> &'static str {
        match self {
            AudioRole::Voice => "ScreenFlow · Voz da chamada",
            AudioRole::Notifications => "ScreenFlow · Sons do aplicativo",
            AudioRole::Streams => "ScreenFlow · Transmissões",
        }
    }
}

/// O que fazer quando a saída padrão muda.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reopen {
    /// Reabre com novas tentativas (1, 2, 5, 10 s…) e avisa quem assiste se desistir e quando o som volta.
    Retry,
    /// Reabre uma vez; se falhar, registra com este começo de frase.
    Once(&'static str),
    /// Não acompanha (os sons do app abrem a cada som).
    Never,
}

/// Uma saída do app: latência pedida ao WASAPI, para que é (no registro) e a entrada no misturador.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputRole {
    pub role: AudioRole,
    pub latency_ms: i32,
    pub what: &'static str,
    pub reopen: Reopen,
}

impl OutputRole {
    /// O som das transmissões de quem assiste.
    pub const STREAMS: Self = Self { role: AudioRole::Streams, latency_ms: 20, what: "o som das transmissões", reopen: Reopen::Retry };
    /// A voz da chamada e da sala.
    pub const VOICE: Self = Self { role: AudioRole::Voice, latency_ms: 40, what: "a voz da chamada", reopen: Reopen::Once("Não deu para abrir a nova saída da voz") };
    /// "Ouvir meu microfone".
    pub const MIC_MONITOR: Self =
        Self { role: AudioRole::Voice, latency_ms: 20, what: "o retorno do microfone", reopen: Reopen::Once("Não deu para ouvir o microfone na nova saída") };

    /// Os sons do app (avisos, mensagens de voz, figurinhas): `what` diz o quê, para o registro.
    pub const fn app_sounds(what: &'static str, role: AudioRole) -> Self {
        Self { role, latency_ms: 60, what, reopen: Reopen::Never }
    }
}

/// O sistema por trás das saídas.
pub trait RenderPlatform: Send + Sync + 'static {
    /// Abre e começa a tocar `source` na saída `speaker_id` (nada, ou desligada: a padrão). Toca enquanto o valor
    /// devolvido existir.
    fn open(&self, source: PlaybackSource, speaker_id: Option<&str>, role: &OutputRole) -> Result<Box<dyn Any + Send>, String>;
    /// Avisa quando a saída padrão muda (enquanto o valor devolvido existir).
    fn watch_default_output(&self, changed: Box<dyn Fn() + Send + Sync>) -> Box<dyn Any + Send>;
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// O abridor de saídas desta função, para quem toca som ([`crate::stream_audio::DecodingPlayback`], a voz).
pub fn output_opener<P: RenderPlatform>(platform: Arc<P>, role: OutputRole) -> OutputOpener {
    Arc::new(move |source: PlaybackSource, speaker_id: Option<&str>, notice: NoticeSink| {
        Ok(Box::new(ReopeningOutput::open(platform.clone(), role, source, speaker_id, notice)?) as Box<dyn SpeakerOutput>)
    })
}

struct State {
    speaker_id: Option<String>,
    output: Option<Box<dyn Any + Send>>,
    disposed: bool,
}

struct Shared<P: RenderPlatform> {
    platform: Arc<P>,
    role: OutputRole,
    source: PlaybackSource,
    notice: NoticeSink,
    state: Mutex<State>,
    generation: AtomicU64,
}

/// Uma saída aberta que reabre quando a saída padrão muda ou a pessoa escolhe outra.
pub struct ReopeningOutput<P: RenderPlatform> {
    shared: Arc<Shared<P>>,
    watcher: Option<Box<dyn Any + Send>>,
}

impl<P: RenderPlatform> ReopeningOutput<P> {
    /// Abre já tocando. Falha se a saída não abrir (quem chama decide: quem assiste fica sem som, a voz não entra).
    pub fn open(platform: Arc<P>, role: OutputRole, source: PlaybackSource, speaker_id: Option<&str>, notice: NoticeSink) -> Result<Self, String> {
        let output = platform.open(source.clone(), speaker_id, &role)?;
        let state = State { speaker_id: speaker_id.map(str::to_string), output: Some(output), disposed: false };
        let shared = Arc::new(Shared { platform, role, source, notice, state: Mutex::new(state), generation: AtomicU64::new(0) });
        let watcher = (role.reopen != Reopen::Never).then(|| {
            let weak = Arc::downgrade(&shared);
            shared.platform.watch_default_output(Box::new(move || {
                if let Some(shared) = weak.upgrade() {
                    Shared::reopen(&shared);
                }
            }))
        });
        Ok(Self { shared, watcher })
    }
}

impl<P: RenderPlatform> SpeakerOutput for ReopeningOutput<P> {
    /// (1.8.3) A pessoa trocou a saída nos ajustes: passa a tocar na nova sem reconectar.
    fn set_speaker(&mut self, speaker_id: Option<&str>) {
        {
            let mut state = lock(&self.shared.state);
            if state.disposed || state.speaker_id.as_deref() == speaker_id {
                return;
            }
            state.speaker_id = speaker_id.map(str::to_string);
        }
        Shared::reopen(&self.shared);
    }
}

impl<P: RenderPlatform> Shared<P> {
    /// Fecha e abre de novo (depois de 400 ms: o driver ainda está trocando de dispositivo), numa thread própria.
    fn reopen(shared: &Arc<Self>) {
        let generation = shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let weak = Arc::downgrade(shared);
        let spawned = std::thread::Builder::new().name("ScreenFlow reabrir a saída de som".into()).spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            let Some(shared) = weak.upgrade() else { return };
            match shared.role.reopen {
                Reopen::Retry => shared.reopen_with_retries(generation),
                Reopen::Once(failed) => {
                    let mut state = lock(&shared.state);
                    if state.disposed {
                        return;
                    }
                    state.output = None;
                    match shared.platform.open(shared.source.clone(), state.speaker_id.as_deref(), &shared.role) {
                        Ok(output) => state.output = Some(output),
                        Err(error) => log::warn(&format!("{failed}: {error}")),
                    }
                }
                Reopen::Never => {}
            }
        });
        if let Err(error) = spawned {
            log::warn(&format!("Não deu para reabrir {}: {error}", shared.role.what));
        }
    }

    /// Se abrir falha, tenta de novo com espera crescente (1, 2, 5, 10 s…) em vez de ficar mudo para sempre; ao
    /// desistir, avisa e registra a causa. Um pedido mais novo cancela as tentativas deste.
    fn reopen_with_retries(&self, generation: u64) {
        let mut backoff = RetryBackoff::new(None);
        loop {
            let failure = {
                let mut state = lock(&self.state);
                if state.disposed || self.generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                log::info("Saída de áudio padrão mudou: tocando no novo dispositivo.");
                state.output = None;
                match self.platform.open(self.source.clone(), state.speaker_id.as_deref(), &self.role) {
                    Ok(output) => {
                        state.output = Some(output);
                        drop(state);
                        if backoff.retries() > 0 {
                            (self.notice)("O som voltou.".into());
                        }
                        return;
                    }
                    Err(failure) => failure,
                }
            };
            let Some(wait) = backoff.try_next() else {
                log::warn(&format!("Não deu para abrir a nova saída de áudio depois de {} tentativas: {failure}", backoff.max_retries() + 1));
                (self.notice)(format!("Sem som: não deu para abrir a saída de áudio ({failure}). O vídeo continua."));
                return;
            };
            log::warn(&format!(
                "Não deu para abrir a nova saída de áudio: {failure}. Tentando de novo em {:.0} s ({} de {}).",
                wait.as_secs_f64(),
                backoff.retries(),
                backoff.max_retries()
            ));
            std::thread::sleep(wait);
        }
    }
}

impl<P: RenderPlatform> Drop for ReopeningOutput<P> {
    fn drop(&mut self) {
        self.watcher = None;
        let output = {
            let mut state = lock(&self.shared.state);
            state.disposed = true;
            state.output.take()
        };
        drop(output);
    }
}
