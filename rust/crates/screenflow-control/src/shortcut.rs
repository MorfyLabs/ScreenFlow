//! (2.1.2) Os atalhos de quem controla outro PC (menu, sair e modo de jogo), escolhidos em Configurações. Sem o Windows.

use std::sync::RwLock;

pub const CTRL: u8 = 1;
pub const ALT: u8 = 2;
pub const SHIFT: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub modifiers: u8,
    pub key: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortcuts {
    pub menu: Shortcut,
    pub exit: Shortcut,
    pub game: Shortcut,
}

impl Shortcuts {
    pub const DEFAULT: Shortcuts = Shortcuts {
        menu: Shortcut { modifiers: CTRL | ALT, key: 0x4D },
        exit: Shortcut { modifiers: CTRL | ALT, key: 0x24 },
        game: Shortcut { modifiers: CTRL | ALT, key: 0x47 },
    };

    /// Do que está salvo; o que estiver vazio ou errado fica no padrão.
    pub fn from_saved(menu: &str, exit: &str, game: &str) -> Self {
        Shortcuts {
            menu: Shortcut::parse(menu).unwrap_or(Self::DEFAULT.menu),
            exit: Shortcut::parse(exit).unwrap_or(Self::DEFAULT.exit),
            game: Shortcut::parse(game).unwrap_or(Self::DEFAULT.game),
        }
    }
}

const NAMED: [(u16, &str); 8] =
    [(0x24, "Home"), (0x23, "End"), (0x21, "PageUp"), (0x22, "PageDown"), (0x2D, "Insert"), (0x2E, "Delete"), (0x20, "Space"), (0x13, "Pause")];

pub fn key_name(key: u16) -> Option<String> {
    match key {
        0x30..=0x39 | 0x41..=0x5A => Some((key as u8 as char).to_string()),
        0x70..=0x7B => Some(format!("F{}", key - 0x6F)),
        _ => NAMED.iter().find(|(k, _)| *k == key).map(|(_, name)| (*name).to_owned()),
    }
}

pub fn key_code(name: &str) -> Option<u16> {
    let upper = name.to_ascii_uppercase();
    if upper.len() == 1 {
        return upper.bytes().next().filter(u8::is_ascii_alphanumeric).map(u16::from);
    }
    if let Some(number) = upper.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()) {
        return (1..=12).contains(&number).then(|| 0x6F + number);
    }
    NAMED.iter().find(|(_, n)| n.eq_ignore_ascii_case(name)).map(|(k, _)| *k)
}

impl Shortcut {
    /// Sozinha, só uma tecla F serve: uma letra sem Ctrl ou Alt roubaria a digitação.
    pub fn usable(self) -> bool {
        key_name(self.key).is_some() && (self.modifiers & (CTRL | ALT) != 0 || (0x70..=0x7B).contains(&self.key))
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let key = key_code(parts.pop()?)?;
        let mut modifiers = 0;
        for part in parts {
            modifiers |= match part.to_ascii_lowercase().as_str() {
                "ctrl" => CTRL,
                "alt" => ALT,
                "shift" => SHIFT,
                _ => return None,
            };
        }
        Some(Shortcut { modifiers, key }).filter(|s| s.usable())
    }

    pub fn text(self) -> String {
        let mut out = String::new();
        for (bit, name) in [(CTRL, "Ctrl+"), (ALT, "Alt+"), (SHIFT, "Shift+")] {
            if self.modifiers & bit != 0 {
                out.push_str(name);
            }
        }
        out + &key_name(self.key).unwrap_or_default()
    }

    /// `held`: os modificadores apertados agora.
    pub fn matches(self, key: u16, held: u8) -> bool {
        self.key == key && self.modifiers == held
    }
}

/// O bit de um modificador (0: outra tecla), para acompanhar o que está apertado.
pub fn modifier_bit(virtual_key: u16) -> u8 {
    match virtual_key {
        0x11 | 0xA2 | 0xA3 => CTRL,
        0x12 | 0xA4 | 0xA5 => ALT,
        0x10 | 0xA0 | 0xA1 => SHIFT,
        _ => 0,
    }
}

static CURRENT: RwLock<Shortcuts> = RwLock::new(Shortcuts::DEFAULT);

pub fn current() -> Shortcuts {
    *CURRENT.read().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn set_current(shortcuts: Shortcuts) {
    *CURRENT.write().unwrap_or_else(std::sync::PoisonError::into_inner) = shortcuts;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_parse_and_print() {
        for s in [Shortcuts::DEFAULT.menu, Shortcuts::DEFAULT.exit, Shortcuts::DEFAULT.game] {
            assert_eq!(Shortcut::parse(&s.text()), Some(s));
        }
        assert_eq!(Shortcuts::DEFAULT.menu.text(), "Ctrl+Alt+M");
        assert_eq!(Shortcut::parse("F8").map(Shortcut::text).as_deref(), Some("F8"));
        assert_eq!(Shortcut::parse("m"), None);
        assert_eq!(Shortcut::parse("Win+M"), None);
        assert_eq!(Shortcuts::from_saved("", "lixo", "ctrl+shift+F5").game.text(), "Ctrl+Shift+F5");
        assert!(Shortcuts::DEFAULT.menu.matches(0x4D, CTRL | ALT) && !Shortcuts::DEFAULT.menu.matches(0x4D, CTRL));
    }
}
