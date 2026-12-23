//! (2.0.3) O controle de jogo de quem assiste, na parte que não depende do Windows: como um controle que não é XInput
//! (PS4, PS5, genérico) vira o formato do controle virtual, e o relatório que faz um controle da Sony vibrar.

use crate::event::GamepadState;
use std::time::{Duration, Instant};

/// Os botões no formato XInput (o mesmo do controle virtual).
pub mod button {
    pub const DPAD_UP: u16 = 0x0001;
    pub const DPAD_DOWN: u16 = 0x0002;
    pub const DPAD_LEFT: u16 = 0x0004;
    pub const DPAD_RIGHT: u16 = 0x0008;
    pub const START: u16 = 0x0010;
    pub const BACK: u16 = 0x0020;
    pub const LEFT_THUMB: u16 = 0x0040;
    pub const RIGHT_THUMB: u16 = 0x0080;
    pub const LEFT_SHOULDER: u16 = 0x0100;
    pub const RIGHT_SHOULDER: u16 = 0x0200;
    pub const GUIDE: u16 = 0x0400;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
}

/// Gatilhos de 0 a 1 e analógicos de -1 a 1 (para cima e para a direita são positivos).
pub fn state(buttons: u16, triggers: (f32, f32), left: (f32, f32), right: (f32, f32)) -> GamepadState {
    let trigger = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let axis = |v: f32| (v.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
    GamepadState {
        buttons,
        left_trigger: trigger(triggers.0),
        right_trigger: trigger(triggers.1),
        left_x: axis(left.0),
        left_y: axis(left.1),
        right_x: axis(right.0),
        right_y: axis(right.1),
    }
}

/// Uma vibração que ninguém renovou nem parou não fica ligada para sempre.
pub const LONGEST_RUMBLE: Duration = Duration::from_secs(10);

/// O que os motores devem fazer agora. O prazo conta desde que o **pedido** mudou: passado dele, para e não religa
/// enquanto o pedido for o mesmo.
#[derive(Debug, Default)]
pub struct RumbleTimer {
    requested: (u8, u8),
    since: Option<Instant>,
}

impl RumbleTimer {
    pub fn apply(&mut self, requested: (u8, u8), now: Instant) -> (u8, u8) {
        if requested != self.requested {
            self.requested = requested;
            self.since = Some(now);
        }
        match self.since {
            Some(since) if now.saturating_duration_since(since) < LONGEST_RUMBLE => requested,
            _ => (0, 0),
        }
    }
}

/// Um analógico de um byte (0 a 255, 128 no meio; no HID, para baixo cresce).
fn byte_axis(v: u8) -> f32 {
    (f32::from(v) - 128.0) / if v > 128 { 127.0 } else { 128.0 }
}

/// Os dois analógicos, os gatilhos e os três bytes de botões, na ordem em que a Sony manda.
fn sony_state(sticks: &[u8], triggers: (u8, u8), buttons: &[u8]) -> GamepadState {
    use button::*;
    // O direcional vem como posição de relógio (0 = cima, de 45 em 45 graus; 8 = solto).
    const HAT: [u16; 8] = [DPAD_UP, DPAD_UP | DPAD_RIGHT, DPAD_RIGHT, DPAD_DOWN | DPAD_RIGHT, DPAD_DOWN, DPAD_DOWN | DPAD_LEFT, DPAD_LEFT, DPAD_UP | DPAD_LEFT];
    let mut pressed = HAT.get(usize::from(buttons[0] & 0x0F)).copied().unwrap_or(0);
    let bits = [
        (buttons[0], 4, X),
        (buttons[0], 5, A),
        (buttons[0], 6, B),
        (buttons[0], 7, Y),
        (buttons[1], 0, LEFT_SHOULDER),
        (buttons[1], 1, RIGHT_SHOULDER),
        (buttons[1], 4, BACK),
        (buttons[1], 5, START),
        (buttons[1], 6, LEFT_THUMB),
        (buttons[1], 7, RIGHT_THUMB),
        (buttons[2], 0, GUIDE),
    ];
    for (byte, bit, value) in bits {
        if byte & (1 << bit) != 0 {
            pressed |= value;
        }
    }
    state(
        pressed,
        (f32::from(triggers.0) / 255.0, f32::from(triggers.1) / 255.0),
        (byte_axis(sticks[0]), -byte_axis(sticks[1])),
        (byte_axis(sticks[2]), -byte_axis(sticks[3])),
    )
}

/// Um relatório de entrada de um DualShock 4 ou DualSense, por cabo ou Bluetooth (simples ou completo). `None`: outro
/// relatório.
pub fn sony_input(product: u16, bluetooth: bool, report: &[u8]) -> Option<GamepadState> {
    let id = *report.first()?;
    if report.len() < 10 {
        return None;
    }
    match product {
        0x0CE6 | 0x0DF2 => {
            // Bluetooth antes do modo completo: o mesmo desenho do DualShock 4.
            if bluetooth && id == 0x01 {
                return Some(sony_state(&report[1..5], (report[8], report[9]), &report[5..8]));
            }
            let d = match id {
                0x01 if report.len() >= 64 => &report[1..],
                0x31 if report.len() >= 55 => &report[2..],
                _ => return None,
            };
            Some(sony_state(&d[0..4], (d[4], d[5]), &d[7..10]))
        }
        0x05C4 | 0x09CC => {
            let d = match id {
                0x01 => report,
                0x11 if report.len() >= 34 => &report[2..],
                _ => return None,
            };
            Some(sony_state(&d[1..5], (d[8], d[9]), &d[5..8]))
        }
        _ => None,
    }
}

pub const SONY: u16 = 0x054C;

fn crc32(parts: [&[u8]; 2]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in parts.into_iter().flatten() {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// O relatório de saída que liga os motores de um DualShock 4 ou DualSense (`large`: o pesado, da esquerda). Só mexe na
/// vibração: a luz e os gatilhos ficam como estão. `None`: não é um controle que se saiba vibrar.
pub fn sony_rumble(vendor: u16, product: u16, bluetooth: bool, large: u8, small: u8, sequence: u8) -> Option<Vec<u8>> {
    if vendor != SONY {
        return None;
    }
    let mut report = match product {
        // DualSense e DualSense Edge.
        0x0CE6 | 0x0DF2 => {
            let mut r = vec![0u8; if bluetooth { 78 } else { 48 }];
            let at = if bluetooth {
                (r[0], r[1], r[2]) = (0x31, (sequence & 0x0F) << 4, 0x10);
                3
            } else {
                r[0] = 0x02;
                1
            };
            (r[at], r[at + 2], r[at + 3]) = (0x03, small, large);
            r
        }
        // DualShock 4 (as duas versões).
        0x05C4 | 0x09CC => {
            let mut r = vec![0u8; if bluetooth { 78 } else { 32 }];
            if bluetooth {
                (r[0], r[1], r[3], r[6], r[7]) = (0x11, 0xC0, 0x01, small, large);
            } else {
                (r[0], r[1], r[4], r[5]) = (0x05, 0x01, small, large);
            }
            r
        }
        _ => return None,
    };
    if bluetooth {
        // Por Bluetooth o controle só aceita o relatório com o CRC (semente 0xA2) no fim.
        let end = report.len() - 4;
        let crc = crc32([&[0xA2], &report[..end]]);
        report[end..].copy_from_slice(&crc.to_le_bytes());
    }
    Some(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticks_and_triggers_use_the_virtual_pad_ranges() {
        let pad = state(button::A | button::Y, (0.0, 1.0), (-1.0, 1.0), (0.5, -2.0));
        assert_eq!((pad.buttons, pad.left_trigger, pad.right_trigger), (0x9000, 0, 255));
        assert_eq!((pad.left_x, pad.left_y, pad.right_x, pad.right_y), (-32767, 32767, 16384, -32767));
    }

    #[test]
    fn a_rumble_nobody_stops_ends_and_stays_off() {
        let mut timer = RumbleTimer::default();
        let t0 = Instant::now();
        assert_eq!(timer.apply((0, 0), t0), (0, 0));
        assert_eq!(timer.apply((50, 0), t0), (50, 0));
        assert_eq!(timer.apply((50, 0), t0 + LONGEST_RUMBLE - Duration::from_millis(1)), (50, 0));
        for ms in [0, 8, 500, 60_000] {
            assert_eq!(timer.apply((50, 0), t0 + LONGEST_RUMBLE + Duration::from_millis(ms)), (0, 0), "religou depois de {ms} ms");
        }
        assert_eq!(timer.apply((60, 0), t0 + LONGEST_RUMBLE * 2), (60, 0));
    }

    #[test]
    fn playstation_reports_become_the_virtual_pad() {
        // DualSense por cabo: analógico esquerdo todo para cima e à direita, R2 no fundo, direcional para baixo, X e Options.
        let mut usb = [0u8; 64];
        usb[0] = 0x01;
        usb[1..5].copy_from_slice(&[255, 0, 128, 128]);
        usb[6] = 255;
        usb[8..11].copy_from_slice(&[0x24, 0x20, 0x00]);
        let pad = sony_input(0x0CE6, false, &usb).unwrap();
        assert_eq!(pad.buttons, button::DPAD_DOWN | button::A | button::START);
        assert_eq!((pad.left_x, pad.left_y, pad.left_trigger, pad.right_trigger), (32767, 32767, 0, 255));
        assert!(pad.right_x.abs() < 200 && pad.right_y.abs() < 200);
        // Bluetooth completo: o mesmo conteúdo um byte adiante.
        let mut full = [0u8; 78];
        full[0] = 0x31;
        full[2..66].copy_from_slice(&usb[1..65.min(usb.len())].iter().copied().chain([0]).collect::<Vec<_>>()[..64]);
        assert_eq!(sony_input(0x0CE6, true, &full), Some(pad));
        // Bluetooth simples (mesmo vindo preenchido até o tamanho do maior relatório).
        let mut simple = [0u8; 78];
        simple[..10].copy_from_slice(&[0x01, 255, 0, 128, 128, 0x24, 0x20, 0x00, 0, 255]);
        assert_eq!(sony_input(0x0CE6, true, &simple), Some(pad));
        // DualShock 4 por cabo e por Bluetooth.
        let mut ds4 = [0u8; 64];
        ds4[..10].copy_from_slice(&[0x01, 255, 0, 128, 128, 0x24, 0x20, 0x00, 0, 255]);
        assert_eq!(sony_input(0x09CC, false, &ds4), Some(pad));
        let mut ds4_bt = [0u8; 78];
        ds4_bt[0] = 0x11;
        ds4_bt[3..12].copy_from_slice(&ds4[1..10]);
        assert_eq!(sony_input(0x05C4, true, &ds4_bt), Some(pad));
        assert_eq!(sony_input(0x0CE6, false, &[0x05; 64]), None);
        assert_eq!(sony_input(0x0001, false, &usb), None);
    }

    #[test]
    fn sony_reports_only_touch_the_motors() {
        assert_eq!(crc32([b"1234", b"56789"]), 0xCBF4_3926);
        let usb = sony_rumble(SONY, 0x0CE6, false, 200, 60, 0).unwrap();
        assert_eq!((usb.len(), &usb[..5]), (48, &[0x02, 0x03, 0, 60, 200][..]));
        assert!(usb[5..].iter().all(|b| *b == 0));
        let bt = sony_rumble(SONY, 0x0DF2, true, 200, 60, 3).unwrap();
        assert_eq!((bt.len(), &bt[..7]), (78, &[0x31, 0x30, 0x10, 0x03, 0, 60, 200][..]));
        assert_eq!(bt[74..], crc32([&[0xA2], &bt[..74]]).to_le_bytes());
        let ds4 = sony_rumble(SONY, 0x09CC, false, 9, 8, 0).unwrap();
        assert_eq!((ds4.len(), &ds4[..6]), (32, &[0x05, 0x01, 0, 0, 8, 9][..]));
        let ds4_bt = sony_rumble(SONY, 0x05C4, true, 9, 8, 0).unwrap();
        assert_eq!(&ds4_bt[..8], &[0x11, 0xC0, 0, 0x01, 0, 0, 8, 9]);
        assert!(sony_rumble(0x045E, 0x028E, false, 1, 1, 0).is_none());
        assert!(sony_rumble(SONY, 0x0001, false, 1, 1, 0).is_none());
    }
}
