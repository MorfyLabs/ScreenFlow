//! O COM de cada thread e a passagem de objetos do WASAPI entre threads.

use std::cell::Cell;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

struct Apartment {
    /// Esta thread iniciou o COM (e o encerra ao sair).
    owned: Cell<bool>,
    ready: Cell<bool>,
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.owned.get() {
            // SAFETY: par do CoInitializeEx bem-sucedido desta mesma thread.
            unsafe { CoUninitialize() };
        }
    }
}

thread_local! {
    static APARTMENT: Apartment = const { Apartment { owned: Cell::new(false), ready: Cell::new(false) } };
}

/// Inicia o COM nesta thread (MTA), uma vez. Uma thread que já está no modelo de apartamento único (a da janela, por
/// exemplo) continua nele: os objetos daqui funcionam nos dois.
pub fn ensure() {
    APARTMENT.with(|apartment| {
        if apartment.ready.get() {
            return;
        }
        // SAFETY: chamada simples, sem ponteiros; o resultado diz se esta thread deve encerrar o COM.
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        apartment.ready.set(true);
        if result.is_ok() {
            apartment.owned.set(true);
        } else if result != RPC_E_CHANGED_MODE {
            screenflow_room::log::debug(&format!("COM não iniciou nesta thread: {result:?}"));
        }
    });
}

/// Um objeto do WASAPI usado por mais de uma thread. Os do áudio (IAudioClient, IAudioCaptureClient,
/// IAudioEndpointVolume, IMMDeviceEnumerator) são de threads livres e todas as threads daqui estão no MTA
/// ([`ensure`]), então isto é seguro; o `windows` não marca as interfaces como `Send` porque não sabe disso.
pub struct Shared<T>(pub T);

// SAFETY: ver acima: só objetos de threads livres, usados de threads no MTA.
unsafe impl<T> Send for Shared<T> {}
// SAFETY: idem; as chamadas a esses objetos podem vir de várias threads ao mesmo tempo.
unsafe impl<T> Sync for Shared<T> {}
