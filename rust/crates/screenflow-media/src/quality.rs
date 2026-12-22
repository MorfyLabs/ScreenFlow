//! Resoluções, taxas de quadros, bitrates e a escolha do codec. Porta de `Media/Quality.cs`.

use crate::fmt;
pub use screenflow_protocol::control::VideoCodec;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EncoderVendor {
    Nvidia,
    Amd,
    Intel,
    Software,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Resolution {
    pub label: String,
    pub width: i32,
    pub height: i32,
}

/// A maior largura que os encoders de hardware aceitam em H.264 (o limite comum de 4096).
pub const MAX_ENCODE_WIDTH: i32 = 4096;

impl Resolution {
    pub fn new(label: &str, width: i32, height: i32) -> Self {
        Resolution { label: label.to_string(), width, height }
    }

    pub fn p720() -> Self {
        Self::new("720p", 1280, 720)
    }

    pub fn p1080() -> Self {
        Self::new("1080p", 1920, 1080)
    }

    pub fn p1440() -> Self {
        Self::new("1440p", 2560, 1440)
    }

    pub fn p2160() -> Self {
        Self::new("4K", 3840, 2160)
    }

    pub fn all() -> [Resolution; 4] {
        [Self::p720(), Self::p1080(), Self::p1440(), Self::p2160()]
    }

    pub fn pixels(&self) -> i64 {
        self.width as i64 * self.height as i64
    }

    pub fn from_label(label: Option<&str>) -> Self {
        let label = label.map(fmt::ordinal_upper);
        Self::all().into_iter().find(|r| Some(fmt::ordinal_upper(&r.label)) == label).unwrap_or_else(Self::p1080)
    }

    /// Escala a resolução para caber na origem, mantendo proporção e dimensões pares.
    pub fn fit_to(&self, source_width: i32, source_height: i32) -> (i32, i32) {
        if source_width <= 0 || source_height <= 0 {
            return (self.width, self.height);
        }
        let scale = fmt::min(1.0, fmt::min(self.width as f64 / source_width as f64, self.height as f64 / source_height as f64));
        even_at_least_2(source_width as f64 * scale, source_height as f64 * scale)
    }

    /// (1.8.3) Para a imagem que junta vários monitores: no máximo os pixels da resolução, mantendo a proporção e sem
    /// passar de [`MAX_ENCODE_WIDTH`]. Nunca aumenta além da origem.
    pub fn fit_to_pixels(&self, source_width: i32, source_height: i32) -> (i32, i32) {
        if source_width <= 0 || source_height <= 0 {
            return (self.width, self.height);
        }
        let scale = fmt::min(1.0, (self.pixels() as f64 / (source_width as f64 * source_height as f64)).sqrt());
        let scale = fmt::min(scale, MAX_ENCODE_WIDTH as f64 / source_width as f64);
        even_at_least_2(source_width as f64 * scale, source_height as f64 * scale)
    }
}

impl std::fmt::Display for Resolution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

fn even_at_least_2(width: f64, height: f64) -> (i32, i32) {
    ((fmt::to_int(fmt::round(width)) & !1).max(2), (fmt::to_int(fmt::round(height)) & !1).max(2))
}

pub const FRAME_RATES: [i32; 5] = [30, 60, 120, 144, 165];

/// Taxas comuns de webcams.
pub const CAMERA_FRAME_RATES: [i32; 3] = [15, 30, 60];

/// Nome curto do perfil pela taxa de pixels (largura × altura × FPS): Leve, Alto, Ultra ou Máximo.
pub fn tier_label(resolution: &Resolution, fps: i32) -> &'static str {
    let rate = resolution.pixels() * fps.max(1) as i64;
    match rate {
        r if r >= 480_000_000 => "Máximo",
        r if r >= 200_000_000 => "Ultra",
        r if r >= 100_000_000 => "Alto",
        _ => "Leve",
    }
}

