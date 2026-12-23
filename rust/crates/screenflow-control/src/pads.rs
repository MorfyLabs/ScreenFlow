//! (2.0.3) O controle de jogo de quem assiste, na parte que não depende do Windows: como um controle que não é XInput
//! (PS4, PS5, genérico) vira o formato do controle virtual, e o relatório que faz um controle da Sony vibrar.

use crate::event::GamepadState;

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
