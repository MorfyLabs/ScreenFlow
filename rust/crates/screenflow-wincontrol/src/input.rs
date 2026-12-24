//! O mouse e o teclado pelo `SendInput` (`SendInputInjector` da 1.8.5). Não alcança janelas de administrador (o Windows
//! bloqueia entrada de um app comum para elas) nem a tela de bloqueio ou do UAC.

use crate::areas;
use crate::plan::{self, MAPVK_VK_TO_VSC_EX, Planned};
use crate::virtual_mouse::MiceThread;
use screenflow_control::area::desk_units;
use screenflow_control::clipboard::Clip;
use screenflow_control::event::RemoteInputEvent;
use screenflow_control::host::{InputInjector, VirtualMouse};
use screenflow_room::log;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use uuid::Uuid;
use windows::Win32::Foundation::{GetLastError, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, MAP_VIRTUAL_KEY_TYPE, MOUSE_EVENT_FLAGS, MOUSEINPUT, MapVirtualKeyW,
    SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// O último `SendInput` foi aceito pelo Windows (para saber se a área de trabalho aceita entrada).
static LAST_SEND_SUCCEEDED: AtomicBool = AtomicBool::new(false);

pub fn last_send_succeeded() -> bool {
    LAST_SEND_SUCCEEDED.load(Ordering::Relaxed)
}

#[derive(Default)]
pub struct SendInputInjector {
    last_failure_log: Mutex<Option<Instant>>,
    /// (2.1.1) Criada no primeiro clique de um mouse à parte.
    mice: OnceLock<Option<MiceThread>>,
}

impl SendInputInjector {
    /// O Windows recusa entrada para janelas de administrador (UIPI) e na tela de bloqueio ou do UAC: o `SendInput`
    /// devolve 0. Fica no registro (no máximo a cada 10 s) para explicar "o controle não faz nada" nesses casos.
    fn send(&self, input: INPUT) {
        let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
        let ok = sent != 0;
        LAST_SEND_SUCCEEDED.store(ok, Ordering::Relaxed);
        if ok {
            return;
        }
        let error = unsafe { GetLastError() }.0;
        let mut last = self.last_failure_log.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if last.is_some_and(|at| at.elapsed() < Duration::from_secs(10)) {
            return;
        }
        *last = Some(Instant::now());
        log::warn(&format!(
            "Controle remoto: o Windows recusou a entrada (erro {error}). A janela em foco pode estar rodando como administrador, ou a tela está bloqueada."
        ));
    }
}

pub(crate) fn to_input(planned: Planned) -> INPUT {
    match planned {
        Planned::Mouse { flags, data, dx, dy } => INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data, dwFlags: MOUSE_EVENT_FLAGS(flags), time: 0, dwExtraInfo: 0 } },
        },
        Planned::Key { virtual_key, scan_code, flags } => INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(virtual_key), wScan: scan_code, dwFlags: KEYBD_EVENT_FLAGS(flags), time: 0, dwExtraInfo: 0 } },
        },
    }
}

impl InputInjector for SendInputInjector {
    fn inject(&self, e: &RemoteInputEvent) -> Result<(), String> {
        if let Some(planned) = plan::plan(e, |vk| unsafe { MapVirtualKeyW(vk, MAP_VIRTUAL_KEY_TYPE(MAPVK_VK_TO_VSC_EX)) }) {
            self.send(to_input(planned));
        }
        Ok(())
    }

    fn separate_mice(&self) -> bool {
        true
    }

    fn virtual_mouse(&self, pointer: Uuid, at: (u16, u16), action: VirtualMouse) -> Result<(), String> {
        let screen = areas::virtual_screen();
        // O mesmo cálculo do Windows para o pixel de uma posição de 0 a 65535 (o das setas).
        let x = screen.x + (i64::from(at.0) * i64::from(screen.width) / 65536) as i32;
        let y = screen.y + (i64::from(at.1) * i64::from(screen.height) / 65536) as i32;
        match self.mice.get_or_init(|| MiceThread::start().ok()) {
            Some(mice) => mice.send(pointer, x, y, action),
            None => return Err("não deu para criar a thread dos mouses".into()),
        }
        Ok(())
    }

    fn virtual_key(&self, pointer: Uuid, e: &RemoteInputEvent) -> Result<(), String> {
        match self.mice.get_or_init(|| MiceThread::start().ok()) {
            Some(mice) => mice.key(pointer, *e),
            None => return Err("não deu para criar a thread dos teclados".into()),
        }
        Ok(())
    }

    fn paste(&self, pointer: Uuid, clip: Clip) -> Result<(), String> {
        match self.mice.get_or_init(|| MiceThread::start().ok()) {
            Some(mice) => mice.paste(pointer, clip),
            None => return Err("não deu para criar a thread dos teclados".into()),
        }
        Ok(())
    }

    /// (1.7.5) Onde está o ponteiro real, de 0 a 65535 sobre a área de trabalho inteira.
    fn cursor_position(&self) -> Result<Option<(u16, u16)>, String> {
        let mut point = POINT::default();
        if unsafe { GetCursorPos(&mut point) }.is_err() {
            return Ok(None);
        }
        Ok(desk_units(point.x, point.y, &areas::virtual_screen()))
    }
}
