//! (2.1.2) Põe na área de transferência deste PC o que quem controla copiou no dele. Arquivos são gravados numa pasta
//! temporária (os de mais de um dia saem no próximo colar) e entram como se tivessem sido copiados no Explorador.

use screenflow_control::clipboard::{Clip, safe_path};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use windows::Win32::Foundation::{GlobalFree, HANDLE, POINT};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::UI::Shell::DROPFILES;

fn put(format: u16, bytes: &[u8]) -> Result<(), String> {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| e.to_string())?;
        let target = GlobalLock(memory).cast::<u8>();
        if target.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err("sem memória".into());
        }
        // SAFETY: o bloco tem o tamanho dos bytes copiados.
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
        let _ = GlobalUnlock(memory);
        let mut opened = OpenClipboard(None);
        for _ in 0..10 {
            if opened.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            opened = OpenClipboard(None);
        }
        let result = opened.and_then(|()| {
            let done = EmptyClipboard().and_then(|()| SetClipboardData(format.into(), Some(HANDLE(memory.0))).map(|_| ()));
            let _ = CloseClipboard();
            done
        });
        if result.is_err() {
            // O Windows não ficou com o bloco.
            let _ = GlobalFree(Some(memory));
        }
        result.map_err(|e| e.to_string())
    }
}

/// Uma imagem de 32 bits, de baixo para cima.
fn dib(png: &[u8]) -> Result<Vec<u8>, String> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|e| e.to_string())?.to_rgba8();
    let (width, height) = image.dimensions();
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width as i32,
        biHeight: height as i32,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    // SAFETY: o cabeçalho é só números.
    let mut out = unsafe { std::slice::from_raw_parts((&raw const header).cast::<u8>(), size_of::<BITMAPINFOHEADER>()) }.to_vec();
    for line in image.as_raw().chunks_exact(width as usize * 4).rev() {
        for pixel in line.as_chunks::<4>().0 {
            out.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    Ok(out)
}

/// A lista de arquivos como o Explorador a copia.
fn drop_list(paths: &[PathBuf]) -> Vec<u8> {
    let header = DROPFILES { pFiles: size_of::<DROPFILES>() as u32, pt: POINT::default(), fNC: false.into(), fWide: true.into() };
    // SAFETY: a estrutura é só números.
    let mut out = unsafe { std::slice::from_raw_parts((&raw const header).cast::<u8>(), size_of::<DROPFILES>()) }.to_vec();
    for path in paths {
        for unit in path.to_string_lossy().encode_utf16().chain([0]) {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }
    out.extend_from_slice(&[0, 0]);
    out
}

fn clean_old(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    let limit = SystemTime::now() - Duration::from_secs(24 * 60 * 60);
    for entry in entries.flatten() {
        if entry.metadata().and_then(|m| m.modified()).is_ok_and(|at| at < limit) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Grava os arquivos numa pasta nova e devolve o que foi copiado (os do topo).
fn save(files: &[(String, Vec<u8>)]) -> Result<Vec<PathBuf>, String> {
    let root = std::env::temp_dir().join("ScreenFlow-colados");
    clean_old(&root);
    let folder = root.join(uuid::Uuid::new_v4().simple().to_string());
    let mut top: Vec<PathBuf> = Vec::new();
    for (name, data) in files {
        let name = safe_path(name);
        let Some(first) = name.split('/').next().filter(|part| !part.is_empty()) else { continue };
        let path = name.split('/').fold(folder.clone(), |path, part| path.join(part));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, data).map_err(|e| e.to_string())?;
        let first = folder.join(first);
        if !top.contains(&first) {
            top.push(first);
        }
    }
    Ok(top)
}

pub fn set(clip: Clip) -> Result<(), String> {
    match clip {
        Clip::Text(text) => {
            let bytes: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            put(CF_UNICODETEXT.0, &bytes)
        }
        Clip::Png(png) => put(CF_DIB.0, &dib(&png)?),
        Clip::Files(files) => {
            let top = save(&files)?;
            if top.is_empty() {
                return Err("nenhum arquivo".into());
            }
            put(CF_HDROP.0, &drop_list(&top))
        }
    }
}
