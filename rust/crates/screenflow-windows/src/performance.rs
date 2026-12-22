//! O modo de desempenho da transmissão (o `SessionPerformance` da 1.8.5), contado por pedido: liga com o primeiro e
//! volta ao normal quando o último sai. Quem liga e desliga de fato é um [`PerformanceSystem`] (o Windows, ou um falso
//! nos testes).

use screenflow_room::log;
use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Os ajustes do sistema.
pub trait PerformanceSystem: Send + Sync + 'static {
    fn apply(&self);
    fn restore(&self);
}

/// Conta os pedidos.
pub struct Performance<S: PerformanceSystem> {
    system: S,
    users: Mutex<usize>,
}

impl<S: PerformanceSystem> Performance<S> {
    pub fn new(system: S) -> Arc<Self> {
        Arc::new(Self { system, users: Mutex::new(0) })
    }

    /// Liga enquanto o valor devolvido existir.
    pub fn request(self: &Arc<Self>) -> Box<dyn Any + Send> {
        let mut users = self.users.lock().unwrap_or_else(PoisonError::into_inner);
        *users += 1;
        if *users == 1 {
            self.system.apply();
            log::info("Desempenho de transmissão ligado: relógio de 1 ms, sem economia de energia do Windows, prioridade acima do normal.");
        }
        Box::new(Release { owner: self.clone(), released: AtomicBool::new(false) })
    }

    pub fn users(&self) -> usize {
        *self.users.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Release<S: PerformanceSystem> {
    owner: Arc<Performance<S>>,
    released: AtomicBool,
}

impl<S: PerformanceSystem> Drop for Release<S> {
    fn drop(&mut self) {
        if self.released.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut users = self.owner.users.lock().unwrap_or_else(PoisonError::into_inner);
        *users = users.saturating_sub(1);
        if *users == 0 {
            self.owner.system.restore();
            log::info("Desempenho de transmissão desligado.");
        }
    }
}
