//! Fotos do perfil e imagens do chat (`ImageTools.cs`). Quem manda: abre o arquivo escolhido (ou a imagem colada), vira
//! conforme a câmera, diminui e grava em JPEG, o que também tira a localização e os outros dados da foto. Quem recebe: só
//! abre JPEG e PNG, e confere o tamanho antes de abrir. Fotos guarda qual é a foto de cada pessoa, para ela aparecer mesmo
//! com a pessoa fora da sala.

use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Rgb, RgbImage, RgbaImage};
use screenflow_room::blob::{MAX_AVATAR_BYTES, MAX_IMAGE_BYTES, MAX_IMAGE_SIDE};
use screenflow_room::log;
use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const AVATAR_SIDE: u32 = 192;
pub const CHAT_MAX_SIDE: u32 = 1920;
/// As imagens do chat ficam em torno disto, para passar rápido mesmo por um caminho lento.
const CHAT_TARGET_BYTES: usize = 600 * 1024;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_LOCAL_SIDE: u32 = 20_000;
/// Mais pixels que isto, vindo da rede, nem abre: um PNG de uma cor só cabe em poucos KB e viraria centenas de MB.
const MAX_DECODE_PIXELS: u64 = 24_000_000;
/// Pessoas cuja foto é lembrada.
const MAX_FACES: usize = 512;
/// Dias que a foto de quem não aparece fica guardada.
const FACE_DAYS: u64 = 30;

/// Hoje, em dias desde 1970.
pub fn today() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400)
}

/// O que o seletor de arquivos mostra.
pub const PATTERNS: &str = "*.jpg;*.jpeg;*.jfif;*.png;*.bmp;*.gif;*.webp;*.tif;*.tiff";

pub fn looks_like_image(path: &Path) -> bool {
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    PATTERNS.split(';').any(|pattern| pattern[2..] == extension)
}

/// Abre uma imagem que veio da rede: só JPEG ou PNG, de tamanho razoável. `side`: diminui para caber nisto.
pub fn decode(data: &[u8], side: u32) -> Option<RgbaImage> {
    let format = image::guess_format(data).ok().filter(|f| matches!(f, ImageFormat::Jpeg | ImageFormat::Png))?;
    let (width, height) = ImageReader::with_format(Cursor::new(data), format).into_dimensions().ok()?;
    let max = MAX_IMAGE_SIDE as u32;
    if width == 0 || height == 0 || width > max || height > max || u64::from(width) * u64::from(height) > MAX_DECODE_PIXELS {
        return None;
    }
    let image = image::load_from_memory_with_format(data, format).ok()?;
    let image = if side > 0 && width.max(height) > side { image.thumbnail(side, side) } else { image };
    Some(image.into_rgba8())
}

/// Abre um arquivo de imagem deste PC, já virado conforme a câmera. Erros explicados em português.
pub fn load_file(path: &Path) -> Result<DynamicImage, String> {
    let info = std::fs::metadata(path).map_err(|_| "O arquivo não existe mais.")?;
    if info.len() == 0 {
        return Err("O arquivo está vazio.".into());
    }
    if info.len() > MAX_FILE_BYTES {
        return Err("A imagem é grande demais (mais de 64 MB).".into());
    }
    load(&std::fs::read(path).map_err(|error| format!("O arquivo não abriu: {error}"))?)
}

pub fn load(data: &[u8]) -> Result<DynamicImage, String> {
    let unknown = |_| "O arquivo não é uma imagem que o ScreenFlow consegue abrir.".to_owned();
    let mut decoder = ImageReader::new(Cursor::new(data)).with_guessed_format().map_err(|_| "O arquivo não abriu.")?.into_decoder().map_err(unknown)?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || width > MAX_LOCAL_SIDE || height > MAX_LOCAL_SIDE {
        return Err("A imagem tem um tamanho que o ScreenFlow não abre.".into());
    }
    let orientation = decoder.orientation().ok();
    let mut image = DynamicImage::from_decoder(decoder).map_err(|_| "A imagem está estragada ou num formato que o ScreenFlow não abre.")?;
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    Ok(image)
}

