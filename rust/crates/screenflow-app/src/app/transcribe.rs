//! Transcrever uma mensagem de voz neste PC. O reconhecimento roda num programa à parte (`ScreenFlow-Transcrever`), que
//! sai quando termina e devolve a memória. O texto fica só na memória: não é gravado nem registrado.

use super::App;
use crate::model::Transcript;
use crate::ui::dialog::Dialog;
use crate::ui::toast::ToastKind;
use screenflow_ffmpeg::audio::{Resampler, SampleFormat};
use screenflow_media::voice_note;
use screenflow_room::log;
use screenflow_update::speech_model::Package;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

const RATE: i32 = 16_000;

/// Para interromper: o aviso e, se o programa de fora estiver rodando, o processo dele.
#[derive(Clone, Default)]
pub(super) struct Stop {
    asked: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Stop {
    #[cfg(test)]
    pub(super) fn asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }

    fn now(&self) {
        self.asked.store(true, Ordering::SeqCst);
        if let Some(child) = self.child.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            let _ = child.kill();
        }
    }
}

/// Quem transforma o som em texto (nos testes, um de mentira).
pub(super) trait Speech: Send + Sync {
    /// O modelo já está neste PC.
    fn ready(&self) -> bool;
    /// Baixa e abre o modelo, contando em que pé está.
    fn fetch(&self, status: &dyn Fn(String), stop: &Stop) -> Result<(), String>;
    /// `audio`: mono, 16 kHz.
    fn transcribe(&self, audio: &[f32], stop: &Stop) -> Result<String, String>;
}

/// O de verdade: o programa ao lado do ScreenFlow e o modelo na pasta de dados.
pub(super) struct Helper {
    pub program: PathBuf,
    pub folder: PathBuf,
}

impl Helper {
    pub(super) fn new(data: &std::path::Path) -> Self {
        let name = if cfg!(windows) { "ScreenFlow-Transcrever.exe" } else { "ScreenFlow-Transcrever" };
        let program = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|folder| folder.join(name))).unwrap_or_else(|| name.into());
        Helper { program, folder: data.join("transcricao").join("parakeet-v3") }
    }

    /// Roda o programa de fora, entrega `input` e devolve o que ele escreveu.
    fn run(&self, args: &[&std::ffi::OsStr], input: Vec<u8>, stop: &Stop) -> Result<String, String> {
        let mut command = Command::new(&self.program);
        command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Sem janela preta, e com prioridade abaixo do normal para não atrapalhar o jogo nem a chamada.
            command.creation_flags(0x0800_0000 | 0x0000_4000);
        }
        let mut child = command.spawn().map_err(|e| format!("O transcritor não abriu ({e}). Reinstale o ScreenFlow."))?;
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        *stop.child.lock().unwrap_or_else(PoisonError::into_inner) = Some(child);
        let writer = std::thread::spawn(move || {
            if let Some(mut stdin) = stdin {
                let _ = stdin.write_all(&input);
            }
        });
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            stdout.map(|mut out| out.read_to_string(&mut text));
            text
        });
        let status = loop {
            let mut slot = stop.child.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(child) = slot.as_mut() else { break None };
            if stop.asked.load(Ordering::SeqCst) {
                let _ = child.kill();
            }
            match child.try_wait() {
                Ok(None) => {}
                done => {
                    *slot = None;
                    break done.ok().flatten();
                }
            }
            drop(slot);
            std::thread::sleep(Duration::from_millis(100));
        };
        let _ = writer.join();
        let text = reader.join().unwrap_or_default();
        match status {
            _ if stop.asked.load(Ordering::SeqCst) => Err("Cancelado.".into()),
            Some(status) if status.success() => Ok(text),
            _ => Err("O transcritor parou antes de terminar. Pode ser falta de memória (ele usa 1,3 GB).".into()),
        }
    }
}

impl Speech for Helper {
    fn ready(&self) -> bool {
        ["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"].iter().all(|name| self.folder.join(name).is_file())
    }

