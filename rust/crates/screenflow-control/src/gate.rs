//! A porta de entrada de tudo que quem assiste manda (`RemoteInputGate.cs`): só passa o que a pessoa tem liberado, no
//! ritmo permitido e sem teclas perigosas, e lembra o que está pressionado para soltar tudo quando o controle acaba.
//! Uma por pessoa. Não mexe no Windows: devolve os eventos aceitos.

use crate::event::{GamepadState, RemoteInputEvent, RemoteInputKind};

/// O que o host libera para uma pessoa (cada um é ligado só por quem transmite). Bits como no C#.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RemoteControlScope(pub u8);

impl RemoteControlScope {
    pub const NONE: Self = Self(0);
    pub const MOUSE: Self = Self(1);
    pub const KEYBOARD: Self = Self(2);
    pub const GAMEPAD: Self = Self(4);
    pub const ALL: Self = Self(7);
    /// Mouse ou teclado (o que conta como "controlar o PC").
    pub const POINTER_OR_KEYS: Self = Self(3);

    pub fn has(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }

    pub fn any(self, flags: Self) -> bool {
        self.0 & flags.0 != 0
    }

    pub fn is_none(self) -> bool {
        self.0 == 0
    }

    /// Como o `ToString()` de um enum `[Flags]` do .NET ("Mouse, Keyboard", "All", "None").
    pub fn name(self) -> String {
        match self.0 {
            0 => "None".into(),
            7 => "All".into(),
            v if v & !7 == 0 => {
                let names: Vec<&str> = [(1, "Mouse"), (2, "Keyboard"), (4, "Gamepad")].iter().filter(|(b, _)| v & b != 0).map(|(_, n)| *n).collect();
                names.join(", ")
            }
            v => v.to_string(),
        }
    }
}

impl std::ops::BitOr for RemoteControlScope {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitAnd for RemoteControlScope {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

/// Teclas que nunca são injetadas: Windows (menu Iniciar e atalhos), suspender e o marcador de texto sintético.
pub fn is_blocked_key(vk: u16) -> bool {
    matches!(vk, 0 | 0x5B | 0x5C | 0x5F | 0xE7 | 0xFF) || vk > 0xFF
}

pub const DEFAULT_EVENTS_PER_SECOND: i32 = 1500;
pub const DEFAULT_BURST: i32 = 400;

#[derive(Clone, Debug)]
pub struct RemoteInputGate {
    keys: [bool; 256],
    scans: [u16; 256],
    extended: [bool; 256],
    buttons: [bool; 5],
    pad_active: bool,
    tokens: f64,
    last_ms: Option<i64>,
    scope: RemoteControlScope,
    events_per_second: i32,
    burst: i32,
}

impl RemoteInputGate {
    pub fn new(scope: RemoteControlScope) -> Self {
        Self::with_rate(scope, DEFAULT_EVENTS_PER_SECOND, DEFAULT_BURST)
    }

    pub fn with_rate(scope: RemoteControlScope, events_per_second: i32, burst: i32) -> Self {
        RemoteInputGate {
            keys: [false; 256],
            scans: [0; 256],
            extended: [false; 256],
            buttons: [false; 5],
            pad_active: false,
            tokens: burst as f64,
            last_ms: None,
            scope,
            events_per_second,
            burst,
        }
    }

    pub fn scope(&self) -> RemoteControlScope {
        self.scope
    }

    pub fn set_scope(&mut self, scope: RemoteControlScope) {
        self.scope = scope;
    }

    /// Algum botão do mouse desta pessoa está pressionado agora.
    pub fn any_button_held(&self) -> bool {
        self.buttons.iter().any(|b| *b)
    }

    /// Esquece os botões do mouse pressionados (o host já os soltou) e devolve os eventos que os soltariam.
    pub fn release_buttons(&mut self) -> Vec<RemoteInputEvent> {
        let mut events = Vec::new();
        for (b, held) in self.buttons.iter_mut().enumerate() {
            if *held {
                events.push(RemoteInputEvent::mouse_button(b as u8, false));
                *held = false;
            }
        }
        events
    }

    /// Filtra um pacote: devolve só o que pode ser executado agora.
    pub fn filter(&mut self, events: &[RemoteInputEvent], now_ms: i64) -> Vec<RemoteInputEvent> {
        let mut accepted = Vec::with_capacity(events.len());
        self.refill(now_ms);
        let granted = self.scope;
        for e in events {
            if self.tokens < 1.0 {
                break;
            }
            match e.kind {
                RemoteInputKind::MouseMove => {
                    if !granted.has(RemoteControlScope::MOUSE) {
                        continue;
                    }
                }
                RemoteInputKind::MouseDelta => {
                    if !granted.has(RemoteControlScope::MOUSE) || e.delta_of() == (0, 0) {
                        continue;
                    }
                }
                RemoteInputKind::MouseButton => {
                    let index = e.button as usize;
                    if !granted.has(RemoteControlScope::MOUSE) || index >= self.buttons.len() {
                        continue;
                    }
                    // Soltar o que não está pressionado é ruído; pressionar de novo é ignorado.
                    if self.buttons[index] == e.down {
                        continue;
                    }
                    self.buttons[index] = e.down;
                }
                RemoteInputKind::Wheel => {
                    if !granted.has(RemoteControlScope::MOUSE) || e.delta == 0 {
                        continue;
                    }
                }
                RemoteInputKind::Key => {
                    if !granted.has(RemoteControlScope::KEYBOARD) || is_blocked_key(e.virtual_key) {
                        continue;
                    }
                    let vk = e.virtual_key as usize;
                    // Repetição de tecla pressionada (autorepeat) passa; solta sem estar pressionada não.
                    if !e.down && !self.keys[vk] {
                        continue;
                    }
                    self.keys[vk] = e.down;
                    self.scans[vk] = e.scan_code;
                    self.extended[vk] = e.extended;
                }
                RemoteInputKind::Gamepad => {
                    if !granted.has(RemoteControlScope::GAMEPAD) {
                        continue;
                    }
                    self.pad_active = !e.pad.is_neutral();
                }
                RemoteInputKind::ReleaseAll => {
                    accepted.extend(self.release_all());
                    continue;
                }
            }
            self.tokens -= 1.0;
            accepted.push(*e);
        }
        accepted
    }

    /// Os eventos que soltam tudo que está pressionado (teclas, botões do mouse e o controle) e zera o estado.
    pub fn release_all(&mut self) -> Vec<RemoteInputEvent> {
        let mut events = self.release_buttons();
        for k in 0..self.keys.len() {
            if self.keys[k] {
                events.push(RemoteInputEvent::key(k as u16, self.scans[k], false, self.extended[k]));
                self.keys[k] = false;
            }
        }
        if self.pad_active {
            events.push(RemoteInputEvent::gamepad(GamepadState::NEUTRAL));
            self.pad_active = false;
        }
        events
    }

    fn refill(&mut self, now_ms: i64) {
        match self.last_ms {
            None => self.last_ms = Some(now_ms),
            Some(last) if now_ms > last => {
                let elapsed = now_ms.wrapping_sub(last) as f64;
                self.tokens = (self.burst as f64).min(self.tokens + elapsed / 1000.0 * self.events_per_second as f64);
                self.last_ms = Some(now_ms);
            }
            Some(_) => {}
        }
    }
}