/// A foto do perfil: o quadrado do meio (um pouco para cima nas fotos em pé), em JPEG de até 96 KB.
pub fn make_avatar(source: &DynamicImage) -> Result<Vec<u8>, String> {
    let (width, height) = (source.width(), source.height());
    let side = width.min(height);
    // O rosto costuma ficar no terço de cima.
    let crop = source.crop_imm((width - side) / 2, (height - side) / 3, side, side);
    let square = render(&crop, AVATAR_SIDE, AVATAR_SIDE);
    for quality in [90, 82, 72, 60] {
        let data = jpeg(&square, quality)?;
        if data.len() <= MAX_AVATAR_BYTES as usize {
            return Ok(data);
        }
    }
    jpeg(&render(&crop, 128, 128), 60)
}

/// Um emoji de servidor: um PNG quadrado com transparência, a imagem inteira no meio.
pub fn make_emoji(source: &DynamicImage) -> Result<Vec<u8>, String> {
    for side in [96u32, 72, 56, 40] {
        let scale = (f64::from(side) / f64::from(source.width())).min(f64::from(side) / f64::from(source.height()));
        let size = |value: u32| ((f64::from(value) * scale).round() as u32).max(1);
        let small = imageops::resize(&source.to_rgba8(), size(source.width()), size(source.height()), FilterType::CatmullRom);
        let mut square = RgbaImage::new(side, side);
        imageops::overlay(&mut square, &small, i64::from(side - small.width()) / 2, i64::from(side - small.height()) / 2);
        let mut data = Vec::new();
        square.write_to(&mut Cursor::new(&mut data), ImageFormat::Png).map_err(|_| "Não deu para usar essa imagem como emoji.")?;
        if data.len() <= screenflow_room::governance::MAX_EMOJI_BYTES as usize {
            return Ok(data);
        }
    }
    Err("Não deu para deixar a imagem pequena o bastante para ser um emoji.".into())
}

/// Uma imagem pronta para mandar pela sala.
#[derive(Clone)]
pub struct Prepared {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Uma imagem do chat: diminui a qualidade e depois o tamanho até caber.
pub fn make_chat_image(source: &DynamicImage) -> Result<Prepared, String> {
    let mut scale = (f64::from(CHAT_MAX_SIDE) / f64::from(source.width().max(source.height()))).min(1.0);
    let mut smallest: Option<Prepared> = None;
    for _ in 0..4 {
        let size = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
        let (width, height) = (size(source.width()), size(source.height()));
        let picture = render(source, width, height);
        for quality in [88, 80, 70] {
            let data = jpeg(&picture, quality)?;
            let fits = data.len() <= CHAT_TARGET_BYTES;
            if fits || smallest.as_ref().is_none_or(|s| data.len() < s.data.len()) {
                smallest = Some(Prepared { data, width, height });
            }
            if fits {
                return smallest.ok_or_else(String::new);
            }
        }
        scale *= 0.75;
    }
    smallest.filter(|s| s.data.len() <= MAX_IMAGE_BYTES as usize).ok_or_else(|| "Não deu para deixar a imagem pequena o bastante para mandar.".into())
}

/// No tamanho pedido, sobre fundo branco (o JPEG não tem transparência).
fn render(source: &DynamicImage, width: u32, height: u32) -> RgbImage {
    let resized = if (source.width(), source.height()) == (width, height) {
        source.to_rgba8()
    } else {
        imageops::resize(&source.to_rgba8(), width, height, FilterType::CatmullRom)
    };
    RgbImage::from_fn(width, height, |x, y| {
        let pixel = resized.get_pixel(x, y).0;
        let alpha = u32::from(pixel[3]);
        Rgb([0, 1, 2].map(|i| ((u32::from(pixel[i]) * alpha + 255 * (255 - alpha)) / 255) as u8))
    })
}

/// A capa de uma música em JPEG de até 160 px de largura, para mandar a quem assiste.
pub fn cover(data: &[u8]) -> Option<Vec<u8>> {
    const WIDTH: u32 = 160;
    let source = load(data).ok()?;
    let width = source.width().min(WIDTH);
    let height = (u64::from(source.height()) * u64::from(width) / u64::from(source.width().max(1))).clamp(1, 640) as u32;
    jpeg(&render(&source, width, height), 82).ok()
}

fn jpeg(image: &RgbImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, quality).encode_image(image).map_err(|error| format!("A imagem não ficou pronta: {error}"))?;
    Ok(data)
}

