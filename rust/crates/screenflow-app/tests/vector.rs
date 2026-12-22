use screenflow_app::ui::{logo, vector};

#[test]
fn parses_commands() {
    let path = vector::parse("M0,0 L10,0 L10,10 Z M2.5,2.5 C3,3 4,4 5,5 Z").unwrap();
    let bounds = path.bounds();
    assert_eq!((bounds.left(), bounds.top(), bounds.right(), bounds.bottom()), (0.0, 0.0, 10.0, 10.0));
    assert!(vector::parse("M0,0 A1,1 0 0 1 2,2").is_none());
    let numbers = vector::parse("M-0.4,438.9 L1e1,-2 H5 V-3 Q1,1 2,2 Z").unwrap();
    assert_eq!(numbers.bounds().left(), -0.4);
}

#[test]
fn logo_draws_the_s_and_the_triangle() {
    let body = egui::Color32::from_rgb(0x2E, 0xE6, 0xA6);
    let play = egui::Color32::WHITE;
    let image = logo::image(76, 63, body, play);
    assert_eq!(image.resolution(), [76, 63]);
    // O centro do triângulo é branco; um canto fica vazio; um ponto do S tem a cor de destaque.
    let at = |x: usize, y: usize| image.pixels()[y * 76 + x];
    assert_eq!(at(39, 32), play);
    assert_eq!(at(0, 0).a(), 0);
    assert_eq!(at(3, 30), body);
    let opaque = image.pixels().iter().filter(|p| p.a() == 255).count();
    assert!(opaque > 76 * 63 / 4, "{opaque}");
}
