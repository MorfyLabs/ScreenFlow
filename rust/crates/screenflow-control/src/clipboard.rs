//! (2.1.2) Colar no PC controlado o que foi copiado no PC de quem controla: texto, imagem ou arquivos, em pedaços pelo
//! canal do controle. Sem o Windows: quem controla junta o que copiou num bloco, e quem transmite remonta e confere.

/// O máximo de um colar (arquivos somados).
pub const MAX_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_FILES: usize = 500;
const HEADER: usize = 9;
const FIRST: u8 = 1;
const LAST: u8 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clip {
    Text(String),
    /// Uma imagem em PNG.
    Png(Vec<u8>),
    /// Caminho relativo (com `/`, pastas incluídas) e conteúdo.
    Files(Vec<(String, Vec<u8>)>),
}

/// Um nome de arquivo ou pasta que o Windows aceita e que não sai da pasta.
pub fn safe_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).take(120).collect();
    let clean = clean.trim_end_matches(['.', ' ']);
    let stem = clean.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    if clean.is_empty() || device { format!("_{clean}") } else { clean.to_owned() }
}

pub fn safe_path(path: &str) -> String {
    path.split(['/', '\\']).filter(|part| !matches!(*part, "" | "." | "..")).map(safe_name).collect::<Vec<_>>().join("/")
}

impl Clip {
    pub fn size(&self) -> usize {
        match self {
            Clip::Text(text) => text.len(),
            Clip::Png(data) => data.len(),
            Clip::Files(files) => files.iter().map(|(name, data)| name.len() + data.len()).sum(),
        }
    }

    pub fn encode(&self) -> Option<Vec<u8>> {
        if self.size() > MAX_BYTES {
            return None;
        }
        let mut out = Vec::with_capacity(self.size() + 16);
        match self {
            Clip::Text(text) => {
                out.push(1);
                out.extend_from_slice(text.as_bytes());
            }
            Clip::Png(data) => {
                out.push(2);
                out.extend_from_slice(data);
            }
            Clip::Files(files) => {
                if files.is_empty() || files.len() > MAX_FILES {
                    return None;
                }
                out.push(3);
                for (name, data) in files {
                    out.extend_from_slice(&u16::try_from(name.len()).ok()?.to_be_bytes());
                    out.extend_from_slice(name.as_bytes());
                    out.extend_from_slice(&u32::try_from(data.len()).ok()?.to_be_bytes());
                    out.extend_from_slice(data);
                }
            }
        }
        Some(out)
    }

    pub fn decode(blob: &[u8]) -> Option<Clip> {
        let (&kind, mut rest) = blob.split_first()?;
        match kind {
            1 => String::from_utf8(rest.to_vec()).ok().map(Clip::Text),
            2 => Some(Clip::Png(rest.to_vec())),
            3 => {
                let mut files = Vec::new();
                while !rest.is_empty() {
                    let (length, after) = rest.split_first_chunk::<2>()?;
                    let (name, after) = after.split_at_checked(usize::from(u16::from_be_bytes(*length)))?;
                    let (size, after) = after.split_first_chunk::<4>()?;
                    let (data, after) = after.split_at_checked(u32::from_be_bytes(*size) as usize)?;
                    let name = safe_path(std::str::from_utf8(name).ok()?);
                    if name.is_empty() || files.len() >= MAX_FILES {
                        return None;
                    }
                    files.push((name, data.to_vec()));
                    rest = after;
                }
                (!files.is_empty()).then_some(Clip::Files(files))
            }
            _ => None,
        }
    }
}

/// O bloco em pedaços de no máximo `size` bytes de conteúdo.
pub fn chunks(id: u32, blob: &[u8], size: usize) -> impl Iterator<Item = Vec<u8>> + '_ {
    let count = blob.len().div_ceil(size.max(1));
    blob.chunks(size.max(1)).enumerate().map(move |(index, part)| {
        let flags = if index == 0 { FIRST } else { 0 } | if index + 1 == count { LAST } else { 0 };
        let mut out = Vec::with_capacity(HEADER + part.len());
        out.extend_from_slice(&id.to_be_bytes());
        out.push(flags);
        out.extend_from_slice(&(blob.len() as u32).to_be_bytes());
        out.extend_from_slice(part);
        out
    })
}

/// Remonta os pedaços de uma pessoa; um pedaço fora de ordem ou grande demais joga tudo fora.
#[derive(Default)]
pub struct Assembler {
    current: Option<(u32, usize, Vec<u8>)>,
}

impl Assembler {
    pub fn push(&mut self, chunk: &[u8]) -> Option<Clip> {
        if chunk.len() < HEADER {
            self.current = None;
            return None;
        }
        let id = u32::from_be_bytes(chunk[..4].try_into().ok()?);
        let flags = chunk[4];
        let total = u32::from_be_bytes(chunk[5..9].try_into().ok()?) as usize;
        if flags & FIRST != 0 {
            // A memória cresce com o que chega, não com o tamanho anunciado.
            self.current = (total <= MAX_BYTES + MAX_FILES * 300).then(|| (id, total, Vec::new()));
        }
        let (current, expected, data) = self.current.as_mut()?;
        if *current != id || data.len() + chunk.len() - HEADER > *expected {
            self.current = None;
            return None;
        }
        data.extend_from_slice(&chunk[HEADER..]);
        if flags & LAST == 0 {
            return None;
        }
        let (_, expected, data) = self.current.take()?;
        (data.len() == expected).then(|| Clip::decode(&data)).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_arrives_whole_in_pieces() {
        let clip = Clip::Files(vec![("pasta/a.txt".into(), vec![7; 10_000]), ("b.bin".into(), Vec::new())]);
        let blob = clip.encode().unwrap();
        let mut assembler = Assembler::default();
        let parts: Vec<_> = chunks(9, &blob, 3000).collect();
        assert!(parts.len() > 3);
        let (last, first) = parts.split_last().unwrap();
        assert!(first.iter().all(|p| assembler.push(p).is_none()));
        assert_eq!(assembler.push(last), Some(clip));
        // Fora de ordem (sem o primeiro): nada.
        assert!(parts[1..].iter().all(|p| assembler.push(p).is_none()));
    }

    #[test]
    fn names_never_leave_the_folder() {
        assert_eq!(safe_path("../..\\windows/./a:b.txt. "), "windows/a_b.txt");
        assert_eq!(safe_name("con.txt"), "_con.txt");
        assert_eq!(safe_name("COM1"), "_COM1");
        assert_eq!(safe_path(".."), "");
    }
}
