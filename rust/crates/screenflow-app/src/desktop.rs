//! A janela do app no Windows (eframe com wgpu): sem a moldura do sistema, com a barra de título desenhada pelo app, como
//! a `WindowChrome` da 1.8.5. O que acontece dentro dela é do [`App`].

use crate::app::{App, Setup};
use crate::platform_win::Windows;
use crate::room::service::Network;
use crate::theme::tokens;
use crate::updates::current_version;
use screenflow_update::updater::Updater;

pub fn run() -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ScreenFlow")
            .with_inner_size([tokens::WINDOW_SIZE.0, tokens::WINDOW_SIZE.1])
            .with_min_inner_size([tokens::WINDOW_MIN_SIZE.0, tokens::WINDOW_MIN_SIZE.1])
            .with_decorations(false)
            .with_transparent(false),
        renderer: eframe::Renderer::Wgpu,
        centered: true,
        ..Default::default()
    };
    eframe::run_native("ScreenFlow", options, Box::new(|cc| Ok(Box::new(Desktop::new(cc))))).map_err(|e| e.to_string())
}

struct Desktop {
    app: App,
}

impl Desktop {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let setup = Setup {
            data: screenflow_settings::settings::data_directory(),
            platform: Box::new(Windows),
            updates: Box::new(Updater::new(current_version())),
            icons: crate::ui::fonts::system_icons(),
            network: Network::Real,
        };
        Desktop { app: App::new(&cc.egui_ctx, setup) }
    }
}

impl eframe::App for Desktop {
    /// Roda também com a janela escondida: os avisos e os relógios não dependem dela.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.app.logic(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.ui(ui);
    }

    fn on_exit(&mut self) {
        self.app.on_exit();
    }
}
