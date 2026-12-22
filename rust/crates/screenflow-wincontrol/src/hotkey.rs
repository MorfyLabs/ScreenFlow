//! A tecla de pânico de quem transmite (`PanicHotkey.cs`): um atalho global (padrão Ctrl+Alt+F12) que corta todo o
//! controle remoto na hora, mesmo com o app em segundo plano ou um jogo em tela cheia. Roda numa thread própria com
//! uma janela só de mensagens.

use screenflow_room::log;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetMessageW, HWND_MESSAGE, MSG, PostThreadMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_HOTKEY, WM_QUIT,
};
use windows::core::w;

pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_NOREPEAT: u32 = 0x4000;
pub const VK_F12: u32 = 0x7B;
const HOTKEY_ID: i32 = 0x5F01;

pub struct PanicHotkey {
    thread: Option<JoinHandle<()>>,
    thread_id: Arc<AtomicU32>,
    registered: Arc<AtomicBool>,
}

impl PanicHotkey {
    /// Ctrl+Alt+F12.
    pub fn new(on_panic: impl Fn() + Send + 'static) -> Self {
        Self::with_keys(on_panic, MOD_CONTROL | MOD_ALT, VK_F12)
    }

    pub fn with_keys(on_panic: impl Fn() + Send + 'static, modifiers: u32, key: u32) -> Self {
        let thread_id = Arc::new(AtomicU32::new(0));
        let registered = Arc::new(AtomicBool::new(false));
        let (ready, wait) = mpsc::channel();
        let (id, reg) = (thread_id.clone(), registered.clone());
        let thread = std::thread::Builder::new()
            .name("ScreenFlow-panic-hotkey".into())
            .spawn(move || run(on_panic, modifiers | MOD_NOREPEAT, key, &id, &reg, ready))
            .ok();
        if thread.is_some() {
            let _ = wait.recv_timeout(Duration::from_secs(3));
        }
        PanicHotkey { thread, thread_id, registered }
    }

    /// O Windows aceitou o atalho (outro programa pode já ter pegado a mesma combinação).
    pub fn registered(&self) -> bool {
        self.registered.load(Ordering::SeqCst)
    }
}

fn run(on_panic: impl Fn(), modifiers: u32, key: u32, id: &AtomicU32, registered: &AtomicBool, ready: mpsc::Sender<()>) {
    id.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
    let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("ScreenFlowPanic"), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) }.ok();
    let ok = hwnd.is_some_and(|h| unsafe { RegisterHotKey(Some(h), HOTKEY_ID, HOT_KEY_MODIFIERS(modifiers), key) }.is_ok());
    registered.store(ok, Ordering::SeqCst);
    if !ok {
        log::warn("A tecla de pânico do controle remoto não foi registrada (outro programa usa a combinação).");
    }
    let _ = ready.send(());
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        if msg.message == WM_HOTKEY
            && msg.wParam.0 == HOTKEY_ID as usize
            && let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&on_panic))
        {
            let text = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned()).unwrap_or_default();
            log::warn(&format!("Tecla de pânico: {text}"));
        }
    }
    if let Some(h) = hwnd {
        unsafe {
            let _ = UnregisterHotKey(Some(h), HOTKEY_ID);
            let _ = DestroyWindow(h);
        }
    }
}

impl Drop for PanicHotkey {
    fn drop(&mut self) {
        let id = self.thread_id.load(Ordering::SeqCst);
        if id != 0 {
            let _ = unsafe { PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        }
        if let Some(thread) = self.thread.take() {
            // Como o `Join(2 s)` da 1.8.5: espera um pouco e segue sem travar se a thread não sair.
            let start = std::time::Instant::now();
            while !thread.is_finished() && start.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(10));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}
