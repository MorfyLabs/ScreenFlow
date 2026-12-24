//! (2.1.1) O mouse à parte de cada pessoa. O Windows só tem um ponteiro, então o clique vai como mensagem direto para a
//! janela que está debaixo da seta da pessoa: o ponteiro de quem transmite não se mexe, e duas pessoas clicam em lugares
//! diferentes ao mesmo tempo. Limite do Windows: jogos e alguns programas (barra de tarefas, menu Iniciar) só atendem o
//! mouse de verdade e ignoram essas mensagens; para eles existe a opção do ponteiro único.
//!
//! (2.1.2) Nas partes do Windows que só atendem o mouse de verdade (barra de tarefas, bandeja, menu Iniciar, menus),
//! o clique pega o ponteiro emprestado só enquanto o botão está apertado e devolve para onde estava.
//!
//! (2.1.2) O teclado também é de cada um: a tecla vai para a janela em que a pessoa clicou por último. O Windows só
//! digita na janela da frente, então ela vem para a frente na hora da tecla; se o dono do PC está digitando, a tecla
//! espera ele parar e a janela dele volta logo depois.
//!
//! Tudo roda numa thread própria: ativar a janela de outro programa pode demorar, e quem recebe a rede não espera.

use crate::clipboard;
use crate::owner;
use screenflow_control::clipboard::Clip;
use screenflow_room::log;
use crate::plan::{self, MAPVK_VK_TO_VSC_EX};
use screenflow_control::event::{MOUSE_BUTTON_LEFT, MOUSE_BUTTON_MIDDLE, MOUSE_BUTTON_RIGHT, MOUSE_BUTTON_X1, RemoteInputEvent};
use screenflow_control::host::VirtualMouse;
use std::collections::HashMap;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use uuid::Uuid;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetDoubleClickTime, INPUT, MAP_VIRTUAL_KEY_TYPE, MapVirtualKeyW, SendInput, SetFocus, VK_LBUTTON, VK_RBUTTON,
};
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

fn send_inputs(inputs: &[INPUT]) {
    if !inputs.is_empty() {
        let _ = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    }
}

/// Uma entrada do `SendInput` que não faz nada (o mouse anda zero). O Windows só deixa trazer uma janela para a frente
/// quem acabou de mandar entrada: sem isto, com o ScreenFlow em segundo plano (liberação pelo "sempre permitir"), a
/// janela clicada não vinha e o teclado não ia para ela.
fn claim_foreground() {
    send_inputs(&[crate::input::to_input(plan::Planned::Mouse { flags: plan::MOUSEEVENTF_MOVE, data: 0, dx: 0, dy: 0 })]);
}

fn class_of(window: HWND) -> String {
    let mut name = [0u16; 96];
    let length = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or(0)])
}

fn needs_real_at(window: HWND) -> bool {
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    plan::needs_real_mouse(&class_of(root)) || plan::needs_real_mouse(&class_of(window))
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
            claim_foreground();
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
    /// Com o mouse de verdade emprestado; `back` é onde ele estava.
    Real { back: (i32, i32) },
    Nothing,
}

#[derive(Default)]
struct Mouse {
    grabs: HashMap<u8, Grab>,
    /// O último aperto: quando, onde, que botão e em que janela (para o duplo clique).
    last_down: Option<(Instant, (i32, i32), u8, isize)>,
    /// A janela em que a pessoa clicou por último (a de fora e a de dentro): é para onde o teclado dela vai.
    focus: Option<(isize, isize)>,
    /// Ctrl, Shift, Alt e Windows que ela está segurando.
    modifiers: Vec<RemoteInputEvent>,
    /// O modificador apertado sozinho até agora (soltar assim é um toque, como a tecla Windows).
    lone: Option<u16>,
}

/// O botão do mouse de verdade, com o ponteiro em `at`.
fn real_button(at: (i32, i32), button: u8, down: bool) {
    let _ = unsafe { SetCursorPos(at.0, at.1) };
    if let Some(planned) = plan::plan(&RemoteInputEvent::mouse_button(button, down), |_| 0) {
        send_inputs(&[crate::input::to_input(planned)]);
    }
}

