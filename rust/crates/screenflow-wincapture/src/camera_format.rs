//! O formato pedido à câmera (o `ChooseFormat` e o `Describe` do `CameraCapture` da 1.8.5), sem o Windows: o mais perto
//! do tamanho pedido, depois do FPS, preferindo os sem compressão (menos CPU).

/// Um formato que a câmera oferece.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameFormat {
    pub width: u32,
    pub height: u32,
    pub rate_numerator: u32,
    pub rate_denominator: u32,
    /// "MJPG", "NV12", "YUY2"…
    pub subtype: String,
}

impl FrameFormat {
    /// O FPS (30 quando a câmera não diz).
    pub fn rate(&self) -> f64 {
        if self.rate_denominator > 0 { self.rate_numerator as f64 / self.rate_denominator as f64 } else { 30.0 }
    }

    /// "1280×720 30 FPS MJPG" (o FPS arredondado para longe do zero, como o formato "0" do .NET).
    pub fn describe(&self) -> String {
        format!("{}×{} {} FPS {}", self.width, self.height, self.rate().round() as i64, self.subtype)
    }
}

/// O índice do formato escolhido (o primeiro dos empatados, como o `OrderBy` do .NET).
pub fn choose(formats: &[FrameFormat], width: i32, height: i32, fps: i32) -> Option<usize> {
    let wanted = width as i64 * height as i64;
    formats
        .iter()
        .enumerate()
        .filter(|(_, f)| f.width > 0 && f.height > 0)
        .min_by(|(ia, a), (ib, b)| {
            let size = |f: &FrameFormat| (f.width as i64 * f.height as i64 - wanted).abs();
            let rate = |f: &FrameFormat| (f.rate() - fps as f64).abs();
            let mjpg = |f: &FrameFormat| f.subtype.eq_ignore_ascii_case("MJPG");
            size(a).cmp(&size(b)).then(rate(a).total_cmp(&rate(b))).then(mjpg(a).cmp(&mjpg(b))).then(ia.cmp(ib))
        })
        .map(|(index, _)| index)
}
