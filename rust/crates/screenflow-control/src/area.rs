//! Onde o mouse de quem controla pode andar no PC de quem transmite (1.6.0, segurança): a área transmitida dentro da
//! área de trabalho inteira do Windows (`RemoteInputArea.cs`).

use screenflow_media::fmt;
use screenflow_media::layout::RelativeRect;

/// Um retângulo da área de trabalho do Windows, em pixels físicos (pode começar em coordenadas negativas).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl ScreenRect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        ScreenRect { x, y, width, height }
    }

    pub fn is_empty(&self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub fn right(&self) -> i32 {
        self.x.wrapping_add(self.width)
    }

    pub fn bottom(&self) -> i32 {
        self.y.wrapping_add(self.height)
    }

    /// A parte deste retângulo que também está em `other` (vazio se não se tocam).
    pub fn intersect(&self, other: &ScreenRect) -> ScreenRect {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= x || bottom <= y { ScreenRect::default() } else { ScreenRect::new(x, y, right.wrapping_sub(x), bottom.wrapping_sub(y)) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RemoteInputArea {
    pub capture: ScreenRect,
    pub virtual_screen: ScreenRect,
}

impl RemoteInputArea {
    pub fn new(capture: ScreenRect, virtual_screen: ScreenRect) -> Self {
        RemoteInputArea { capture, virtual_screen }
    }

    /// A área onde o mouse pode andar: o que é transmitido e está de verdade na área de trabalho.
    pub fn allowed(&self) -> ScreenRect {
        self.capture.intersect(&self.virtual_screen)
    }

    /// A posição do vídeo (0 a 65535) vira a posição na área de trabalho inteira (0 a 65535, como o `SendInput` com
    /// `MOUSEEVENTF_VIRTUALDESK`), presa dentro de [`Self::allowed`]. `None` sem área (janela minimizada, fora da tela).
    pub fn map(&self, x: u16, y: u16) -> Option<(u16, u16)> {
        let allowed = self.allowed();
        let (capture, screen) = (&self.capture, &self.virtual_screen);
        if allowed.is_empty() || capture.is_empty() || screen.is_empty() {
            return None;
        }
        let px = capture.x.wrapping_add(fmt::to_int(fmt::round(x as f64 / 65535.0 * (capture.width - 1) as f64)));
        let py = capture.y.wrapping_add(fmt::to_int(fmt::round(y as f64 / 65535.0 * (capture.height - 1) as f64)));
        let px = px.clamp(allowed.x, allowed.right() - 1);
        let py = py.clamp(allowed.y, allowed.bottom() - 1);
        Some((normalize(px.wrapping_sub(screen.x), screen.width), normalize(py.wrapping_sub(screen.y), screen.height)))
    }

    /// De volta para pixels: o pixel que o Windows usa para a posição normalizada.
    pub fn to_pixels(&self, x: u16, y: u16) -> (i32, i32) {
        let s = &self.virtual_screen;
        (s.x.wrapping_add((x as i64 * s.width as i64 / 65536) as i32), s.y.wrapping_add((y as i64 * s.height as i64 / 65536) as i32))
    }

    /// A área transmitida: o retângulo da fonte (monitor ou janela) com o recorte escolhido em Transmitir, se houver.
    pub fn crop(source: ScreenRect, region: Option<&RelativeRect>) -> ScreenRect {
        let Some(r) = region.and_then(|r| r.clean()) else { return source };
        if source.is_empty() {
            return source;
        }
        let round = |v: f64| fmt::to_int(fmt::round(v));
        let x = source.x.wrapping_add(round(r.x * source.width as f64));
        let y = source.y.wrapping_add(round(r.y * source.height as f64));
        let w = round(r.width * source.width as f64).max(1);
        let h = round(r.height * source.height as f64).max(1);
        ScreenRect::new(x, y, w, h).intersect(&source)
    }
}

/// (1.7.5) Um ponto da área de trabalho, em pixels, na escala do movimento com `virtual_desk` (0 a 65535 sobre a área de
/// trabalho inteira): onde está o ponteiro real para devolvê-lo depois. `None` com a área de trabalho vazia.
pub fn desk_units(px: i32, py: i32, virtual_screen: &ScreenRect) -> Option<(u16, u16)> {
    if virtual_screen.is_empty() {
        return None;
    }
    Some((normalize(px.wrapping_sub(virtual_screen.x), virtual_screen.width), normalize(py.wrapping_sub(virtual_screen.y), virtual_screen.height)))
}

// O Windows calcula o pixel como (n * largura) / 65536; o centro do pixel evita cair no vizinho por arredondamento.
fn normalize(offset: i32, size: i32) -> u16 {
    let value = (offset as f64 + 0.5) * 65536.0 / size as f64;
    // O `(long)` do .NET satura (e dá 0 para NaN, que não acontece aqui).
    (value as i64).clamp(0, 65535) as u16
}
