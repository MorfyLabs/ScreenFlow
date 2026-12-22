//! Fotos da moldura com o desenhista de software. Com `SCREENFLOW_SNAPSHOT_DIR`, as fotos vão para essa pasta (PNG).

use screenflow_app::shell::Shell;
use screenflow_app::theme::{Mode, Theme};
use screenflow_app::{demo, snapshot};

fn save(name: &str, image: &egui::ColorImage) {
    let Some(dir) = std::env::var_os("SCREENFLOW_SNAPSHOT_DIR") else { return };
    screenflow_app::captures::save_png(image, &std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
}

fn shot(mode: Mode, color: Option<&str>) -> egui::ColorImage {
    let ctx = egui::Context::default();
    let mut shell = Shell::new(&ctx, Theme::new(mode, color), None);
    let mut model = demo::model();
    snapshot::capture(&ctx, (1320.0, 860.0), 1.0, 3, |ui| shell.show(ui, &mut model, |ui, theme, gradients, model| {
            screenflow_app::pages::home::show(ui, theme, gradients, &mut model.home);
        }))
}

#[test]
fn shell_dark_and_light() {
    let dark = shot(Mode::Dark, None);
    assert_eq!(dark.resolution(), [1320, 860]);
    // A barra de título é SurfaceSunken; a coluna dos servidores, RailGlass sobre o degradê.
    assert_eq!(dark.pixels()[10 * 1320 + 600], egui::Color32::from_rgb(0x0A, 0x11, 0x28));
    save("moldura-escura", &dark);
    let light = shot(Mode::Light, Some("rosa"));
    save("moldura-clara-rosa", &light);
    assert_ne!(light.pixels()[10 * 1320 + 600], dark.pixels()[10 * 1320 + 600]);
}
