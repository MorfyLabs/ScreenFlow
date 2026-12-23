//! O lado de quem assiste do controle remoto (`RemoteInputCapture.cs`): com o host deixando e a pessoa tendo ligado, pega o
//! mouse sobre o vídeo, o teclado e o controle de jogo, e manda para o host. Só vale com o player na frente.
//! Os ganchos rodam numa thread própria: na thread da janela, ocupada desenhando o vídeo, o mouse do PC inteiro travaria, e
//! o Windows desliga sem aviso um gancho que demora para responder.

use crate::platform::{CaptureNote, Spot};
use screenflow_control::area::ScreenRect;
use screenflow_control::event::{GamepadState, MAX_EVENTS_PER_PACKET, RemoteInputEvent};
use screenflow_control::gate::RemoteControlScope;
use screenflow_control::mapping::{GamepadSampler, InputQueue, video_point};
use screenflow_room::log;
use screenflow_session::viewer::ViewerSession;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_G, VK_HOME, VK_M, VK_MENU};
use windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED, LLMHF_INJECTED,
    MSG, MSLLHOOKSTRUCT, PostThreadMessageW, SetCursorPos, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

/// Com um player na frente, o que foi pego sai a cada 8 ms.
const PACE: Duration = Duration::from_millis(8);
/// Só com o controle de jogo e nada para ler, não precisa acordar tanto.
const IDLE: Duration = Duration::from_millis(250);
/// Procurar controles nas quatro portas é lento com elas vazias.
const PAD_SCAN: Duration = Duration::from_secs(1);

struct Shared {
    session: Arc<ViewerSession>,
    notify: Arc<dyn Fn(CaptureNote) + Send + Sync>,
    /// A janela do player e onde ele está nela.
    spot: Mutex<Option<(isize, Spot)>>,
    queue: Mutex<InputQueue>,
    /// O último movimento ainda não mandado (negativo: nenhum).
    pending_move: AtomicI64,
    buttons: [AtomicBool; 5],
    stop: AtomicBool,
    /// O M do Ctrl+Alt+M está apertado (segurar a tecla repete a descida).
    menu_key: AtomicBool,
    /// (2.0.3) Modo de jogo: onde o ponteiro ficou parado. Enquanto existe, só o quanto o mouse andou vai para o host.
    anchor: Mutex<Option<(i32, i32)>>,
    game_key: AtomicBool,
}

