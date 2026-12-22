//! "Testar microfone" e "Ouvir meu microfone" das Configurações › Voz e áudio.

use super::App;
use crate::pages::settings::{MIC_MONITOR_TEXT, MIC_TEST_TEXT, MicView, Nav};
use egui::Context;
use screenflow_media::audio::{MixQueue, VoiceGate};
use screenflow_media::voice::VoiceProcessor;
use screenflow_media::voice_note::SAMPLE_RATE;
use screenflow_room::log;
use screenflow_session::speaker_output::OutputRole;
use screenflow_session::stream_audio::{PlaybackSource, SpeakerOutput};
use screenflow_session::voice_engine::VoiceInput;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

const TICK: Duration = Duration::from_millis(33);
/// Quanto a barra desce por volta (ela sobe na hora).
const FALL: f32 = 0.04;
/// O som do retorno começa com 40 ms guardados e nunca atrasa mais que 200 ms.
const PREBUFFER: usize = 1920;
const MAX_QUEUE: usize = 9600;

/// O teste em andamento.
enum Test {
    Opening,
    /// Já na voz, mostra o volume da própria chamada.
    Call,
    /// O volume medido (os bits de um `f64`) e o microfone, que fecha ao sair de escopo.
    Own(Arc<AtomicU64>, Box<dyn VoiceInput>),
}

/// O retorno: o microfone para antes da saída.
struct Monitor {
    _input: Box<dyn VoiceInput>,
    _output: Box<dyn SpeakerOutput>,
    processor: Arc<Mutex<(VoiceProcessor, VoiceGate)>>,
}

#[derive(Default)]
pub(super) struct MicTest {
    test: Option<Test>,
    shown: f32,
    problem: Option<String>,
    monitor: Option<Monitor>,
    /// Abrindo o retorno: muda a cada pedido (e ao sair da tela), e o que abre fora de hora fecha.
    turn: u64,
    opening: bool,
    monitor_problem: Option<String>,
}

/// Fechar o microfone espera a thread dele: fora da tela.
fn close(what: impl Send + 'static) {
    let _ = std::thread::Builder::new().name("fechar o microfone".into()).spawn(move || drop(what));
}

impl App {
    pub(super) fn toggle_mic_test(&mut self) {
        if self.mic.test.is_some() {
            return self.stop_mic_test();
        }
        self.mic.problem = None;
        if self.rooms.voice_room().is_some() {
            self.mic.test = Some(Test::Call);
            return;
        }
        let Some(open) = self.platform.microphone().filter(|_| self.online) else { return };
        self.mic.test = Some(Test::Opening);
        let draft = &self.model.settings.draft;
        let (device, gain) = (draft.microphone_id.clone(), draft.mic_gain_db);
        let start = move || {
            let mut input = open(device.as_deref())?;
            let level = Arc::new(AtomicU64::new((-100f64).to_bits()));
            let (shared, mut processor, mut gate) = (level.clone(), VoiceProcessor::new(SAMPLE_RATE), VoiceGate::new());
            processor.set_manual_gain_db(gain);
            // Como na voz: o volume do microfone entra antes do portão (a barra mostra o que o portão vê).
            input.start(Box::new(move |samples| {
                let mut frame = samples.to_vec();
                processor.apply_manual_gain(&mut frame);
                gate.process(&frame);
                shared.store(gate.level_db().to_bits(), Ordering::Relaxed);
            }));
            Ok::<_, String>((level, input))
        };
        self.jobs.run("testar o microfone", start, |app, _, opened| {
            if !matches!(app.mic.test, Some(Test::Opening)) {
                return close(opened);
            }
            match opened {
                Ok((level, input)) => app.mic.test = Some(Test::Own(level, input)),
                Err(problem) => {
                    log::warn(&format!("Teste do microfone: {problem}"));
                    app.mic.test = None;
                    app.mic.problem = Some(problem);
                }
            }
        });
    }

    fn stop_mic_test(&mut self) {
        self.mic.shown = 0.0;
        if let Some(Test::Own(level, input)) = self.mic.test.take() {
            close((level, input));
        }
    }

