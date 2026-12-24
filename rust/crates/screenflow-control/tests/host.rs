//! Os limites do lado de quem transmite que os vetores sorteados quase nunca acertam em cheio: a tolerância para
//! devolver o ponteiro real, o tempo máximo segurando um botão e os controles virtuais (limite e espaçamento).

use screenflow_control::area::{RemoteInputArea, ScreenRect};
use screenflow_control::event::{GamepadState, RemoteInputEvent, RemoteInputKind};
use screenflow_control::gate::RemoteControlScope;
use screenflow_control::host::{
    GrantOutcome, InputInjector, MAX_HOLD_MS, MAX_VIRTUAL_PADS, PAD_CREATE_SPACING_MS, RemoteControlHost, STALE_HOLD_MS, VirtualMouse, VirtualPad, VirtualPadFactory,
};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone, Default)]
struct Injector {
    log: Arc<Mutex<Vec<RemoteInputEvent>>>,
    cursor: Arc<Mutex<Option<(u16, u16)>>>,
}

impl InputInjector for Injector {
    fn inject(&self, e: &RemoteInputEvent) -> Result<(), String> {
        self.log.lock().unwrap().push(*e);
        Ok(())
    }

    fn cursor_position(&self) -> Result<Option<(u16, u16)>, String> {
        Ok(*self.cursor.lock().unwrap())
    }
}

struct Pad(Arc<Mutex<Vec<GamepadState>>>, Arc<AtomicUsize>);

impl VirtualPad for Pad {
    fn submit(&mut self, state: GamepadState) -> Result<(), String> {
        self.0.lock().unwrap().push(state);
        Ok(())
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        self.1.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Default)]
struct Pads {
    created: Arc<AtomicUsize>,
    alive: Arc<AtomicUsize>,
    states: Arc<Mutex<Vec<GamepadState>>>,
}

impl VirtualPadFactory for Pads {
    fn driver_available(&self) -> bool {
        true
    }

    fn create(&self) -> Option<Box<dyn VirtualPad>> {
        self.created.fetch_add(1, Ordering::SeqCst);
        self.alive.fetch_add(1, Ordering::SeqCst);
        Some(Box::new(Pad(self.states.clone(), self.alive.clone())))
    }
}

fn id(i: u128) -> Uuid {
    Uuid::from_u128(i)
}

/// Clica e solta com o ponteiro real de quem transmite em (1000, 1000) e a seta em (30000, 30000), mexendo o ponteiro
/// real `moved` unidades durante o clique. Devolve se ele voltou para (1000, 1000).
fn gives_back(moved: u16) -> bool {
    let injector = Injector::default();
    *injector.cursor.lock().unwrap() = Some((1000, 1000));
    let host = RemoteControlHost::new(Box::new(injector.clone()), Box::new(Pads::default()), None, None);
    host.grant(id(1), "Ana", RemoteControlScope::MOUSE, None, None);
    host.apply(id(1), &[RemoteInputEvent::mouse_move(30000, 30000), RemoteInputEvent::mouse_button(0, true)], 10, None);
    *injector.cursor.lock().unwrap() = Some((30000 + moved, 30000));
    injector.log.lock().unwrap().clear();
    host.apply(id(1), &[RemoteInputEvent::mouse_button(0, false)], 20, None);
    let log = injector.log.lock().unwrap();
    log.iter().any(|e| e.virtual_desk && e.x == 1000 && e.y == 1000)
}

#[test]
fn real_cursor_returns_only_within_tolerance() {
    assert!(gives_back(0));
    assert!(gives_back(160));
    assert!(!gives_back(161));
}

