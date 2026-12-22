//! As capturas de som do PC: o loopback normal da saída padrão com buffer curto (o `LowLatencyLoopbackCapture` da 1.8.5,
//! um `WasapiCapture` do NAudio com 30 ms e leitura a cada metade do buffer) e o loopback de processo (o
//! `ProcessLoopbackCapture`: "tudo menos este processo e os filhos" ou "só ele e os filhos", com o evento do WASAPI) e
//! o microfone (o `WasapiCapture(device, true, 20)` do `MicrophoneInput`).

use crate::com::{self, Shared};
use screenflow_session::system_audio::{PcmCapture, PcmFormat, PcmSink, StoppedSink};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, E_FAIL, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eConsole, eMultimedia, eRender,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::core::{HRESULT, HSTRING, IUnknown, Interface, Ref, implement};

/// 100 ns por milissegundo (o `ReftimesPerMillisec` do NAudio).
const REFTIMES_PER_MS: i64 = 10_000;
/// O loopback normal: 30 ms de buffer (o NAudio usa 100 ms e lê a cada 50 ms).
const LOOPBACK_BUFFER_MS: i64 = 30;
/// O loopback de processo: 500 ms em unidades de 100 ns, só capacidade, não atrasa nada.
const PROCESS_BUFFER: i64 = 5_000_000;
/// Espera pelo evento do WASAPI no loopback de processo; cobre o caso de ele não vir.
const EVENT_WAIT_MS: u32 = 20;
/// O microfone: 20 ms de buffer com o evento do WASAPI.
const MICROPHONE_BUFFER_MS: i64 = 20;
/// O Windows tem até isso para responder à ativação do loopback de processo.
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(5);

const ACTIVATION_TYPE_PROCESS_LOOPBACK: i32 = 1;
const MODE_INCLUDE_TREE: i32 = 0;
const MODE_EXCLUDE_TREE: i32 = 1;
const VT_BLOB: u16 = 65;

/// O formato pedido ao Windows no loopback de processo (ele converte sozinho): 48 kHz estéreo float, o mesmo do Opus.
pub const PROCESS_FORMAT: PcmFormat = PcmFormat { sample_rate: 48_000, channels: 2, bits: 32, float: true };

fn text(error: windows::core::Error) -> String {
    let message = error.message();
    if message.trim().is_empty() { format!("{:?}", error.code()) } else { message.trim().to_string() }
}

/// Por que o microfone não abriu, para mostrar a quem usa.
fn microphone_problem(error: windows::core::Error) -> String {
    match error.code().0 as u32 {
        0x8007_0490 => "Nenhum microfone foi encontrado. Conecte um microfone (ou fone com microfone) e tente de novo.".into(),
        0x8007_0005 => "O Windows bloqueou o microfone. Abra Configurações › Privacidade e segurança › Microfone e permita o acesso dos aplicativos da área de trabalho.".into(),
        0x8889_0004 => "O microfone foi desconectado. Conecte de novo e tente outra vez.".into(),
        0x8889_000A => "Outro programa está usando o microfone sozinho. Feche-o e tente de novo.".into(),
        _ => format!("O microfone não abriu: {}", text(error)),
    }
}

/// Um evento do Windows (auto-reset) que fecha ao sair.
struct Event(HANDLE);

