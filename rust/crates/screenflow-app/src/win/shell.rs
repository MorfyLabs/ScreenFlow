//! A janela escondida que ouve o Windows por trás do app (`TrayIcon.cs`, `GlobalHotkeys.cs` e a parte do Windows do
//! `PresenceService.cs`): o ícone perto do relógio e o menu dele, os atalhos globais, a troca de rede, o desligamento e
//! a presença. Numa thread própria, para funcionar igual com a janela do app minimizada ou escondida.

use crate::i18n::tr;
use super::presence::{self, Names};
use super::toast::Toasts;
use super::{copy_text, window};
use crate::desk::{DeskEvent, HotkeyAction, Hotkeys, NativeNotice, Tray, TrayCommand, TrayRow, Watch};
use crate::keys;
use crate::ui::app_icon::Badge;
use egui::Color32;
use screenflow_room::log;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::NetworkManagement::IpHelper::{CancelMibChangeNotify2, MIB_NOTIFICATION_TYPE, MIB_UNICASTIPADDRESS_ROW, NotifyUnicastIpAddressChange};
use windows::Win32::Networking::WinSock::AF_UNSPEC;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_LARGE_ICON, NIIF_NOSOUND, NIIF_USER, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NIN_BALLOONUSERCLICK, NIN_SELECT, NOTIFY_ICON_DATA_FLAGS, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetCursorPos,
    GetMessageW, GetWindowLongPtrW, HICON, KillTimer, MF_CHECKED, MF_DISABLED, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SM_CXSMICON, SetForegroundWindow, SetMenuDefaultItem, SetTimer, SetWindowLongPtrW, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONUP, WM_NULL,
    WM_QUERYENDSESSION, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{HSTRING, PCSTR, w};

const ICON_MESSAGE: u32 = WM_APP + 0x51;
const ORDERS_MESSAGE: u32 = WM_APP + 0x52;
const NETWORK_MESSAGE: u32 = WM_APP + 0x53;
const WATCH_TIMER: usize = 1;
const NETWORK_TIMER: usize = 2;
/// De quanto em quanto tempo a presença olha o PC.
const WATCH_EVERY_MS: u32 = 4000;
/// Um clique gera mais de um evento: só o primeiro conta.
const CLICK_GAP: Duration = Duration::from_millis(400);

/// Por onde os eventos chegam ao app: uma fila e o toque que acorda a tela.
#[derive(Clone)]
pub struct Events {
    queue: Arc<Mutex<Vec<DeskEvent>>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Events {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Events { queue: Arc::default(), wake }
    }

    pub fn push(&self, event: DeskEvent) {
        self.queue.lock().unwrap().push(event);
        (self.wake)();
    }

    /// O toque que acorda a tela.
    pub fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        self.wake.clone()
    }

    pub fn take(&self) -> Vec<DeskEvent> {
        std::mem::take(&mut self.queue.lock().unwrap())
    }
}

/// O ícone escolhido pelo teclado (`NIN_SELECT | NINF_KEY`, que o crate `windows` não traz).
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

enum Order {
    Tray(Option<Tray>),
    Hotkeys(Hotkeys),
    Notice(NativeNotice),
    Withdraw(String),
    /// Procurar o programa em tela cheia para mostrar aos outros.
    Activity(bool),
    Quit,
}

