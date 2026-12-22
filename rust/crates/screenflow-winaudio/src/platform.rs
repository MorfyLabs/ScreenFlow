//! O Windows por trás do [`SystemAudioCapture`](screenflow_session::system_audio::SystemAudioCapture) e da
//! [`AppAudioMixer`]: o que cada pedido de captura abre, como na `CreateCapture` da 1.8.5.

use crate::capture::WasapiCapture;
use crate::watch::{OutputWatcher, VolumeMonitor};
use crate::{processes, sessions};
use screenflow_media::app_audio::ProcessEntry;
use screenflow_session::app_mixer::{AppAudioMixer, MixerPlatform};
use screenflow_session::microphone::MicPlatform;
use screenflow_session::system_audio::{AudioPlatform, CaptureRequest, PcmCapture};
use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;

/// Processos, sessões de som e loopback de processo do Windows, para a mistura por app.
#[derive(Default)]
pub struct WindowsProcesses;

impl MixerPlatform for WindowsProcesses {
    fn own_process_id(&self) -> i32 {
        std::process::id() as i32
    }

    fn process_table(&self) -> Result<HashMap<i32, ProcessEntry>, String> {
        processes::snapshot()
    }

    fn sound_sessions(&self) -> Result<Vec<i32>, String> {
        Ok(sessions::scan()?.into_keys().collect())
    }

    fn excluding_self(&self) -> Result<Box<dyn PcmCapture>, String> {
        Ok(Box::new(WasapiCapture::excluding_process(std::process::id())?))
    }

    fn only_process(&self, process_id: i32) -> Result<Box<dyn PcmCapture>, String> {
        Ok(Box::new(WasapiCapture::only_process(process_id as u32)?))
    }
}

/// O som do PC no Windows.
pub struct WindowsAudio {
    processes: Arc<WindowsProcesses>,
}

impl Default for WindowsAudio {
    fn default() -> Self {
        Self { processes: Arc::new(WindowsProcesses) }
    }
}

impl AudioPlatform for WindowsAudio {
    fn process_loopback_supported(&self) -> bool {
        processes::process_loopback_supported()
    }

    fn open(&self, request: &CaptureRequest) -> Result<Box<dyn PcmCapture>, String> {
        Ok(match request {
            CaptureRequest::OnlyApps(exes) => Box::new(AppAudioMixer::open_only(self.processes.clone(), exes)?),
            CaptureRequest::Without(exes) => Box::new(AppAudioMixer::open(self.processes.clone(), exes)?),
            CaptureRequest::ExcludingSelf => Box::new(WasapiCapture::excluding_process(std::process::id())?),
            CaptureRequest::Everything => Box::new(WasapiCapture::default_loopback()?),
        })
    }

    fn watch_default_output(&self, changed: Box<dyn Fn() + Send + Sync>) -> Box<dyn Any + Send> {
        Box::new(OutputWatcher::new(changed))
    }

    fn watch_volume(&self, changed: Box<dyn Fn(f32, bool) + Send + Sync>) -> Result<Box<dyn Any + Send>, String> {
        Ok(Box::new(VolumeMonitor::new(changed)?))
    }
}

/// Os microfones do Windows, para a voz.
#[derive(Default)]
pub struct WindowsMicrophones;

impl MicPlatform for WindowsMicrophones {
    fn open(&self, device_id: Option<&str>) -> Result<(Box<dyn PcmCapture>, String), String> {
        let (capture, name) = WasapiCapture::microphone(device_id)?;
        Ok((Box::new(capture), name))
    }

    fn watch_default_input(&self, changed: Box<dyn Fn() + Send + Sync>) -> Box<dyn Any + Send> {
        Box::new(OutputWatcher::input(changed))
    }
}
