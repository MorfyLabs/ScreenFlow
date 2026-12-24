//! A área de transferência do Windows: imagens (o texto fica com o egui) e arquivos copiados no Explorador.

use crate::desk::Pasted;
use screenflow_control::clipboard::{Clip, MAX_BYTES, MAX_FILES};
use std::path::PathBuf;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::Graphics::Gdi::{BI_BITFIELDS, BI_RGB, BITMAPINFOHEADER, BITMAPV5HEADER, LCS_GM_IMAGES};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

/// A área de transferência aberta (fecha sozinha). Outro programa pode estar com ela: tenta algumas vezes.
struct Clipboard;

impl Clipboard {
    fn open() -> windows::core::Result<Self> {
        let mut last = Ok(());
        for _ in 0..10 {
            last = unsafe { OpenClipboard(None) };
            if last.is_ok() {
                return Ok(Clipboard);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        last.map(|()| Clipboard)
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

/// Copia uma imagem (com transparência, para quem entende).
pub fn set_image(image: &image::RgbaImage) -> windows::core::Result<()> {
    let (width, height) = image.dimensions();
    let header = BITMAPV5HEADER {
        bV5Size: size_of::<BITMAPV5HEADER>() as u32,
        bV5Width: width as i32,
        bV5Height: height as i32, // de baixo para cima, como os programas antigos esperam
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_BITFIELDS,
        bV5SizeImage: width * height * 4,
        bV5RedMask: 0x00FF_0000,
        bV5GreenMask: 0x0000_FF00,
        bV5BlueMask: 0x0000_00FF,
        bV5AlphaMask: 0xFF00_0000,
        bV5CSType: 0x7352_4742, // sRGB
        bV5Intent: LCS_GM_IMAGES as u32,
        ..Default::default()
    };
    let row = width as usize * 4;
    let mut pixels = Vec::with_capacity(row * height as usize);
    for line in image.as_raw().chunks_exact(row).rev() {
        for pixel in line.as_chunks::<4>().0 {
            pixels.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    unsafe {
        let size = size_of::<BITMAPV5HEADER>();
        let memory = GlobalAlloc(GMEM_MOVEABLE, size + pixels.len())?;
        let target = GlobalLock(memory).cast::<u8>();
        if target.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err(windows::core::Error::from_thread());
        }
        // SAFETY: o bloco tem o tamanho do cabeçalho mais o dos pixels.
        std::ptr::copy_nonoverlapping((&raw const header).cast::<u8>(), target, size);
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), target.add(size), pixels.len());
        let _ = GlobalUnlock(memory);
        let result = Clipboard::open().and_then(|_open| {
            EmptyClipboard()?;
            SetClipboardData(CF_DIBV5.0.into(), Some(HANDLE(memory.0))).map(|_| ())
        });
        if result.is_err() {
            // O Windows não ficou com o bloco: é nosso para soltar.
            let _ = GlobalFree(Some(memory));
        }
        result
    }
}

/// Lê os arquivos ou a imagem copiados (nada: só texto, ou vazio).
pub fn read() -> Option<Pasted> {
    unsafe {
        let has = |format: u16| IsClipboardFormatAvailable(format.into()).is_ok();
        if has(CF_UNICODETEXT.0) || (!has(CF_HDROP.0) && !has(CF_DIB.0)) {
            return None;
        }
        let _open = Clipboard::open().ok()?;
        if has(CF_HDROP.0) {
            let drop = HDROP(GetClipboardData(CF_HDROP.0.into()).ok()?.0);
            let count = DragQueryFileW(drop, u32::MAX, None);
            let files: Vec<PathBuf> = (0..count)
                .map(|i| {
                    let mut path = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                    let length = DragQueryFileW(drop, i, Some(&mut path)) as usize;
                    PathBuf::from(String::from_utf16_lossy(&path[..length]))
                })
                .collect();
            return (!files.is_empty()).then_some(Pasted::Files(files));
        }
        let memory = HGLOBAL(GetClipboardData(CF_DIB.0.into()).ok()?.0);
        let size = GlobalSize(memory);
        let source = GlobalLock(memory).cast::<u8>().cast_const();
        if source.is_null() {
            return None;
        }
        // SAFETY: o Windows diz o tamanho do bloco, que fica preso até o GlobalUnlock.
        let image = decode_dib(std::slice::from_raw_parts(source, size));
        let _ = GlobalUnlock(memory);
        image.map(Pasted::Image)
    }
}

/// Um DIB de 24 ou 32 bits sem compressão (o que os programas de hoje copiam).
fn decode_dib(data: &[u8]) -> Option<image::RgbaImage> {
    if data.len() < size_of::<BITMAPINFOHEADER>() {
        return None;
    }
    // SAFETY: o tamanho foi conferido e o cabeçalho é só números.
    let header = unsafe { data.as_ptr().cast::<BITMAPINFOHEADER>().read_unaligned() };
    let (width, height) = (u32::try_from(header.biWidth).ok()?, header.biHeight.unsigned_abs());
    let bytes = match header.biBitCount {
        24 if header.biCompression == BI_RGB.0 => 3,
        32 if header.biCompression == BI_RGB.0 || header.biCompression == BI_BITFIELDS.0 => 4,
        _ => return None,
    };
    if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
        return None;
    }
    let masks = if header.biCompression == BI_BITFIELDS.0 && header.biSize as usize == size_of::<BITMAPINFOHEADER>() { 12 } else { 0 };
    let start = header.biSize as usize + masks + header.biClrUsed as usize * 4;
    let stride = (width as usize * bytes).next_multiple_of(4);
    let rows = data.get(start..start.checked_add(stride.checked_mul(height as usize)?)?)?;
    let mut out = image::RgbaImage::new(width, height);
    let mut transparent = true;
    for y in 0..height {
        let line = if header.biHeight > 0 { height - 1 - y } else { y } as usize;
        for x in 0..width {
            let p = line * stride + x as usize * bytes;
            let alpha = if bytes == 4 { rows[p + 3] } else { 255 };
            transparent &= alpha == 0;
            out.put_pixel(x, y, image::Rgba([rows[p + 2], rows[p + 1], rows[p], alpha]));
        }
    }
    if transparent {
        // Muitos programas deixam o quarto byte zerado: a imagem é opaca.
        out.pixels_mut().for_each(|p| p.0[3] = 255);
    }
    Some(out)
}

/// O número da cópia atual: muda a cada vez que algo é copiado neste PC.
pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// Passa do limite do que dá para colar no outro PC.
pub struct TooBig;

/// Os arquivos (pastas com o que têm dentro) para mandar. Erro: passa do limite.
fn gather(paths: Vec<PathBuf>) -> Result<Vec<(String, Vec<u8>)>, TooBig> {
    let mut files = Vec::new();
    let mut total = 0;
    let mut waiting: Vec<(PathBuf, String)> = paths.into_iter().rev().filter_map(|p| Some((p.clone(), p.file_name()?.to_string_lossy().into_owned()))).collect();
    while let Some((path, name)) = waiting.pop() {
        let Ok(info) = std::fs::symlink_metadata(&path) else { continue };
        if info.is_dir() {
            for entry in std::fs::read_dir(&path).map_err(|_| TooBig)?.flatten() {
                waiting.push((entry.path(), format!("{name}/{}", entry.file_name().to_string_lossy())));
                if waiting.len() + files.len() > MAX_FILES {
                    return Err(TooBig);
                }
            }
        } else if info.is_file() {
            total += usize::try_from(info.len()).map_err(|_| TooBig)?;
            if total > MAX_BYTES || files.len() >= MAX_FILES {
                return Err(TooBig);
            }
            files.push((name, std::fs::read(&path).map_err(|_| TooBig)?));
        }
    }
    Ok(files)
}

fn copied_text() -> Option<String> {
    unsafe {
        IsClipboardFormatAvailable(CF_UNICODETEXT.0.into()).ok()?;
        let _open = Clipboard::open().ok()?;
        let memory = HGLOBAL(GetClipboardData(CF_UNICODETEXT.0.into()).ok()?.0);
        let size = GlobalSize(memory) / 2;
        let source = GlobalLock(memory).cast::<u16>().cast_const();
        if source.is_null() {
            return None;
        }
        // SAFETY: o Windows diz o tamanho do bloco, que fica preso até o GlobalUnlock.
        let units = std::slice::from_raw_parts(source, size);
        let text = String::from_utf16_lossy(&units[..units.iter().position(|&u| u == 0).unwrap_or(size)]);
        let _ = GlobalUnlock(memory);
        Some(text)
    }
}

/// O que colar no PC controlado. `Ok(None)`: nada copiado. Erro: grande demais.
pub fn copied() -> Result<Option<Clip>, TooBig> {
    let clip = match copied_text() {
        Some(text) if !text.is_empty() => Some(Clip::Text(text)),
        _ => match read() {
            Some(Pasted::Files(paths)) => Some(gather(paths)?).filter(|files| !files.is_empty()).map(Clip::Files),
            Some(Pasted::Image(image)) => {
                let mut png = std::io::Cursor::new(Vec::new());
                image.write_to(&mut png, image::ImageFormat::Png).ok().map(|()| Clip::Png(png.into_inner()))
            }
            None => None,
        },
    };
    match clip {
        Some(clip) if clip.size() > MAX_BYTES => Err(TooBig),
        clip => Ok(clip),
    }
}
