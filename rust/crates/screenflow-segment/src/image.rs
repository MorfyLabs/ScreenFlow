//! A imagem de fundo da câmera (`CameraBackgroundImage.cs`), ajustada ao tamanho do quadro (preenche tudo e corta o
//! que sobrar, como "cobrir"), em BGRA. Só arquivos de imagem comuns e de tamanho razoável; qualquer problema vira
//! "sem imagem" (o efeito desfoca).
//!
//! Diferença: a 1.8.5 amplia com o bicúbico do GDI+ do Windows; aqui é o Catmull-Rom do crate `image` (o resultado é
//! parecido, não igual byte a byte).

use screenflow_room::log;
use std::path::Path;

/// Maior arquivo aceito (um fundo não precisa de mais).
pub const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;

/// Maior lado aceito, em pixels (protege contra imagens gigantes que gastariam toda a memória).
pub const MAX_SIDE: u32 = 8192;

pub const EXTENSIONS: [&str; 5] = [".png", ".jpg", ".jpeg", ".bmp", ".gif"];

/// A imagem no tamanho pedido, em BGRA; `None` sem imagem ou se não abriu.
pub fn load(path: Option<&str>, width: usize, height: usize) -> Option<Vec<u8>> {
    let path = path.filter(|p| !p.trim().is_empty())?;
    if width < 2 || height < 2 {
        return None;
    }
    match try_load(Path::new(path), width as u32, height as u32) {
        Ok(image) => image,
        Err(e) => {
            log::warn(&format!("Imagem de fundo da câmera não abriu: {e}"));
            None
        }
    }
}

fn try_load(path: &Path, width: u32, height: u32) -> Result<Option<Vec<u8>>, String> {
    let Ok(info) = std::fs::metadata(path) else { return Ok(None) };
    let extension = path.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
    if !info.is_file() || info.len() > MAX_FILE_BYTES || !EXTENSIONS.contains(&extension.as_str()) {
        return Ok(None);
    }
    let reader = image::ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
    let (w, h) = reader.into_dimensions().map_err(|e| e.to_string())?;
    if !(1..=MAX_SIDE).contains(&w) || !(1..=MAX_SIDE).contains(&h) {
        return Ok(None);
    }
    let source = image::ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?.decode().map_err(|e| e.to_string())?;
    Ok(Some(cover(&source.to_rgba8(), width, height)))
}

/// Amplia para cobrir `width`×`height` mantendo a proporção, corta o centro e devolve em BGRA.
pub fn cover(source: &image::RgbaImage, width: u32, height: u32) -> Vec<u8> {
    let scale = (width as f64 / source.width() as f64).max(height as f64 / source.height() as f64);
    let w = ((source.width() as f64 * scale).round() as u32).max(width);
    let h = ((source.height() as f64 * scale).round() as u32).max(height);
    let resized = image::imageops::resize(source, w, h, image::imageops::FilterType::CatmullRom);
    let cropped = image::imageops::crop_imm(&resized, (w - width) / 2, (h - height) / 2, width, height).to_image();
    let mut bgra = cropped.into_raw();
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
    bgra
}