#[test]
fn hold_is_released_exactly_at_max_hold() {
    let injector = Injector::default();
    let host = RemoteControlHost::new(Box::new(injector.clone()), Box::new(Pads::default()), None, None);
    host.grant(id(1), "Ana", RemoteControlScope::MOUSE, None, None);
    host.apply(id(1), &[RemoteInputEvent::mouse_move(5, 5), RemoteInputEvent::mouse_button(0, true)], 0, None);
    // Mexendo o mouse o tempo todo (não é a regra do botão parado): só o tempo máximo solta.
    for t in (1_000..MAX_HOLD_MS).step_by(1_000) {
        host.apply(id(1), &[RemoteInputEvent::mouse_move(6, 6)], t, None);
        host.tick(t);
    }
    assert!(host.pointers()[0].holding);
    injector.log.lock().unwrap().clear();
    host.tick(MAX_HOLD_MS);
    assert!(!host.pointers()[0].holding);
    let log = injector.log.lock().unwrap();
    assert!(log.iter().any(|e| e.kind == RemoteInputKind::MouseButton && !e.down && e.button == 0));
}

#[test]
fn virtual_pads_are_limited_and_spaced() {
    let pads = Pads::default();
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let time = clock.clone();
    let host =
        RemoteControlHost::new(Box::new(Injector::default()), Box::new(pads.clone()), None, None).with_clock(move || time.load(Ordering::SeqCst));
    let press = GamepadState { buttons: 0x1000 | 0x0400, ..GamepadState::NEUTRAL };
    for i in 0..6u128 {
        assert_eq!(host.set_gamepad(id(i), &format!("P{i}"), true, None), GrantOutcome::Granted);
    }
    // Dentro do espaçamento só o primeiro sai.
    for i in 0..6u128 {
        host.apply(id(i), &[RemoteInputEvent::gamepad(press)], 1, None);
    }
    assert_eq!(pads.created.load(Ordering::SeqCst), 1);
    // O botão Xbox não passa para quem só tem o controle de jogo.
    assert_eq!(pads.states.lock().unwrap()[0].buttons, 0x1000);
    for round in 1..12 {
        clock.fetch_add(PAD_CREATE_SPACING_MS.max(5_000), Ordering::SeqCst);
        for i in 0..6u128 {
            let state = GamepadState { left_trigger: round, ..press };
            host.apply(id(i), &[RemoteInputEvent::gamepad(state)], 1 + round as i64, None);
        }
    }
    assert_eq!(pads.alive.load(Ordering::SeqCst), MAX_VIRTUAL_PADS);
    // Quem também tem mouse ou teclado passa na frente do limite.
    host.grant(id(5), "P5", RemoteControlScope::KEYBOARD | RemoteControlScope::GAMEPAD, None, None);
    clock.fetch_add(10_000, Ordering::SeqCst);
    host.apply(id(5), &[RemoteInputEvent::gamepad(press)], 100, None);
    assert_eq!(pads.alive.load(Ordering::SeqCst), MAX_VIRTUAL_PADS + 1);
    // Desligar o controle de jogo tira o controle virtual (parado antes de sair); cortar tudo tira os outros.
    host.set_gamepad(id(5), "P5", false, None);
    assert_eq!(pads.alive.load(Ordering::SeqCst), MAX_VIRTUAL_PADS);
    assert!(pads.states.lock().unwrap().last().unwrap().is_neutral());
    host.revoke_all();
    assert_eq!(pads.alive.load(Ordering::SeqCst), 0);
    assert!(host.all_grants().is_empty());
}

