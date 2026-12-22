//! As saídas de som do app (o `AudioOutputs` e a `SessionWasapiOut` da 1.8.3): WASAPI compartilhado, por eventos, com um
//! identificador de sessão e um nome próprios para cada função (voz, avisos, transmissões), então cada uma aparece com o
//! volume dela no misturador do Windows. O formato da fonte (48 kHz estéreo float) vai direto ao Windows, que converte
//! para o do dispositivo. Sem escolha, ou com a escolhida desligada, toca na padrão; se a sessão própria não abrir, abre
//! sem ela.
//!
//! Diferença da versão em C#: lá a saída de reserva é o `WasapiOut` do NAudio, que converte o formato com um
//! reamostrador dele; aqui a reserva é a mesma saída sem a sessão própria, e quem converte é o Windows (o mesmo
//! `AUTOCONVERTPCM` da saída principal).

use crate::com::{self, Shared};
use crate::mixer;
use crate::watch::OutputWatcher;
use screenflow_room::log;
use screenflow_session::speaker_output::{OutputRole, RenderPlatform};
use screenflow_session::stream_audio::PlaybackSource;
use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE,
    IAudioClient, IAudioRenderClient, IAudioSessionControl, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, WAVEFORMATEX, eMultimedia, eRender,
};
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentThread, SetEvent, SetThreadPriority, THREAD_PRIORITY_HIGHEST, WaitForSingleObject};
use windows::core::{GUID, HSTRING};

fn text(error: windows::core::Error) -> String {
    let message = error.message();
    if message.trim().is_empty() { format!("{:?}", error.code()) } else { message.trim().to_string() }
}

/// As saídas de som do Windows, para o [`screenflow_session::speaker_output::output_opener`].
#[derive(Default)]
pub struct WindowsSpeakers;

impl RenderPlatform for WindowsSpeakers {
    fn open(&self, source: PlaybackSource, speaker_id: Option<&str>, role: &OutputRole) -> Result<Box<dyn Any + Send>, String> {
        Ok(Box::new(start(source, speaker_id, role)?))
    }

    fn watch_default_output(&self, changed: Box<dyn Fn() + Send + Sync>) -> Box<dyn Any + Send> {
        Box::new(OutputWatcher::new(changed))
    }
}

/// Abre e começa a tocar `source`. Toca enquanto o resultado existir.
pub fn start(source: PlaybackSource, speaker_id: Option<&str>, role: &OutputRole) -> Result<RenderStream, String> {
    com::ensure();
    let device = find_device(speaker_id, role.what)?;
    let session = GUID::from_u128(role.role.session());
    match RenderStream::open(&device, source.clone(), role, Some(session)) {
        Ok(stream) => Ok(stream),
        Err(error) => {
            log::warn(&format!("Saída com sessão própria para {} não abriu ({error}); usando a saída comum do Windows.", role.what));
            RenderStream::open(&device, source, role, None)
        }
    }
}

fn find_device(speaker_id: Option<&str>, what: &str) -> Result<IMMDevice, String> {
    // SAFETY: chamadas COM com objetos válidos.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(text)?;
        if let Some(id) = speaker_id.filter(|id| !id.is_empty()) {
            match enumerator.GetDevice(&HSTRING::from(id)) {
                Ok(device) => {
                    if device.GetState().is_ok_and(|state| state == DEVICE_STATE_ACTIVE) {
                        return Ok(device);
                    }
                    log::info(&format!("A saída escolhida para {what} não está ligada; usando a padrão do Windows."));
                }
                Err(error) => log::info(&format!("A saída escolhida para {what} não está disponível ({}); usando a padrão do Windows.", text(error))),
            }
        }
        enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia).map_err(text)
    }
}

/// Um evento do Windows (auto-reset) que fecha ao sair.
struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: handle criado por CreateEventW e fechado uma vez.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Uma saída tocando.
pub struct RenderStream {
    client: Arc<Shared<IAudioClient>>,
    event: Arc<Shared<Event>>,
    stop: Arc<AtomicBool>,
    done: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
    /// Enquanto viver, o mixer ajusta o volume desta saída.
    _volume: Option<Arc<Shared<ISimpleAudioVolume>>>,
}

/// O nome, o ícone e o grupo que o Windows mostra para a sessão desta função. Cada função ganha o próprio grupo: sem
/// isso o misturador junta tudo o que é do mesmo processo numa barra só. Só enfeite: se falhar, o som toca do mesmo jeito.
fn apply_name(control: &IAudioSessionControl, session: GUID, name: &str) {
    // SAFETY: controle válido; as strings vivem durante a chamada.
    unsafe {
        if let Err(error) = control.SetDisplayName(&HSTRING::from(name), std::ptr::null()) {
            log::debug(&format!("Nome da sessão de áudio não aplicado: {}", text(error)));
            return;
        }
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        if let Err(error) = control.SetIconPath(&HSTRING::from(exe), std::ptr::null()) {
            log::debug(&format!("Ícone da sessão de áudio não aplicado: {}", text(error)));
        }
        if let Err(error) = control.SetGroupingParam(&session, std::ptr::null()) {
            log::debug(&format!("Grupo da sessão de áudio não aplicado: {}", text(error)));
        }
    }
}

