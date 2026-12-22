//! Retângulos: a região e as áreas tapadas da captura, a grade das transmissões lado a lado e o quadrinho da câmera.
//! Porta de `Media/CaptureArea.cs`, `Media/GridLayout.cs` e `Media/CameraPipLayout.cs`.

use crate::fmt;

/// Um retângulo em pixels da origem (monitor ou janela).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl PixelRect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        PixelRect { x, y, width, height }
    }

    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }

    pub fn is_empty(&self) -> bool {
        self.width <= 0 || self.height <= 0
    }
}

/// Um retângulo em frações da origem (0 a 1): a mesma região vale em qualquer resolução.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RelativeRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl RelativeRect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        RelativeRect { x, y, width, height }
    }

    /// A área onde o Windows mostra as notificações (canto de baixo à direita, acima da barra de tarefas).
    pub const NOTIFICATIONS: RelativeRect = RelativeRect::new(0.74, 0.62, 0.26, 0.38);

    /// O retângulo arrumado: dentro de 0..1 e com tamanho. Nada se não sobra nada.
    pub fn clean(&self) -> Option<RelativeRect> {
        if !self.x.is_finite() || !self.y.is_finite() || !self.width.is_finite() || !self.height.is_finite() {
            return None;
        }
        let x = fmt::clamp(self.x, 0.0, 1.0);
        let y = fmt::clamp(self.y, 0.0, 1.0);
        let right = fmt::clamp(self.x + self.width, 0.0, 1.0);
        let bottom = fmt::clamp(self.y + self.height, 0.0, 1.0);
        if right - x < 0.01 || bottom - y < 0.01 { None } else { Some(RelativeRect::new(x, y, right - x, bottom - y)) }
    }

    pub fn to_pixels(&self, width: i32, height: i32) -> PixelRect {
        let r = |v: f64| fmt::to_int(fmt::round(v));
        PixelRect::new(r(self.x * width as f64), r(self.y * height as f64), r(self.width * width as f64), r(self.height * height as f64))
    }
}

pub const MAX_MASKS: usize = 8;
/// A menor região aceita (o encoder precisa de um tamanho mínimo).
pub const MIN_REGION_PIXELS: i32 = 128;

/// O que a captura da tela mostra (1.4.0): o cursor ou não, só uma região e as áreas tapadas de preto antes de codificar.
#[derive(Clone, Debug, PartialEq)]
pub struct CaptureArea {
    pub show_cursor: bool,
    pub region: Option<RelativeRect>,
    pub masks: Vec<RelativeRect>,
}

impl Default for CaptureArea {
    fn default() -> Self {
        CaptureArea { show_cursor: true, region: None, masks: Vec::new() }
    }
}

impl CaptureArea {
    /// A região em pixels da origem: dentro dela, com lados pares e pelo menos [`MIN_REGION_PIXELS`]. Sem região (ou
    /// uma que cobre quase tudo), a origem inteira.
    pub fn region_in(&self, source_width: i32, source_height: i32) -> PixelRect {
        let whole = PixelRect::new(0, 0, source_width & !1, source_height & !1);
        let Some(region) = self.region.and_then(|r| r.clean()) else { return whole };
        if source_width < MIN_REGION_PIXELS || source_height < MIN_REGION_PIXELS {
            return whole;
        }
        let pixels = region.to_pixels(source_width, source_height);
        let width = pixels.width.clamp(MIN_REGION_PIXELS, source_width) & !1;
        let height = pixels.height.clamp(MIN_REGION_PIXELS, source_height) & !1;
        let x = pixels.x.clamp(0, source_width - width);
        let y = pixels.y.clamp(0, source_height - height);
        let result = PixelRect::new(x, y, width, height);
        if result.width >= whole.width - 2 && result.height >= whole.height - 2 { whole } else { result }
    }