thread_local! {
    /// A captura desta thread de ganchos (as funções do Windows não recebem dados próprios).
    static HOOKED: RefCell<Option<Arc<Shared>>> = const { RefCell::new(None) };
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn foreground() -> isize {
    let window = unsafe { GetForegroundWindow() };
    window.0 as isize
}

fn is_down(key: u16) -> bool {
    let state = unsafe { GetAsyncKeyState(i32::from(key)) };
    state < 0
}

/// A janela da frente, se ela é deste programa.
fn own_foreground() -> Option<isize> {
    let window = unsafe { GetForegroundWindow() };
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    let own = unsafe { GetCurrentProcessId() };
    (!window.is_invalid() && process == own).then_some(window.0 as isize)
}

impl Shared {
    /// O player, se a janela dele está na frente.
    fn front(&self) -> Option<Spot> {
        lock(&self.spot).as_ref().filter(|(window, _)| *window == foreground()).map(|(_, spot)| spot.clone())
    }

    fn push(&self, event: RemoteInputEvent) {
        lock(&self.queue).push(event);
    }

    /// Liga o modo de jogo (ponteiro parado no meio do vídeo) ou desliga.
    fn set_game_mode(&self, on: bool) {
        let mut anchor = lock(&self.anchor);
        let wanted = if on {
            self.front().filter(|_| self.session.relative_mouse_available() && self.session.control_scope().has(RemoteControlScope::MOUSE)).and_then(|spot| {
                let view = spot.view;
                unsafe { SetCursorPos(view.x + view.width / 2, view.y + view.height / 2) }.ok()?;
                let mut at = POINT::default();
                unsafe { GetCursorPos(&mut at) }.ok()?;
                Some((at.x, at.y))
            })
        } else {
            None
        };
        if anchor.is_some() != wanted.is_some() {
            (self.notify)(CaptureNote::GameMode(wanted.is_some()));
        }
        *anchor = wanted;
    }

    /// Uma tecla. Devolve se ela não deve chegar a este PC.
    fn key(&self, message: u32, data: &KBDLLHOOKSTRUCT) -> bool {
        let Some(spot) = self.front() else { return false };
        if data.flags.contains(LLKHF_INJECTED) {
            return false;
        }
        let down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
        if !down && !matches!(message, WM_KEYUP | WM_SYSKEYUP) {
            return false;
        }
        let key = data.vkCode as u16;
        // Ctrl+Alt+Home: a saída. Nunca vai para o host.
        if down && key == VK_HOME.0 && is_down(VK_CONTROL.0) && is_down(VK_MENU.0) {
            (self.notify)(CaptureNote::Exit);
            return true;
        }
        // Ctrl+Alt+M: o menu flutuante do player. Também não vai para o host.
        if key == VK_M.0 && !down && self.menu_key.swap(false, Ordering::SeqCst) {
            return true;
        }
        if key == VK_M.0 && down && is_down(VK_CONTROL.0) && is_down(VK_MENU.0) {
            if !self.menu_key.swap(true, Ordering::SeqCst) {
                (self.notify)(CaptureNote::Menu);
            }
            return true;
        }
        // Ctrl+Alt+G: o modo de jogo. Também não vai para o host.
        if key == VK_G.0 && !down && self.game_key.swap(false, Ordering::SeqCst) {
            return true;
        }
        if key == VK_G.0 && down && is_down(VK_CONTROL.0) && is_down(VK_MENU.0) {
            if !self.game_key.swap(true, Ordering::SeqCst) {
                let on = lock(&self.anchor).is_none();
                self.set_game_mode(on);
            }
            return true;
        }
        // Sem o teclado liberado, ou com o foco no chat da chamada, a tecla fica neste PC.
        if !self.session.control_scope().has(RemoteControlScope::KEYBOARD) || !spot.keys_to_host {
            return false;
        }
        if (1..256).contains(&data.vkCode) {
            self.push(RemoteInputEvent::key(key, data.scanCode as u16, down, data.flags.contains(LLKHF_EXTENDED)));
        }
        true
    }

    /// O mouse. Devolve se o clique não deve chegar a este PC.
    fn mouse(&self, message: u32, data: &MSLLHOOKSTRUCT) -> bool {
        if !self.session.control_scope().has(RemoteControlScope::MOUSE) || data.flags & LLMHF_INJECTED != 0 {
            return false;
        }
        let (x, y) = (data.pt.x, data.pt.y);
        let over = |r: &ScreenRect| !r.is_empty() && x >= r.x && y >= r.y && x < r.right() && y < r.bottom();
        let anchor = *lock(&self.anchor);
        // No modo de jogo o ponteiro não sai do lugar: nada flutuando por cima atrapalha.
        let spot = self.front().filter(|spot| anchor.is_some() || !spot.pass_through.iter().any(over));
        if let (Some((ax, ay)), WM_MOUSEMOVE, true) = (anchor, message, spot.is_some()) {
            lock(&self.queue).movement(x - ax, y - ay);
            return true;
        }
        let point = spot.as_ref().and_then(|spot| video_point(x, y, spot.view, spot.video.0, spot.video.1));
        if message == WM_MOUSEMOVE {
            // O ponteiro daqui anda normalmente; o do host segue a posição sobre o vídeo.
            if let Some((x, y)) = point {
                self.pending_move.store(i64::from(x) << 16 | i64::from(y), Ordering::SeqCst);
            }
            return false;
        }
        let extra = (data.mouseData >> 16) as u16;
        let side = if extra == 1 { 3 } else { 4 };
        let button = match message {
            WM_LBUTTONDOWN => Some((0, true)),
            WM_LBUTTONUP => Some((0, false)),
            WM_RBUTTONDOWN => Some((1, true)),
            WM_RBUTTONUP => Some((1, false)),
            WM_MBUTTONDOWN => Some((2, true)),
            WM_MBUTTONUP => Some((2, false)),
            WM_XBUTTONDOWN => Some((side, true)),
            WM_XBUTTONUP => Some((side, false)),
            _ => None,
        };
        if let Some((button, down)) = button {
            let held = &self.buttons[button as usize];
            // O botão que desceu no vídeo sobe no vídeo mesmo que o mouse tenha saído.
            if (down && point.is_none()) || (!down && !held.load(Ordering::SeqCst)) {
                return false;
            }
            held.store(down, Ordering::SeqCst);
            // O clique vai no lugar certo: a posição vai antes do botão.
            if let Some((x, y)) = point.filter(|_| anchor.is_none()) {
                self.push(RemoteInputEvent::mouse_move(x, y));
            }
            if down && spot.is_some_and(|spot| !spot.keys_to_host) {
                (self.notify)(CaptureNote::VideoClicked);
            }
            self.push(RemoteInputEvent::mouse_button(button, down));
            return true;
        }
        if matches!(message, WM_MOUSEWHEEL | WM_MOUSEHWHEEL) && point.is_some() {
            let delta = extra as i16;
            if delta != 0 {
                self.push(RemoteInputEvent::wheel(delta, message == WM_MOUSEHWHEEL));
            }
            return true;
        }
        false
    }

    /// Manda o que foi pego, até a captura parar.
    fn send(&self, gamepad_only: bool) {
        let mut pad = Pad::default();
        let mut sampler = GamepadSampler::default();
        let (mut was_front, mut was_keys) = (false, false);
        while !self.stop.load(Ordering::SeqCst) {
            let front = self.front();
            std::thread::park_timeout(if gamepad_only && (pad.index.is_none() || front.is_none()) { IDLE } else { PACE });
            if self.stop.load(Ordering::SeqCst) {
                break;
            }
            let front = self.front();
            let keys = front.as_ref().is_some_and(|spot| spot.keys_to_host);
            if was_keys && !keys && front.is_some() {
                // O foco foi para o chat da chamada: solta no host o que estava apertado, depois do que já esperava.
                self.push(RemoteInputEvent::RELEASE_ALL);
            }
            was_keys = keys;
            let in_front = front.is_some();
            if was_front && !in_front {
                self.forget();
                sampler.reset();
                self.session.send_control_input(&[RemoteInputEvent::RELEASE_ALL]);
            }
            was_front = in_front;
            // Saiu da frente ou perdeu o mouse: o ponteiro volta a andar.
            if lock(&self.anchor).is_some() && (!in_front || !self.session.control_scope().has(RemoteControlScope::MOUSE)) {
                self.set_game_mode(false);
            }
            if !in_front {
                lock(&self.queue).clear();
                continue;
            }
            if self.session.control_scope().has(RemoteControlScope::GAMEPAD)
                && let Some(state) = sampler.next(pad.read())
            {
                self.push(RemoteInputEvent::gamepad(state));
            }
            let mut batch = Vec::new();
            // O movimento vai antes do que chegou depois dele (o clique já leva a própria posição).
            let position = self.pending_move.swap(-1, Ordering::SeqCst);
            if position >= 0 {
                batch.push(RemoteInputEvent::mouse_move((position >> 16) as u16, position as u16));
            }
            batch.extend(lock(&self.queue).take());
            for packet in batch.chunks(MAX_EVENTS_PER_PACKET) {
                self.session.send_control_input(packet);
            }
        }
        // Solta tudo no PC do host.
        self.set_game_mode(false);
        self.forget();
        self.session.send_control_input(&[RemoteInputEvent::RELEASE_ALL]);
    }

    fn forget(&self) {
        lock(&self.queue).clear();
        self.pending_move.store(-1, Ordering::SeqCst);
        for button in &self.buttons {
            button.store(false, Ordering::SeqCst);
        }
    }
}

/// O primeiro controle de jogo ligado neste PC (Xbox e os compatíveis).
#[derive(Default)]
struct Pad {
    index: Option<u32>,
    next_scan: Option<Instant>,
}

fn read_pad(index: u32) -> Option<GamepadState> {
    let mut state = XINPUT_STATE::default();
    if unsafe { XInputGetState(index, &mut state) } != 0 {
        return None;
    }
    let pad = state.Gamepad;
    Some(GamepadState {
        buttons: pad.wButtons.0,
        left_trigger: pad.bLeftTrigger,
        right_trigger: pad.bRightTrigger,
        left_x: pad.sThumbLX,
        left_y: pad.sThumbLY,
        right_x: pad.sThumbRX,
        right_y: pad.sThumbRY,
    })
}

/// Há um controle de jogo ligado agora.
pub fn gamepad_connected() -> bool {
    (0..4).any(|index| read_pad(index).is_some())
}

impl Pad {
    fn read(&mut self) -> Option<GamepadState> {
        if let Some(state) = self.index.and_then(read_pad) {
            return Some(state);
        }
        let now = Instant::now();
        if self.index.is_none() && self.next_scan.is_some_and(|at| now < at) {
            return None;
        }
        self.next_scan = Some(now + PAD_SCAN);
        let found = (0..4).find_map(|index| Some((index, read_pad(index)?)));
        self.index = found.map(|(index, _)| index);
        found.map(|(_, state)| state)
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    // SAFETY: com código 0 ou mais, o Windows passa um KBDLLHOOKSTRUCT válido durante a chamada.
    if code >= 0 && HOOKED.with_borrow(|s| s.as_ref().is_some_and(|s| s.key(message.0 as u32, unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) }))) {
        return LRESULT(1);
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

unsafe extern "system" fn mouse_hook(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    // SAFETY: com código 0 ou mais, o Windows passa um MSLLHOOKSTRUCT válido durante a chamada.
    if code >= 0 && HOOKED.with_borrow(|s| s.as_ref().is_some_and(|s| s.mouse(message.0 as u32, unsafe { &*(data.0 as *const MSLLHOOKSTRUCT) }))) {
        return LRESULT(1);
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

fn hook_loop(shared: Arc<Shared>, id: &AtomicU32, ready: mpsc::Sender<()>) {
    HOOKED.set(Some(shared));
    let module = unsafe { GetModuleHandleW(None) }.ok().map(Into::into);
    let keyboard = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), module, 0) };
    let mouse = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), module, 0) };
    if let Some(error) = keyboard.as_ref().err().or(mouse.as_ref().err()) {
        log::warn(&format!("Controle remoto: o Windows não deixou capturar o teclado ou o mouse ({error})."));
    }
    id.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
    let _ = ready.send(());
    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {}
    for hook in [keyboard, mouse].into_iter().flatten() {
        let _ = unsafe { UnhookWindowsHookEx(hook) };
    }
    HOOKED.set(None);
}

