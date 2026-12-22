//! (1.5.0) O contêiner do WebP (RIFF) sem decodificar as imagens: se é animado, o tamanho, as repetições e, num animado,
//! cada quadro como um WebP estático. As figurinhas do WhatsApp são WebP animados assim. Porta de `Media/WebPFile.cs`.

pub const MAX_FRAMES: usize = 2000;
pub const MAX_SIDE: i32 = 16383;

/// Um quadro de um WebP animado: onde fica, quanto tempo, como mistura e sai, e a imagem como um WebP sozinho.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebPFrame {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub duration_ms: i32,
    pub blend: bool,
    pub dispose_to_background: bool,
    pub image: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebPFile {
    pub is_animated: bool,
    pub width: i32,
    pub height: i32,
    /// Quantas vezes a animação toca (0: sem parar).
    pub loops: i32,
    /// Os quadros (só num animado; num estático, vazia: o arquivo inteiro é a imagem).
    pub frames: Vec<WebPFrame>,
}

/// Começa com "RIFF....WEBP".
pub fn is_webp(data: &[u8]) -> bool {
    data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP"
}

fn u32_le(data: &[u8]) -> u32 {
    u32::from_le_bytes([data[0], data[1], data[2], data[3]])
}

fn u24(data: &[u8]) -> i32 {
    data[0] as i32 | (data[1] as i32) << 8 | (data[2] as i32) << 16
}

fn write_u24(data: &mut [u8], value: i32) {
    data[0] = value as u8;
    data[1] = (value >> 8) as u8;
    data[2] = (value >> 16) as u8;
}

fn padded(length: usize) -> usize {
    length + (length & 1)
}

impl WebPFile {
    /// Lê o contêiner. Nada se não for WebP ou se algo estiver fora do lugar.
    pub fn try_read(data: &[u8]) -> Option<WebPFile> {
        if !is_webp(data) {
            return None;
        }
        let riff_size = u32_le(&data[4..]) as u64;
        let end = (data.len() as u64).min(8 + riff_size) as usize;
        let mut offset = 12;
        let (mut width, mut height, mut loops) = (0, 0, 0);
        let (mut extended, mut animation_flag, mut simple) = (false, false, false);
        let mut frames = Vec::new();
        while offset + 8 <= end {
            let tag = &data[offset..offset + 4];
            let size = u32_le(&data[offset + 4..]) as usize;
            let payload = offset + 8;
            if size > end - payload {
                return None;
            }
            let chunk = &data[payload..payload + size];
            match tag {
                b"VP8X" => {
                    if size < 10 {
                        return None;
                    }
                    extended = true;
                    animation_flag = chunk[0] & 0x02 != 0;
                    width = u24(&chunk[4..]) + 1;
                    height = u24(&chunk[7..]) + 1;
                }
                b"ANIM" => {
                    if size < 6 {
                        return None;
                    }
                    loops = u16::from_le_bytes([chunk[4], chunk[5]]) as i32;
                }
                b"ANMF" => {
                    if size < 16 || frames.len() >= MAX_FRAMES {
                        return None;
                    }
                    frames.push(read_frame(chunk, width, height)?);
                }
                b"VP8 " | b"VP8L" => {
                    simple = true;
                    if !extended && let Some((w, h)) = image_size(tag, chunk) {
                        (width, height) = (w, h);
                    }
                }
                _ => {}
            }
            offset = payload + size + (size & 1);
        }
        if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
            return None;
        }
        if animation_flag {
            if frames.is_empty() {
                return None;
            }
            return Some(WebPFile { is_animated: true, width, height, loops, frames });
        }
        simple.then_some(WebPFile { is_animated: false, width, height, loops: 0, frames: Vec::new() })
    }
}

fn read_frame(chunk: &[u8], canvas_width: i32, canvas_height: i32) -> Option<WebPFrame> {
    let x = u24(chunk) * 2;
    let y = u24(&chunk[3..]) * 2;
    let width = u24(&chunk[6..]) + 1;
    let height = u24(&chunk[9..]) + 1;
    let duration = u24(&chunk[12..]);
    let flags = chunk[15];
    if x + width > canvas_width || y + height > canvas_height {
        return None;
    }
    let mut alpha: &[u8] = &[];
    let mut image: &[u8] = &[];
    let mut lossless = false;
    let mut offset = 16;
    while offset + 8 <= chunk.len() {
        let tag = &chunk[offset..offset + 4];
        let size = u32_le(&chunk[offset + 4..]) as usize;
        if size > chunk.len() - offset - 8 {
            return None;
        }
        let whole = &chunk[offset..offset + 8 + size];
        match tag {
            b"ALPH" => alpha = whole,
            b"VP8 " => image = whole,
            b"VP8L" => {
                image = whole;
                lossless = true;
            }
            _ => {}
        }
        offset += 8 + size + (size & 1);
    }
    if image.is_empty() {
        return None;
    }
    Some(WebPFrame {
        x,
        y,
        width,
        height,
        duration_ms: duration,
        blend: flags & 0x02 == 0,
        dispose_to_background: flags & 0x01 != 0,
        image: standalone(width, height, if lossless { &[] } else { alpha }, image),
    })
}

/// Um WebP estático com a imagem do quadro (com o VP8X quando tem a transparência separada).
fn standalone(width: i32, height: i32, alpha: &[u8], image: &[u8]) -> Vec<u8> {
    let extended = !alpha.is_empty();
    let body = 4 + if extended { 18 + padded(alpha.len()) } else { 0 } + padded(image.len());
    let mut file = vec![0u8; 8 + body];
    file[..4].copy_from_slice(b"RIFF");
    file[4..8].copy_from_slice(&(body as u32).to_le_bytes());
    file[8..12].copy_from_slice(b"WEBP");
    let mut offset = 12;
    if extended {
        file[offset..offset + 4].copy_from_slice(b"VP8X");
        file[offset + 4..offset + 8].copy_from_slice(&10u32.to_le_bytes());
        file[offset + 8] = 0x10;
        write_u24(&mut file[offset + 12..], width - 1);
        write_u24(&mut file[offset + 15..], height - 1);
        offset += 18;
        file[offset..offset + alpha.len()].copy_from_slice(alpha);
        offset += padded(alpha.len());
    }
    file[offset..offset + image.len()].copy_from_slice(image);
    file
}

fn image_size(tag: &[u8], chunk: &[u8]) -> Option<(i32, i32)> {
    if tag == b"VP8 " && chunk.len() >= 10 && chunk[3] == 0x9D && chunk[4] == 0x01 && chunk[5] == 0x2A {
        let w = u16::from_le_bytes([chunk[6], chunk[7]]) as i32 & 0x3FFF;
        let h = u16::from_le_bytes([chunk[8], chunk[9]]) as i32 & 0x3FFF;
        return Some((w, h));
    }
    if tag == b"VP8L" && chunk.len() >= 5 && chunk[0] == 0x2F {
        let bits = u32_le(&chunk[1..]);
        return Some(((bits & 0x3FFF) as i32 + 1, ((bits >> 14) & 0x3FFF) as i32 + 1));
    }
    None
}
