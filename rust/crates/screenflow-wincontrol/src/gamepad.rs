//! O controle virtual de Xbox 360 pelo ViGEmBus (`ViGEmGamepadFactory` da 1.8.5). O ViGEmBus é o driver mais usado
//! (Steam Input, DS4Windows, Sunshine), mas foi aposentado pelo autor em 2023: continua funcionando, sem atualizações.
//! A escolha fica atrás de [`VirtualPadFactory`] para trocar de driver sem mexer no resto.

use screenflow_control::event::GamepadState;
use screenflow_control::host::{RumbleSink, VirtualPad, VirtualPadFactory};
use screenflow_room::log;
use std::sync::{Arc, Mutex, PoisonError};
use vigem_client::{Client, TargetId, XButtons, XGamepad, Xbox360Wired};

/// Limite de controles virtuais ao mesmo tempo (o Xbox 360 tem 4 posições).
pub const MAX_PADS: usize = 4;

#[derive(Default)]
struct Inner {
    client: Option<Arc<Client>>,
    count: usize,
}

impl Inner {
    fn client(&mut self) -> Option<Arc<Client>> {
        if self.client.is_none() {
            match Client::connect() {
                Ok(client) => self.client = Some(Arc::new(client)),
                Err(e) => log::info(&format!("Driver de controle virtual (ViGEmBus) indisponível: {e}")),
            }
        }
        self.client.clone()
    }
}

#[derive(Default)]
pub struct ViGEmGamepadFactory {
    inner: Arc<Mutex<Inner>>,
}

impl ViGEmGamepadFactory {
    /// Solta a conexão com o driver (os controles já criados seguram a deles até saírem).
    pub fn close(&self) {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner).client = None;
    }
}

impl VirtualPadFactory for ViGEmGamepadFactory {
    fn driver_available(&self) -> bool {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner).client().is_some()
    }

    fn create(&self) -> Option<Box<dyn VirtualPad>> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.count >= MAX_PADS {
            return None;
        }
        let client = inner.client()?;
        let mut target = Xbox360Wired::new(client, TargetId::XBOX360_WIRED);
        if let Err(e) = target.plugin() {
            log::warn(&format!("Não foi possível criar o controle virtual: {e}"));
            return None;
        }
        // Espera o Windows terminar de instalar o controle (as versões antigas do driver não sabem responder: segue).
        if let Err(e) = target.wait_ready() {
            log::debug(&format!("Controle virtual: o driver não confirmou que está pronto ({e})."));
        }
        inner.count += 1;
        Some(Box::new(Pad { target, owner: self.inner.clone() }))
    }
}

struct Pad {
    target: Xbox360Wired<Arc<Client>>,
    owner: Arc<Mutex<Inner>>,
}

impl VirtualPad for Pad {
    fn submit(&mut self, s: GamepadState) -> Result<(), String> {
        let report = XGamepad {
            buttons: XButtons { raw: s.buttons },
            left_trigger: s.left_trigger,
            right_trigger: s.right_trigger,
            thumb_lx: s.left_x,
            thumb_ly: s.left_y,
            thumb_rx: s.right_x,
            thumb_ry: s.right_y,
        };
        self.target.update(&report).map_err(|e| format!("controle virtual: {e}"))
    }

    fn on_rumble(&mut self, mut rumble: RumbleSink) {
        // A thread acaba sozinha quando o controle sai (o driver cancela o pedido).
        match self.target.request_notification() {
            Ok(request) => drop(request.spawn_thread(move |_, n| rumble(n.large_motor, n.small_motor))),
            Err(e) => log::info(&format!("Controle virtual sem aviso de vibração: {e}")),
        }
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        // O `Drop` do Xbox360Wired tira o controle do Windows (unplug).
        let _ = self.target.unplug();
        let mut owner = self.owner.lock().unwrap_or_else(PoisonError::into_inner);
        owner.count = owner.count.saturating_sub(1);
    }
}