/// A parte do app: manda ordens para a janela escondida e lê o que ela viu.
pub struct Shell {
    hwnd: Arc<AtomicIsize>,
    orders: Arc<Mutex<Vec<Order>>>,
    watch: Arc<Mutex<Watch>>,
    finished: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl Shell {
    pub fn start(events: Events) -> Self {
        let mut shell = Shell { hwnd: Arc::default(), orders: Arc::default(), watch: Arc::default(), finished: Arc::default(), thread: None };
        let (ready, wait) = mpsc::channel();
        let (hwnd, orders, watch, finished) = (shell.hwnd.clone(), shell.orders.clone(), shell.watch.clone(), shell.finished.clone());
        let thread = std::thread::Builder::new().name("ScreenFlow bandeja".into()).spawn(move || run(events, hwnd, orders, watch, finished, &ready));
        match thread {
            Ok(thread) => {
                let _ = wait.recv_timeout(Duration::from_secs(5));
                shell.thread = Some(thread);
            }
            Err(error) => {
                log::warn(&format!("O ícone perto do relógio e os atalhos não vão funcionar: {error}"));
            }
        }
        shell
    }

    fn order(&self, order: Order) {
        self.orders.lock().unwrap().push(order);
        let hwnd = self.hwnd.load(Ordering::SeqCst);
        if hwnd != 0 {
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut c_void)), ORDERS_MESSAGE, WPARAM(0), LPARAM(0)) };
        }
    }

    /// O ícone perto do relógio (nada: sem ícone).
    pub fn set_tray(&self, tray: Option<Tray>) {
        self.order(Order::Tray(tray));
    }

    /// Troca todos os atalhos globais. O que não deu para registrar volta em [`DeskEvent::HotkeysFailed`].
    pub fn set_hotkeys(&self, keys: Hotkeys) {
        self.order(Order::Hotkeys(keys));
    }

    pub fn notify(&self, notice: NativeNotice) {
        self.order(Order::Notice(notice));
    }

    pub fn withdraw(&self, id: String) {
        self.order(Order::Withdraw(id));
    }

    pub fn set_activity(&self, on: bool) {
        self.order(Order::Activity(on));
    }

    /// O que a presença viu na última olhada.
    pub fn watch(&self) -> Watch {
        self.watch.lock().unwrap().clone()
    }

    /// O app já fechou tudo: o Windows pode terminar de desligar.
    pub fn session_done(&self) {
        *self.finished.0.lock().unwrap() = true;
        self.finished.1.notify_all();
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.session_done();
        self.order(Order::Quit);
        if let Some(thread) = self.thread.take() {
            // Espera um pouco (o ícone precisa sair da bandeja) e segue sem travar se a thread não sair.
            let start = Instant::now();
            while !thread.is_finished() && start.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(10));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

struct State {
    hwnd: HWND,
    events: Events,
    orders: Arc<Mutex<Vec<Order>>>,
    watch: Arc<Mutex<Watch>>,
    finished: Arc<(Mutex<bool>, Condvar)>,
    taskbar_created: u32,
    tray: RefCell<Option<Tray>>,
    icons: RefCell<HashMap<Badge, isize>>,
    accent: Cell<Color32>,
    balloon_icon: Cell<isize>,
    added: Cell<bool>,
    /// O aviso do balão na tela e quando ele saiu.
    balloon: RefCell<Option<(String, Instant)>>,
    last_click: Cell<Option<Instant>>,
    last_menu: Cell<Option<Instant>>,
    menu_open: Cell<bool>,
    registered: RefCell<Vec<i32>>,
    toasts: RefCell<Toasts>,
    names: RefCell<Names>,
    activity: Cell<bool>,
}

fn run(
    events: Events,
    shared: Arc<AtomicIsize>,
    orders: Arc<Mutex<Vec<Order>>>,
    watch: Arc<Mutex<Watch>>,
    finished: Arc<(Mutex<bool>, Condvar)>,
    ready: &mpsc::Sender<()>,
) {
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    dark_menus();
    // Janela oculta comum (não "message-only"): só janelas de topo recebem o aviso de que a barra de tarefas foi recriada
    // e de que o Windows está desligando.
    let created = unsafe {
        let instance = GetModuleHandleW(None).map(|m| m.into()).ok();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance.unwrap_or_default(),
            lpszClassName: w!("ScreenFlowBandeja"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        CreateWindowExW(WS_EX_TOOLWINDOW, w!("ScreenFlowBandeja"), w!("ScreenFlowTray"), WS_POPUP, -32000, -32000, 0, 0, None, None, instance, None)
    };
    let hwnd = match created {
        Ok(hwnd) => hwnd,
        Err(error) => {
            log::warn(&format!("O ícone perto do relógio e os atalhos não vão funcionar: {error}"));
            let _ = ready.send(());
            return;
        }
    };
    let state = Box::new(State {
        hwnd,
        events,
        orders,
        watch,
        finished,
        taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        tray: RefCell::default(),
        icons: RefCell::default(),
        accent: Cell::new(Color32::WHITE),
        balloon_icon: Cell::new(0),
        added: Cell::new(false),
        balloon: RefCell::default(),
        last_click: Cell::default(),
        last_menu: Cell::default(),
        menu_open: Cell::default(),
        registered: RefCell::default(),
        toasts: RefCell::default(),
        names: RefCell::default(),
        activity: Cell::new(false),
    });
    let mut network = HANDLE::default();
    unsafe {
        // SAFETY: a caixa vive até o fim desta função, depois que a janela foi destruída.
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&raw const *state) as isize);
        SetTimer(Some(hwnd), WATCH_TIMER, WATCH_EVERY_MS, None);
        let _ = NotifyUnicastIpAddressChange(AF_UNSPEC, Some(address_changed), Some(hwnd.0.cast_const()), false, &mut network);
    }
    shared.store(hwnd.0 as isize, Ordering::SeqCst);
    let _ = ready.send(());
    state.look();
    state.run_orders();

    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    shared.store(0, Ordering::SeqCst);
    if !network.is_invalid() {
        unsafe {
            let _ = CancelMibChangeNotify2(network);
        }
    }
    state.dispose_icons();
    drop(state);
    if com {
        unsafe { CoUninitialize() };
    }
}

