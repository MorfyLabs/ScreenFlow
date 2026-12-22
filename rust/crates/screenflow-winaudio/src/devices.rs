//! As saídas de som e os microfones ligados no Windows, com o nome que ele mostra (o `Speakers` e o `Microphones` da
//! 1.8.5).

use crate::com;
use screenflow_room::culture::compare_ignore_case;
use screenflow_room::log;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{DEVICE_STATE_ACTIVE, EDataFlow, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eRender};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};

/// Um aparelho de som: o id do Windows e o nome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
}

/// Saídas de som ligadas, por nome.
pub fn speakers() -> Vec<AudioDevice> {
    list(eRender).unwrap_or_else(|error| {
        log::warn(&format!("Não foi possível listar as saídas de som: {error}"));
        Vec::new()
    })
}

/// Microfones ligados, por nome.
pub fn microphones() -> Vec<AudioDevice> {
    list(eCapture).unwrap_or_else(|error| {
        log::warn(&format!("Não foi possível listar os microfones: {error}"));
        Vec::new()
    })
}

fn list(flow: EDataFlow) -> Result<Vec<AudioDevice>, String> {
    com::ensure();
    let mut found = Vec::new();
    // SAFETY: chamadas COM com objetos válidos.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.message())?;
        let devices = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE).map_err(|e| e.message())?;
        for index in 0..devices.GetCount().map_err(|e| e.message())? {
            let device = devices.Item(index).map_err(|e| e.message())?;
            let id = device.GetId().map_err(|e| e.message())?;
            let text = id.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id.0 as *const _));
            found.push(AudioDevice { id: text, name: friendly_name(&device).map_err(|e| e.message())? });
        }
    }
    found.sort_by(|a, b| compare_ignore_case(&a.name, &b.name).then_with(|| a.name.cmp(&b.name)));
    Ok(found)
}

/// O nome que o Windows mostra ("Fones de ouvido (JBL)").
pub fn friendly_name(device: &IMMDevice) -> windows::core::Result<String> {
    // SAFETY: o PROPVARIANT é limpo com PropVariantClear e a string com CoTaskMemFree.
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ)?;
        let mut value = store.GetValue(&PKEY_Device_FriendlyName)?;
        let text = PropVariantToStringAlloc(&value);
        let _ = PropVariantClear(&mut value);
        let text = text?;
        let name = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0 as *const _));
        Ok(name)
    }
}
