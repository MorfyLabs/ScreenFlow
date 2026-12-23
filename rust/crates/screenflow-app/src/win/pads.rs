//! (2.0.3) O controle de jogo ligado neste PC: Xbox e compatíveis pelo XInput; PS4, PS5 e genéricos pela biblioteca
//! `gilrs` (Windows.Gaming.Input). A vibração que volta do jogo vai pelo XInput ou, nos controles da Sony, por HID.

use gilrs::{Axis, Button, Gamepad, GamepadId, Gilrs};
use screenflow_control::event::GamepadState;
use screenflow_control::pads::{self, button};
use screenflow_room::log;
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XINPUT_VIBRATION, XInputGetState, XInputSetState};

/// Procurar controles nas quatro portas é lento com elas vazias.
const SCAN: Duration = Duration::from_secs(1);
/// Uma vibração que ninguém renovou nem parou não fica ligada para sempre.
const LONGEST_RUMBLE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq)]
enum Which {
    XInput(u32),
    Other(GamepadId),
}

#[derive(Default)]
pub struct Pad {
    which: Option<Which>,
    next_scan: Option<Instant>,
    /// Criado só se não houver um controle XInput.
    gilrs: Option<Gilrs>,
    failed: bool,
    rumble: (u8, u8),
    rumble_since: Option<Instant>,
    sequence: u8,
    sony: Option<hidapi::HidDevice>,
}

fn read_xinput(index: u32) -> Option<GamepadState> {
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

fn read_other(pad: Gamepad<'_>) -> GamepadState {
    const MAP: [(Button, u16); 15] = [
        (Button::South, button::A),
        (Button::East, button::B),
        (Button::West, button::X),
        (Button::North, button::Y),
        (Button::LeftTrigger, button::LEFT_SHOULDER),
        (Button::RightTrigger, button::RIGHT_SHOULDER),
        (Button::Select, button::BACK),
        (Button::Start, button::START),
        (Button::Mode, button::GUIDE),
        (Button::LeftThumb, button::LEFT_THUMB),
        (Button::RightThumb, button::RIGHT_THUMB),
        (Button::DPadUp, button::DPAD_UP),
        (Button::DPadDown, button::DPAD_DOWN),
        (Button::DPadLeft, button::DPAD_LEFT),
        (Button::DPadRight, button::DPAD_RIGHT),
    ];
    let buttons = MAP.iter().filter(|(b, _)| pad.is_pressed(*b)).fold(0, |all, (_, bit)| all | bit);
    let trigger = |b: Button| pad.button_data(b).map_or(0.0, |d| d.value());
    let stick = |x: Axis, y: Axis| (pad.value(x), pad.value(y));
    pads::state(
        buttons,
        (trigger(Button::LeftTrigger2), trigger(Button::RightTrigger2)),
        stick(Axis::LeftStickX, Axis::LeftStickY),
        stick(Axis::RightStickX, Axis::RightStickY),
    )
}

/// Há um controle de jogo ligado agora.
pub fn connected() -> bool {
    Pad::default().read().is_some()
}

impl Pad {
    pub fn found(&self) -> bool {
        self.which.is_some()
    }

    fn others(&mut self) -> Option<&mut Gilrs> {
        if self.gilrs.is_none() && !self.failed {
            match Gilrs::new() {
                Ok(gilrs) => self.gilrs = Some(gilrs),
                Err(error) => {
                    self.failed = true;
                    log::warn(&format!("Controle de jogo: {error}"));
                }
            }
        }
        let gilrs = self.gilrs.as_mut()?;
        while gilrs.next_event().is_some() {}
        Some(gilrs)
    }

    pub fn read(&mut self) -> Option<GamepadState> {
        match self.which {
            Some(Which::XInput(index)) => {
                if let Some(state) = read_xinput(index) {
                    return Some(state);
                }
                self.lost();
            }
            Some(Which::Other(id)) => {
                if let Some(pad) = self.others().and_then(|g| g.connected_gamepad(id)) {
                    return Some(read_other(pad));
                }
                self.lost();
            }
            None => {}
        }
        let now = Instant::now();
        if self.next_scan.is_some_and(|at| now < at) {
            return None;
        }
        self.next_scan = Some(now + SCAN);
        if let Some((index, state)) = (0..4).find_map(|i| Some((i, read_xinput(i)?))) {
            self.which = Some(Which::XInput(index));
            return Some(state);
        }
        let (id, state) = self.others()?.gamepads().next().map(|(id, pad)| (id, read_other(pad)))?;
        self.which = Some(Which::Other(id));
        Some(state)
    }

    fn lost(&mut self) {
        self.which = None;
        self.next_scan = None;
        self.sony = None;
        self.rumble = (0, 0);
        self.rumble_since = None;
    }

    /// Liga, muda ou desliga os motores (`large`: o pesado; `small`: o leve). Só escreve quando muda.
    pub fn set_rumble(&mut self, wanted: (u8, u8)) {
        if wanted == (0, 0) {
            self.rumble_since = None;
        } else if wanted != self.rumble {
            self.rumble_since = Some(Instant::now());
        }
        let wanted = if self.rumble_since.is_some_and(|at| at.elapsed() < LONGEST_RUMBLE) { wanted } else { (0, 0) };
        // Depois de passar do prazo o pedido continua igual: não religa.
        if wanted == self.rumble || self.which.is_none() {
            return;
        }
        self.rumble = wanted;
        let (large, small) = wanted;
        match self.which {
            Some(Which::XInput(index)) => {
                let motors = XINPUT_VIBRATION { wLeftMotorSpeed: u16::from(large) * 257, wRightMotorSpeed: u16::from(small) * 257 };
                unsafe { XInputSetState(index, &motors) };
            }
            Some(Which::Other(id)) => self.rumble_sony(id, large, small),
            None => {}
        }
    }

    /// Genéricos que não são XInput não têm um jeito comum de vibrar: só os da Sony.
    fn rumble_sony(&mut self, id: GamepadId, large: u8, small: u8) {
        let Some((vendor, product)) = self.others().and_then(|g| g.connected_gamepad(id)).and_then(|p| Some((p.vendor_id()?, p.product_id()?))) else {
            return;
        };
        if vendor != pads::SONY {
            return;
        }
        let Ok(api) = hidapi::HidApi::new() else { return };
        // O relatório muda conforme é cabo ou Bluetooth.
        let Some(info) = api.device_list().find(|d| d.vendor_id() == vendor && d.product_id() == product) else { return };
        let bluetooth = matches!(info.bus_type(), hidapi::BusType::Bluetooth);
        if self.sony.is_none() {
            self.sony = info.open_device(&api).map_err(|e| log::info(&format!("Controle da Sony sem vibração: {e}"))).ok();
        }
        self.sequence = self.sequence.wrapping_add(1);
        if let (Some(device), Some(report)) = (&self.sony, pads::sony_rumble(vendor, product, bluetooth, large, small, self.sequence))
            && device.write(&report).is_err()
        {
            self.sony = None;
        }
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        self.set_rumble((0, 0));
    }
}