    /// As áreas tapadas, em pixels da imagem que sai (depois do corte da região), cortadas nas bordas.
    pub fn masks_in(&self, source_width: i32, source_height: i32) -> Vec<PixelRect> {
        if self.masks.is_empty() {
            return Vec::new();
        }
        let region = self.region_in(source_width, source_height);
        let mut result = Vec::new();
        for mask in self.masks.iter().take(MAX_MASKS) {
            let Some(clean) = mask.clean() else { continue };
            let pixels = clean.to_pixels(source_width, source_height);
            let left = pixels.x.max(region.x) - region.x;
            let top = pixels.y.max(region.y) - region.y;
            let right = pixels.right().min(region.right()) - region.x;
            let bottom = pixels.bottom().min(region.bottom()) - region.y;
            if right - left >= 2 && bottom - top >= 2 {
                result.push(PixelRect::new(left, top, right - left, bottom - top));
            }
        }
        result
    }

    /// Em palavras, para a tela Transmissão.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(region) = self.region.and_then(|r| r.clean()) {
            parts.push(format!("região de {} × {} da tela", fmt::percent(region.width, 0), fmt::percent(region.height, 0)));
        }
        match self.masks.len() {
            0 => {}
            1 => parts.push("1 área tapada".to_string()),
            n => parts.push(format!("{n} áreas tapadas")),
        }
        if !self.show_cursor {
            parts.push("sem o cursor".to_string());
        }
        if parts.is_empty() { "Tela inteira, com o cursor.".to_string() } else { format!("{}.", parts.join(", ")) }
    }
}

// ───────────────────────── grade ─────────────────────────

const VIDEO_RATIO: f64 = 16.0 / 9.0;

/// Quantas colunas e linhas usar para `count` células: a que deixa cada célula maior para um vídeo 16:9.
pub fn grid_shape(count: i32, width: i32, height: i32) -> (i32, i32) {
    if count <= 1 {
        return (1, 1);
    }
    let mut best_columns = 1;
    let mut best_score = -1.0;
    for columns in 1..=count {
        let rows = (count + columns - 1) / columns;
        let cell_width = width as f64 / columns as f64;
        let cell_height = height as f64 / rows as f64;
        let fit_width = fmt::min(cell_width, cell_height * VIDEO_RATIO);
        let score = fit_width * (fit_width / VIDEO_RATIO);
        if score > best_score + 1e-6 {
            best_score = score;
            best_columns = columns;
        }
    }
    (best_columns, (count + best_columns - 1) / best_columns)
}

/// As células (em pixels, dentro de 0,0 até largura × altura) para `count` janelas; a última linha fica centralizada.
pub fn grid_cells(count: i32, width: i32, height: i32) -> Vec<PixelRect> {
    if count <= 0 || width <= 0 || height <= 0 {
        return Vec::new();
    }
    let (columns, rows) = grid_shape(count, width, height);
    let mut result = Vec::with_capacity(count as usize);
    for row in 0..rows {
        let in_row = columns.min(count - row * columns);
        let y0 = height * row / rows;
        let y1 = height * (row + 1) / rows;
        let cell_width = width / columns;
        let offset = (width - cell_width * in_row) / 2;
        for column in 0..in_row {
            result.push(PixelRect::new(offset + cell_width * column, y0, cell_width, y1 - y0));
        }
    }
    result
}

/// (1.7.6) Os quadros da chamada: retângulos 16:9 do maior tamanho que cabe, com `gap` entre eles, o bloco centralizado.
pub fn fit_cells(count: i32, width: i32, height: i32, gap: i32) -> Vec<PixelRect> {
    if count <= 0 || width <= 0 || height <= 0 {
        return Vec::new();
    }
    let gap = gap.max(0);
    let mut best_columns = 1;
    let mut best_width = -1.0;
    for columns in 1..=count {
        let rows = (count + columns - 1) / columns;
        let by_width = (width - gap * (columns - 1)) as f64 / columns as f64;
        let by_height = (height - gap * (rows - 1)) as f64 / rows as f64 * VIDEO_RATIO;
        let fit = fmt::min(by_width, by_height);
        if fit > best_width + 1e-6 {
            best_width = fit;
            best_columns = columns;
        }
    }
    let tile_width = fmt::to_int(best_width.floor()).max(1);
    let tile_height = fmt::to_int((tile_width as f64 / VIDEO_RATIO).floor()).max(1);
    let total_rows = (count + best_columns - 1) / best_columns;
    let block_height = total_rows * tile_height + gap * (total_rows - 1);
    let top = ((height - block_height) / 2).max(0);
    let mut result = Vec::with_capacity(count as usize);
    for row in 0..total_rows {
        let in_row = best_columns.min(count - row * best_columns);
        let row_width = in_row * tile_width + gap * (in_row - 1);
        let left = ((width - row_width) / 2).max(0);
        for column in 0..in_row {
            result.push(PixelRect::new(left + column * (tile_width + gap), top + row * (tile_height + gap), tile_width, tile_height));
        }
    }
    result
}

