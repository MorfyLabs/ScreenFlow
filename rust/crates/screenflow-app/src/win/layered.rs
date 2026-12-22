//! As janelinhas desenhadas por cima de tudo (o aviso "AO VIVO", as setas de quem controla, a escolha de uma área): cada
//! uma é uma janela em camadas do Windows, com transparência por pixel, na thread de quem a criou. Não dependem da janela do
//! app, que pode estar minimizada, nem gastam a placa de vídeo durante um jogo.

use super::wide;
use std::cell::RefCell;
use std::sync::Once;
use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, Pixmap, Rect, Shader, Stroke, Transform};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CALCRECT, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, GdiFlush,
    GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HWND_TOPMOST, IDC_ARROW, IDC_CROSS, LoadCursorW, MSG, PM_REMOVE, PeekMessageW, RegisterClassW,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, ShowWindow, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WINDOW_EX_STYLE, WM_KEYDOWN,
    WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, w};

/// O que a pessoa fez numa janela que recebe o mouse e o teclado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Down(i32, i32),
    Move(i32, i32),
    Up(i32, i32),
    Key(u16),
    LostFocus,
}

thread_local! {
    /// O que chegou às janelas desta thread desde a última volta.
    static INPUT: RefCell<Vec<Input>> = const { RefCell::new(Vec::new()) };
}

const PASSIVE: PCWSTR = w!("ScreenFlowAviso");
const ACTIVE: PCWSTR = w!("ScreenFlowArea");

fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        for (name, cursor) in [(PASSIVE, IDC_ARROW), (ACTIVE, IDC_CROSS)] {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: module.into(),
                hCursor: LoadCursorW(None, cursor).unwrap_or_default(),
                lpszClassName: name,
                ..Default::default()
            };
            RegisterClassW(&class);
        }
    });
}

extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let point = || ((l.0 & 0xFFFF) as i16 as i32, (l.0 >> 16 & 0xFFFF) as i16 as i32);
    let input = match message {
        WM_LBUTTONDOWN => Some(Input::Down(point().0, point().1)),
        WM_MOUSEMOVE => Some(Input::Move(point().0, point().1)),
        WM_LBUTTONUP => Some(Input::Up(point().0, point().1)),
        WM_KEYDOWN => Some(Input::Key(w.0 as u16)),
        WM_KILLFOCUS => Some(Input::LostFocus),
        _ => None,
    };
    if let Some(input) = input {
        INPUT.with_borrow_mut(|list| list.push(input));
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// Entrega as mensagens que chegaram às janelas desta thread e devolve o que a pessoa fez.
pub fn pump() -> Vec<Input> {
    let mut message = MSG::default();
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    INPUT.with_borrow_mut(std::mem::take)
}

/// Uma janela em camadas; some quando é solta (na mesma thread que a criou).
pub struct Layer(HWND);

impl Layer {
    /// `passive`: o clique passa direto e a janela nunca pega o foco.
    pub fn new(title: &str, passive: bool) -> Option<Self> {
        register();
        let mut style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        if passive {
            style |= WS_EX_TRANSPARENT | WS_EX_NOACTIVATE;
        }
        let class = if passive { PASSIVE } else { ACTIVE };
        unsafe {
            let module = GetModuleHandleW(None).ok()?;
            CreateWindowExW(WINDOW_EX_STYLE(style.0), class, &HSTRING::from(title), WS_POPUP, 0, 0, 1, 1, None, None, Some(module.into()), None).ok().map(Layer)
        }
    }

    pub fn window(&self) -> HWND {
        self.0
    }

    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.0, SW_SHOWNOACTIVATE);
        }
    }

    /// De volta para cima de tudo (outro programa pode ter passado na frente).
    pub fn raise(&self) {
        unsafe {
            let _ = SetWindowPos(self.0, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    /// Põe o desenho na janela, com o canto em (x, y) da tela.
    pub fn paint(&self, picture: &Picture, x: i32, y: i32) {
        let size = SIZE { cx: picture.width(), cy: picture.height() };
        let Some(section) = Section::new(size.cx, size.cy) else { return };
        // RGBA com o alfa já multiplicado para BGRA.
        for (target, source) in section.pixels().as_chunks_mut::<4>().0.iter_mut().zip(picture.pixmap.data().as_chunks::<4>().0) {
            *target = [source[2], source[1], source[0], source[3]];
        }
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
        unsafe {
            let _ = UpdateLayeredWindow(self.0, None, Some(&POINT { x, y }), Some(&size), Some(section.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA);
        }
    }

    pub fn move_to(&self, x: i32, y: i32) {
        unsafe {
            let _ = SetWindowPos(self.0, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

/// Um pedaço de memória onde o GDI desenha.
struct Section {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    length: usize,
}

impl Section {
    fn new(width: i32, height: i32) -> Option<Self> {
        let info = BITMAPINFO {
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
        let mut bits = std::ptr::null_mut();
        unsafe {
            let dc = CreateCompatibleDC(None);
            let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            let old = SelectObject(dc, bitmap.into());
            Some(Section { dc, bitmap, old, bits: bits.cast(), length: width as usize * height as usize * 4 })
        }
    }

    #[allow(clippy::mut_from_ref)]
    fn pixels(&self) -> &mut [u8] {
        // SAFETY: a imagem tem `length` bytes e vive até o `drop`; cada seção é usada por uma função só de cada vez.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.length)
        }
    }
}

impl Drop for Section {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// A escala (1,0 = 96 pontos por polegada) do monitor onde está o ponto.
pub fn scale_at(x: i32, y: i32) -> f32 {
    let (mut dx, mut dy) = (96, 96);
    unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    }
    dx.max(96) as f32 / 96.0
}

/// O retângulo inteiro do monitor onde está o ponto.
pub fn monitor_at(x: i32, y: i32) -> RECT {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST), &mut info);
    }
    info.rcMonitor
}

/// Uma letra e o tamanho dela, em pixels.
#[derive(Clone, Copy, Debug)]
pub struct Font {
    pub size: f32,
    pub bold: bool,
}

/// O texto já desenhado: a cobertura de cada pixel.
pub struct Text {
    pub width: i32,
    pub height: i32,
    coverage: Vec<u8>,
}

/// Desenha um texto em até `max` de largura (`wrap`: em várias linhas; senão corta com "…").
pub fn text(value: &str, font: Font, max: i32, wrap: bool) -> Text {
    let empty = Text { width: 0, height: 0, coverage: Vec::new() };
    let mut letters = wide(value);
    letters.pop();
    if letters.is_empty() {
        return empty;
    }
    let format = DT_NOPREFIX | if wrap { DT_WORDBREAK } else { DT_SINGLELINE | DT_END_ELLIPSIS };
    unsafe {
        let weight = if font.bold { 600 } else { 400 };
        let handle = CreateFontW(
            -font.size.round() as i32, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI"),
        );
        let measure = |dc: HDC, letters: &mut Vec<u16>, mut area: RECT, format: DRAW_TEXT_FORMAT| {
            let old = SelectObject(dc, handle.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x00FF_FFFF));
            DrawTextW(dc, letters, &mut area, format);
            SelectObject(dc, old);
            area
        };
        let mut result = empty;
        if let Some(probe) = Section::new(1, 1) {
            let area = measure(probe.dc, &mut letters, RECT { right: max.max(1), ..Default::default() }, format | DT_CALCRECT);
            let (width, height) = (area.right.clamp(1, max.max(1)), area.bottom.max(1));
            if let Some(section) = Section::new(width, height) {
                measure(section.dc, &mut letters, RECT { left: 0, top: 0, right: width, bottom: height }, format);
                // Branco sobre preto: o brilho de cada pixel é quanto da letra passa por ele.
                result = Text { width, height, coverage: section.pixels().as_chunks::<4>().0.iter().map(|p| p[1]).collect() };
            }
        }
        let _ = DeleteObject(handle.into());
        result
    }
}

/// O desenho de uma janela.
pub struct Picture {
    pixmap: Pixmap,
}

pub fn rgba(color: [u8; 4]) -> Color {
    Color::from_rgba8(color[0], color[1], color[2], color[3])
}

/// Um retângulo de cantos redondos.
pub fn rounded(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
    let rect = Rect::from_xywh(x, y, w, h)?;
    let r = radius.min(w / 2.0).min(h / 2.0);
    if r <= 0.0 {
        return Some(PathBuilder::from_rect(rect));
    }
    // O quanto a curva se afasta do canto para parecer um arco.
    let k = r * 0.447_715;
    let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let mut path = PathBuilder::new();
    path.move_to(left + r, top);
    path.line_to(right - r, top);
    path.cubic_to(right - k, top, right, top + k, right, top + r);
    path.line_to(right, bottom - r);
    path.cubic_to(right, bottom - k, right - k, bottom, right - r, bottom);
    path.line_to(left + r, bottom);
    path.cubic_to(left + k, bottom, left, bottom - k, left, bottom - r);
    path.line_to(left, top + r);
    path.cubic_to(left, top + k, left + k, top, left + r, top);
    path.close();
    path.finish()
}

impl Picture {
    pub fn new(width: i32, height: i32) -> Option<Self> {
        Pixmap::new(width.max(1) as u32, height.max(1) as u32).map(|pixmap| Picture { pixmap })
    }

    pub fn width(&self) -> i32 {
        self.pixmap.width() as i32
    }

    pub fn height(&self) -> i32 {
        self.pixmap.height() as i32
    }

    pub fn clear(&mut self, color: [u8; 4]) {
        self.pixmap.fill(rgba(color));
    }

    /// Pinta o retângulo sem misturar com o que estava lá (o transparente apaga).
    pub fn replace(&mut self, x: f32, y: f32, w: f32, h: f32, color: [u8; 4]) {
        let paint = Paint { shader: Shader::SolidColor(rgba(color)), blend_mode: tiny_skia::BlendMode::Source, anti_alias: false, ..Default::default() };
        if let Some(rect) = Rect::from_xywh(x, y, w, h) {
            self.pixmap.fill_rect(rect, &paint, Transform::identity(), None);
        }
    }

    pub fn fill(&mut self, path: Option<Path>, color: [u8; 4]) {
        let paint = Paint { shader: Shader::SolidColor(rgba(color)), anti_alias: true, ..Default::default() };
        if let Some(path) = path {
            self.pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    pub fn stroke(&mut self, path: Option<Path>, color: [u8; 4], width: f32, dash: Option<(f32, f32)>) {
        let paint = Paint { shader: Shader::SolidColor(rgba(color)), anti_alias: true, ..Default::default() };
        let stroke = Stroke {
            width,
            line_join: tiny_skia::LineJoin::Round,
            dash: dash.and_then(|(on, off)| tiny_skia::StrokeDash::new(vec![on, off], 0.0)),
            ..Default::default()
        };
        if let Some(path) = path {
            self.pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }

    pub fn circle(&mut self, x: f32, y: f32, radius: f32, color: [u8; 4]) {
        self.fill(PathBuilder::from_circle(x, y, radius), color);
    }

    /// Uma foto (RGBA) num círculo, com a transparência dada.
    pub fn photo(&mut self, x: f32, y: f32, radius: f32, picture: &screenflow_media::app_audio::SmallImage, opacity: f32) {
        let Some(size) = tiny_skia::IntSize::from_wh(picture.width, picture.height) else { return };
        let mut data = picture.rgba.clone();
        for p in data.as_chunks_mut::<4>().0 {
            let alpha = p[3] as u16;
            for channel in &mut p[..3] {
                *channel = (*channel as u16 * alpha / 255) as u8;
            }
        }
        let Some(source) = Pixmap::from_vec(data, size) else { return };
        let side = picture.width.min(picture.height).max(1) as f32;
        let scale = radius * 2.0 / side;
        let place = Transform::from_row(scale, 0.0, 0.0, scale, x - picture.width as f32 * scale / 2.0, y - picture.height as f32 * scale / 2.0);
        let paint = Paint {
            shader: tiny_skia::Pattern::new(source.as_ref(), tiny_skia::SpreadMode::Pad, tiny_skia::FilterQuality::Bilinear, opacity, place),
            anti_alias: true,
            ..Default::default()
        };
        if let Some(path) = PathBuilder::from_circle(x, y, radius) {
            self.pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    pub fn text(&mut self, text: &Text, x: f32, y: f32, color: [u8; 4]) {
        let (x, y) = (x.round() as i32, y.round() as i32);
        let (width, height) = (self.width(), self.height());
        let data = self.pixmap.data_mut();
        for row in 0..text.height {
            for column in 0..text.width {
                let (tx, ty) = (x + column, y + row);
                if tx < 0 || ty < 0 || tx >= width || ty >= height {
                    continue;
                }
                let alpha = text.coverage[(row * text.width + column) as usize] as u32 * color[3] as u32 / 255;
                if alpha == 0 {
                    continue;
                }
                let at = ((ty * width + tx) * 4) as usize;
                for (channel, ink) in [color[0], color[1], color[2], 255].into_iter().enumerate() {
                    let below = data[at + channel] as u32;
                    data[at + channel] = ((ink as u32 * alpha + below * (255 - alpha)) / 255) as u8;
                }
            }
        }
    }
}
