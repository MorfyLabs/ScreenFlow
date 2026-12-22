//! Uma captura aberta na GPU (o `ICaptureSource` da 1.8.5): o último quadro fica sempre na mesma textura BGRA, do
//! tamanho da captura.

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

pub trait GpuCapture: Send {
    /// "Windows.Graphics.Capture", "DXGI Desktop Duplication"…
    fn backend(&self) -> String;
    fn width(&self) -> i32;
    fn height(&self) -> i32;
    /// A textura com o último quadro.
    fn texture(&self) -> &ID3D11Texture2D;
    /// Espera um quadro novo e devolve o instante dele (relógio de mídia, µs); nada se o prazo acabou sem quadro.
    fn wait_for_frame(&mut self, timeout: Duration) -> Option<i64>;
    /// A origem mudou de tamanho: a captura precisa ser refeita.
    fn size_changed(&self) -> bool {
        false
    }
    /// A origem acabou (janela fechada, monitor desligado): refazer a captura de nada adianta.
    fn lost(&self) -> bool {
        false
    }
}

/// Um objeto do Direct3D que passa de uma thread para outra: o device tem a proteção multithread ligada.
pub(crate) struct Shared<T>(pub T);

// SAFETY: só usado com objetos do device da captura, que tem a proteção multithread ligada (ver `GpuDevice`).
unsafe impl<T> Send for Shared<T> {}
unsafe impl<T> Sync for Shared<T> {}

/// Um sinal que volta a desligar quando alguém o recebe (o `AutoResetEvent` do .NET).
#[derive(Default)]
pub(crate) struct Signal {
    set: Mutex<bool>,
    changed: Condvar,
}

impl Signal {
    pub fn set(&self) {
        *self.set.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.changed.notify_all();
    }

    /// Espera o sinal até `timeout`; devolve se veio (e o desliga).
    pub fn wait(&self, timeout: Duration) -> bool {
        let guard = self.set.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut guard, _) = self.changed.wait_timeout_while(guard, timeout, |set| !*set).unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *guard)
    }
}
