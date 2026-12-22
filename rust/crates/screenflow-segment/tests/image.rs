//! A imagem de fundo: cobre o quadro mantendo a proporção, em BGRA, e recusa o que não é imagem comum.

use screenflow_segment::image::{cover, load};

#[test]
fn covers_the_frame_and_keeps_the_middle() {
    // Metade esquerda vermelha, direita azul, 40×10: num quadro 20×20 sobra o meio (corta os lados).
    let source = image::RgbaImage::from_fn(40, 10, |x, _| if x < 20 { image::Rgba([255, 0, 0, 128]) } else { image::Rgba([0, 0, 255, 128]) });
    let bgra = cover(&source, 20, 20);
    assert_eq!(bgra.len(), 20 * 20 * 4);
    let at = |x: usize, y: usize| &bgra[(y * 20 + x) * 4..(y * 20 + x) * 4 + 4];
    assert_eq!(at(0, 10), &[0, 0, 255, 255]); // vermelho em BGRA, opaco
    assert_eq!(at(19, 10), &[255, 0, 0, 255]); // azul
}

#[test]
fn only_common_images_that_open() {
    let dir = std::env::temp_dir().join(format!("screenflow-bg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let png = dir.join("fundo.png");
    image::RgbaImage::from_pixel(8, 4, image::Rgba([10, 20, 30, 255])).save(&png).unwrap();
    let loaded = load(Some(png.to_str().unwrap()), 16, 9).unwrap();
    assert_eq!(&loaded[..4], &[30, 20, 10, 255]);
    // Extensão fora da lista, arquivo que não é imagem, caminho vazio, tamanho pequeno demais.
    let txt = dir.join("fundo.txt");
    std::fs::copy(&png, &txt).unwrap();
    assert!(load(Some(txt.to_str().unwrap()), 16, 9).is_none());
    let fake = dir.join("falso.jpg");
    std::fs::write(&fake, b"isto nao e imagem").unwrap();
    assert!(load(Some(fake.to_str().unwrap()), 16, 9).is_none());
    assert!(load(Some("  "), 16, 9).is_none());
    assert!(load(None, 16, 9).is_none());
    assert!(load(Some(png.to_str().unwrap()), 1, 9).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
