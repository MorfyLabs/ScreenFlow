//! Um quadro e a duração de um vídeo, pelo próprio Windows (a mesma miniatura do Explorador de Arquivos).

use std::path::Path;
use windows::Win32::Foundation::{PROPERTYKEY, SIZE};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits, GetObjectW, HBITMAP};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{IShellItem2, IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_THUMBNAILONLY};
use windows::core::{GUID, HSTRING, Interface};

/// `System.Media.Duration`, em centésimos de microssegundo.
const DURATION: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x64440490_4c8b_11d1_8b70_080036b11a03), pid: 3 };

pub fn video_preview(path: &Path) -> (Option<image::RgbaImage>, i32) {
    unsafe {
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = preview(path);
        if started {
            CoUninitialize();
        }
        result
    }
}

unsafe fn preview(path: &Path) -> (Option<image::RgbaImage>, i32) {
    unsafe {
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem2>(&HSTRING::from(path.as_os_str()), None) else { return (None, 0) };
        let duration = item.GetUInt64(&DURATION).map_or(0, |ticks| (ticks as f64 / 10_000_000.0).round() as i32);
        let frame = item.cast::<IShellItemImageFactory>().and_then(|factory| factory.GetImage(SIZE { cx: 1280, cy: 1280 }, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK));
        let image = frame.ok().and_then(|bitmap| {
            let image = pixels(bitmap);
            let _ = DeleteObject(bitmap.into());
            image
        });
        // Um quadro todo preto é pior que nenhum.
        (image.filter(|image| image.pixels().any(|p| p.0[..3].iter().any(|c| *c > 20))), duration)
    }
}

unsafe fn pixels(bitmap: HBITMAP) -> Option<image::RgbaImage> {
    unsafe {
        let mut info = BITMAP::default();
        if GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut info).cast())) == 0 {
            return None;
        }
        let (width, height) = (info.bmWidth, info.bmHeight.abs());
        if width <= 0 || height <= 0 || width > 16_384 || height > 16_384 {
            return None;
        }
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut data = vec![0u8; width as usize * height as usize * 4];
        let dc = CreateCompatibleDC(None);
        let lines = GetDIBits(dc, bitmap, 0, height as u32, Some(data.as_mut_ptr().cast()), &mut header, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        if lines == 0 {
            return None;
        }
        for i in (0..data.len()).step_by(4) {
            data.swap(i, i + 2);
            data[i + 3] = 255;
        }
        image::RgbaImage::from_raw(width as u32, height as u32, data)
    }
}
