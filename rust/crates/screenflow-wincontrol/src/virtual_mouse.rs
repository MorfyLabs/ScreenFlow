//! (2.1.1) O mouse à parte de cada pessoa. O Windows só tem um ponteiro, então o clique vai como mensagem direto para a
//! janela que está debaixo da seta da pessoa: o ponteiro de quem transmite não se mexe, e duas pessoas clicam em lugares
//! diferentes ao mesmo tempo. Limite do Windows: jogos e alguns programas (barra de tarefas, menu Iniciar) só atendem o
//! mouse de verdade e ignoram essas mensagens; para eles existe a opção do ponteiro único.
//!
//! Tudo roda numa thread própria: ativar a janela de outro programa pode demorar, e quem recebe a rede não espera.

use screenflow_control::event::{MOUSE_BUTTON_LEFT, MOUSE_BUTTON_MIDDLE, MOUSE_BUTTON_RIGHT, MOUSE_BUTTON_X1};
use screenflow_control::host::VirtualMouse;
use std::collections::HashMap;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};
use uuid::Uuid;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetDoubleClickTime, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;

const MK_LBUTTON: usize = 0x0001;
const MK_RBUTTON: usize = 0x0002;
const MK_MBUTTON: usize = 0x0010;
const MK_XBUTTON1: usize = 0x0020;
const MK_XBUTTON2: usize = 0x0040;
/// O menor tamanho a que uma janela é puxada pela beirada.
const MIN_SIZE: (i32, i32) = (160, 90);

fn mk(button: u8) -> usize {
    match button {
        MOUSE_BUTTON_LEFT => MK_LBUTTON,
        MOUSE_BUTTON_RIGHT => MK_RBUTTON,
        MOUSE_BUTTON_MIDDLE => MK_MBUTTON,
        MOUSE_BUTTON_X1 => MK_XBUTTON1,
        _ => MK_XBUTTON2,
    }
}

/// A mensagem de apertar, soltar e duplo clique de um botão na área da janela, e a parte alta do `wParam`.
fn messages(button: u8) -> (u32, u32, u32, usize) {
    match button {
        MOUSE_BUTTON_LEFT => (WM_LBUTTONDOWN, WM_LBUTTONUP, WM_LBUTTONDBLCLK, 0),
        MOUSE_BUTTON_RIGHT => (WM_RBUTTONDOWN, WM_RBUTTONUP, WM_RBUTTONDBLCLK, 0),
        MOUSE_BUTTON_MIDDLE => (WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MBUTTONDBLCLK, 0),
        MOUSE_BUTTON_X1 => (WM_XBUTTONDOWN, WM_XBUTTONUP, WM_XBUTTONDBLCLK, 1 << 16),
        _ => (WM_XBUTTONDOWN, WM_XBUTTONUP, WM_XBUTTONDBLCLK, 2 << 16),
    }
}

fn point_param(x: i32, y: i32) -> LPARAM {
    LPARAM((((y as u32 & 0xFFFF) << 16) | (x as u32 & 0xFFFF)) as isize)
}

fn post(window: HWND, message: u32, wparam: usize, lparam: LPARAM) {
    // Janela que fechou no meio do caminho: a mensagem só se perde.
    let _ = unsafe { PostMessageW(Some(window), message, WPARAM(wparam), lparam) };
}

fn client(window: HWND, x: i32, y: i32) -> LPARAM {
    let mut point = POINT { x, y };
    let _ = unsafe { ScreenToClient(window, &mut point) };
    point_param(point.x, point.y)
}

fn window_rect(window: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(window, &mut rect) }.ok().map(|()| rect)
}

/// Traz a janela para a frente, para o teclado ir para ela.
fn activate(root: HWND, window: HWND) {
    unsafe {
        let own = GetCurrentThreadId();
        let front = GetForegroundWindow();
        let front_thread = GetWindowThreadProcessId(front, None);
        let target_thread = GetWindowThreadProcessId(window, None);
        let attached_front = front != root && front_thread != 0 && front_thread != own && AttachThreadInput(own, front_thread, true).as_bool();
        let attached_target = target_thread != 0 && target_thread != own && target_thread != front_thread && AttachThreadInput(own, target_thread, true).as_bool();
        if front != root {
            let _ = SetForegroundWindow(root);
        }
        if attached_target || (attached_front && target_thread == front_thread) {
            let _ = SetFocus(Some(window));
        }
        if attached_target {
            let _ = AttachThreadInput(own, target_thread, false);
        }
        if attached_front {
            let _ = AttachThreadInput(own, front_thread, false);
        }
    }
}

