//! Os eventos de entrada que quem assiste manda para o PC de quem transmite (1.6.0) e o formato binário deles
//! (`RemoteInputEvent.cs`). O mouse vai em coordenadas normalizadas (0 a 65535 sobre a tela).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RemoteInputKind {
    MouseMove = 1,
    MouseButton = 2,
    Wheel = 3,
    Key = 4,
    Gamepad = 5,
    ReleaseAll = 6,
    /// (2.0.3) Quanto o mouse andou, e não onde ele está: é o que os jogos leem para girar a câmera. Só vai para quem
    /// avisou que entende (`ControlGrant::relative_mouse`), porque um tipo desconhecido derruba o pacote inteiro.
    MouseDelta = 7,
}

impl RemoteInputKind {
    pub fn from_byte(value: u8) -> Option<Self> {
        Some(match value {
            1 => Self::MouseMove,
            2 => Self::MouseButton,
            3 => Self::Wheel,
            4 => Self::Key,
            5 => Self::Gamepad,
            6 => Self::ReleaseAll,
            7 => Self::MouseDelta,
            _ => return None,
        })
    }

    /// Bytes depois do tipo.
    fn size(self) -> usize {
        match self {
            Self::MouseMove | Self::MouseDelta => 4,
            Self::MouseButton => 2,
            Self::Wheel => 3,
            Self::Key => 5,
            Self::Gamepad => 12,
            Self::ReleaseAll => 0,
        }
    }
}

/// O estado do controle virtual (mesmo formato do XUSB do Xbox 360): botões, gatilhos e analógicos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct GamepadState {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
    pub right_y: i16,
}

impl GamepadState {
    pub const NEUTRAL: GamepadState = GamepadState { buttons: 0, left_trigger: 0, right_trigger: 0, left_x: 0, left_y: 0, right_x: 0, right_y: 0 };

    pub fn is_neutral(&self) -> bool {
        *self == Self::NEUTRAL
    }
}

pub const MOUSE_BUTTON_LEFT: u8 = 0;
pub const MOUSE_BUTTON_RIGHT: u8 = 1;
pub const MOUSE_BUTTON_MIDDLE: u8 = 2;
pub const MOUSE_BUTTON_X1: u8 = 3;
pub const MOUSE_BUTTON_X2: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RemoteInputEvent {
    pub kind: RemoteInputKind,
    pub x: u16,
    pub y: u16,
    pub button: u8,
    pub down: bool,
    pub delta: i16,
    pub horizontal: bool,
    pub virtual_key: u16,
    pub scan_code: u16,
    pub extended: bool,
    pub pad: GamepadState,
    /// Só no host, nunca vem da rede: X e Y já são a posição na área de trabalho inteira do Windows
    /// ([`crate::area::RemoteInputArea::map`]), e não a posição sobre o vídeo.
    pub virtual_desk: bool,
}

impl RemoteInputEvent {
    const fn of(kind: RemoteInputKind) -> Self {
        RemoteInputEvent {
            kind,
            x: 0,
            y: 0,
            button: 0,
            down: false,
            delta: 0,
            horizontal: false,
            virtual_key: 0,
            scan_code: 0,
            extended: false,
            pad: GamepadState::NEUTRAL,
            virtual_desk: false,
        }
    }

    pub const fn mouse_move(x: u16, y: u16) -> Self {
        RemoteInputEvent { x, y, ..Self::of(RemoteInputKind::MouseMove) }
    }

    /// O movimento já na área de trabalho inteira (só o host cria).
    pub const fn desk_move(x: u16, y: u16) -> Self {
        RemoteInputEvent { virtual_desk: true, ..Self::mouse_move(x, y) }
    }

    /// (2.0.3) O movimento relativo (os dois números vão nos campos da posição).
    pub const fn mouse_delta(dx: i16, dy: i16) -> Self {
        RemoteInputEvent { x: dx as u16, y: dy as u16, ..Self::of(RemoteInputKind::MouseDelta) }
    }

    pub const fn delta_of(&self) -> (i16, i16) {
        (self.x as i16, self.y as i16)
    }

    pub const fn mouse_button(button: u8, down: bool) -> Self {
        RemoteInputEvent { button, down, ..Self::of(RemoteInputKind::MouseButton) }
    }

    pub const fn wheel(delta: i16, horizontal: bool) -> Self {
        RemoteInputEvent { delta, horizontal, ..Self::of(RemoteInputKind::Wheel) }
    }

    pub const fn key(virtual_key: u16, scan_code: u16, down: bool, extended: bool) -> Self {
        RemoteInputEvent { virtual_key, scan_code, down, extended, ..Self::of(RemoteInputKind::Key) }
    }

    pub const fn gamepad(pad: GamepadState) -> Self {
        RemoteInputEvent { pad, ..Self::of(RemoteInputKind::Gamepad) }
    }

