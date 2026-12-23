//! (2.0.3) O controle de jogo ligado neste PC: Xbox e compatíveis pelo XInput; PS4 e PS5 lendo o HID direto; os outros
//! pela biblioteca `gilrs` (Windows.Gaming.Input). A leitura e a vibração ficam numa thread só do controle, para nada
//! disso atrasar o teclado e o mouse.

use gilrs::{Axis, Button, Gamepad, GamepadId, Gilrs};
use hidapi::{BusType, HidApi, HidDevice};
use screenflow_control::event::GamepadState;
use screenflow_control::pads::{self, RumbleTimer, button};
use screenflow_room::log;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XINPUT_VIBRATION, XInputGetState, XInputSetState};

const PACE: Duration = Duration::from_millis(4);
/// Procurar controles é lento com as portas vazias.
const SCAN: Duration = Duration::from_secs(1);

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

/// Um DualShock 4 ou DualSense aberto pelo HID.
struct Sony {
    device: HidDevice,
    product: u16,
    bluetooth: bool,
    last: GamepadState,
    sequence: u8,
}

fn is_sony_pad(vendor: u16, product: u16) -> bool {
    vendor == pads::SONY && matches!(product, 0x05C4 | 0x09CC | 0x0CE6 | 0x0DF2)
}

impl Sony {
    fn open() -> Option<Self> {
        let api = HidApi::new().ok()?;
        let info = api.device_list().find(|d| is_sony_pad(d.vendor_id(), d.product_id()))?;
        let device = info.open_device(&api).map_err(|e| log::info(&format!("Controle da Sony: {e}"))).ok()?;
        device.set_blocking_mode(false).ok()?;
        Some(Sony { product: info.product_id(), bluetooth: matches!(info.bus_type(), BusType::Bluetooth), device, last: GamepadState::NEUTRAL, sequence: 0 })
    }

    /// O relatório mais novo (os que se acumularam são lidos e descartados). `None`: o controle sumiu.
    fn read(&mut self) -> Option<GamepadState> {
        let mut report = [0u8; 600];
        for _ in 0..64 {
            match self.device.read(&mut report) {
                Ok(0) => break,
                Ok(length) => {
                    if let Some(state) = pads::sony_input(self.product, self.bluetooth, &report[..length]) {
                        self.last = state;
                    }
                }
                Err(_) => return None,
            }
        }
        Some(self.last)
    }

    fn rumble(&mut self, large: u8, small: u8) {
        self.sequence = self.sequence.wrapping_add(1);
        if let Some(report) = pads::sony_rumble(pads::SONY, self.product, self.bluetooth, large, small, self.sequence)
            && let Err(error) = self.device.write(&report)
        {
            log::info(&format!("Controle da Sony sem vibração: {error}"));
        }
    }
}

enum Which {
    XInput(u32),
    Sony(Sony),
    Other(GamepadId),
}

#[derive(Default)]
struct Reader {
    which: Option<Which>,
    next_scan: Option<Instant>,
    /// Criado só se não houver um controle XInput nem da Sony.
    gilrs: Option<Gilrs>,
    failed: bool,
}

impl Reader {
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

    fn find(&mut self) -> Option<Which> {
        if let Some(index) = (0..4).find(|&i| read_xinput(i).is_some()) {
            return Some(Which::XInput(index));
        }
        if let Some(sony) = Sony::open() {
            return Some(Which::Sony(sony));
        }
        let found = self.others()?.gamepads().find(|(_, pad)| pad.vendor_id() != Some(pads::SONY));
        found.map(|(id, _)| Which::Other(id))
    }

    fn read(&mut self) -> Option<GamepadState> {
        if self.which.is_none() {
            let now = Instant::now();
            if self.next_scan.is_some_and(|at| now < at) {
                // A lista do Windows chega um pouco depois de criada: as mensagens continuam sendo lidas.
                if let Some(gilrs) = self.gilrs.as_mut() {
                    while gilrs.next_event().is_some() {}
                }
                return None;
            }
            self.next_scan = Some(now + SCAN);
            self.which = self.find();
        }
        let state = match &mut self.which {
            Some(Which::XInput(index)) => read_xinput(*index),
            Some(Which::Sony(sony)) => sony.read(),
            Some(Which::Other(id)) => {
                let id = *id;
                self.others().and_then(|g| g.connected_gamepad(id)).map(read_other)
            }
            None => return None,
        };
        if state.is_none() {
            self.which = None;
            self.next_scan = None;
        }
        state
    }

    /// Liga, muda ou desliga os motores (`large`: o pesado; `small`: o leve). Os genéricos que não são XInput não têm um
    /// jeito comum de vibrar.
    fn rumble(&mut self, (large, small): (u8, u8)) {
        match &mut self.which {
            Some(Which::XInput(index)) => {
                let motors = XINPUT_VIBRATION { wLeftMotorSpeed: u16::from(large) * 257, wRightMotorSpeed: u16::from(small) * 257 };
                unsafe { XInputSetState(*index, &motors) };
            }
            Some(Which::Sony(sony)) => sony.rumble(large, small),
            Some(Which::Other(_)) | None => {}
        }
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<Option<GamepadState>>,
    /// A vibração pedida (pesado no byte de cima).
    rumble: AtomicU16,
    stop: AtomicBool,
}

fn run(shared: &Shared) {
    let mut reader = Reader::default();
    let mut timer = RumbleTimer::default();
    let mut applied = (0, 0);
    while !shared.stop.load(Ordering::SeqCst) {
        let state = reader.read();
        *shared.state.lock().unwrap_or_else(PoisonError::into_inner) = state;
        let [large, small] = shared.rumble.load(Ordering::SeqCst).to_be_bytes();
        let wanted = timer.apply((large, small), Instant::now());
        if state.is_none() {
            applied = (0, 0);
        } else if wanted != applied {
            applied = wanted;
            reader.rumble(wanted);
        }
        std::thread::sleep(PACE);
    }
    if applied != (0, 0) {
        reader.rumble((0, 0));
    }
}

/// O controle deste PC enquanto a captura está ligada.
pub struct Pad {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Default for Pad {
    fn default() -> Self {
        let shared = Arc::<Shared>::default();
        let mine = shared.clone();
        let thread = std::thread::Builder::new().name("ScreenFlow controle de jogo".into()).spawn(move || run(&mine));
        Pad { shared, thread: thread.map_err(|e| log::warn(&format!("Controle de jogo: {e}"))).ok() }
    }
}

impl Pad {
    pub fn read(&self) -> Option<GamepadState> {
        *self.shared.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn found(&self) -> bool {
        self.read().is_some()
    }

    pub fn set_rumble(&self, (large, small): (u8, u8)) {
        self.shared.rumble.store(u16::from_be_bytes([large, small]), Ordering::SeqCst);
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Há um controle de jogo ligado agora: um XInput ou um HID que se diz joystick ou gamepad.
pub fn connected() -> bool {
    (0..4).any(|i| read_xinput(i).is_some())
        || HidApi::new().is_ok_and(|api| api.device_list().any(|d| d.usage_page() == 1 && matches!(d.usage(), 4 | 5)))
}