impl Event {
    fn new() -> Result<Self, String> {
        // SAFETY: sem nome nem atributos; o handle é fechado no Drop.
        unsafe { CreateEventW(None, false, false, None) }.map(Self).map_err(text)
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: handle criado por CreateEventW e fechado uma vez.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Como a thread espera o próximo pedaço.
enum Pace {
    /// Dorme (o `WasapiCapture` do NAudio sem evento: metade da duração real do buffer).
    Sleep(Duration),
    /// O evento do WASAPI, com tempo limite em milissegundos.
    Event(Arc<Shared<Event>>, u32),
}

/// Uma captura aberta e ainda parada.
pub struct WasapiCapture {
    client: Option<Shared<IAudioClient>>,
    capture: Option<Shared<IAudioCaptureClient>>,
    format: PcmFormat,
    block_align: usize,
    pace: Option<Pace>,
    wake: Option<Arc<Shared<Event>>>,
    stop: Arc<AtomicBool>,
    done: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
    name: &'static str,
}

impl WasapiCapture {
    /// Todo o som da saída padrão (multimídia), com buffer curto: o loopback normal.
    pub fn default_loopback() -> Result<Self, String> {
        com::ensure();
        // SAFETY: chamadas COM com objetos válidos; o formato devolvido pelo GetMixFormat é liberado com CoTaskMemFree
        // depois do Initialize, que o copia.
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(text)?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia).map_err(text)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(text)?;
            let mix = client.GetMixFormat().map_err(text)?;
            let format = describe(mix);
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            let initialized = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, REFTIMES_PER_MS * LOOPBACK_BUFFER_MS, 0, mix, None);
            CoTaskMemFree(Some(mix as *const _));
            initialized.map_err(text)?;
            // Como o NAudio: a duração real do buffer (pode ser maior que a pedida) e a leitura a cada metade dela.
            let frames = client.GetBufferSize().map_err(text)?;
            let actual = 10_000_000i64 * frames as i64 / format.sample_rate.max(1) as i64;
            let sleep = Duration::from_millis((actual / REFTIMES_PER_MS / 2).max(1) as u64);
            let capture: IAudioCaptureClient = client.GetService().map_err(text)?;
            Ok(Self::new(client, capture, format, Pace::Sleep(sleep), None, "ScreenFlow som do PC (loopback)"))
        }
    }

    /// Tudo que toca no PC menos `process_id` e os processos filhos dele (Windows 10 2004 ou mais novo).
    pub fn excluding_process(process_id: u32) -> Result<Self, String> {
        Self::process(process_id, MODE_EXCLUDE_TREE)
    }

    /// Só o que `process_id` e os processos filhos dele tocam (Windows 10 2004 ou mais novo).
    pub fn only_process(process_id: u32) -> Result<Self, String> {
        Self::process(process_id, MODE_INCLUDE_TREE)
    }

    /// O microfone `device_id` (se não existir mais, ou sem um escolhido: o padrão do Windows para comunicação geral,
    /// o `Role.Console` da 1.8.5), no formato da mistura dele. Devolve também o nome do microfone.
    pub fn microphone(device_id: Option<&str>) -> Result<(Self, String), String> {
        com::ensure();
        // SAFETY: chamadas COM com objetos válidos; o formato devolvido pelo GetMixFormat é liberado com CoTaskMemFree
        // depois do Initialize, que o copia.
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(microphone_problem)?;
            let chosen = device_id.and_then(|id| match enumerator.GetDevice(&HSTRING::from(id)) {
                Ok(device) => Some(device),
                Err(error) => {
                    screenflow_room::log::info(&format!("O microfone escolhido não está disponível ({}); usando o padrão do Windows.", text(error)));
                    None
                }
            });
            let device = match chosen {
                Some(device) => device,
                None => enumerator.GetDefaultAudioEndpoint(eCapture, eConsole).map_err(microphone_problem)?,
            };
            let name = crate::devices::friendly_name(&device).unwrap_or_else(|_| "Microfone".into());
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(microphone_problem)?;
            let mix = client.GetMixFormat().map_err(microphone_problem)?;
            let format = describe(mix);
            let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            let initialized = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, REFTIMES_PER_MS * MICROPHONE_BUFFER_MS, 0, mix, None);
            CoTaskMemFree(Some(mix as *const _));
            initialized.map_err(microphone_problem)?;
            // Como o NAudio com evento: espera até 3 vezes a duração real do buffer.
            let frames = client.GetBufferSize().map_err(microphone_problem)?;
            let actual = 10_000_000i64 * frames as i64 / format.sample_rate.max(1) as i64;
            let wait = (3 * actual / REFTIMES_PER_MS).max(1) as u32;
            let event = Arc::new(Shared(Event::new()?));
            client.SetEventHandle(event.0.0).map_err(microphone_problem)?;
            let capture: IAudioCaptureClient = client.GetService().map_err(microphone_problem)?;
            Ok((Self::new(client, capture, format, Pace::Event(event.clone(), wait), Some(event), "ScreenFlow microfone"), name))
        }
    }

    fn process(process_id: u32, mode: i32) -> Result<Self, String> {
        com::ensure();
        let client = activate_process_loopback(process_id, mode)?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
            nChannels: 2,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 48_000 * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let event = Arc::new(Shared(Event::new()?));
        // SAFETY: o formato vive até o fim da chamada; o evento vive enquanto a captura existir.
        unsafe {
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, PROCESS_BUFFER, 0, &format, None).map_err(text)?;
            client.SetEventHandle(event.0.0).map_err(text)?;
            let capture: IAudioCaptureClient = client.GetService().map_err(text)?;
            Ok(Self::new(client, capture, PROCESS_FORMAT, Pace::Event(event.clone(), EVENT_WAIT_MS), Some(event), "ScreenFlow som do PC"))
        }
    }

    fn new(client: IAudioClient, capture: IAudioCaptureClient, format: PcmFormat, pace: Pace, wake: Option<Arc<Shared<Event>>>, name: &'static str) -> Self {
        Self {
            client: Some(Shared(client)),
            capture: Some(Shared(capture)),
            block_align: (format.channels.max(1) * format.bits / 8).max(1) as usize,
            format,
            pace: Some(pace),
            wake,
            stop: Arc::default(),
            done: Arc::default(),
            thread: None,
            name,
        }
    }
}

