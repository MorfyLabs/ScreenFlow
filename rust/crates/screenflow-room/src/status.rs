//! O status que a pessoa escolhe e que a sala mostra ao lado da foto. Porta de `Room/UserStatus.cs`.

use crate::text;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum UserStatus {
    #[default]
    Available = 0,
    Idle = 1,
    DoNotDisturb = 2,
    /// Aparece como desconectada para quem tem a 1.7 ou mais nova.
    Invisible = 3,
}

pub const MAX_CUSTOM_LENGTH: usize = 40;

impl UserStatus {
    /// O byte do pacote; valor que não existe vira Disponível.
    pub fn from_byte(value: u8) -> Self {
        match value {
            1 => Self::Idle,
            2 => Self::DoNotDisturb,
            3 => Self::Invisible,
            _ => Self::Available,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Ausente",
            Self::DoNotDisturb => "Não perturbar",
            Self::Invisible => "Invisível",
            Self::Available => "Disponível",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Idle => "Mostra que você se afastou do PC.",
            Self::DoNotDisturb => "Sem sons nem avisos de mensagens neste PC.",
            Self::Invisible => "Você aparece como desconectado para os outros.",
            Self::Available => "Você aparece online para todo mundo.",
        }
    }

    pub fn appears_online(self) -> bool {
        self != Self::Invisible
    }

    /// Texto de uma linha para a lista de pessoas.
    pub fn summary(self, activity: Option<&str>) -> String {
        let activity = activity.map(text::trim).filter(|a| !a.is_empty());
        match (self, activity) {
            (Self::Invisible, _) => "Offline".into(),
            (Self::Idle, None) => "Ausente".into(),
            (Self::Idle, Some(a)) => format!("Ausente · {a}"),
            (Self::DoNotDisturb, None) => "Não perturbar".into(),
            (Self::DoNotDisturb, Some(a)) => format!("Não perturbar · {a}"),
            (Self::Available, a) => a.unwrap_or("").into(),
        }
    }
}

/// O status personalizado ("🎮 jogando até tarde") limpo, com até 40 letras. Vazio: sem status.
pub fn clean_custom(text_value: Option<&str>) -> String {
    text::clean_short(text_value, MAX_CUSTOM_LENGTH, &['\u{200D}', '\u{FE0F}'])
}
