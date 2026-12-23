//! O programa no Windows: a abertura (`App.xaml.cs`: log, uma cópia só, os pedidos do instalador) e a janela (eframe com
//! wgpu), sem a moldura do sistema e com a barra de título desenhada pelo app, como a `WindowChrome` da 1.8.5. O que
//! acontece dentro dela é do [`App`].

use crate::app::{App, Setup, Startup};
use crate::platform_win::Windows;
use crate::room::service::Network;
use crate::theme::tokens;
use crate::ui::app_icon::{self, Badge};
use crate::updates::current_version;
use crate::win::shell::Events;
use crate::win::window::Handle;
use crate::win::{self, instance};
use eframe::egui_wgpu::{WgpuSetup, WgpuSetupCreateNew};
use eframe::wgpu;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use screenflow_room::log;
use screenflow_settings::settings::{AppSettings, data_directory};
use screenflow_settings::startup::{FILE_NAME, MAX_FILE_LENGTH, StartupOptions, windows_startup};
use screenflow_update::updater::Updater;
use std::path::Path;
use std::sync::Arc;

/// Abre o ScreenFlow e só volta quando ele fecha. Devolve o código de saída do programa.
pub fn run(args: &[String]) -> i32 {
    let data = data_directory();
    let logs = data.join("logs");
    log::configure(&logs);
    log_panics();
    if let Err(error) = win::register_process() {
        log::warn(&format!("AppUserModelID não definido: {error}"));
    }
    log::info(&format!("ScreenFlow {} iniciando ({})", current_version().display(), windows_version()));
    // Antes de qualquer leitura das configurações: sem isto a senha do servidor, o PIN e as chaves deste PC não são
    // gravados nem abertos (e os que a 1.8.5 guardou somem no primeiro salvamento).
    screenflow_security::secret::register(Some(Arc::new(screenflow_security::secret::Dpapi)));
    // Antes de conferir se já há outra cópia aberta: uma cópia sem permissão não alcança a que tem.
    let settings = screenflow_settings::settings::SettingsStore::open(&data.join("settings.json")).current;
    if screenflow_update::elevation::should_elevate(settings.run_as_admin, screenflow_update::elevation::is_limited_admin()) {
        log::info("Pedindo a permissão de administrador para abrir.");
        log::flush();
        if screenflow_update::elevation::relaunch(args) {
            return 0;
        }
        log::warn("A permissão de administrador não foi dada: o ScreenFlow abre sem ela.");
    }
    // Um link screenflow:// nunca entrega opções ao app: se veio um, todos os argumentos são descartados.
    let args: &[String] = if args.iter().any(|a| a.trim_start().to_ascii_lowercase().starts_with("screenflow:")) { &[] } else { args };
    let Some(_instance) = instance::acquire() else {
        log::info("O ScreenFlow já está aberto: pedindo para a outra cópia aparecer.");
        log::flush();
        return 0;
    };
    let startup = Startup {
        options: StartupOptions::parse(args).merge(&installer_requests(&data)),
        // Com termos por aceitar, a janela aparece mesmo quando ele abre junto com o Windows.
        in_tray: windows_startup::starts_in_tray(args) && settings.accepted_terms >= crate::app::terms::TERMS_VERSION,
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| open(startup)));
    let problem = match result {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(format!("O ScreenFlow não abriu: {error}")),
        // O texto e o lugar do erro já estão no log.
        Err(panic) => Some(format!("O ScreenFlow fechou por um erro: {}", panic_text(&*panic))),
    };
    if let Some(problem) = problem {
        log::error(&problem);
        log::flush();
        win::message_box(&format!("{problem}\n\nOs detalhes foram salvos no log ({}).", logs.display()), true);
        return 3;
    }
    log::info("Encerrando.");
    log::flush();
    0
}

/// Todo erro que derrubaria uma thread vai para o log, com o lugar.
fn log_panics() {
    std::panic::set_hook(Box::new(|info| {
        let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("sem nome").to_owned();
        log::error(&format!("Erro inesperado ({thread}, {place}): {}\n{}", panic_text(info.payload()), std::backtrace::Backtrace::force_capture()));
        log::flush();
    }));
}

fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic.downcast_ref::<&str>().map(|s| (*s).to_owned()).or_else(|| panic.downcast_ref::<String>().cloned()).unwrap_or_else(|| "sem descrição".into())
}

fn windows_version() -> String {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let read = |name: &str| {
        let key = win::wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
        let (name, mut buffer) = (win::wide(name), [0u16; 128]);
        let mut size = size_of_val(&buffer) as u32;
        // SAFETY: os textos terminam em zero e o tamanho é o do espaço dado.
        let code = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size)
        };
        (code == 0).then(|| String::from_utf16_lossy(&buffer[..(size as usize / 2).saturating_sub(1)]))
    };
    format!("{} build {}", read("ProductName").unwrap_or_else(|| "Windows".into()), read("CurrentBuildNumber").unwrap_or_default())
}

