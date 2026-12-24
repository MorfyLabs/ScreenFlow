//! (2.1.2) O dono do PC tem prioridade no teclado: enquanto ele digita, as teclas dos outros esperam, e a janela dele
//! volta para a frente assim que eles param (ou na hora, se ele apertar uma tecla). Um gancho só olha quando a entrada é de
//! verdade (não injetada); nada do que ele digita é guardado.

use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{LazyLock, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetMessageW, IsWindow, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PostThreadMessageW,
    SetForegroundWindow, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_LBUTTONDOWN, WM_QUIT, WM_RBUTTONDOWN,
    WM_SYSKEYDOWN,
};

/// Sem o dono digitar por isto, as teclas dos outros podem entrar.
const PAUSE: u64 = 700;
/// O máximo que uma tecla espera (o mouse de todos passa pela mesma fila).
const MAX_WAIT: u64 = 1500;
/// Quem usou o PC há pouco quer a janela de volta.
const ACTIVE: u64 = 30_000;
/// Depois disto sem ninguém de fora digitar, a janela do dono volta.
const IDLE: u64 = 500;

static CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);
static TYPED: AtomicU64 = AtomicU64::new(0);
static USED: AtomicU64 = AtomicU64::new(0);
static BORROWED_AT: AtomicU64 = AtomicU64::new(0);
/// A janela do dono, enquanto a frente está emprestada (0: não está).
static OWNER: AtomicIsize = AtomicIsize::new(0);

/// Nunca é 0, que quer dizer "nunca".
fn now() -> u64 {
    CLOCK.elapsed().as_millis() as u64 + 1
}

fn since(at: &AtomicU64) -> u64 {
    match at.load(Ordering::Relaxed) {
        0 => u64::MAX,
        at => now().saturating_sub(at),
    }
}

/// Espera o dono parar de digitar (sem prender a fila para sempre).
pub(crate) fn wait_for_pause() {
    let started = now();
    while since(&TYPED) < PAUSE && now() - started < MAX_WAIT {
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Antes de trazer a janela de outra pessoa para a frente: guarda a do dono, se ele está usando o PC.
pub(crate) fn borrow() {
    BORROWED_AT.store(now(), Ordering::Relaxed);
    if OWNER.load(Ordering::SeqCst) == 0 && since(&USED) < ACTIVE {
        OWNER.store(unsafe { GetForegroundWindow() }.0 as isize, Ordering::SeqCst);
    }
}

fn restore() {
    let window = OWNER.swap(0, Ordering::SeqCst);
    let window = HWND(window as *mut _);
    if !window.is_invalid() && unsafe { IsWindow(Some(window)) }.as_bool() {
        let _ = unsafe { SetForegroundWindow(window) };
    }
}

pub(crate) fn give_back_when_idle() {
    if OWNER.load(Ordering::SeqCst) != 0 && since(&BORROWED_AT) >= IDLE {
        restore();
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 && matches!(message.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        // SAFETY: com código 0 ou mais, o Windows passa um KBDLLHOOKSTRUCT válido durante a chamada.
        let injected = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) }.flags.contains(LLKHF_INJECTED);
        if !injected {
            TYPED.store(now(), Ordering::Relaxed);
            USED.store(now(), Ordering::Relaxed);
            // A tecla dele vai para a janela dele, não para a emprestada.
            restore();
        }
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

unsafe extern "system" fn mouse_hook(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: com código 0 ou mais, o Windows passa um MSLLHOOKSTRUCT válido durante a chamada.
        let injected = unsafe { &*(data.0 as *const MSLLHOOKSTRUCT) }.flags & LLMHF_INJECTED != 0;
        if !injected {
            USED.store(now(), Ordering::Relaxed);
            // Ele clicou: a janela que vale agora é a que ele escolheu.
            if matches!(message.0 as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN) {
                OWNER.store(0, Ordering::SeqCst);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

/// O gancho ligado; ao soltar, desliga.
pub(crate) struct Watch {
    thread: u32,
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
        OWNER.store(0, Ordering::SeqCst);
    }
}

/// Numa thread própria: um gancho numa thread ocupada travaria o mouse e o teclado do PC.
pub(crate) fn watch() -> Option<Watch> {
    let (ready, wait) = mpsc::channel();
    let id: std::sync::Arc<OnceLock<u32>> = Default::default();
    let mine = id.clone();
    std::thread::Builder::new()
        .name("ScreenFlow dono do teclado".into())
        .spawn(move || {
            let module = unsafe { GetModuleHandleW(None) }.ok().map(Into::into);
            let keyboard = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), module, 0) };
            let mouse = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), module, 0) };
            let _ = mine.set(unsafe { GetCurrentThreadId() });
            let _ = ready.send(());
            let mut message = MSG::default();
            while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {}
            for hook in [keyboard, mouse].into_iter().flatten() {
                let _ = unsafe { UnhookWindowsHookEx(hook) };
            }
        })
        .ok()?;
    wait.recv_timeout(Duration::from_secs(2)).ok()?;
    Some(Watch { thread: *id.get()? })
}