    fn fetch(&self, status: &dyn Fn(String), stop: &Stop) -> Result<(), String> {
        // Um nome por tentativa: a que acabou de ser cancelada ainda pode estar apagando o arquivo dela.
        static ATTEMPT: AtomicU32 = AtomicU32::new(0);
        // Um download de cada vez: o de segundo plano e o do botão não podem abrir o pacote na mesma pasta juntos.
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        if self.ready() {
            return Ok(());
        }
        remove_leftovers(&self.folder);
        let archive = self.folder.with_extension(format!("{}-{}.tar.bz2", std::process::id(), ATTEMPT.fetch_add(1, Ordering::SeqCst)));
        let package = Package::parakeet();
        let version = crate::updates::current_version();
        let mut shown = u64::MAX;
        package.download(
            version,
            &archive,
            &mut |read| {
                let percent = read * 100 / package.bytes;
                if percent != shown {
                    shown = percent;
                    status(format!("Baixando o reconhecimento de fala… {percent}%"));
                }
            },
            &stop.asked,
        )?;
        status("Preparando o reconhecimento de fala…".into());
        let result = self.run(&["extrair".as_ref(), archive.as_os_str(), self.folder.as_os_str()], Vec::new(), stop);
        let _ = std::fs::remove_file(&archive);
        match result {
            Err(_) if !stop.asked.load(Ordering::SeqCst) => Err("Não deu para abrir o pacote baixado. Confira se há pelo menos 1,2 GB livres no disco e tente de novo.".into()),
            result => result.map(drop),
        }
    }

    fn transcribe(&self, audio: &[f32], stop: &Stop) -> Result<String, String> {
        let input = audio.iter().flat_map(|s| s.to_le_bytes()).collect();
        self.run(&["transcrever".as_ref(), self.folder.as_os_str()], input, stop)
    }
}

