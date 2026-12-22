//! A troca da saída padrão de som (o `DeviceWatcher` da 1.8.5) e o volume geral dela (o `SystemVolumeMonitor`).

use crate::com::{self, Shared};
use screenflow_room::log;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    eCapture, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{PCWSTR, implement};

#[implement(IMMNotificationClient)]
struct OutputClient {
    flow: EDataFlow,
    last_default: Mutex<Option<String>>,
    changed: Box<dyn Fn() + Send + Sync>,
}

impl IMMNotificationClient_Impl for OutputClient_Impl {
    fn OnDeviceStateChanged(&self, _device: &PCWSTR, _state: DEVICE_STATE) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDeviceAdded(&self, _device: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _device: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, device: &PCWSTR) -> windows::core::Result<()> {
        if flow != self.flow || role != eMultimedia {
            return Ok(());
        }
        // SAFETY: o Windows passa uma string terminada em zero (ou nula, quando não há saída padrão).
        let id = if device.is_null() { None } else { unsafe { device.to_string() }.ok() };
        {
            let mut last = self.last_default.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if *last == id {
                return Ok(());
            }
            *last = id;
        }
        (self.changed)();
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _device: &PCWSTR, _key: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Avisa quando a saída (ou o microfone) padrão de som (multimídia) muda, enquanto existir. Sem conseguir registrar, não
/// avisa nada.
pub struct OutputWatcher {
    registered: Option<(Shared<IMMDeviceEnumerator>, Shared<IMMNotificationClient>)>,
}

impl OutputWatcher {
    /// A saída padrão.
    pub fn new(changed: Box<dyn Fn() + Send + Sync>) -> Self {
        Self::watch(eRender, changed)
    }

    /// O microfone padrão (o `DeviceWatcher(DataFlow.Capture, …)` do `MicrophoneInput`).
    pub fn input(changed: Box<dyn Fn() + Send + Sync>) -> Self {
        Self::watch(eCapture, changed)
    }

    fn watch(flow: EDataFlow, changed: Box<dyn Fn() + Send + Sync>) -> Self {
        com::ensure();
        let client: IMMNotificationClient = OutputClient { flow, last_default: Mutex::new(None), changed }.into();
        // SAFETY: chamadas COM com objetos válidos; o registro é desfeito no Drop.
        let registered = unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .and_then(|enumerator| enumerator.RegisterEndpointNotificationCallback(&client).map(|()| enumerator))
        };
        match registered {
            Ok(enumerator) => Self { registered: Some((Shared(enumerator), Shared(client))) },
            Err(error) => {
                log::debug(&format!("Sem aviso de troca de dispositivo de áudio: {}", error.message()));
                Self { registered: None }
            }
        }
    }

    /// Está registrado no Windows.
    pub fn registered(&self) -> bool {
        self.registered.is_some()
    }
}

impl Drop for OutputWatcher {
    fn drop(&mut self) {
        if let Some((enumerator, client)) = self.registered.take() {
            com::ensure();
            // SAFETY: desfaz o registro feito no `new` com os mesmos objetos.
            let _ = unsafe { enumerator.0.UnregisterEndpointNotificationCallback(&client.0) };
        }
    }
}

struct VolumeShared {
    volume: Shared<IAudioEndpointVolume>,
    changed: Box<dyn Fn(f32, bool) + Send + Sync>,
    pending: AtomicBool,
    disposed: AtomicBool,
}

impl VolumeShared {
    fn read(&self) {
        if self.disposed.load(Ordering::SeqCst) {
            return;
        }
        com::ensure();
        // SAFETY: objeto válido enquanto este estado existir.
        let read = unsafe { self.volume.0.GetMasterVolumeLevel().and_then(|db| self.volume.0.GetMute().map(|muted| (db, muted.as_bool()))) };
        match read {
            Ok((db, muted)) => (self.changed)(db, muted),
            Err(error) => log::debug(&format!("Não deu para ler o volume do PC: {}", error.message())),
        }
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeCallback {
    shared: Arc<VolumeShared>,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    /// A notificação do Windows não pode esperar nem chamar o volume de volta: a leitura vai para outra thread, uma por
    /// vez (as que chegam enquanto uma está pendente são a mesma leitura).
    fn OnNotify(&self, _data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        let shared = &self.shared;
        if shared.disposed.load(Ordering::SeqCst) || shared.pending.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let shared = shared.clone();
        let spawned = std::thread::Builder::new().name("ScreenFlow volume do PC".into()).spawn(move || {
            shared.pending.store(false, Ordering::SeqCst);
            shared.read();
        });
        if spawned.is_err() {
            self.shared.pending.store(false, Ordering::SeqCst);
        }
        Ok(())
    }
}

/// O volume geral da saída padrão, em dB, e o mudo, lidos agora e a cada mudança (1.3.0), enquanto existir.
pub struct VolumeMonitor {
    shared: Arc<VolumeShared>,
    callback: Shared<IAudioEndpointVolumeCallback>,
}

impl VolumeMonitor {
    pub fn new(changed: Box<dyn Fn(f32, bool) + Send + Sync>) -> Result<Self, String> {
        com::ensure();
        // SAFETY: chamadas COM com objetos válidos.
        let volume: IAudioEndpointVolume = unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.message())?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia).map_err(|e| e.message())?;
            device.Activate(CLSCTX_ALL, None).map_err(|e| e.message())?
        };
        let shared = Arc::new(VolumeShared { volume: Shared(volume), changed, pending: AtomicBool::new(false), disposed: AtomicBool::new(false) });
        let callback: IAudioEndpointVolumeCallback = VolumeCallback { shared: shared.clone() }.into();
        // SAFETY: o registro é desfeito no Drop.
        unsafe { shared.volume.0.RegisterControlChangeNotify(&callback) }.map_err(|e| e.message())?;
        shared.read();
        Ok(Self { shared, callback: Shared(callback) })
    }
}

impl Drop for VolumeMonitor {
    fn drop(&mut self) {
        self.shared.disposed.store(true, Ordering::SeqCst);
        com::ensure();
        // SAFETY: desfaz o registro feito no `new`.
        let _ = unsafe { self.shared.volume.0.UnregisterControlChangeNotify(&self.callback.0) };
    }
}