/// Uma captura ligada; ao soltar, para e manda o host soltar tudo.
pub struct Capture {
    shared: Arc<Shared>,
    sender: Option<JoinHandle<()>>,
    hooks: Option<JoinHandle<()>>,
    hook_id: Arc<AtomicU32>,
}

impl Capture {
    pub fn start(session: Arc<ViewerSession>, gamepad_only: bool, notify: Arc<dyn Fn(CaptureNote) + Send + Sync>) -> Option<Self> {
        let shared = Arc::new(Shared {
            session,
            notify,
            spot: Mutex::default(),
            queue: Mutex::default(),
            pending_move: AtomicI64::new(-1),
            buttons: Default::default(),
            stop: AtomicBool::new(false),
            menu_key: AtomicBool::new(false),
            anchor: Mutex::default(),
            game_key: AtomicBool::new(false),
        });
        let hook_id = Arc::new(AtomicU32::new(0));
        let named = |name: &str| std::thread::Builder::new().name(name.into());
        let warn = |error: std::io::Error| log::warn(&format!("Controle remoto: {error}"));
        let mine = shared.clone();
        let sender = named("ScreenFlow envio do controle remoto").spawn(move || mine.send(gamepad_only)).map_err(warn).ok()?;
        let mut capture = Capture { shared, sender: Some(sender), hooks: None, hook_id };
        if !gamepad_only {
            let (ready, wait) = mpsc::channel();
            let (shared, id) = (capture.shared.clone(), capture.hook_id.clone());
            capture.hooks = Some(named("ScreenFlow controle remoto").spawn(move || hook_loop(shared, &id, ready)).map_err(warn).ok()?);
            let _ = wait.recv_timeout(Duration::from_secs(2));
        }
        Some(capture)
    }
}

impl crate::platform::RemoteCapture for Capture {
    fn update(&self, spot: Option<Spot>) {
        *lock(&self.shared.spot) = spot.and_then(|spot| Some((own_foreground()?, spot)));
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let id = self.hook_id.load(Ordering::SeqCst);
        if id != 0 {
            let _ = unsafe { PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            if let Some(hooks) = self.hooks.take() {
                let _ = hooks.join();
            }
        }
        if let Some(sender) = self.sender.take() {
            sender.thread().unpark();
            let _ = sender.join();
        }
    }
}
