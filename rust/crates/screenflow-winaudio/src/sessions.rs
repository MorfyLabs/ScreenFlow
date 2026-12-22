//! Processos com sessão de som (tocando agora ou parados) em todas as saídas de som ligadas (o `AudioSessions` da 1.8.5).

use crate::com;
use screenflow_room::log;
use std::collections::HashMap;
use windows::Win32::Foundation::S_OK;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, AudioSessionStateExpired, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::Interface;

/// Id do processo → se está tocando agora.
pub fn scan() -> Result<HashMap<i32, bool>, String> {
    com::ensure();
    let mut result = HashMap::new();
    // SAFETY: chamadas COM com objetos válidos.
    let devices = unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.message())?;
        enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).map_err(|e| e.message())?
    };
    // SAFETY: idem.
    let count = unsafe { devices.GetCount() }.map_err(|e| e.message())?;
    for index in 0..count {
        // SAFETY: índice dentro da contagem.
        let Ok(device) = (unsafe { devices.Item(index) }) else { continue };
        if let Err(error) = scan_device(&device, &mut result) {
            log::warn(&format!("Não deu para ler as sessões de som de {}: {error}", name(&device)));
        }
    }
    Ok(result)
}

fn scan_device(device: &IMMDevice, result: &mut HashMap<i32, bool>) -> windows::core::Result<()> {
    // SAFETY: chamadas COM com objetos válidos; cada sessão é solta ao fim da volta.
    unsafe {
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for index in 0..sessions.GetCount()? {
            let Ok(session) = sessions.GetSession(index) else { continue };
            let Ok(session) = session.cast::<IAudioSessionControl2>() else { continue };
            let Ok(state) = session.GetState() else { continue };
            // S_OK é a sessão dos sons do sistema; S_FALSE, qualquer outra (as duas são "sucesso").
            if state == AudioSessionStateExpired || session.IsSystemSoundsSession() == S_OK {
                continue;
            }
            let Ok(id) = session.GetProcessId() else { continue };
            let playing = result.get(&(id as i32)).copied().unwrap_or(false) || state == AudioSessionStateActive;
            result.insert(id as i32, playing);
        }
    }
    Ok(())
}

fn name(device: &IMMDevice) -> String {
    // SAFETY: só lê o id do dispositivo; a string é liberada pelo `windows`.
    unsafe { device.GetId() }.ok().and_then(|id| unsafe { id.to_string() }.ok()).unwrap_or_else(|| "uma saída de som".into())
}