/// Qual é a foto de cada pessoa que este PC já viu (`fotos.txt`, uma por linha: a pessoa e o arquivo).
pub struct Faces {
    path: PathBuf,
    known: HashMap<Uuid, String>,
    /// O último dia (desde 1970) em que cada uma apareceu.
    seen: HashMap<Uuid, u64>,
}

impl Faces {
    pub fn open(path: PathBuf) -> Self {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let known = text.lines().filter_map(|line| line.split_once(' ')).filter_map(|(id, photo)| Some((Uuid::parse_str(id).ok()?, photo.to_owned()))).take(MAX_FACES).collect();
        let dates = std::fs::read_to_string(path.with_file_name("fotos-vistas.txt")).unwrap_or_default();
        let seen = dates.lines().filter_map(|line| line.split_once(' ')).filter_map(|(id, day)| Some((Uuid::parse_str(id).ok()?, day.parse().ok()?))).collect();
        Self { path, known, seen }
    }

    /// Esquece a foto de quem não aparece há mais de [`FACE_DAYS`] dias. Devolve os arquivos que sobraram sem dono.
    pub fn expire(&mut self, today: u64) -> Vec<String> {
        let old: Vec<Uuid> = self.known.keys().copied().filter(|id| today.saturating_sub(*self.seen.entry(*id).or_insert(today)) > FACE_DAYS).collect();
        let gone: Vec<String> = old.iter().filter_map(|id| self.known.remove(id)).collect();
        self.seen.retain(|id, _| self.known.contains_key(id));
        self.save();
        gone.into_iter().filter(|photo| !self.known.values().any(|kept| kept == photo)).collect()
    }

    /// A pessoa apareceu hoje. Devolve se o dia guardado mudou.
    pub fn saw(&mut self, person: Uuid, today: u64) -> bool {
        self.known.contains_key(&person) && self.seen.insert(person, today) != Some(today)
    }

    pub fn iter(&self) -> impl Iterator<Item = (Uuid, &str)> {
        self.known.iter().map(|(id, photo)| (*id, photo.as_str()))
    }

    /// O que a pessoa mostra agora (nada: tirou a foto). Devolve se mudou.
    pub fn remember(&mut self, person: Uuid, photo: Option<&str>) -> bool {
        if self.known.get(&person).map(String::as_str) == photo {
            return false;
        }
        match photo {
            Some(photo) if self.known.len() < MAX_FACES || self.known.contains_key(&person) => {
                self.known.insert(person, photo.to_owned());
            }
            Some(_) => return false,
            None => {
                self.known.remove(&person);
            }
        }
        true
    }

    pub fn save(&self) {
        let text: String = self.known.iter().map(|(id, photo)| format!("{} {photo}\n", id.simple())).collect();
        if let Err(error) = std::fs::write(&self.path, text) {
            log::warn(&format!("Não deu para guardar de quem é cada foto: {error}"));
        }
        let dates: String = self.seen.iter().map(|(id, day)| format!("{} {day}\n", id.simple())).collect();
        if let Err(error) = std::fs::write(self.path.with_file_name("fotos-vistas.txt"), dates) {
            log::warn(&format!("Não deu para guardar quando cada pessoa apareceu: {error}"));
        }
    }
}

#[cfg(test)]
mod face_tests {
    use super::*;

    #[test]
    fn a_photo_stays_thirty_days_after_the_person_was_last_seen() {
        let folder = std::env::temp_dir().join(format!("fotos-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&folder).unwrap();
        let person = Uuid::new_v4();
        let mut faces = Faces::open(folder.join("fotos.txt"));
        assert!(faces.remember(person, Some("abc")));
        assert!(faces.saw(person, 100));
        faces.save();
        let mut again = Faces::open(folder.join("fotos.txt"));
        assert!(again.expire(130).is_empty());
        assert_eq!(again.iter().count(), 1);
        assert_eq!(again.expire(131), vec!["abc".to_owned()]);
        assert_eq!(again.iter().count(), 0);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
