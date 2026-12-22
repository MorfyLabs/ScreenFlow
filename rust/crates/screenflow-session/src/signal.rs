//! Um aviso que acorda quem espera (o `AutoResetEvent` do C#): `set` acorda uma espera, que limpa o aviso ao sair.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

#[derive(Default)]
pub struct Signal {
    set: Mutex<bool>,
    wake: Condvar,
}

impl Signal {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&self) {
        *self.set.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.notify_all();
    }

    /// Espera o aviso (ou o prazo). Verdadeiro se foi avisado.
    pub fn wait(&self, timeout: Duration) -> bool {
        let guard = self.set.lock().unwrap_or_else(|e| e.into_inner());
        let (mut guard, _) = self.wake.wait_timeout_while(guard, timeout, |set| !*set).unwrap_or_else(|e| e.into_inner());
        std::mem::replace(&mut *guard, false)
    }
}
