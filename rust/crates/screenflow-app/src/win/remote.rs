//! O lado de quem assiste do controle remoto (`RemoteInputCapture.cs`): com o host deixando e a pessoa tendo ligado, pega o
//! mouse sobre o vídeo, o teclado e o controle de jogo, e manda para o host. Só vale com o player na frente.
//! Os ganchos rodam numa thread própria: na thread da janela, ocupada desenhando o vídeo, o mouse do PC inteiro travaria, e
//! o Windows desliga sem aviso um gancho que demora para responder.

use super::clipboard;
use super::pads::Pad;
use crate::platform::{CaptureNote, Spot};
use screenflow_control::area::ScreenRect;
use screenflow_control::event::{MAX_EVENTS_PER_PACKET, RemoteInputEvent};
use screenflow_control::gate::RemoteControlScope;
use screenflow_control::shortcut;
use screenflow_control::mapping::{GamepadSampler, InputQueue, video_point};
use screenflow_room::log;
use screenflow_session::viewer::ViewerSession;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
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
/// Daqui para cima o colar demora o bastante para avisar.
const SLOW_PASTE: usize = 1024 * 1024;
const VK_LCONTROL: u16 = 0xA2;

/// Um conjunto pequeno de teclas.
#[derive(Default)]
struct Keys([AtomicU64; 4]);

impl Keys {
    fn bit(&self, key: u16) -> (&AtomicU64, u64) {
        (&self.0[usize::from(key >> 6 & 3)], 1 << (key & 63))
    }
    fn add(&self, key: u16) {
        let (word, bit) = self.bit(key);
        word.fetch_or(bit, Ordering::SeqCst);
    }
    fn contains(&self, key: u16) -> bool {
        let (word, bit) = self.bit(key);
        word.load(Ordering::SeqCst) & bit != 0
    }
    fn swap_remove(&self, key: u16) -> bool {
        let (word, bit) = self.bit(key);
        word.fetch_and(!bit, Ordering::SeqCst) & bit != 0
    }
    fn clear(&self) {
        self.0.iter().for_each(|word| word.store(0, Ordering::SeqCst));
    }
}

struct Shared {
    session: Arc<ViewerSession>,
    notify: Arc<dyn Fn(CaptureNote) + Send + Sync>,
    /// A janela do player e onde ele está nela.
    spot: Mutex<Option<(isize, Spot)>>,
    queue: Arc<Mutex<InputQueue>>,
    /// O último movimento ainda não mandado (negativo: nenhum).
    pending_move: AtomicI64,
    buttons: [AtomicBool; 5],
    stop: AtomicBool,
    /// Os Ctrl, Alt e Shift apertados (um bit por tecla, de 0xA0 a 0xA5).
    held: Arc<AtomicU8>,
    /// As teclas de atalho apertadas (segurar repete a descida).
    swallowed: Keys,
    /// A cópia deste PC que já foi levada (ou ficou velha): o número que o Windows dá a cada cópia.
    pasted: AtomicU32,
    /// Um colar está indo: outro Ctrl+V agora colaria a cópia velha de lá.
    pasting: Arc<AtomicBool>,
    /// (2.0.3) Modo de jogo: onde o ponteiro ficou parado. Enquanto existe, só o quanto o mouse andou vai para o host.
    anchor: Mutex<Option<(i32, i32)>>,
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

fn cursor() -> Option<(i32, i32)> {
    let mut at = POINT::default();
    unsafe { GetCursorPos(&mut at) }.ok()?;
    Some((at.x, at.y))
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
        // Nada de travar `anchor` durante as chamadas ao Windows: o gancho do mouse também o usa.
        let wanted = on
            .then(|| self.front())
            .flatten()
            .filter(|_| self.session.relative_mouse_available() && self.session.control_scope().has(RemoteControlScope::MOUSE))
            .and_then(|spot| {
                let view = spot.view;
                unsafe { SetCursorPos(view.x + view.width / 2, view.y + view.height / 2) }.ok()?;
                cursor()
            });
        let was = std::mem::replace(&mut *lock(&self.anchor), wanted);
        if was.is_some() != wanted.is_some() {
            (self.notify)(CaptureNote::GameMode(wanted.is_some()));
        }
    }