/// Os menus do Windows no tema escuro quando o Windows está no escuro. A função só existe por número (é a que o próprio
/// Explorer usa); sem ela, o menu fica claro.
fn dark_menus() {
    type SetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;
    const ALLOW_DARK: i32 = 1;
    unsafe {
        let Ok(library) = LoadLibraryW(w!("uxtheme.dll")) else { return };
        if let Some(function) = GetProcAddress(library, PCSTR(135 as *const u8)) {
            // SAFETY: a assinatura desta entrada é a mesma desde o Windows 10 1903 (na 1809 ela recebe só sim ou não).
            std::mem::transmute::<unsafe extern "system" fn() -> isize, SetPreferredAppMode>(function)(ALLOW_DARK);
        }
    }
}

unsafe extern "system" fn address_changed(context: *const c_void, _row: *const MIB_UNICASTIPADDRESS_ROW, _kind: MIB_NOTIFICATION_TYPE) {
    let _ = unsafe { PostMessageW(Some(HWND(context.cast_mut())), NETWORK_MESSAGE, WPARAM(0), LPARAM(0)) };
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: o ponteiro é o da caixa criada em `run`, que só sai depois da janela; antes dele (e na criação), é nulo.
    let state = unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State).as_ref() };
    let Some(state) = state else { return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) } };
    let handled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| state.message(message, wparam, lparam)));
    match handled {
        Ok(Some(result)) => result,
        Ok(None) => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        // O pânico já foi para o log (ver `desktop::run`): a janela escondida continua.
        Err(_) => LRESULT(0),
    }
}

