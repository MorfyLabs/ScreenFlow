//! Os nomes das teclas nas configurações (os do `Key` do WPF, que a 1.8.5 grava) e o código delas no Windows.

/// O código da tecla no Windows (`KeyInterop.VirtualKeyFromKey`, mais os botões laterais do mouse). `None`: não é o
/// nome de uma tecla.
pub fn virtual_key(name: &str) -> Option<u16> {
    let bytes = name.as_bytes();
    if let [c] = bytes {
        return c.is_ascii_alphanumeric().then(|| u16::from(c.to_ascii_uppercase()));
    }
    // "D0" a "D9": os números de cima das letras.
    if let [b'D', digit @ b'0'..=b'9'] = bytes {
        return Some(u16::from(*digit));
    }
    if let Some(n) = name.strip_prefix("NumPad").and_then(|n| n.parse::<u16>().ok()).filter(|n| *n <= 9) {
        return Some(0x60 + n);
    }
    if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some(0x70 + n - 1);
    }
    Some(match name {
        "XButton1" => 0x05,
        "XButton2" => 0x06,
        "Cancel" => 0x03,
        "Back" => 0x08,
        "Tab" => 0x09,
        "Clear" => 0x0C,
        "Return" | "Enter" => 0x0D,
        "Pause" => 0x13,
        "Capital" | "CapsLock" => 0x14,
        "Escape" => 0x1B,
        "Space" => 0x20,
        "Prior" | "PageUp" => 0x21,
        "Next" | "PageDown" => 0x22,
        "End" => 0x23,
        "Home" => 0x24,
        "Left" => 0x25,
        "Up" => 0x26,
        "Right" => 0x27,
        "Down" => 0x28,
        "Snapshot" | "PrintScreen" => 0x2C,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "LWin" => 0x5B,
        "RWin" => 0x5C,
        "Apps" => 0x5D,
        "Multiply" => 0x6A,
        "Add" => 0x6B,
        "Separator" => 0x6C,
        "Subtract" => 0x6D,
        "Decimal" => 0x6E,
        "Divide" => 0x6F,
        "NumLock" => 0x90,
        "Scroll" => 0x91,
        "LeftShift" => 0xA0,
        "RightShift" => 0xA1,
        "LeftCtrl" => 0xA2,
        "RightCtrl" => 0xA3,
        "LeftAlt" => 0xA4,
        "RightAlt" => 0xA5,
        "BrowserBack" => 0xA6,
        "BrowserForward" => 0xA7,
        "VolumeMute" => 0xAD,
        "VolumeDown" => 0xAE,
        "VolumeUp" => 0xAF,
        "MediaNextTrack" => 0xB0,
        "MediaPreviousTrack" => 0xB1,
        "MediaStop" => 0xB2,
        "MediaPlayPause" => 0xB3,
        "Oem1" | "OemSemicolon" => 0xBA,
        "OemPlus" => 0xBB,
        "OemComma" => 0xBC,
        "OemMinus" => 0xBD,
        "OemPeriod" => 0xBE,
        "Oem2" | "OemQuestion" => 0xBF,
        "Oem3" | "OemTilde" => 0xC0,
        "AbntC1" => 0xC1,
        "AbntC2" => 0xC2,
        "Oem4" | "OemOpenBrackets" => 0xDB,
        "Oem5" | "OemPipe" => 0xDC,
        "Oem6" | "OemCloseBrackets" => 0xDD,
        "Oem7" | "OemQuotes" => 0xDE,
        "Oem8" => 0xDF,
        "Oem102" | "OemBackslash" => 0xE2,
        _ => return None,
    })
}