/// (2.0.3) Modo de jogo com só parte da área de trabalho transmitida: o ponteiro não sai dela e nada é clicado fora.
#[test]
fn relative_movement_stays_inside_what_is_shared() {
    let injector = Injector::default();
    // Uma área de trabalho de 2000x1000 com só a metade da esquerda transmitida.
    let area = || Some(RemoteInputArea::new(ScreenRect::new(0, 0, 1000, 1000), ScreenRect::new(0, 0, 2000, 1000)));
    let host = RemoteControlHost::new(Box::new(injector.clone()), Box::new(Pads::default()), None, Some(Box::new(area)));
    host.grant(id(1), "Ana", RemoteControlScope::MOUSE, None, None);
    let take = || std::mem::take(&mut *injector.log.lock().unwrap());

    *injector.cursor.lock().unwrap() = Some((10_000, 30_000));
    host.apply(id(1), &[RemoteInputEvent::mouse_delta(5, 5)], 10, None);
    assert_eq!(take(), [RemoteInputEvent::mouse_delta(5, 5)]);

    // O movimento levou o ponteiro para a outra metade: ele volta para a beirada.
    *injector.cursor.lock().unwrap() = Some((60_000, 30_000));
    host.apply(id(1), &[RemoteInputEvent::mouse_delta(900, 0)], 20, None);
    let log = take();
    assert_eq!(log.len(), 2);
    assert!(log[1].kind == RemoteInputKind::MouseMove && log[1].virtual_desk && log[1].x < 33_000, "{log:?}");

    // Ainda fora (o Windows não obedeceu): clique e rolagem não valem.
    host.apply(id(1), &[RemoteInputEvent::mouse_button(0, true), RemoteInputEvent::mouse_button(0, false), RemoteInputEvent::wheel(120, false)], 30, None);
    assert!(take().is_empty());

    // Dentro: o clique vale e o ponteiro não é levado a lugar nenhum.
    *injector.cursor.lock().unwrap() = Some((10_000, 30_000));
    host.apply(id(1), &[RemoteInputEvent::mouse_button(1, true), RemoteInputEvent::mouse_button(1, false)], 40, None);
    assert_eq!(take(), [RemoteInputEvent::mouse_button(1, true), RemoteInputEvent::mouse_button(1, false)]);

    // Voltou a apontar: o clique de novo leva o ponteiro real até a seta.
    host.apply(id(1), &[RemoteInputEvent::mouse_move(30_000, 30_000), RemoteInputEvent::mouse_button(0, true)], 50, None);
    let log = take();
    assert!(log.first().is_some_and(|e| e.kind == RemoteInputKind::MouseMove), "{log:?}");
}

/// Um injetor que sabe clicar sem o ponteiro real: guarda o que cada mouse fez.
#[derive(Clone, Default)]
struct Separate {
    real: Arc<Mutex<Vec<RemoteInputEvent>>>,
    #[allow(clippy::type_complexity)]
    mice: Arc<Mutex<Vec<(Uuid, (u16, u16), VirtualMouse)>>>,
    keys: Arc<Mutex<Vec<(Uuid, u16, bool)>>>,
}

impl InputInjector for Separate {
    fn inject(&self, e: &RemoteInputEvent) -> Result<(), String> {
        self.real.lock().unwrap().push(*e);
        Ok(())
    }

    fn separate_mice(&self) -> bool {
        true
    }

    fn virtual_mouse(&self, pointer: Uuid, at: (u16, u16), action: VirtualMouse) -> Result<(), String> {
        self.mice.lock().unwrap().push((pointer, at, action));
        Ok(())
    }

    fn virtual_key(&self, pointer: Uuid, e: &RemoteInputEvent) -> Result<(), String> {
        self.keys.lock().unwrap().push((pointer, e.virtual_key, e.down));
        Ok(())
    }
}

/// (2.1.1) Duas pessoas clicam e arrastam ao mesmo tempo, cada uma no seu lugar, sem o ponteiro real.
#[test]
fn each_person_has_a_mouse_of_their_own() {
    let injector = Separate::default();
    let host = RemoteControlHost::new(Box::new(injector.clone()), Box::new(Pads::default()), None, None);
    host.grant(id(1), "Ana", RemoteControlScope::MOUSE, None, None);
    host.grant(id(2), "Bia", RemoteControlScope::MOUSE, None, None);
    let take = || std::mem::take(&mut *injector.mice.lock().unwrap());
    let down = VirtualMouse::Button { button: 0, down: true };
    let up = VirtualMouse::Button { button: 0, down: false };

    host.apply(id(1), &[RemoteInputEvent::mouse_move(1000, 1000), RemoteInputEvent::mouse_button(0, true)], 10, None);
    host.apply(id(2), &[RemoteInputEvent::mouse_move(60_000, 2000), RemoteInputEvent::mouse_button(0, true)], 20, None);
    assert_eq!(take(), [(id(1), (1000, 1000), down), (id(2), (60_000, 2000), down)]);
    assert!(host.pointers().iter().all(|p| p.holding));

    // Arrastando: cada um leva o seu.
    host.apply(id(1), &[RemoteInputEvent::mouse_move(1500, 1000), RemoteInputEvent::mouse_button(0, false)], 30, None);
    host.apply(id(2), &[RemoteInputEvent::wheel(120, false), RemoteInputEvent::mouse_button(0, false)], 40, None);
    assert_eq!(
        take(),
        [
            (id(1), (1500, 1000), VirtualMouse::Move),
            (id(1), (1500, 1000), up),
            (id(2), (60_000, 2000), VirtualMouse::Wheel { delta: 120, horizontal: false }),
            (id(2), (60_000, 2000), up),
        ]
    );
    assert!(injector.real.lock().unwrap().is_empty(), "o ponteiro real não é tocado");
}