/// O que o botão apertado está fazendo.
#[derive(Clone, Copy)]
enum Grab {
    /// Na área da janela: as próximas mensagens vão para ela até soltar, mesmo com a seta fora.
    Client { window: isize },
    /// Segurando a barra de título: a janela anda junto.
    Title { window: isize, from: (i32, i32), rect: RECT },
    /// Puxando uma beirada (`hit` do `WM_NCHITTEST`).
    Edge { window: isize, hit: u32, from: (i32, i32), rect: RECT },
    /// Num botão da barra de título: vale se soltar em cima dele.
    Caption { window: isize, hit: u32 },
    Nothing,
}

#[derive(Default)]
struct Mouse {
    grabs: HashMap<u8, Grab>,
    /// O último aperto: quando, onde, que botão e em que janela (para o duplo clique).
    last_down: Option<(Instant, (i32, i32), u8, isize)>,
}

impl Mouse {
    fn held(&self) -> usize {
        self.grabs.keys().fold(0, |all, &button| all | mk(button))
    }

    fn is_double(&mut self, at: (i32, i32), button: u8, window: isize) -> bool {
        let time = Duration::from_millis(u64::from(unsafe { GetDoubleClickTime() }));
        let (dx, dy) = unsafe { (GetSystemMetrics(SM_CXDOUBLECLK).max(4), GetSystemMetrics(SM_CYDOUBLECLK).max(4)) };
        let double = self.last_down.is_some_and(|(when, (x, y), b, w)| {
            b == button && w == window && when.elapsed() <= time && (at.0 - x).abs() <= dx && (at.1 - y).abs() <= dy
        });
        // Um terceiro clique começa a contar de novo.
        self.last_down = (!double).then(|| (Instant::now(), at, button, window));
        double
    }
}

/// Os mouses de todo mundo. Cada um guarda os seus botões e o que está arrastando.
#[derive(Default)]
pub struct Mice {
    mice: HashMap<Uuid, Mouse>,
}

impl Mice {
    /// `x` e `y` em pixels da área de trabalho.
    pub fn apply(&mut self, pointer: Uuid, x: i32, y: i32, action: VirtualMouse) {
        let mouse = self.mice.entry(pointer).or_default();
        match action {
            VirtualMouse::Move => mouse.moved(x, y),
            VirtualMouse::Button { button, down: true } => mouse.down(x, y, button),
            VirtualMouse::Button { button, down: false } => mouse.up(x, y, button),
            VirtualMouse::Wheel { delta, horizontal } => mouse.wheel(x, y, delta, horizontal),
        }
    }
}

impl Mouse {
    fn down(&mut self, x: i32, y: i32, button: u8) {
        let window = unsafe { WindowFromPoint(POINT { x, y }) };
        if window.is_invalid() {
            return;
        }
        let root = unsafe { GetAncestor(window, GA_ROOT) };
        let mut hit = 0usize;
        // Uma janela travada não responde: o clique é ignorado em vez de travar os outros.
        let answered = unsafe {
            SendMessageTimeoutW(window, WM_NCHITTEST, WPARAM(0), point_param(x, y), SMTO_ABORTIFHUNG, 150, Some(&mut hit))
        };
        if answered.0 == 0 {
            return;
        }
        let hit = hit as u32;
        activate(root, window);
        let (down, _, double, high) = messages(button);
        let key = window.0 as isize;
        let is_double = self.is_double((x, y), button, key);
        let grab = if hit == HTCLIENT {
            let params = client(window, x, y);
            let held = self.held() | mk(button);
            post(window, WM_MOUSEMOVE, held & !mk(button), params);
            let wants_double = unsafe { GetClassLongPtrW(window, GCL_STYLE) } as u32 & CS_DBLCLKS.0 != 0;
            post(window, if is_double && wants_double { double } else { down }, held | high, params);
            Grab::Client { window: key }
        } else if button != MOUSE_BUTTON_LEFT {
            if button == MOUSE_BUTTON_RIGHT && hit == HTCAPTION {
                post(root, WM_CONTEXTMENU, root.0 as usize, point_param(x, y));
            }
            Grab::Nothing
        } else {
            let top = root.0 as isize;
            match (hit, window_rect(root)) {
                (HTCAPTION, Some(rect)) => {
                    if is_double {
                        let command = if unsafe { IsZoomed(root) }.as_bool() { SC_RESTORE } else { SC_MAXIMIZE };
                        post(root, WM_SYSCOMMAND, command as usize, LPARAM(0));
                        Grab::Nothing
                    } else {
                        Grab::Title { window: top, from: (x, y), rect }
                    }
                }
                (HTCLOSE | HTMINBUTTON | HTMAXBUTTON, _) => Grab::Caption { window: top, hit },
                (HTLEFT..=HTBOTTOMRIGHT, Some(rect)) => Grab::Edge { window: top, hit, from: (x, y), rect },
                _ => Grab::Nothing,
            }
        };
        self.grabs.insert(button, grab);
    }