/// O formato da mistura do dispositivo: o tamanho do contêiner (`wBitsPerSample`) e se é float, pelo tipo ou pelo
/// subtipo do formato estendido.
///
/// # Safety
/// `format` aponta para um WAVEFORMATEX válido (estendido se o tipo disser).
unsafe fn describe(format: *const WAVEFORMATEX) -> PcmFormat {
    // SAFETY: ver acima; o formato estendido só é lido quando o tipo diz que ele é.
    unsafe {
        let base = std::ptr::read_unaligned(format);
        let tag = base.wFormatTag as u32;
        let float = tag == WAVE_FORMAT_IEEE_FLOAT
            || (tag == WAVE_FORMAT_EXTENSIBLE && base.cbSize >= 22 && {
                let extensible = std::ptr::read_unaligned(format as *const WAVEFORMATEXTENSIBLE);
                let sub = extensible.SubFormat;
                sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
            });
        PcmFormat { sample_rate: base.nSamplesPerSec as i32, channels: base.nChannels as i32, bits: base.wBitsPerSample as i32, float }
    }
}

/// Os parâmetros da ativação do loopback de processo.
#[repr(C)]
struct ActivationParams {
    activation_type: i32,
    target_process_id: u32,
    loopback_mode: i32,
}

/// PROPVARIANT com VT_BLOB (24 bytes em 64 bits: tipo, 3 reservados, tamanho e ponteiro alinhado). Feito à mão, como
/// na versão em C#: o PROPVARIANT do `windows` libera o conteúdo ao sair, e este aponta para a pilha.
#[repr(C)]
struct BlobVariant {
    kind: u16,
    reserved: [u16; 3],
    size: u32,
    data: *const ActivationParams,
}

/// Onde a ativação deixa o cliente (ou o erro) e o sinal de que respondeu.
type Activation = Arc<(Mutex<Option<Result<IAudioClient, String>>>, Condvar)>;

/// Recebe o resultado da ativação. O `implement` do `windows` já o faz ágil (o Windows chama de qualquer thread).
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct ActivationHandler {
    result: Activation,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
    fn ActivateCompleted(&self, operation: Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let outcome = (|| {
            let operation = operation.ok().map_err(text)?;
            let mut result = HRESULT(0);
            let mut client: Option<IUnknown> = None;
            // SAFETY: os dois ponteiros são locais e válidos.
            unsafe { operation.GetActivateResult(&mut result, &mut client) }.map_err(text)?;
            result.ok().map_err(text)?;
            client.ok_or_else(|| "O Windows não devolveu o cliente de áudio.".to_string())?.cast::<IAudioClient>().map_err(text)
        })();
        let (slot, signal) = &*self.result;
        *slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(outcome);
        signal.notify_all();
        Ok(())
    }
}

fn activate_process_loopback(process_id: u32, mode: i32) -> Result<IAudioClient, String> {
    let parameters = ActivationParams { activation_type: ACTIVATION_TYPE_PROCESS_LOOPBACK, target_process_id: process_id, loopback_mode: mode };
    let variant = BlobVariant { kind: VT_BLOB, reserved: [0; 3], size: std::mem::size_of::<ActivationParams>() as u32, data: &parameters };
    let result: Activation = Arc::default();
    let handler: IActivateAudioInterfaceCompletionHandler = ActivationHandler { result: result.clone() }.into();
    // SAFETY: os parâmetros e o PROPVARIANT ficam vivos até a resposta (esperada abaixo); o Windows só os lê durante a
    // chamada. A operação devolvida fica guardada até o fim (o `GC.KeepAlive` da versão em C#).
    let operation = unsafe {
        ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&variant as *const BlobVariant as *const PROPVARIANT), &handler)
    }
    .map_err(text)?;
    let (slot, signal) = &*result;
    let guard = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut guard, timeout) = signal.wait_timeout_while(guard, ACTIVATION_TIMEOUT, |r| r.is_none()).unwrap_or_else(std::sync::PoisonError::into_inner);
    drop(operation);
    if timeout.timed_out() {
        return Err("O Windows não respondeu ao pedido do som do PC.".into());
    }
    guard.take().unwrap_or_else(|| Err(text(E_FAIL.into())))
}