/// Apaga pacotes que ficaram de um download interrompido (o app fechado no meio).
fn remove_leftovers(folder: &std::path::Path) {
    let (Some(parent), Some(name)) = (folder.parent(), folder.file_name().and_then(|n| n.to_str())) else { return };
    for entry in std::fs::read_dir(parent).into_iter().flatten().flatten() {
        if entry.file_name().to_str().is_some_and(|file| file.starts_with(name) && file.ends_with(".tar.bz2")) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[derive(Default)]
pub(super) struct Transcripts {
    pub(super) engine: Option<Arc<dyn Speech>>,
    states: HashMap<String, Transcript>,
    /// A que está sendo feita (uma de cada vez).
    running: Option<(String, Stop)>,
    changed: bool,
}

impl Transcripts {
    pub(super) fn new(engine: Option<Arc<dyn Speech>>) -> Self {
        Transcripts { engine, ..Default::default() }
    }

    pub(super) fn state(&self, id: &str) -> Option<&Transcript> {
        self.states.get(id)
    }

    pub(super) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    fn set(&mut self, id: &str, state: Transcript) {
        self.states.insert(id.to_owned(), state);
        self.changed = true;
    }

    pub(super) fn hide(&mut self, id: &str) {
        self.changed |= self.states.remove(id).is_some();
    }

    /// Interrompe a que está sendo feita.
    pub(super) fn cancel(&mut self) {
        if let Some((id, stop)) = self.running.take() {
            stop.now();
            self.hide(&id);
        }
    }
}

/// A pessoa desmarcou o reconhecimento de fala no instalador: o app não baixa sozinho.
const DECLINED: &str = "sem-transcricao.txt";

/// Quanto esperar depois de abrir antes de baixar em segundo plano, para não disputar com o começo.
const BACKGROUND_WAIT: Duration = Duration::from_secs(20);

impl App {
    /// (2.1.1) O reconhecimento de fala vem na instalação; numa atualização (silenciosa) ou se o download de lá falhou,
    /// o app baixa sozinho em segundo plano.
    pub(super) fn fetch_speech_in_background(&mut self) {
        let Some(engine) = self.transcripts.engine.clone() else { return };
        if engine.ready() || self.data.join(DECLINED).is_file() {
            return;
        }
        self.jobs.run(
            "reconhecimento de fala",
            move || {
                std::thread::sleep(BACKGROUND_WAIT);
                engine.fetch(&|_| {}, &Stop::default())
            },
            |app, _, result| match result {
                Ok(()) => app.toasts.push(ToastKind::Success, "Reconhecimento de fala pronto: o botão \"Transcrever\" já funciona."),
                // Sem internet, por exemplo: tenta de novo na próxima vez que abrir (ou no botão "Transcrever").
                Err(problem) => log::warn(&format!("O reconhecimento de fala não foi baixado: {problem}")),
            },
        );
    }

    /// "Transcrever": na primeira vez, pergunta antes de baixar o modelo.
    pub(super) fn transcribe_voice(&mut self, id: &str) {
        let Some(engine) = self.transcripts.engine.clone() else { return };
        if self.transcripts.running.is_some() {
            return self.toasts.push(ToastKind::Warning, "Espere a transcrição que está em andamento terminar.");
        }
        if engine.ready() {
            return self.start_transcription(id.to_owned());
        }
        let text = "O reconhecimento de fala ainda não está neste PC. O ScreenFlow baixa: 466 MB. Deixe 1,2 GB livres no disco (depois de pronto ele ocupa 640 MB).\n\nA transcrição é feita neste PC: o áudio não é enviado a lugar nenhum.";
        let id = id.to_owned();
        self.confirm(Dialog::confirm("Baixar para transcrever?", text, "Baixar", false), move |app, _| app.start_transcription(id));
    }

    fn start_transcription(&mut self, id: String) {
        let Some(engine) = self.transcripts.engine.clone() else { return };
        let Some((voice, local)) = self.voice_source(&id) else { return };
        let blobs = self.rooms.blobs();
        if self.transcripts.running.is_some() {
            return;
        }
        let stop = Stop::default();
        self.transcripts.running = Some((id.clone(), stop.clone()));
        self.transcripts.set(&id, Transcript::Working("Transcrevendo…".into()));
        let post = self.jobs.post();
        let key = id.clone();
        let working = stop.clone();
        self.jobs.run(
            "transcrever",
            move || {
                let data = local.or_else(|| blobs.and_then(|blobs| blobs.get(&voice.id))).ok_or("O áudio não está mais neste PC.")?;
                let samples = super::voice_notes::decode(&data, &voice).ok_or("Este áudio não abre.")?;
                let report = |text: String| {
                    let (key, stop) = (key.clone(), working.clone());
                    post.send(move |app, _| {
                        if !stop.asked.load(Ordering::SeqCst) {
                            app.transcripts.set(&key, Transcript::Working(text));
                        }
                    });
                };
                if !engine.ready() {
                    engine.fetch(&report, &working)?;
                    report("Transcrevendo…".into());
                }
                engine.transcribe(&to_16k(&samples)?, &working)
            },
            move |app, ctx, result: Result<String, String>| {
                // Cancelada: outra pode já ter começado.
                if stop.asked.load(Ordering::SeqCst) {
                    return;
                }
                app.transcripts.running = None;
                let state = match result {
                    Ok(text) if text.trim().is_empty() => Transcript::Failed("Não encontrei fala neste áudio.".into()),
                    Ok(text) => Transcript::Done(text.trim().to_owned()),
                    Err(problem) => Transcript::Failed(problem),
                };
                app.transcripts.set(&id, state);
                ctx.request_repaint();
            },
        );
    }
}

fn to_16k(samples: &[f32]) -> Result<Vec<f32>, String> {
    let mut resampler = Resampler::new(voice_note::SAMPLE_RATE, 1, SampleFormat::F32, RATE, 1)?;
    let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    Ok(resampler.convert(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// O programa e o modelo de verdade. Não roda no CI (o modelo tem quase 500 MB): só com `SCREENFLOW_STT_PROGRAM`,
    /// `SCREENFLOW_STT_PACKAGE` (o .tar.bz2) e `SCREENFLOW_STT_AUDIO` (f32 mono 16 kHz).
    #[test]
    fn the_real_helper_extracts_transcribes_and_cancels() {
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let (Some(program), Some(package), Some(audio)) = (var("SCREENFLOW_STT_PROGRAM"), var("SCREENFLOW_STT_PACKAGE"), var("SCREENFLOW_STT_AUDIO")) else { return };
        let folder = std::env::temp_dir().join(format!("sf transcrição {}", std::process::id())).join("parakeet-v3");
        let helper = Helper { program, folder: folder.clone() };
        assert!(!helper.ready());
        helper.run(&["extrair".as_ref(), package.as_os_str(), folder.as_os_str()], Vec::new(), &Stop::default()).unwrap();
        assert!(helper.ready());
        let audio: Vec<f32> = std::fs::read(audio).unwrap().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let text = helper.transcribe(&audio, &Stop::default()).unwrap();
        println!("{text}");
        assert!(text.len() > 40);
        let stop = Stop::default();
        let (other, asked) = (stop.clone(), std::time::Instant::now());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            other.now();
        });
        assert_eq!(helper.transcribe(&audio, &stop), Err("Cancelado.".into()));
        assert!(asked.elapsed() < Duration::from_secs(5) && stop.child.lock().unwrap().is_none(), "o programa morreu e foi recolhido");
        std::fs::remove_dir_all(folder.parent().unwrap()).unwrap();
    }
}