    fn moved(&mut self, x: i32, y: i32) {
        let held = self.held();
        for grab in self.grabs.values() {
            match *grab {
                Grab::Client { window } => {
                    let window = HWND(window as *mut _);
                    post(window, WM_MOUSEMOVE, held, client(window, x, y));
                }
                Grab::Title { window, from, rect } => {
                    let window = HWND(window as *mut _);
                    // Maximizada não se arrasta por aqui: restaure pelo botão ou com duplo clique na barra.
                    if !unsafe { IsZoomed(window) }.as_bool() {
                        let _ = unsafe {
                            SetWindowPos(window, None, rect.left + x - from.0, rect.top + y - from.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS)
                        };
                    }
                }
                Grab::Edge { window, hit, from, rect } => {
                    let window = HWND(window as *mut _);
                    let (dx, dy) = (x - from.0, y - from.1);
                    let mut new = rect;
                    if matches!(hit, HTLEFT | HTTOPLEFT | HTBOTTOMLEFT) {
                        new.left = (rect.left + dx).min(rect.right - MIN_SIZE.0);
                    }
                    if matches!(hit, HTRIGHT | HTTOPRIGHT | HTBOTTOMRIGHT) {
                        new.right = (rect.right + dx).max(rect.left + MIN_SIZE.0);
                    }
                    if matches!(hit, HTTOP | HTTOPLEFT | HTTOPRIGHT) {
                        new.top = (rect.top + dy).min(rect.bottom - MIN_SIZE.1);
                    }
                    if matches!(hit, HTBOTTOM | HTBOTTOMLEFT | HTBOTTOMRIGHT) {
                        new.bottom = (rect.bottom + dy).max(rect.top + MIN_SIZE.1);
                    }
                    let _ = unsafe {
                        SetWindowPos(window, None, new.left, new.top, new.right - new.left, new.bottom - new.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS)
                    };
                }
                Grab::Caption { .. } | Grab::Nothing => {}
            }
        }
    }

    fn up(&mut self, x: i32, y: i32, button: u8) {
        let Some(grab) = self.grabs.remove(&button) else { return };
        match grab {
            Grab::Client { window } => {
                let window = HWND(window as *mut _);
                let (_, up, _, high) = messages(button);
                post(window, up, self.held() | high, client(window, x, y));
            }
            Grab::Caption { window, hit } => {
                let window = HWND(window as *mut _);
                let mut now = 0usize;
                let answered = unsafe {
                    SendMessageTimeoutW(window, WM_NCHITTEST, WPARAM(0), point_param(x, y), SMTO_ABORTIFHUNG, 150, Some(&mut now))
                };
                if answered.0 != 0 && now as u32 == hit {
                    let command = match hit {
                        HTCLOSE => SC_CLOSE,
                        HTMINBUTTON => SC_MINIMIZE,
                        _ if unsafe { IsZoomed(window) }.as_bool() => SC_RESTORE,
                        _ => SC_MAXIMIZE,
                    };
                    post(window, WM_SYSCOMMAND, command as usize, LPARAM(0));
                }
            }
            Grab::Title { .. } | Grab::Edge { .. } | Grab::Nothing => {}
        }
    }

    fn wheel(&mut self, x: i32, y: i32, delta: i16, horizontal: bool) {
        let window = unsafe { WindowFromPoint(POINT { x, y }) };
        if window.is_invalid() {
            return;
        }
        let message = if horizontal { WM_MOUSEHWHEEL } else { WM_MOUSEWHEEL };
        // A rolagem leva a posição na tela, não a da janela.
        post(window, message, ((delta as u16 as usize) << 16) | self.held(), point_param(x, y));
    }
}

/// A thread que aplica os mouses, na ordem em que chegam. Acaba quando isto é solto.
pub struct MiceThread(Sender<(Uuid, i32, i32, VirtualMouse)>);

impl MiceThread {
    pub fn start() -> std::io::Result<Self> {
        let (send, receive) = channel::<(Uuid, i32, i32, VirtualMouse)>();
        std::thread::Builder::new().name("ScreenFlow mouses".into()).spawn(move || {
            // Cria a fila de mensagens desta thread, que o `AttachThreadInput` pede.
            let mut message = MSG::default();
            let _ = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE) };
            let mut mice = Mice::default();
            for (pointer, x, y, action) in receive {
                mice.apply(pointer, x, y, action);
            }
        })?;
        Ok(MiceThread(send))
    }

    pub fn send(&self, pointer: Uuid, x: i32, y: i32, action: VirtualMouse) {
        let _ = self.0.send((pointer, x, y, action));
    }
}