/// (2.1.1) O botão de um mouse à parte é solto ao cortar, ao trocar de jeito e quando a pessoa some.
#[test]
fn a_separate_mouse_never_leaves_a_button_stuck() {
    let injector = Separate::default();
    let host = RemoteControlHost::new(Box::new(injector.clone()), Box::new(Pads::default()), None, None);
    let up = |button| VirtualMouse::Button { button, down: false };
    let press = |who, now| {
        host.grant(who, "Ana", RemoteControlScope::MOUSE, None, None);
        host.apply(who, &[RemoteInputEvent::mouse_move(1000, 1000), RemoteInputEvent::mouse_button(0, true)], now, None);
        injector.mice.lock().unwrap().clear();
    };
    let last = || injector.mice.lock().unwrap().last().map(|(who, _, action)| (*who, *action));

    press(id(1), 10);
    host.revoke(id(1), true);
    assert_eq!(last(), Some((id(1), up(0))));

    press(id(2), 20);
    host.tick(20 + STALE_HOLD_MS);
    assert_eq!(last(), Some((id(2), up(0))));

    press(id(3), 30);
    host.set_separate_mice(false);
    assert_eq!(last(), Some((id(3), up(0))));

    // Desligado: volta a ser o ponteiro real.
    host.apply(id(3), &[RemoteInputEvent::mouse_move(2000, 2000), RemoteInputEvent::mouse_button(1, true)], 40, None);
    assert!(injector.mice.lock().unwrap().len() == 1);
    assert!(injector.real.lock().unwrap().iter().any(|e| e.kind == RemoteInputKind::MouseButton && e.down));
}

/// (2.1.2) Com os mouses separados, a tecla de cada um sai no nome dele, liberada na mão ou de uma vez, com ou sem o
/// controle de jogo, e é solta ao cortar. No jeito antigo, vai direto.
#[test]
fn each_person_has_a_keyboard_of_their_own() {
    let injector = Separate::default();
    let host = RemoteControlHost::new(Box::new(injector.clone()), Box::new(Pads::default()), None, None);
    host.grant(id(1), "Ana", RemoteControlScope::POINTER_OR_KEYS, None, None);
    host.grant(id(2), "Bia", RemoteControlScope::ALL, None, None);
    let key = |vk, down| RemoteInputEvent::key(vk, 30, down, false);
    let take = || std::mem::take(&mut *injector.keys.lock().unwrap());

    host.apply(id(1), &[key(0x41, true), key(0x41, false)], 10, None);
    host.apply(id(2), &[key(0x42, true)], 20, None);
    assert_eq!(take(), [(id(1), 0x41, true), (id(1), 0x41, false), (id(2), 0x42, true)]);
    host.revoke(id(2), true);
    assert_eq!(take(), [(id(2), 0x42, false)]);
    assert!(injector.real.lock().unwrap().iter().all(|e| e.kind != RemoteInputKind::Key));

    host.set_separate_mice(false);
    host.apply(id(1), &[key(0x43, true)], 30, None);
    assert!(take().is_empty());
    assert!(injector.real.lock().unwrap().iter().any(|e| e.kind == RemoteInputKind::Key && e.virtual_key == 0x43));
}