// ───────────────────────── quadrinho da câmera ─────────────────────────

pub const PIP_MIN_FRACTION: f64 = 0.08;
pub const PIP_MAX_FRACTION: f64 = 0.8;
pub const PIP_MIN_WIDTH: f64 = 140.0;
pub const PIP_GAP: f64 = 24.0;
pub const PIP_BOTTOM_GAP: f64 = 96.0;

/// (1.7.5) A largura do quadrinho: a escolhida (fração do player) ou uns 22% (entre 200 e 440), cabendo no player.
pub fn pip_width(area_width: f64, area_height: f64, aspect: f64, fraction: f64) -> f64 {
    if area_width <= 0.0 || area_height <= 0.0 {
        return PIP_MIN_WIDTH;
    }
    let aspect = fmt::clamp(if aspect.is_finite() { aspect } else { 9.0 / 16.0 }, 0.4, 1.4);
    let width = if fraction > 0.0 { area_width * fraction } else { fmt::clamp(area_width * 0.22, 200.0, 440.0) };
    let max = fmt::min(area_width * PIP_MAX_FRACTION, area_height * PIP_MAX_FRACTION / aspect);
    fmt::round(fmt::clamp(width, fmt::min(PIP_MIN_WIDTH, max), max))
}

/// A largura como fração do player (o que fica guardado).
pub fn pip_fraction_of(width: f64, area_width: f64) -> f64 {
    if area_width <= 0.0 { 0.0 } else { fmt::clamp(width / area_width, PIP_MIN_FRACTION, PIP_MAX_FRACTION) }
}

/// O canto de cima à esquerda do quadrinho. Sem posição escolhida (`fx` ou `fy` negativo), vale o canto: 0 em cima à
/// direita, 1 embaixo à direita, 2 embaixo à esquerda.
pub fn pip_place(area_width: f64, area_height: f64, width: f64, height: f64, fx: f64, fy: f64, corner: i32) -> (f64, f64) {
    let free_x = fmt::max(0.0, area_width - width);
    let free_y = fmt::max(0.0, area_height - height);
    let (x, y) = if fx < 0.0 || fy < 0.0 || !fx.is_finite() || !fy.is_finite() {
        match corner {
            1 => (area_width - width - PIP_GAP, area_height - height - PIP_BOTTOM_GAP),
            2 => (PIP_GAP, area_height - height - PIP_BOTTOM_GAP),
            _ => (area_width - width - PIP_GAP, PIP_GAP),
        }
    } else {
        (fx * free_x, fy * free_y)
    };
    (fmt::round(fmt::clamp(x, 0.0, free_x)), fmt::round(fmt::clamp(y, 0.0, free_y)))
}

/// De volta: a posição como fração do espaço livre, presa entre 0 e 1.
pub fn pip_fractions(area_width: f64, area_height: f64, width: f64, height: f64, x: f64, y: f64) -> (f64, f64) {
    let free_x = area_width - width;
    let free_y = area_height - height;
    (
        if free_x <= 0.0 { 0.0 } else { fmt::clamp(x / free_x, 0.0, 1.0) },
        if free_y <= 0.0 { 0.0 } else { fmt::clamp(y / free_y, 0.0, 1.0) },
    )
}
