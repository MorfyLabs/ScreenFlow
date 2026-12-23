//! O que o host transmite e os recursos que cada lado anuncia no handshake. Porta de `Media/StreamMode.cs`
//! (`StreamModes`).

use crate::control::StreamMode;

/// Recursos anunciados pelo viewer no handshake. Hosts antigos ignoram a lista.
pub const FEATURE_AUDIO_ONLY: &str = "audio-only";
pub const FEATURE_CAMERA: &str = "camera";
/// O viewer recebe a segunda faixa de vídeo (a câmera junto com a tela) e mostra num quadrinho (1.1.0).
pub const FEATURE_CAMERA_OVERLAY: &str = "camera-overlay";
/// O viewer entende a paridade espalhada (1.1.1).
pub const FEATURE_SPREAD_FEC: &str = "fec-spread";
/// O viewer mostra os controles de quem assiste (1.2.0): só ele recebe `remote`, `media` e `apps`.
pub const FEATURE_REMOTE_CONTROL: &str = "remote-control";
/// O viewer entende a minutagem da 1.4.0 (e a resposta `mediaresult`).
pub const FEATURE_MEDIA_SEEK: &str = "media-seek";
/// (1.7.2) Quem transmite assistindo a própria tela, do mesmo PC.
pub const SELF_VIEW_PREFIX: &str = "self-view:";
/// O viewer segue o host (1.5.0): uma despedida com volta prevista não encerra o player.
pub const FEATURE_FOLLOW_HOST: &str = "follow-host";
/// O viewer entende o controle remoto do PC (1.6.0).
pub const FEATURE_REMOTE_INPUT: &str = "remote-input";

pub const VIEWER_FEATURES: [&str; 8] = [
    FEATURE_AUDIO_ONLY, FEATURE_CAMERA, FEATURE_CAMERA_OVERLAY, FEATURE_SPREAD_FEC, FEATURE_REMOTE_CONTROL, FEATURE_MEDIA_SEEK,
    FEATURE_FOLLOW_HOST, FEATURE_REMOTE_INPUT,
];

/// Recursos anunciados pelo host na boas-vindas. "frame-nack": o host reenvia um frame inteiro (NACK sem índices).
pub const HOST_FEATURE_FRAME_NACK: &str = "frame-nack";
pub const HOST_FEATURE_REMOTE_CONTROL: &str = "remote-control";
pub const HOST_FEATURE_MEDIA_SEEK: &str = "media-seek";
pub const HOST_FEATURE_REMOTE_INPUT: &str = "remote-input";

pub const HOST_FEATURES: [&str; 4] = [HOST_FEATURE_FRAME_NACK, HOST_FEATURE_REMOTE_CONTROL, HOST_FEATURE_MEDIA_SEEK, HOST_FEATURE_REMOTE_INPUT];

pub fn viewer_features() -> Vec<String> {
    VIEWER_FEATURES.iter().map(|f| f.to_string()).collect()
}

pub fn host_features() -> Vec<String> {
    HOST_FEATURES.iter().map(|f| f.to_string()).collect()
}

pub fn label(mode: StreamMode, camera_with_screen: bool) -> &'static str {
    match mode {
        StreamMode::Camera => "Câmera",
        StreamMode::AudioOnly => "Festa de música",
        StreamMode::Screen if camera_with_screen => "Tela + câmera",
        StreamMode::Screen => "Tela",
    }
}

pub fn description(mode: StreamMode) -> &'static str {
    match mode {
        StreamMode::Camera => "Mostre a sua webcam com o som do PC.",
        StreamMode::AudioOnly => "Só o áudio do PC, em alta qualidade, para ouvir junto.",
        StreamMode::Screen => "Um monitor ou uma janela, com o som do PC.",
    }
}

pub fn has_video(mode: StreamMode) -> bool {
    mode != StreamMode::AudioOnly
}

/// O que está indo para quem assiste, em uma frase curta: "tela, câmera e áudio", "só o áudio (festa de música)".
pub fn summary(mode: StreamMode, audio: bool, camera_with_screen: bool) -> String {
    if mode == StreamMode::AudioOnly {
        return "só o áudio (festa de música)".into();
    }
    let mut parts = Vec::with_capacity(3);
    if mode == StreamMode::Screen {
        parts.push("tela");
    }
    if mode == StreamMode::Camera || camera_with_screen {
        parts.push("câmera");
    }
    if audio {
        parts.push("áudio");
    }
    match parts.as_slice() {
        [one] => format!("só a {one}"),
        [a, b] => format!("{a} e {b}"),
        [a, b, c] => format!("{a}, {b} e {c}"),
        // Não acontece: a tela ou a câmera sempre entram.
        _ => String::new(),
    }
}

/// (2.0.3) O controle remoto passa pelo servidor, cifrado entre as duas pontas. Quem transmite diz no Publish, o
/// servidor no PublishAccepted e no Welcome, e quem assiste no Hello.
pub const FEATURE_RELAY_CONTROL: &str = "relay-control";
/// (2.0.3) Quem assiste sabe tremer o controle de jogo dele com o que o jogo manda para o controle virtual.
pub const FEATURE_RUMBLE: &str = "rumble";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_match_the_csharp_text() {
        assert_eq!(summary(StreamMode::Screen, true, true), "tela, câmera e áudio");
        assert_eq!(summary(StreamMode::Camera, true, false), "câmera e áudio");
        assert_eq!(summary(StreamMode::Screen, false, false), "só a tela");
        assert_eq!(summary(StreamMode::AudioOnly, true, true), "só o áudio (festa de música)");
        assert_eq!(label(StreamMode::Screen, true), "Tela + câmera");
    }
}