/// Bitrate alvo em kbps para HEVC/AV1. H.264 recebe +40% para qualidade equivalente (AV1, −10%).
pub fn target_bitrate_kbps(resolution: &Resolution, fps: i32, codec: VideoCodec) -> i32 {
    let reference = resolution.pixels() as f64 * fps as f64;
    let bpp = if reference <= 1280.0 * 720.0 * 60.0 {
        0.135
    } else if reference <= 1920.0 * 1080.0 * 60.0 {
        0.10
    } else if reference <= 2560.0 * 1440.0 * 144.0 {
        0.095
    } else {
        0.085
    };
    let kbps = codec_factor(reference * bpp / 1000.0, codec);
    fmt::to_int(fmt::clamp(fmt::round(kbps / 500.0) * 500.0, 2_000.0, 150_000.0))
}

fn codec_factor(kbps: f64, codec: VideoCodec) -> f64 {
    match codec {
        VideoCodec::H264 => kbps * 1.4,
        VideoCodec::Av1 => kbps * 0.9,
        VideoCodec::Hevc => kbps,
    }
}

/// Bitrate da câmera que vai junto com a tela (cerca de 2 Mbps em 720p a 30 FPS no HEVC).
pub fn camera_overlay_bitrate_kbps(width: i32, height: i32, fps: i32, codec: VideoCodec) -> i32 {
    let kbps = codec_factor(width as f64 * height as f64 * fps as f64 * 0.075 / 1000.0, codec);
    fmt::to_int(fmt::clamp(fmt::round(kbps / 100.0) * 100.0, 600.0, 6_000.0))
}

/// Encolhe (nunca aumenta) um tamanho para caber em `max_width`×`max_height`, sem distorcer e com lados pares.
pub fn fit_within(width: i32, height: i32, max_width: i32, max_height: i32) -> (i32, i32) {
    if width <= 0 || height <= 0 {
        return ((max_width & !1).max(2), (max_height & !1).max(2));
    }
    let scale = fmt::min(1.0, fmt::min(max_width as f64 / width as f64, max_height as f64 / height as f64));
    even_at_least_2(width as f64 * scale, height as f64 * scale)
}

/// Bitrate por viewer quando o host envia uma cópia para cada pessoa: 80% do upload dividido pelos viewers.
pub fn per_viewer_bitrate_kbps(target_kbps: i32, upload_mbps: f64, viewers: i32) -> i32 {
    if upload_mbps <= 0.0 || viewers <= 0 {
        return target_kbps;
    }
    let share = fmt::to_int(upload_mbps * 1000.0 * 0.8 / viewers as f64);
    target_kbps.min(share).max(1_000)
}

pub fn codec_label(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::Av1 => "AV1",
        VideoCodec::Hevc => "HEVC",
        VideoCodec::H264 => "H.264",
    }
}

/// Ordem de preferência: a do host (se os dois têm), depois AV1, HEVC, H.264, limitada ao que os dois lados suportam.
pub fn choose_codec(host_encoders: &[VideoCodec], viewer_decoders: &[VideoCodec], host_preferred: Option<VideoCodec>) -> Option<VideoCodec> {
    let common: Vec<VideoCodec> = host_encoders.iter().copied().filter(|c| viewer_decoders.contains(c)).collect();
    if let Some(preferred) = host_preferred.filter(|p| common.contains(p)) {
        return Some(preferred);
    }
    [VideoCodec::Av1, VideoCodec::Hevc, VideoCodec::H264].into_iter().find(|c| common.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_and_fits() {
        assert_eq!(target_bitrate_kbps(&Resolution::p1080(), 60, VideoCodec::Hevc), 12_500);
        assert_eq!(Resolution::from_label(Some("4k")), Resolution::p2160());
        assert_eq!(Resolution::from_label(None), Resolution::p1080());
        assert_eq!(Resolution::p1080().fit_to(3840, 2160), (1920, 1080));
        assert_eq!(choose_codec(&[VideoCodec::H264, VideoCodec::Hevc], &[VideoCodec::Hevc, VideoCodec::H264], None), Some(VideoCodec::Hevc));
        assert_eq!(choose_codec(&[VideoCodec::Av1], &[VideoCodec::H264], None), None);
    }
}