impl RenderStream {
    fn open(device: &IMMDevice, source: PlaybackSource, role: &OutputRole, session: Option<GUID>) -> Result<Self, String> {
        let latency_ms = role.latency_ms.clamp(10, 200) as i64;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
            nChannels: 2,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 48_000 * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let name = role.role.name();
        // SAFETY: chamadas COM com objetos válidos; o formato e o GUID vivem durante a chamada; o evento vive enquanto
        // a saída existir.
        let (client, render, event, buffer_frames) = unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(text)?;
            let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, latency_ms * 10_000, 0, &format, session.as_ref().map(|g| g as *const GUID)).map_err(text)?;
            let event = Arc::new(Shared(Event(CreateEventW(None, false, false, None).map_err(text)?)));
            client.SetEventHandle(event.0.0).map_err(text)?;
            let render: IAudioRenderClient = client.GetService().map_err(text)?;
            let frames = client.GetBufferSize().map_err(text)?;
            (client, render, event, frames)
        };
        // O controle e o volume desta sessão vêm do próprio fluxo (sem procurar entre as sessões do Windows).
        let mut volume = None;
        if let Some(session) = session {
            // SAFETY: cliente inicializado.
            match unsafe { client.GetService::<IAudioSessionControl>() } {
                Ok(control) => apply_name(&control, session, name),
                Err(error) => log::debug(&format!("Nome da sessão de áudio não aplicado: {}", text(error))),
            }
            // SAFETY: idem.
            match unsafe { client.GetService::<ISimpleAudioVolume>() } {
                Ok(service) => {
                    let service = Arc::new(Shared(service));
                    mixer::opened(role.role, &service);
                    volume = Some(service);
                }
                Err(error) => log::warn(&format!("O volume de {name} não vai seguir o mixer: {}", text(error))),
            }
        }
        let client = Arc::new(Shared(client));
        let (stop, done) = (Arc::new(AtomicBool::new(false)), Arc::new((Mutex::new(false), Condvar::new())));
        let wait_ms = (latency_ms * 4).max(200) as u32;
        let thread = {
            let (client, render, event, stop, done) = (client.clone(), Shared(render), event.clone(), stop.clone(), done.clone());
            std::thread::Builder::new()
                .name(format!("Saída de som ({name})"))
                .spawn(move || {
                    // O envoltório inteiro entra na thread (não só o objeto de dentro, que não é `Send`).
                    let (client, render, event) = (client, render, event);
                    com::ensure();
                    // SAFETY: muda só a prioridade desta thread.
                    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
                    let failure = render_loop(&client.0, &render.0, &event.0, &source, buffer_frames, wait_ms, &stop);
                    if let Err(error) = failure {
                        log::warn(&format!("A saída de som \"{name}\" parou: {error}"));
                    }
                    // SAFETY: parar duas vezes não faz mal.
                    let _ = unsafe { client.0.Stop() };
                    let (flag, signal) = &*done;
                    *flag.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = true;
                    signal.notify_all();
                })
                .map_err(|e| e.to_string())?
        };
        Ok(Self { client, event, stop, done, thread: Some(thread), _volume: volume })
    }
}

fn render_loop(
    client: &IAudioClient, render: &IAudioRenderClient, event: &Event, source: &PlaybackSource, buffer_frames: u32, wait_ms: u32, stop: &Arc<AtomicBool>,
) -> Result<(), String> {
    let mut scratch = Vec::<f32>::new();
    fill(render, source, buffer_frames, &mut scratch)?;
    // SAFETY: cliente inicializado.
    unsafe { client.Start() }.map_err(text)?;
    while !stop.load(Ordering::SeqCst) {
        // Sem evento por um tempo (dispositivo parado): tenta de novo.
        // SAFETY: evento válido enquanto a saída existir.
        if unsafe { WaitForSingleObject(event.0, wait_ms) } != WAIT_OBJECT_0 {
            continue;
        }
        if stop.load(Ordering::SeqCst) {
            break;
        }
        // SAFETY: cliente válido.
        let padding = unsafe { client.GetCurrentPadding() }.map_err(text)?;
        let free = buffer_frames.saturating_sub(padding);
        if free > 0 {
            fill(render, source, free, &mut scratch)?;
        }
    }
    Ok(())
}

fn fill(render: &IAudioRenderClient, source: &PlaybackSource, frames: u32, scratch: &mut Vec<f32>) -> Result<(), String> {
    let samples = frames as usize * 2;
    scratch.resize(samples, 0.0);
    source.read(&mut scratch[..samples]);
    // SAFETY: o GetBuffer devolve espaço para `frames` quadros de 8 bytes, válido até o ReleaseBuffer.
    unsafe {
        let buffer = render.GetBuffer(frames).map_err(text)?;
        std::ptr::copy_nonoverlapping(scratch.as_ptr() as *const u8, buffer, samples * 4);
        render.ReleaseBuffer(frames, 0).map_err(text)
    }
}

impl Drop for RenderStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // SAFETY: evento válido (o Arc está aqui).
        let _ = unsafe { SetEvent(self.event.0.0) };
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != std::thread::current().id()
        {
            let (flag, signal) = &*self.done;
            let guard = flag.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let (guard, _) = signal.wait_timeout_while(guard, Duration::from_secs(2), |done| !*done).unwrap_or_else(std::sync::PoisonError::into_inner);
            if *guard {
                drop(guard);
                let _ = thread.join();
            }
        }
        com::ensure();
        // SAFETY: cliente válido; parar e zerar depois da thread sair.
        unsafe {
            let _ = self.client.0.Stop();
            let _ = self.client.0.Reset();
        }
    }
}