/// O que o instalador deixou pedido: lido uma vez e apagado.
fn installer_requests(data: &Path) -> StartupOptions {
    let path = data.join(FILE_NAME);
    let Ok(info) = path.metadata() else { return StartupOptions::default() };
    let content = if info.len() <= MAX_FILE_LENGTH as u64 { std::fs::read_to_string(&path).ok() } else { None };
    if let Err(error) = std::fs::remove_file(&path) {
        log::warn(&format!("Os pedidos do instalador não foram apagados: {error}"));
    }
    let options = StartupOptions::parse_file(content.as_deref());
    if options.any() {
        log::info(&format!("Pedidos do instalador: {options:?}"));
    }
    options
}

/// Há uma placa de vídeo de verdade (não o desenho pelo processador) com DirectX 12.
fn has_dx12_card() -> bool {
    let instance = wgpu::Instance::default();
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::DX12));
    adapters.iter().any(|a| a.get_info().device_type != wgpu::DeviceType::Cpu)
}

/// A placa que desenha a janela: a do monitor principal pelo DirectX 12, depois qualquer outra, e por fim o desenho pelo
/// processador (máquinas virtuais, área de trabalho remota). Só não abre se nem esse existir.
///
/// O OpenGL só é carregado num PC sem placa de DirectX 12: senão o driver dele entra na memória sem nunca desenhar nada. E a
/// placa é avisada para reservar pouca memória de cada vez (o padrão é para jogos, com blocos de centenas de MB).
fn graphics() -> WgpuSetup {
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = if has_dx12_card() { wgpu::Backends::DX12 } else { wgpu::Backends::DX12 | wgpu::Backends::GL };
    // É o que deixa as janelas transparentes (o painel por cima dos jogos) no DirectX 12.
    setup.instance_descriptor.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
    setup.power_preference = wgpu::PowerPreference::None;
    let device = setup.device_descriptor.clone();
    setup.device_descriptor = Arc::new(move |adapter| wgpu::DeviceDescriptor { memory_hints: wgpu::MemoryHints::MemoryUsage, ..device(adapter) });
    setup.native_adapter_selector = Some(Arc::new(|adapters: &[wgpu::Adapter], surface: Option<&wgpu::Surface<'_>>| {
        let order = |adapter: &&wgpu::Adapter| {
            let info = adapter.get_info();
            (info.device_type == wgpu::DeviceType::Cpu, info.backend != wgpu::Backend::Dx12)
        };
        let chosen = adapters.iter().filter(|a| surface.is_none_or(|s| a.is_surface_supported(s))).min_by_key(order);
        let adapter = chosen.ok_or_else(|| "o Windows não tem uma placa de vídeo que o ScreenFlow consiga usar (atualize o driver de vídeo)".to_owned())?;
        let info = adapter.get_info();
        log::info(&format!("Janela desenhada por {} ({:?}, driver {})", info.name, info.backend, info.driver_info));
        Ok(adapter.clone())
    }));
    WgpuSetup::CreateNew(setup)
}

fn open(startup: Startup) -> Result<(), String> {
    let size = 64;
    let icon = egui::IconData { rgba: app_icon::render(size, saved_accent(), Badge::None), width: size, height: size };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("ScreenFlow")
        .with_icon(icon)
        .with_inner_size([tokens::WINDOW_SIZE.0, tokens::WINDOW_SIZE.1])
        .with_min_inner_size([tokens::WINDOW_MIN_SIZE.0, tokens::WINDOW_MIN_SIZE.1])
        .with_decorations(false)
        .with_transparent(false)
        .with_active(!startup.in_tray);
    // O eframe sempre mostra a janela depois do primeiro desenho: para abrir só no ícone perto do relógio, ela nasce fora
    // da tela, o app a esconde, e na primeira vez que aparece vai para o meio (`desk::DeskState::unseen`).
    if startup.in_tray {
        viewport = viewport.with_position([-32000.0, -32000.0]);
    }
    let mut options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        centered: !startup.in_tray,
        ..Default::default()
    };
    options.wgpu_options.wgpu_setup = graphics();
    eframe::run_native("ScreenFlow", options, Box::new(|cc| Ok(Box::new(Desktop::new(cc, startup))))).map_err(|e| e.to_string())
}

/// A cor do tema guardada, para a janela já nascer com o ícone certo.
fn saved_accent() -> egui::Color32 {
    let settings = std::fs::read_to_string(data_directory().join("settings.json")).unwrap_or_default();
    let color = AppSettings::from_json(&settings).ok().and_then(|s| s.color_theme);
    crate::ui::widgets::solid(&crate::theme::Theme::new(crate::theme::Mode::Dark, color.as_deref()), "Accent")
}

struct Desktop {
    app: App,
}

impl Desktop {
    fn new(cc: &eframe::CreationContext<'_>, startup: Startup) -> Self {
        let window = match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => Some(Handle(handle.hwnd.get())),
            _ => None,
        };
        let data = data_directory();
        let wake: Arc<dyn Fn() + Send + Sync> = {
            let ctx = cc.egui_ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        let events = Events::new(wake);
        let show = events.clone();
        instance::listen(move || show.push(crate::desk::DeskEvent::Show));
        let setup = Setup {
            platform: Box::new(Windows::new(window, data.clone(), events)),
            data,
            updates: Box::new(Updater::new(current_version())),
            icons: crate::ui::fonts::system_icons(),
            network: Network::Real,
            startup,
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
