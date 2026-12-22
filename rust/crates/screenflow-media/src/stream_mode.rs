//! O que o host transmite: a tela (monitor ou janela), a câmera, ou só o áudio do PC (festa de música). Porta de
//! `Media/StreamMode.cs`.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StreamMode {
    #[default]
    Screen = 0,
    Camera = 1,
    AudioOnly = 2,
}

/// Recursos anunciados pelo viewer no handshake. Hosts antigos ignoram a lista.
pub const FEATURE_AUDIO_ONLY: &str = "audio-only";
pub const FEATURE_CAMERA: &str = "camera";
/// O viewer recebe a segunda faixa de vídeo (a câmera junto com a tela) e mostra num quadrinho (1.1.0).
pub const FEATURE_CAMERA_OVERLAY: &str = "camera-overlay";
/// O viewer entende a paridade espalhada (1.1.1).
pub const FEATURE_SPREAD_FEC: &str = "fec-spread";
/// O viewer mostra os controles de quem assiste (1.2.0).
pub const FEATURE_REMOTE_CONTROL: &str = "remote-control";
/// O viewer entende a minutagem da 1.4.0.
pub const FEATURE_MEDIA_SEEK: &str = "media-seek";
/// (1.7.2) Quem transmite assistindo a própria tela, do mesmo PC.
pub const SELF_VIEW_PREFIX: &str = "self-view:";
/// O viewer segue o host (1.5.0).
pub const FEATURE_FOLLOW_HOST: &str = "follow-host";
/// O viewer entende o controle remoto do PC (1.6.0).
pub const FEATURE_REMOTE_INPUT: &str = "remote-input";

pub const VIEWER_FEATURES: [&str; 8] = [
    FEATURE_AUDIO_ONLY,
    FEATURE_CAMERA,
    FEATURE_CAMERA_OVERLAY,
    FEATURE_SPREAD_FEC,
    FEATURE_REMOTE_CONTROL,
    FEATURE_MEDIA_SEEK,
    FEATURE_FOLLOW_HOST,
    FEATURE_REMOTE_INPUT,
];

/// "frame-nack": o host reenvia um frame inteiro quando o viewer não recebeu nada dele.
pub const HOST_FEATURE_FRAME_NACK: &str = "frame-nack";
pub const HOST_FEATURE_REMOTE_CONTROL: &str = "remote-control";
pub const HOST_FEATURE_MEDIA_SEEK: &str = "media-seek";
pub const HOST_FEATURE_REMOTE_INPUT: &str = "remote-input";

pub const HOST_FEATURES: [&str; 4] = [HOST_FEATURE_FRAME_NACK, HOST_FEATURE_REMOTE_CONTROL, HOST_FEATURE_MEDIA_SEEK, HOST_FEATURE_REMOTE_INPUT];

impl StreamMode {
    pub fn from_i32(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::Screen),
            1 => Some(Self::Camera),
            2 => Some(Self::AudioOnly),
            _ => None,
        }
    }

    /// O nome do enum no C# (como vai no `settings.json`).
    pub fn name(self) -> &'static str {
        match self {
            Self::Screen => "Screen",
            Self::Camera => "Camera",
            Self::AudioOnly => "AudioOnly",
        }
    }

    pub fn label(self, camera_with_screen: bool) -> &'static str {
        match self {
            Self::Camera => "Câmera",
            Self::AudioOnly => "Festa de música",
            Self::Screen => {
                if camera_with_screen {
                    "Tela + câmera"
                } else {
                    "Tela"
                }
            }
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Camera => "Mostre a sua webcam com o som do PC.",
            Self::AudioOnly => "Só o áudio do PC, em alta qualidade, para ouvir junto.",
            Self::Screen => "Um monitor ou uma janela, com o som do PC.",
        }
    }

    pub fn has_video(self) -> bool {
        self != Self::AudioOnly
    }

    /// O que está indo para quem assiste, em uma frase curta: "tela, câmera e áudio", "só o áudio (festa de música)".
    pub fn summary(self, audio: bool, camera_with_screen: bool) -> String {
        if self == Self::AudioOnly {
            return "só o áudio (festa de música)".into();
        }
        let mut parts: Vec<&str> = Vec::with_capacity(3);
        if self == Self::Screen {
            parts.push("tela");
        }
        if self == Self::Camera || camera_with_screen {
            parts.push("câmera");
        }
        if audio {
            parts.push("áudio");
        }
        match parts.len() {
            1 => format!("só a {}", parts[0]),
            2 => format!("{} e {}", parts[0], parts[1]),
            _ => format!("{}, {} e {}", parts[0], parts[1], parts[2]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries() {
        assert_eq!(StreamMode::Screen.summary(true, true), "tela, câmera e áudio");
        assert_eq!(StreamMode::Camera.summary(true, false), "câmera e áudio");
        assert_eq!(StreamMode::Screen.summary(false, false), "só a tela");
        assert_eq!(StreamMode::AudioOnly.summary(true, true), "só o áudio (festa de música)");
    }
}
