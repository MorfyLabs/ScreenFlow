//! Nomes de arquivos que chegam pelo chat. Porta de `Files/FileNames.cs`: o nome vem de outro PC, então fica só o nome
//! (sem pasta, sem "..", sem caracteres que o Windows não aceita, sem nomes reservados como CON e sem os invisíveis que
//! escondem a extensão de verdade, como em "foto\u{202E}gpj.exe").

use crate::text;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ChatFileKind {
    #[default]
    File = 0,
    Image = 1,
    Video = 2,
    Audio = 3,
}

impl ChatFileKind {
    pub fn from_byte(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::File),
            1 => Some(Self::Image),
            2 => Some(Self::Video),
            3 => Some(Self::Audio),
            _ => None,
        }
    }
}

pub const MAX_NAME_LENGTH: usize = 120;
pub const FALLBACK: &str = "arquivo";

const INVALID: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

const RESERVED: [&str; 32] = [
    "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM0", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "COM¹",
    "COM²", "COM³", "LPT0", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9", "LPT¹", "LPT²", "LPT³",
];

const DANGEROUS: &[&str] = &[
    ".exe", ".com", ".bat", ".cmd", ".scr", ".pif", ".msi", ".msp", ".mst", ".msc", ".cpl", ".dll", ".sys", ".drv", ".ocx", ".ps1", ".ps2",
    ".psm1", ".psd1", ".ps1xml", ".psc1", ".vbs", ".vbe", ".vb", ".js", ".jse", ".wsf", ".wsh", ".ws", ".wsc", ".hta", ".sct", ".jar", ".lnk",
    ".url", ".scf", ".reg", ".inf", ".chm", ".application", ".appref-ms", ".gadget", ".appx", ".appxbundle", ".msix", ".msixbundle", ".iso",
    ".img", ".vhd", ".vhdx", ".docm", ".dotm", ".xlsm", ".xltm", ".xlam", ".xll", ".pptm", ".potm", ".ppam", ".ppsm", ".sldm", ".xla",
    ".xlm", ".ppa", ".mdb", ".mde", ".accdb", ".accde", ".accda", ".ade", ".adp", ".one", ".onepkg", ".search-ms", ".searchconnector-ms",
    ".library-ms", ".settingcontent-ms", ".diagcab", ".theme", ".themepack", ".deskthemepack", ".rdp", ".website", ".mht", ".mhtml", ".xbap",
    ".jnlp", ".wsb", ".vsto", ".msh", ".msh1", ".msh2", ".mshxml", ".msh1xml", ".msh2xml", ".py", ".pyw", ".pyz", ".pyc", ".mof", ".job",
];

const IMAGES: &[&str] = &[".png", ".jpg", ".jpeg", ".jfif", ".gif", ".bmp", ".webp", ".tif", ".tiff", ".ico"];
const VIDEOS: &[&str] = &[".mp4", ".m4v", ".mov", ".avi", ".wmv", ".mkv", ".webm", ".mpg", ".mpeg", ".3gp", ".ts", ".flv"];
const AUDIOS: &[&str] = &[".mp3", ".wav", ".ogg", ".opus", ".m4a", ".aac", ".flac", ".wma"];

/// Marcas de direção, espaços de largura zero e o BOM.
fn is_invisible(c: char) -> bool {
    matches!(c as u32, 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x2069 | 0xFEFF | 0x061C | 0x180E)
}

/// `Path.GetExtension`: do último ponto em diante; vazio sem ponto ou com o ponto no fim.
pub fn path_extension(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i + 1 < name.len() => &name[i..],
        _ => "",
    }
}

/// Só o nome do arquivo, seguro para gravar no Windows. Nunca vazio.
pub fn clean(name: Option<&str>) -> String {
    let Some(name) = name.filter(|n| !text::is_null_or_white_space(Some(n))) else { return FALLBACK.into() };
    let replaced = name.replace('\\', "/");
    let last = replaced.split('/').rfind(|p| !p.is_empty()).unwrap_or("");
    let mut builder = String::with_capacity(last.len());
    for c in last.chars() {
        if c.is_control() || is_invisible(c) || c == '\u{FFFD}' {
            continue;
        }
        if INVALID.contains(&c) {
            builder.push('_');
        } else {
            builder.push(c);
        }
    }
    let mut clean = text::trim(&builder).trim_end_matches(['.', ' ']).to_string();
    if clean.is_empty() || clean.chars().all(|c| c == '.') {
        return FALLBACK.into();
    }
    let stem = clean.split('.').next().unwrap_or("").trim_end_matches(' ');
    if RESERVED.iter().any(|r| text::upper_invariant(r) == text::upper_invariant(stem)) {
        clean = format!("_{clean}");
    }
    if text::utf16_len(&clean) > MAX_NAME_LENGTH {
        let mut extension = path_extension(&clean).to_string();
        if text::utf16_len(&extension) > 16 {
            extension.clear();
        }
        let stem = &clean[..clean.len() - extension.len()];
        let room = MAX_NAME_LENGTH - text::utf16_len(&extension);
        clean = format!("{}{extension}", text::truncate(stem, room).trim_end_matches(['.', ' ']));
    }
    if clean.is_empty() { FALLBACK.into() } else { clean }
}

