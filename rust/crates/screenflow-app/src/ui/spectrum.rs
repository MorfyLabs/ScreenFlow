//! As barras do som da festa de música (`SpectrumVisualizer.cs`): sobem rápido, descem devagar, com um risco no ponto mais
//! alto e o reflexo embaixo.

use super::paint::color;
use egui::{Color32, Painter, Rect, pos2, vec2};
use screenflow_media::meter::AudioMeter;

const BANDS: usize = 48;
const GAP: f32 = 6.0;
const PALETTE: [u32; 4] = [0xFF2EE6A6, 0xFF22D3EE, 0xFF8B6CFF, 0xFFFF4D8D];

#[derive(Clone, Debug)]
pub struct Spectrum {
    shown: [f32; BANDS],
    peaks: [f32; BANDS],
    updates: i64,
}

impl Default for Spectrum {
    fn default() -> Self {
        Spectrum { shown: [0.0; BANDS], peaks: [0.0; BANDS], updates: -1 }
    }
}

/// A cor na posição `t` (0 a 1) da largura.
fn ink(t: f32) -> Color32 {
    let place = t.clamp(0.0, 1.0) * (PALETTE.len() - 1) as f32;
    let index = (place as usize).min(PALETTE.len() - 2);
    color(PALETTE[index]).lerp_to_gamma(color(PALETTE[index + 1]), place - index as f32)
}

impl Spectrum {
    /// Anda um quadro com o som do medidor (sem medidor: as barras descem).
    pub fn step(&mut self, meter: Option<&AudioMeter>) {
        let mut bands = vec![0.0; meter.map_or(BANDS, AudioMeter::band_count)];
        if let Some(meter) = meter {
            let updates = meter.updates();
            if updates == self.updates {
                meter.decay(0.94);
            }
            self.updates = updates;
            meter.copy_bands(&mut bands);
        }
        for i in 0..BANDS {
            let target = bands.get(i * bands.len() / BANDS).copied().unwrap_or(0.0).clamp(0.0, 1.0);
            let shown = &mut self.shown[i];
            *shown += (target - *shown) * if target > *shown { 0.6 } else { 0.18 };
            self.peaks[i] = (self.peaks[i] - 0.008).max(*shown);
        }
    }

    pub fn paint(&self, painter: &Painter, rect: Rect) {
        let width = ((rect.width() - GAP * (BANDS - 1) as f32) / BANDS as f32).max(2.0);
        let radius = (width / 2.0).min(4.0);
        let base = rect.min.y + rect.height() * 0.78;
        let room = base - rect.min.y;
        for i in 0..BANDS {
            let x = rect.min.x + i as f32 * (width + GAP);
            if x + width > rect.max.x + 1.0 {
                break;
            }
            let value = self.shown[i];
            let height = (value * room).max(3.0);
            let fill = if value < 0.02 { color(0x408B9BC4) } else { ink(i as f32 / (BANDS - 1) as f32) };
            painter.rect_filled(Rect::from_min_size(pos2(x, base - height), vec2(width, height)), radius, fill);
            painter.rect_filled(Rect::from_min_size(pos2(x, base + 4.0), vec2(width, height * 0.35)), radius, fill.gamma_multiply(0.18));
            if self.peaks[i] > 0.04 {
                painter.rect_filled(Rect::from_min_size(pos2(x, base - self.peaks[i] * room - 5.0), vec2(width, 2.5)), 1.0, fill.gamma_multiply(0.8));
            }
        }
    }
}
