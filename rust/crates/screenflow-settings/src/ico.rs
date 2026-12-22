//! Um arquivo .ico com imagens PNG dentro (`IcoFile.cs`, 1.7.3; o formato que o Windows aceita desde o Vista). Serve
//! para o ícone do ScreenFlow fixado na barra de tarefas ficar na cor do tema.

const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

/// As imagens não servem para um .ico (o C# lança `ArgumentException`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadIcon(pub &'static str);

/// Monta o .ico: cada tamanho (1 a 256 pixels, sem repetir) e o PNG dele.
pub fn build(images: &[(i32, &[u8])]) -> Result<Vec<u8>, BadIcon> {
    if images.is_empty() || images.len() > 16 {
        return Err(BadIcon("O .ico precisa de 1 a 16 imagens."));
    }
    if images.iter().any(|(size, _)| !(1..=256).contains(size)) {
        return Err(BadIcon("Cada imagem do .ico tem de 1 a 256 pixels."));
    }
    let mut sizes: Vec<i32> = images.iter().map(|(s, _)| *s).collect();
    sizes.sort_unstable();
    sizes.dedup();
    if sizes.len() != images.len() {
        return Err(BadIcon("Tamanhos repetidos no .ico."));
    }
    if images.iter().any(|(_, png)| !png.starts_with(&PNG_SIGNATURE)) {
        return Err(BadIcon("Cada imagem do .ico precisa ser um PNG."));
    }
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // reservado
    out.extend_from_slice(&1u16.to_le_bytes()); // 1 = ícone
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as i32;
    for (size, png) in images {
        let side = if *size >= 256 { 0 } else { *size as u8 }; // 0 quer dizer 256
        out.extend_from_slice(&[side, side, 0, 0]); // sem paleta
        out.extend_from_slice(&1u16.to_le_bytes()); // planos
        out.extend_from_slice(&32u16.to_le_bytes()); // bits por pixel
        out.extend_from_slice(&(png.len() as i32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as i32;
    }
    for (_, png) in images {
        out.extend_from_slice(png);
    }
    Ok(out)
}

/// O nome do arquivo para uma cor ("screenflow-22c55e.ico"): cor nova, arquivo novo (o Windows guarda ícones por
/// caminho).
pub fn name_for(r: u8, g: u8, b: u8) -> String {
    format!("screenflow-{r:02x}{g:02x}{b:02x}.ico")
}