impl State {
    fn message(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        if message == self.taskbar_created && message != 0 {
            // O Explorer reiniciou: o ícone sumiu e precisa ser posto de novo.
            self.added.set(false);
            self.update_icon();
            return Some(LRESULT(0));
        }
        match message {
            ICON_MESSAGE => self.icon_event((lparam.0 & 0xFFFF) as u32),
            ORDERS_MESSAGE => self.run_orders(),
            // Uma troca de rede vem com vários avisos: espera assentar.
            NETWORK_MESSAGE => {
                unsafe { SetTimer(Some(self.hwnd), NETWORK_TIMER, 2000, None) };
            }
            WM_TIMER if wparam.0 == WATCH_TIMER => self.look(),
            WM_TIMER if wparam.0 == NETWORK_TIMER => {
                let _ = unsafe { KillTimer(Some(self.hwnd), NETWORK_TIMER) };
                self.events.push(DeskEvent::NetworkChanged);
            }
            WM_HOTKEY => {
                if let Some(action) = HotkeyAction::ALL.into_iter().find(|a| *a as i32 == wparam.0 as i32) {
                    self.events.push(DeskEvent::Hotkey(action));
                }
            }
            WM_QUERYENDSESSION => return Some(LRESULT(1)),
            WM_ENDSESSION => {
                if wparam.0 != 0 {
                    // Depois que esta função volta, o Windows pode encerrar o programa: espera o app guardar tudo.
                    self.events.push(DeskEvent::SessionEnding);
                    let done = self.finished.0.lock().unwrap();
                    let _ = self.finished.1.wait_timeout_while(done, Duration::from_secs(4), |done| !*done);
                }
            }
            WM_DESTROY => unsafe { PostQuitMessage(0) },
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn run_orders(&self) {
        let orders = std::mem::take(&mut *self.orders.lock().unwrap());
        for order in orders {
            match order {
                Order::Tray(tray) => self.set_tray(tray),
                Order::Hotkeys(keys) => self.set_hotkeys(&keys),
                Order::Notice(notice) => self.notify(notice),
                Order::Withdraw(id) => self.toasts.borrow().withdraw(&id),
                Order::Activity(on) => {
                    if self.activity.replace(on) != on {
                        self.look();
                    }
                }
                Order::Quit => {
                    self.set_tray(None);
                    self.set_hotkeys(&Vec::new());
                    let _ = unsafe { DestroyWindow(self.hwnd) };
                }
            }
        }
    }

    fn look(&self) {
        let seen = presence::look(&mut self.names.borrow_mut(), self.activity.get());
        let changed = {
            let mut watch = self.watch.lock().unwrap();
            let changed = watch.activity != seen.activity || watch.covered != seen.covered || (watch.idle_ms > 60_000) != (seen.idle_ms > 60_000);
            *watch = seen;
            changed
        };
        if changed {
            (self.events.wake)();
        }
    }

    // ───────────────────────── Atalhos globais ─────────────────────────

    fn set_hotkeys(&self, keys: &Hotkeys) {
        for id in self.registered.borrow_mut().drain(..) {
            let _ = unsafe { UnregisterHotKey(Some(self.hwnd), id) };
        }
        let mut failed = Vec::new();
        for (action, spec) in keys {
            let id = *action as i32;
            // Os modificadores guardados têm os mesmos números do Windows.
            let modifiers = HOT_KEY_MODIFIERS(u32::from(spec.modifiers)) | MOD_NOREPEAT;
            let registered =
                keys::virtual_key(&spec.key).is_some_and(|key| unsafe { RegisterHotKey(Some(self.hwnd), id, modifiers, u32::from(key)) }.is_ok());
            if registered {
                self.registered.borrow_mut().push(id);
            } else {
                failed.push(*action);
            }
        }
        self.events.push(DeskEvent::HotkeysFailed(failed));
    }

    // ───────────────────────── Ícone perto do relógio ─────────────────────────

    fn data(&self, flags: NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.hwnd, uID: 1, uFlags: flags, ..Default::default() }
    }

    fn set_tray(&self, tray: Option<Tray>) {
        let Some(tray) = tray else {
            if self.added.replace(false) {
                let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data(NOTIFY_ICON_DATA_FLAGS(0))) };
            }
            *self.tray.borrow_mut() = None;
            return;
        };
        if self.accent.replace(tray.accent) != tray.accent {
            // Cor nova: os ícones são desenhados de novo.
            self.dispose_icons();
        }
        let same = self.added.get() && self.tray.borrow().as_ref().is_some_and(|t| (&t.tip, t.badge, t.accent) == (&tray.tip, tray.badge, tray.accent));
        *self.tray.borrow_mut() = Some(tray);
        if !same {
            self.update_icon();
        }
    }

    fn dispose_icons(&self) {
        let old: Vec<isize> = self.icons.borrow_mut().drain().map(|(_, icon)| icon).chain(Some(self.balloon_icon.replace(0))).collect();
        for icon in old.into_iter().filter(|i| *i != 0) {
            let _ = unsafe { DestroyIcon(HICON(icon as *mut c_void)) };
        }
    }

    fn icon(&self, badge: Badge) -> HICON {
        if let Some(icon) = self.icons.borrow().get(&badge) {
            return HICON(*icon as *mut c_void);
        }
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) };
        let size = if (16..=64).contains(&size) { size } else { 16 };
        let Some(icon) = window::icon(size as u32, self.accent.get(), badge) else {
            log::warn("Não foi possível desenhar o ícone da bandeja.");
            return HICON::default();
        };
        self.icons.borrow_mut().insert(badge, icon.0 as isize);
        icon
    }

    fn update_icon(&self) {
        let Some((tip, badge)) = self.tray.borrow().as_ref().map(|t| (t.tip.clone(), t.badge)) else { return };
        let mut data = self.data(NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP);
        data.uCallbackMessage = ICON_MESSAGE;
        data.hIcon = self.icon(badge);
        copy_text(&tr(&tip), &mut data.szTip);
        unsafe {
            if self.added.get() && Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() {
                return;
            }
            // Se já existia (o Explorer reiniciou no meio do caminho), tenta atualizar.
            let added = Shell_NotifyIconW(NIM_ADD, &data).as_bool() || Shell_NotifyIconW(NIM_MODIFY, &data).as_bool();
            self.added.set(added);
            if !added {
                return log::debug("Ícone da bandeja indisponível no momento.");
            }
            let mut version = self.data(NOTIFY_ICON_DATA_FLAGS(0));
            version.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &version);
        }
    }

    fn icon_event(&self, event: u32) {
        let fresh = |last: &Cell<Option<Instant>>| {
            let now = Instant::now();
            let fresh = last.get().is_none_or(|t| now - t >= CLICK_GAP);
            if fresh {
                last.set(Some(now));
            }
            fresh
        };
        match event {
            WM_LBUTTONUP | NIN_SELECT | NIN_KEYSELECT => {
                if fresh(&self.last_click) {
                    self.events.push(DeskEvent::Show);
                }
            }
            WM_CONTEXTMENU | WM_RBUTTONUP => {
                if fresh(&self.last_menu) {
                    self.show_menu();
                }
            }
            NIN_BALLOONUSERCLICK => {
                let id = self.balloon.borrow_mut().take().map(|(id, _)| id).unwrap_or_default();
                self.events.push(DeskEvent::Notice(id));
            }
            _ => {}
        }
    }

    fn show_menu(&self) {
        if self.menu_open.get() {
            return;
        }
        let rows = self.tray.borrow().as_ref().map(|t| t.menu.clone()).unwrap_or_default();
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else { return };
        for row in &rows {
            unsafe {
                let _ = match row {
                    TrayRow::Title(text) => AppendMenuW(menu, MF_STRING | MF_DISABLED, 0, &HSTRING::from(&*tr(text))),
                    TrayRow::Divider => AppendMenuW(menu, MF_SEPARATOR, 0, None),
                    TrayRow::Item { command, text, checked } => {
                        let flags = if *checked { MF_STRING | MF_CHECKED } else { MF_STRING };
                        // O "&" do Windows sublinha a letra seguinte: dobrado, aparece ele mesmo.
                        AppendMenuW(menu, flags, *command as usize, &HSTRING::from(tr(text).replace('&', "&&")))
                    }
                };
            }
        }
        let chosen = unsafe {
            let _ = SetMenuDefaultItem(menu, TrayCommand::Open as u32, 0);
            let mut point = POINT::default();
            let _ = GetCursorPos(&mut point);
            // O menu só percebe o clique fora quando a janela dele está em primeiro plano.
            let _ = SetForegroundWindow(self.hwnd);
            self.menu_open.set(true);
            let chosen = TrackPopupMenuEx(menu, (TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY | TPM_BOTTOMALIGN).0, point.x, point.y, self.hwnd, None);
            self.menu_open.set(false);
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            chosen.0
        };
        if let Some(command) = u16::try_from(chosen).ok().and_then(TrayCommand::from_id) {
            self.events.push(DeskEvent::Tray(command));
        }
    }

    // ───────────────────────── Avisos do Windows ─────────────────────────

    fn notify(&self, notice: NativeNotice) {
        if notice.id.is_empty() || notice.id.starts_with(BALLOON_ONLY) {
            return self.balloon(&notice);
        }
        let (events, again) = (self.events.clone(), notice.clone());
        let (orders, hwnd) = (self.orders.clone(), self.hwnd.0 as isize);
        let shown = self.toasts.borrow_mut().show(
            &notice,
            move |id| events.push(DeskEvent::Notice(id)),
            move || {
                // Recusado depois de aceito: volta como balão, na thread da janela.
                orders.lock().unwrap().push(Order::Notice(NativeNotice { id: format!("{BALLOON_ONLY}{}", again.id), ..again.clone() }));
                let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut c_void)), ORDERS_MESSAGE, WPARAM(0), LPARAM(0)) };
            },
        );
        if !shown {
            self.balloon(&notice);
        }
    }

    fn balloon(&self, notice: &NativeNotice) {
        let id = notice.id.strip_prefix(BALLOON_ONLY).unwrap_or(&notice.id);
        if !self.added.get() {
            self.update_icon();
        }
        if self.balloon_icon.get() == 0 {
            self.balloon_icon.set(window::icon(48, self.accent.get(), Badge::None).map(|i| i.0 as isize).unwrap_or_default());
        }
        let mut data = self.data(NIF_INFO);
        copy_text(&tr(&notice.title), &mut data.szInfoTitle);
        // Sem texto o Windows não mostra o balão.
        copy_text(&tr(if notice.body.is_empty() { " " } else { &notice.body }), &mut data.szInfo);
        data.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON;
        if notice.quiet {
            data.dwInfoFlags |= NIIF_NOSOUND;
        }
        data.hBalloonIcon = HICON(self.balloon_icon.get() as *mut c_void);
        // O Windows só mostra um balão por vez: com outro ainda esperando, o clique abre a central inteira.
        let crowded = self.balloon.borrow().as_ref().is_some_and(|(other, at)| other != id && at.elapsed() < Duration::from_secs(30));
        *self.balloon.borrow_mut() = Some((if crowded || notice.count > 1 { String::new() } else { id.to_owned() }, Instant::now()));
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }
}

/// Marca de um aviso que a central do Windows já recusou: vai direto para o balão.
const BALLOON_ONLY: &str = "\u{1}";
