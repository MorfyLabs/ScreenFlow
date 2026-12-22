//! Um pedaço de memória onde o Windows desenha (a tela reduzida, uma janela, um ícone) e que volta em RGBA.

use screenflow_media::app_audio::SmallImage;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC,
    HGDIOBJ, ReleaseDC, SelectObject,
};

/// O desenho da tela inteira (só para ler).
pub(crate) struct ScreenDc(pub HDC);

impl ScreenDc {
    pub(crate) fn new() -> Option<Self> {
        // SAFETY: sem janela, o Windows devolve o contexto da tela.
        let dc = unsafe { GetDC(None) };
        (!dc.is_invalid()).then_some(ScreenDc(dc))
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: o contexto é o do `GetDC` acima, solto uma vez.
        unsafe { ReleaseDC(None::<HWND>, self.0) };
    }
}

pub(crate) struct Canvas {
    pub dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    width: i32,
    height: i32,
}

impl Canvas {
    /// Uma imagem de 32 bits, de cima para baixo, começando toda zerada.
    pub(crate) fn new(width: i32, height: i32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: a estrutura descreve a imagem; os objetos são soltos em `drop`.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            let old = SelectObject(dc, bitmap.into());
            Some(Canvas { dc, bitmap, old, bits: bits.cast(), width, height })
        }
    }

    /// O que foi desenhado. `opaque`: ignora a transparência (a tela e as janelas não a preenchem).
    pub(crate) fn image(&self, opaque: bool) -> SmallImage {
        let length = self.width as usize * self.height as usize * 4;
        // SAFETY: a imagem tem `largura × altura × 4` bytes e vive até o `drop`; o GdiFlush termina o que estava na fila.
        let bgra = unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits, length)
        };
        let mut rgba = Vec::with_capacity(length);
        for pixel in bgra.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], if opaque { 255 } else { pixel[3] }]);
        }
        SmallImage { width: self.width as u32, height: self.height as u32, rgba }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: os objetos são os de `new`, soltos uma vez e na ordem certa.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}