    pub const RELEASE_ALL: RemoteInputEvent = Self::of(RemoteInputKind::ReleaseAll);
}

/// Eventos por pacote (um pacote cabe sempre em [`MAX_PACKET_BYTES`]).
pub const MAX_EVENTS_PER_PACKET: usize = 64;
pub const MAX_PACKET_BYTES: usize = 1 + MAX_EVENTS_PER_PACKET * 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidEvents;

impl std::fmt::Display for InvalidEvents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Quantidade de eventos inválida.")
    }
}

impl std::error::Error for InvalidEvents {}

/// O pacote de eventos (vai selado pelo `InputSealer`).
pub fn write(events: &[RemoteInputEvent]) -> Result<Vec<u8>, InvalidEvents> {
    if events.is_empty() || events.len() > MAX_EVENTS_PER_PACKET {
        return Err(InvalidEvents);
    }
    let mut b = Vec::with_capacity(MAX_PACKET_BYTES);
    b.push(events.len() as u8);
    for e in events {
        b.push(e.kind as u8);
        match e.kind {
            RemoteInputKind::MouseMove | RemoteInputKind::MouseDelta => {
                b.extend_from_slice(&e.x.to_be_bytes());
                b.extend_from_slice(&e.y.to_be_bytes());
            }
            RemoteInputKind::MouseButton => b.extend_from_slice(&[e.button, e.down as u8]),
            RemoteInputKind::Wheel => {
                b.extend_from_slice(&e.delta.to_be_bytes());
                b.push(e.horizontal as u8);
            }
            RemoteInputKind::Key => {
                b.extend_from_slice(&e.virtual_key.to_be_bytes());
                b.extend_from_slice(&e.scan_code.to_be_bytes());
                b.push(e.down as u8 | (e.extended as u8) << 1);
            }
            RemoteInputKind::Gamepad => {
                let p = &e.pad;
                b.extend_from_slice(&p.buttons.to_be_bytes());
                b.extend_from_slice(&[p.left_trigger, p.right_trigger]);
                for v in [p.left_x, p.left_y, p.right_x, p.right_y] {
                    b.extend_from_slice(&v.to_be_bytes());
                }
            }
            RemoteInputKind::ReleaseAll => {}
        }
    }
    Ok(b)
}

fn u16_at(s: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([s[i], s[i + 1]])
}

fn i16_at(s: &[u8], i: usize) -> i16 {
    i16::from_be_bytes([s[i], s[i + 1]])
}

/// Lê o pacote inteiro ou nada: tipo desconhecido, tamanho errado ou sobra de bytes derrubam o pacote (quem manda lixo
/// não executa nada).
pub fn try_read(data: &[u8]) -> Option<Vec<RemoteInputEvent>> {
    if data.is_empty() || data.len() > MAX_PACKET_BYTES {
        return None;
    }
    let count = data[0] as usize;
    if count == 0 || count > MAX_EVENTS_PER_PACKET {
        return None;
    }
    let mut events = Vec::with_capacity(count);
    let mut o = 1;
    for _ in 0..count {
        if o >= data.len() {
            return None;
        }
        let kind = RemoteInputKind::from_byte(data[o])?;
        o += 1;
        let size = kind.size();
        if o + size > data.len() {
            return None;
        }
        let s = &data[o..o + size];
        o += size;
        events.push(match kind {
            RemoteInputKind::MouseMove => RemoteInputEvent::mouse_move(u16_at(s, 0), u16_at(s, 2)),
            RemoteInputKind::MouseDelta => RemoteInputEvent::mouse_delta(i16_at(s, 0), i16_at(s, 2)),
            RemoteInputKind::MouseButton => {
                if s[0] > MOUSE_BUTTON_X2 || s[1] > 1 {
                    return None;
                }
                RemoteInputEvent::mouse_button(s[0], s[1] == 1)
            }
            RemoteInputKind::Wheel => {
                if s[2] > 1 {
                    return None;
                }
                RemoteInputEvent::wheel(i16_at(s, 0), s[2] == 1)
            }
            RemoteInputKind::Key => {
                if s[4] & !3 != 0 {
                    return None;
                }
                RemoteInputEvent::key(u16_at(s, 0), u16_at(s, 2), s[4] & 1 != 0, s[4] & 2 != 0)
            }
            RemoteInputKind::Gamepad => RemoteInputEvent::gamepad(GamepadState {
                buttons: u16_at(s, 0),
                left_trigger: s[2],
                right_trigger: s[3],
                left_x: i16_at(s, 4),
                left_y: i16_at(s, 6),
                right_x: i16_at(s, 8),
                right_y: i16_at(s, 10),
            }),
            RemoteInputKind::ReleaseAll => RemoteInputEvent::RELEASE_ALL,
        });
    }
    (o == data.len()).then_some(events)
}