    pub(super) fn toggle_mic_monitor(&mut self) {
        if self.mic.monitor.is_some() {
            return self.stop_monitor();
        }
        let Some((open, speaker)) = self.platform.microphone().zip(self.platform.output(OutputRole::MIC_MONITOR)).filter(|_| self.online && !self.mic.opening) else { return };
        self.mic.opening = true;
        self.mic.monitor_problem = None;
        self.mic.turn += 1;
        let (turn, draft) = (self.mic.turn, &self.model.settings.draft);
        let (microphone, output_id) = (draft.microphone_id.clone(), draft.speaker_id.clone());
        let mut processor = VoiceProcessor::new(SAMPLE_RATE);
        processor.set_manual_gain_db(draft.mic_gain_db);
        processor.auto_gain = draft.voice_auto_gain;
        let mut gate = VoiceGate::new();
        gate.sensitivity = draft.voice_sensitivity;
        let start = move || {
            let queue = Arc::new(Mutex::new(MixQueue::new(1, PREBUFFER, MAX_QUEUE).ok_or("A saída do retorno não abriu.")?));
            let source = queue.clone();
            let reader = PlaybackSource::new(Arc::new(move |out: &mut [f32]| {
                let mut mono = vec![0.0; out.len() / 2];
                let frames = mono.len();
                source.lock().unwrap_or_else(PoisonError::into_inner).mix_into(&mut mono, frames);
                for (pair, sample) in out.chunks_mut(2).zip(&mono) {
                    pair.fill(*sample);
                }
                out.len()
            }));
            let output = speaker(reader, output_id.as_deref(), Box::new(|notice| log::info(&format!("Ouvir o microfone: {notice}"))))?;
            let mut input = open(microphone.as_deref())?;
            let processor = Arc::new(Mutex::new((processor, gate)));
            let shared = processor.clone();
            // O mesmo caminho da voz: volume do microfone, portão, ajuste automático, compressor e limitador.
            input.start(Box::new(move |samples| {
                let mut frame = samples.to_vec();
                {
                    let (processor, gate) = &mut *shared.lock().unwrap_or_else(PoisonError::into_inner);
                    processor.apply_manual_gain(&mut frame);
                    gate.process(&frame);
                    let speech = gate.level_db() >= gate.threshold_db();
                    processor.process(&mut frame, speech);
                }
                queue.lock().unwrap_or_else(PoisonError::into_inner).push(&frame);
            }));
            Ok::<_, String>(Monitor { _input: input, _output: output, processor })
        };
        self.jobs.run("ouvir o microfone", start, move |app, _, opened| {
            if app.mic.turn != turn {
                return close(opened);
            }
            app.mic.opening = false;
            match opened {
                Ok(monitor) => app.mic.monitor = Some(monitor),
                Err(problem) => {
                    log::warn(&format!("Ouvir o microfone: {problem}"));
                    app.mic.monitor_problem = Some(problem);
                }
            }
        });
    }

    fn stop_monitor(&mut self) {
        self.mic.turn += 1;
        self.mic.opening = false;
        if let Some(monitor) = self.mic.monitor.take() {
            close(monitor);
        }
    }

    /// Fora da tela da voz, nenhum dos dois continua.
    pub(super) fn sync_mic_test(&mut self) {
        let shown = self.model.settings.open && self.model.settings.nav == Nav::Voice && !self.desk.hidden;
        if !shown && (self.mic.test.is_some() || self.mic.monitor.is_some() || self.mic.opening) {
            self.stop_mic_test();
            self.stop_monitor();
        }
    }

    /// O que o cartão da voz mostra agora.
    pub(super) fn mic_view(&mut self, ctx: &Context) -> MicView {
        let db = match &self.mic.test {
            Some(Test::Call) => match self.rooms.voice_room().and_then(|room| room.voice()) {
                Some(voice) => voice.input_level_db(),
                None => -100.0,
            },
            Some(Test::Own(level, _)) => f64::from_bits(level.load(Ordering::Relaxed)),
            _ => -100.0,
        };
        let draft = &self.model.settings.draft;
        if let Some(monitor) = &self.mic.monitor {
            let (processor, gate) = &mut *monitor.processor.lock().unwrap_or_else(PoisonError::into_inner);
            processor.set_manual_gain_db(draft.mic_gain_db);
            processor.auto_gain = draft.voice_auto_gain;
            gate.sensitivity = draft.voice_sensitivity;
        }
        let level = ((db + 60.0) / 60.0).clamp(0.0, 1.0) as f32;
        self.mic.shown = level.max(self.mic.shown - FALL);
        let above = db >= -30.0 - draft.voice_sensitivity.clamp(0.0, 1.0) * 30.0;
        let testing = matches!(self.mic.test, Some(Test::Call | Test::Own(..)));
        if testing {
            ctx.request_repaint_after(TICK);
        }
        let test_text = match &self.mic.problem {
            _ if testing && above => ("Passando da marca: é assim que a sua voz vai para os outros.".to_owned(), "Success"),
            _ if testing && db > -100.0 => ("Abaixo da marca: isso não vai pela rede (silêncio e ruído ficam de fora).".to_owned(), "TextSubtle"),
            _ if testing => ("Ouvindo o microfone… fale normalmente.".to_owned(), "TextSubtle"),
            Some(problem) => (problem.clone(), "Danger"),
            None => (MIC_TEST_TEXT.to_owned(), "TextSubtle"),
        };
        let monitor_text = match &self.mic.monitor_problem {
            _ if self.mic.monitor.is_some() => {
                ("Você está se ouvindo. Use fone de ouvido: na caixa de som o microfone capta o próprio som e começa a apitar.".to_owned(), "Success")
            }
            Some(problem) => (problem.clone(), "Danger"),
            None => (MIC_MONITOR_TEXT.to_owned(), "TextSubtle"),
        };
        MicView { level: if testing { self.mic.shown } else { 0.0 }, testing: self.mic.test.is_some(), test_text, monitoring: self.mic.monitor.is_some(), monitor_text }
    }
}