    /// Uma tecla. Devolve se ela não deve chegar a este PC.
    fn key(&self, message: u32, data: &KBDLLHOOKSTRUCT) -> bool {
        if data.flags.contains(LLKHF_INJECTED) {
            return false;
        }
        let Some(spot) = self.front() else {
            // Fora do player: nada fica marcado como apertado.
            self.held.store(0, Ordering::SeqCst);
            self.swallowed.clear();
            return false;
        };
        let down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
        if !down && !matches!(message, WM_KEYUP | WM_SYSKEYUP) {
            return false;
        }
        let key = data.vkCode as u16;
        // O Ctrl e o Alt que vão para o host são segurados aqui e o Windows não os vê apertados: a conta é nossa.
        if (0xA0..=0xA5).contains(&key) {
            let bit = 1u8 << (key - 0xA0);
            if down { self.held.fetch_or(bit, Ordering::SeqCst) } else { self.held.fetch_and(!bit, Ordering::SeqCst) };
        }
        let held = self.held.load(Ordering::SeqCst);
        let modifiers = [(0b11, shortcut::SHIFT), (0b1100, shortcut::CTRL), (0b11_0000, shortcut::ALT)]
            .iter()
            .filter(|(keys, _)| held & keys != 0)
            .fold(0, |all, (_, bit)| all | bit);
        let keys = shortcut::current();
        // O soltar de um atalho também não vai para o host.
        if !down && self.swallowed.swap_remove(key) {
            return true;
        }
        if down && self.swallowed.contains(key) {
            return true;
        }
        if down && keys.exit.matches(key, modifiers) {
            self.swallowed.add(key);
            (self.notify)(CaptureNote::Exit);
            return true;
        }
        if down && keys.menu.matches(key, modifiers) {
            self.swallowed.add(key);
            // O menu precisa do ponteiro.
            self.set_game_mode(false);
            (self.notify)(CaptureNote::Menu);
            return true;
        }
        if down && keys.game.matches(key, modifiers) {
            self.swallowed.add(key);
            let on = lock(&self.anchor).is_none() && spot.mouse_to_host;
            self.set_game_mode(on);
            return true;
        }
        // Sem o teclado liberado, ou com o foco no chat da chamada, a tecla fica neste PC.
        if !self.session.control_scope().has(RemoteControlScope::KEYBOARD) || !spot.keys_to_host {
            return false;
        }
        // Enquanto o colar vai, o V não passa.
        if down && modifiers == shortcut::CTRL && key == u16::from(b'V') && self.pasting.load(Ordering::SeqCst) {
            self.swallowed.add(key);
            return true;
        }
        if down && modifiers == shortcut::CTRL {
            // Copiou no PC de quem transmite: o Ctrl+V de agora em diante cola o de lá.
            if key == u16::from(b'C') || key == u16::from(b'X') {
                self.pasted.store(clipboard::sequence(), Ordering::SeqCst);
            }
            // Copiou algo neste PC: o Ctrl+V leva para lá e cola.
            if key == u16::from(b'V') && self.session.paste_available() && self.pasted.swap(clipboard::sequence(), Ordering::SeqCst) != clipboard::sequence() {
                self.swallowed.add(key);
                self.paste(data.scanCode as u16);
                return true;
            }
        }
        if (1..256).contains(&data.vkCode) {
            self.push(RemoteInputEvent::key(key, data.scanCode as u16, down, data.flags.contains(LLKHF_EXTENDED)));
        }
        true
    }

    /// Fora da thread do gancho: ler e mandar demora.
    fn paste(&self, scan: u16) {
        let (session, notify) = (self.session.clone(), self.notify.clone());
        let (queue, pasting, held) = (self.queue.clone(), self.pasting.clone(), self.held.clone());
        pasting.store(true, Ordering::SeqCst);
        let work = move || {
            match clipboard::copied() {
                Ok(clip) => {
                    let big = clip.as_ref().is_some_and(|clip| clip.size() > SLOW_PASTE);
                    if big {
                        notify(CaptureNote::Pasting);
                    }
                    if !clip.is_some_and(|clip| session.send_clipboard(&clip)) {
                        // Nada foi daqui: é o Ctrl+V de sempre, com o Ctrl mesmo que a pessoa já o tenha soltado.
                        let ctrl = held.load(Ordering::SeqCst) & 0b1100 == 0;
                        let v = u16::from(b'V');
                        let mut queue = lock(&queue);
                        if ctrl {
                            queue.push(RemoteInputEvent::key(VK_LCONTROL, 0x1D, true, false));
                        }
                        queue.push(RemoteInputEvent::key(v, scan, true, false));
                        queue.push(RemoteInputEvent::key(v, scan, false, false));
                        if ctrl {
                            queue.push(RemoteInputEvent::key(VK_LCONTROL, 0x1D, false, false));
                        }
                    }
                }
                Err(clipboard::TooBig) => notify(CaptureNote::PasteTooBig),
            }
            pasting.store(false, Ordering::SeqCst);
        };
        if let Err(error) = std::thread::Builder::new().name("ScreenFlow colar".into()).spawn(work) {
            self.pasting.store(false, Ordering::SeqCst);
            log::warn(&format!("Controle remoto: {error}"));
        }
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
        let spot = self.front().filter(|spot| spot.mouse_to_host && (anchor.is_some() || !spot.pass_through.iter().any(over)));
        if let (Some(anchor), WM_MOUSEMOVE, true) = (anchor, message, spot.is_some()) {
            // A conta é a partir de onde o ponteiro está agora: se algo o tirou do lugar, a diferença não se repete.
            let (ax, ay) = cursor().unwrap_or(anchor);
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
        let pad = Pad::default();
        let mut sampler = GamepadSampler::default();
        let (mut was_front, mut was_keys, mut was_mouse) = (false, false, false);
        while !self.stop.load(Ordering::SeqCst) {
            let front = self.front();
            std::thread::park_timeout(if gamepad_only && (!pad.found() || front.is_none()) { IDLE } else { PACE });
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
            let mouse = front.as_ref().is_some_and(|spot| spot.mouse_to_host);
            if was_mouse && !mouse && front.is_some() {
                // O mouse foi desligado no menu: o host solta o que estava apertado.
                self.set_game_mode(false);
                self.forget();
                self.push(RemoteInputEvent::RELEASE_ALL);
            }
            was_mouse = mouse;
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
                pad.set_rumble((0, 0));
                continue;
            }
            // Sem o controle liberado, `rumble` é zero.
            pad.set_rumble(self.session.rumble());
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
            queue: Arc::default(),
            pending_move: AtomicI64::new(-1),
            buttons: Default::default(),
            stop: AtomicBool::new(false),
            held: Arc::default(),
            swallowed: Keys::default(),
            pasted: AtomicU32::new(0),
            pasting: Arc::default(),
            anchor: Mutex::default(),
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