/// A extensão de verdade (a última), em minúsculas, com o ponto (".zip"). Vazia sem extensão.
pub fn extension(name: &str) -> String {
    text::lower_invariant(path_extension(&clean(Some(name))))
}

/// Roda um programa (ou tem macros) ao abrir.
pub fn is_dangerous(name: &str) -> bool {
    DANGEROUS.contains(&extension(name).as_str())
}

pub fn kind_of(name: &str) -> ChatFileKind {
    let extension = extension(name);
    let e = extension.as_str();
    if IMAGES.contains(&e) {
        ChatFileKind::Image
    } else if VIDEOS.contains(&e) {
        ChatFileKind::Video
    } else if AUDIOS.contains(&e) {
        ChatFileKind::Audio
    } else {
        ChatFileKind::File
    }
}

/// Um número formatado como o .NET formata com "0", "0.0" ou "0.00" no português do Brasil: o valor com 15 dígitos
/// significativos, arredondado com o meio para longe do zero, e vírgula no lugar do ponto.
pub fn format_decimal(value: f64, decimals: usize) -> String {
    let scientific = format!("{:.14e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    let digits: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
    // Os dígitos são d0.d1d2... × 10^exponent; ficam os que vão até `decimals` casas.
    let keep = exponent + 1 + decimals as i32;
    let mut kept: Vec<u8> = if keep <= 0 { Vec::new() } else { digits.iter().take(keep as usize).copied().collect() };
    while kept.len() < keep.max(0) as usize {
        kept.push(0);
    }
    let round_up = keep >= 0 && digits.get(keep as usize).is_some_and(|&d| d >= 5);
    let mut integer_digits = exponent + 1;
    if round_up {
        let mut i = kept.len();
        loop {
            if i == 0 {
                kept.insert(0, 1);
                integer_digits += 1;
                break;
            }
            i -= 1;
            if kept[i] == 9 {
                kept[i] = 0;
            } else {
                kept[i] += 1;
                break;
            }
        }
    }
    let total_integer = integer_digits.max(0) as usize;
    let mut all: Vec<u8> = vec![0; (decimals + total_integer).saturating_sub(kept.len())];
    all.extend(kept);
    let split = all.len() - decimals;
    let integer: String = all[..split].iter().map(|d| (d + b'0') as char).collect();
    let integer = integer.trim_start_matches('0');
    let integer = if integer.is_empty() { "0" } else { integer };
    let fraction: String = all[split..].iter().map(|d| (d + b'0') as char).collect();
    let negative = value < 0.0 && all.iter().any(|&d| d != 0);
    let sign = if negative { "-" } else { "" };
    if decimals == 0 { format!("{sign}{integer}") } else { format!("{sign}{integer},{fraction}") }
}

/// "820 bytes", "12 KB", "1,4 MB", "2,35 GB".
pub fn size_text(bytes: i64) -> String {
    if bytes < 1024 {
        return if bytes == 1 { "1 byte".into() } else { format!("{bytes} bytes") };
    }
    if bytes < 1024 * 1024 {
        return format!("{} KB", format_decimal(bytes as f64 / 1024.0, 0));
    }
    if bytes < 1024 * 1024 * 1024 {
        let decimals = if bytes < 100 * 1024 * 1024 { 1 } else { 0 };
        return format!("{} MB", format_decimal(bytes as f64 / (1024.0 * 1024.0), decimals));
    }
    format!("{} GB", format_decimal(bytes as f64 / (1024.0 * 1024.0 * 1024.0), 2))
}

/// "3,2 MB/s".
pub fn speed_text(bytes_per_second: f64) -> String {
    format!("{}/s", size_text(bytes_per_second.max(0.0) as i64))
}

/// Um nome que ainda não existe na pasta: "foto.png", "foto (1).png", "foto (2).png"...
pub fn unique(folder: &std::path::Path, name: &str) -> std::path::PathBuf {
    let clean = clean(Some(name));
    let path = folder.join(&clean);
    if !path.exists() {
        return path;
    }
    let extension = path_extension(&clean);
    let stem = &clean[..clean.len() - extension.len()];
    for i in 1..1000 {
        let path = folder.join(format!("{stem} ({i}){extension}"));
        if !path.exists() {
            return path;
        }
    }
    folder.join(format!("{stem} ({}){extension}", uuid::Uuid::new_v4().simple()))
}