impl PcmCapture for WasapiCapture {
    fn format(&self) -> PcmFormat {
        self.format
    }

    fn start(&mut self, mut data: PcmSink, mut stopped: StoppedSink) -> Result<(), String> {
        if self.thread.is_some() {
            return Ok(());
        }
        let (Some(client), Some(capture), Some(pace)) = (self.client.take(), self.capture.take(), self.pace.take()) else {
            return Err("a captura já foi usada".into());
        };
        let (stop, done, block_align) = (self.stop.clone(), self.done.clone(), self.block_align);
        let thread = std::thread::Builder::new()
            .name(self.name.into())
            .spawn(move || {
                com::ensure();
                let error = run(&client.0, &capture.0, &pace, block_align, &stop, &mut data);
                // SAFETY: o cliente é válido; parar duas vezes não faz mal.
                let _ = unsafe { client.0.Stop() };
                drop((capture, client));
                {
                    let (flag, signal) = &*done;
                    *flag.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = true;
                    signal.notify_all();
                }
                // Só um erro avisa (parar de propósito não reinicia nada).
                if let Some(error) = error.filter(|_| !stop.load(Ordering::SeqCst)) {
                    stopped(error);
                }
            })
            .map_err(|e| e.to_string())?;
        self.thread = Some(thread);
        Ok(())
    }
}

/// Lê até parar. Devolve o erro que fez parar.
fn run(client: &IAudioClient, capture: &IAudioCaptureClient, pace: &Pace, block_align: usize, stop: &AtomicBool, data: &mut PcmSink) -> Option<String> {
    // SAFETY: cliente inicializado e válido.
    if let Err(error) = unsafe { client.Start() } {
        return Some(text(error));
    }
    let mut buffer: Vec<u8> = Vec::with_capacity(48_000 * 8 / 10);
    while !stop.load(Ordering::SeqCst) {
        match pace {
            Pace::Sleep(duration) => std::thread::sleep(*duration),
            // SAFETY: o evento vive enquanto a captura existir (o Arc está aqui).
            Pace::Event(event, wait) => {
                let _ = unsafe { WaitForSingleObject(event.0.0, *wait) } == WAIT_OBJECT_0;
            }
        }
        if stop.load(Ordering::SeqCst) {
            break;
        }
        buffer.clear();
        if let Err(error) = drain(capture, block_align, stop, &mut buffer) {
            return Some(error);
        }
        if !buffer.is_empty() && !stop.load(Ordering::SeqCst) {
            data(&buffer);
        }
    }
    None
}

/// Junta todos os pacotes prontos (silêncio vira zeros).
fn drain(capture: &IAudioCaptureClient, block_align: usize, stop: &AtomicBool, buffer: &mut Vec<u8>) -> Result<(), String> {
    // SAFETY: o ponteiro do GetBuffer vale até o ReleaseBuffer e tem `frames * block_align` bytes.
    unsafe {
        let mut frames_ready = capture.GetNextPacketSize().map_err(text)?;
        while frames_ready > 0 && !stop.load(Ordering::SeqCst) {
            let (mut pointer, mut frames, mut flags) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
            capture.GetBuffer(&mut pointer, &mut frames, &mut flags, None, None).map_err(text)?;
            let length = frames as usize * block_align;
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || pointer.is_null() {
                buffer.resize(buffer.len() + length, 0);
            } else if length > 0 {
                buffer.extend_from_slice(std::slice::from_raw_parts(pointer, length));
            }
            capture.ReleaseBuffer(frames).map_err(text)?;
            frames_ready = capture.GetNextPacketSize().map_err(text)?;
        }
    }
    Ok(())
}

impl Drop for WasapiCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(wake) = &self.wake {
            // SAFETY: evento válido (o Arc está aqui).
            let _ = unsafe { SetEvent(wake.0.0) };
        }
        // Espera um pouco a thread sair; se ela estiver presa entregando um bloco a quem está fechando a captura, segue
        // mesmo assim (ela para sozinha logo depois e solta o cliente).
        let Some(thread) = self.thread.take() else { return };
        if thread.thread().id() == std::thread::current().id() {
            return;
        }
        let (flag, signal) = &*self.done;
        let guard = flag.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (guard, _) = signal.wait_timeout_while(guard, Duration::from_secs(1), |done| !*done).unwrap_or_else(std::sync::PoisonError::into_inner);
        if *guard {
            drop(guard);
            let _ = thread.join();
        }
    }
}