fn pointer_now() -> (i32, i32) {
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    (point.x, point.y)
}

impl Mouse {
    fn held(&self) -> usize {
        let buttons = self.grabs.keys().fold(0, |all, &button| all | mk(button));
        // Ctrl e Shift que a pessoa está segurando vão junto do clique.
        self.modifiers.iter().fold(buttons, |all, key| match key.virtual_key {
            0x10 | 0xA0 | 0xA1 => all | 0x0004,
            0x11 | 0xA2 | 0xA3 => all | 0x0008,
            _ => all,
        })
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
    /// Uma tecla de `pointer`, na janela dele.
    pub fn key(&mut self, pointer: Uuid, e: &RemoteInputEvent) {
        self.mice.entry(pointer).or_default().key(*e);
    }

    /// Um de cada vez: o Windows só tem uma área de transferência.
    pub fn paste(&mut self, pointer: Uuid, clip: Clip) {
        if let Err(message) = clipboard::set(clip) {
            log::warn(&format!("Controle remoto: não deu para colar ({message})."));
            return;
        }
        self.mice.entry(pointer).or_default().press_paste();
        // O programa lê a área de transferência ao tratar o Ctrl+V: um instante antes de outra pessoa colar.
        std::thread::sleep(Duration::from_millis(150));
    }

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
    /// Traz para a frente a janela desta pessoa (se ela escolheu uma e ela ainda existe).
    fn bring_focus(&mut self) {
        let Some((root, window)) = self.focus else { return };
        let (root, window) = (HWND(root as *mut _), HWND(window as *mut _));
        if !unsafe { IsWindow(Some(root)) }.as_bool() {
            self.focus = None;
            return;
        }
        let front = unsafe { GetForegroundWindow() };
        // Um diálogo ou menu aberto pela janela dela continua sendo dela.
        if front == root || unsafe { GetAncestor(front, GA_ROOTOWNER) } == root {
            return;
        }
        owner::wait_for_pause();
        owner::borrow();
        activate(root, window);
    }

    /// Manda teclas com os modificadores desta pessoa em volta, para não misturar com os dos outros.
    fn type_keys(&mut self, keys: &[RemoteInputEvent]) {
        self.bring_focus();
        let map = |vk| unsafe { MapVirtualKeyW(vk, MAP_VIRTUAL_KEY_TYPE(MAPVK_VK_TO_VSC_EX)) };
        let inputs: Vec<INPUT> = plan::wrapped(&self.modifiers, keys).iter().filter_map(|e| plan::plan(e, map)).map(crate::input::to_input).collect();
        send_inputs(&inputs);
    }

    fn key(&mut self, e: RemoteInputEvent) {
        if plan::is_modifier(e.virtual_key) {
            let held = self.modifiers.iter().position(|k| k.virtual_key == e.virtual_key);
            match (e.down, held) {
                (true, None) => {
                    self.lone = self.modifiers.is_empty().then_some(e.virtual_key);
                    self.modifiers.push(e);
                }
                (false, Some(index)) => {
                    let down = self.modifiers.remove(index);
                    if self.lone.take() == Some(e.virtual_key) {
                        self.type_keys(&[down, e]);
                    }
                }
                // Repetição de quem já está apertado, ou soltar sem ter apertado.
                _ => {}
            }
            return;
        }
        self.lone = None;
        self.type_keys(&[e]);
    }

    /// Ctrl+V na janela desta pessoa, esteja ela segurando o Ctrl ou já tenha soltado.
    fn press_paste(&mut self) {
        let key = |vk, down| RemoteInputEvent::key(vk, 0, down, false);
        let held = std::mem::replace(&mut self.modifiers, vec![key(0x11, true)]);
        self.type_keys(&[key(0x56, true), key(0x56, false)]);
        // `wrapped` solta o Ctrl depois: o que ela ainda segura continua valendo para as próximas teclas.
        self.modifiers = held;
    }

    fn down(&mut self, x: i32, y: i32, button: u8) {
        self.lone = None;
        let window = unsafe { WindowFromPoint(POINT { x, y }) };
        if window.is_invalid() {
            return;
        }
        if needs_real_at(window) {
            // Se o dono está com um botão apertado, o ponteiro é dele.
            let busy = |key: u16| unsafe { GetAsyncKeyState(i32::from(key)) } < 0;
            if self.grabs.is_empty() && (busy(VK_LBUTTON.0) || busy(VK_RBUTTON.0)) {
                return;
            }
            let back = pointer_now();
            // O que a pessoa digitar depois vai para o que ela abrir aqui (a busca do menu Iniciar, por exemplo).
            self.focus = None;
            real_button((x, y), button, true);
            self.grabs.insert(button, Grab::Real { back });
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
        self.focus = Some((root.0 as isize, window.0 as isize));
        owner::borrow();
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
                Grab::Real { .. } => {
                    let _ = unsafe { SetCursorPos(x, y) };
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
            Grab::Real { back } => {
                real_button((x, y), button, false);
                // Os programas leem onde o ponteiro está ao tratar o soltar: um instante antes de devolver.
                std::thread::sleep(Duration::from_millis(30));
                let _ = unsafe { SetCursorPos(back.0, back.1) };
            }
            Grab::Title { .. } | Grab::Edge { .. } | Grab::Nothing => {}
        }
    }

    fn wheel(&mut self, x: i32, y: i32, delta: i16, horizontal: bool) {
        let window = unsafe { WindowFromPoint(POINT { x, y }) };
        if window.is_invalid() {
            return;
        }
        if needs_real_at(window) {
            let back = pointer_now();
            let _ = unsafe { SetCursorPos(x, y) };
            let event = RemoteInputEvent::wheel(delta, horizontal);
            if let Some(planned) = plan::plan(&event, |_| 0) {
                send_inputs(&[crate::input::to_input(planned)]);
            }
            std::thread::sleep(Duration::from_millis(30));
            let _ = unsafe { SetCursorPos(back.0, back.1) };
            return;
        }
        let message = if horizontal { WM_MOUSEHWHEEL } else { WM_MOUSEWHEEL };
        // A rolagem leva a posição na tela, não a da janela.
        post(window, message, ((delta as u16 as usize) << 16) | self.held(), point_param(x, y));
    }
}

enum Job {
    Mouse(Uuid, i32, i32, VirtualMouse),
    Key(Uuid, RemoteInputEvent),
    Paste(Uuid, Clip),
}

/// A thread que aplica os mouses e os teclados, na ordem em que chegam. Acaba quando isto é solto.
pub struct MiceThread(Sender<Job>);

impl MiceThread {
    pub fn start() -> std::io::Result<Self> {
        let (send, receive) = channel::<Job>();
        std::thread::Builder::new().name("ScreenFlow mouses".into()).spawn(move || {
            // Cria a fila de mensagens desta thread, que o `AttachThreadInput` pede.
            let mut message = MSG::default();
            let _ = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE) };
            let mut mice = Mice::default();
            let _watch = owner::watch();
            loop {
                match receive.recv_timeout(Duration::from_millis(100)) {
                    Ok(Job::Mouse(pointer, x, y, action)) => mice.apply(pointer, x, y, action),
                    Ok(Job::Key(pointer, e)) => mice.key(pointer, &e),
                    Ok(Job::Paste(pointer, clip)) => mice.paste(pointer, clip),
                    Err(RecvTimeoutError::Timeout) => owner::give_back_when_idle(),
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        })?;
        Ok(MiceThread(send))
    }

    pub fn send(&self, pointer: Uuid, x: i32, y: i32, action: VirtualMouse) {
        let _ = self.0.send(Job::Mouse(pointer, x, y, action));
    }

    pub fn key(&self, pointer: Uuid, e: RemoteInputEvent) {
        let _ = self.0.send(Job::Key(pointer, e));
    }

    pub fn paste(&self, pointer: Uuid, clip: Clip) {
        let _ = self.0.send(Job::Paste(pointer, clip));
    }
}
