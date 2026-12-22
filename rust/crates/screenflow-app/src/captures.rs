//! O modo `--capturas pasta` (como o da 1.8.5): fotografa as telas com os dados de demonstração, sem janela e sem placa de
//! vídeo, para comparar com as fotos da versão em C# no CI.

use crate::model::{Blocked, Card, Follow};
use crate::shell::Shell;
use crate::theme::{Mode, Theme, tokens};
use crate::pages::settings::Nav;
use crate::sticker_art::ArtCache;
use crate::ui::toast::{ToastKind, Toasts};
use crate::{demo, demo_stickers, snapshot};
use screenflow_media::sticker_library::StickerLibrary;
use screenflow_settings::settings::AppSettings;
use std::path::Path;

/// Salva uma imagem do egui em PNG.
pub fn save_png(image: &egui::ColorImage, path: &Path) -> Result<(), String> {
    let [w, h] = image.resolution();
    let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
    let buffer = image::RgbaImage::from_raw(w as u32, h as u32, bytes).ok_or("imagem com tamanho errado")?;
    buffer.save(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// O centro da janela numa cena.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Center {
    /// O Início (Amigos).
    Home,
    /// A sala da rede (canais e chat), com a voz conectada.
    Server,
    /// A mensagem direta com a primeira pessoa da coluna, com a voz conectada.
    Direct,
    /// A mesma mensagem direta com o cartão da pessoa aberto à direita.
    DirectProfile,
    /// O Início com o painel das figurinhas aberto (pelo item "Pacotes de figurinhas").
    Stickers,
    /// O Início com a central de notificações do sininho aberta.
    Notices,
    /// A sala da rede com o mixer rápido aberto.
    Mixer,
    /// O Início com os avisos rápidos no canto.
    Toasts,
    /// Um canal ainda sem mensagens.
    Empty,
    /// A sala da rede que não abriu.
    Blocked,
    /// Uma mensagem grande sendo escrita, com mensagens novas embaixo.
    Writing,
}

/// Uma cena: o nome do arquivo, o modo, a cor do tema e o que muda nos dados de demonstração.
struct Scene {
    name: &'static str,
    mode: Mode,
    color: Option<&'static str>,
    /// O que fica no centro da janela.
    center: Center,
    /// Abre as Configurações por cima, no item dado.
    settings: Option<Nav>,
    size: (f32, f32),
}

/// O tamanho de abertura da janela e o menor que ela aceita.
const NORMAL: (f32, f32) = tokens::WINDOW_SIZE;
const SMALL: (f32, f32) = tokens::WINDOW_MIN_SIZE;

const SCENES: &[Scene] = &[
    Scene { name: "01-inicio-escuro", mode: Mode::Dark, color: None, center: Center::Home, settings: None, size: NORMAL },
    Scene { name: "02-inicio-claro", mode: Mode::Light, color: None, center: Center::Home, settings: None, size: NORMAL },
    Scene { name: "03-inicio-violeta", mode: Mode::Dark, color: Some("violeta"), center: Center::Home, settings: None, size: NORMAL },
    Scene { name: "04-chat-da-rede", mode: Mode::Dark, color: None, center: Center::Server, settings: None, size: NORMAL },
    Scene { name: "05-chat-tema-claro", mode: Mode::Light, color: None, center: Center::Server, settings: None, size: NORMAL },
    Scene { name: "06-configuracoes", mode: Mode::Dark, color: None, center: Center::Home, settings: Some(Nav::Stream), size: NORMAL },
    Scene { name: "07-configuracoes-perfil", mode: Mode::Light, color: None, center: Center::Home, settings: Some(Nav::Profile), size: NORMAL },
    Scene { name: "08-configuracoes-voz", mode: Mode::Dark, color: None, center: Center::Home, settings: Some(Nav::Voice), size: NORMAL },
    Scene { name: "09-configuracoes-player", mode: Mode::Dark, color: Some("azul"), center: Center::Home, settings: Some(Nav::Player), size: NORMAL },
    Scene { name: "10-configuracoes-servidor", mode: Mode::Dark, color: None, center: Center::Home, settings: Some(Nav::Server), size: NORMAL },
    Scene { name: "11-configuracoes-rede", mode: Mode::Light, color: None, center: Center::Home, settings: Some(Nav::Network), size: NORMAL },
    Scene { name: "12-mensagens-diretas", mode: Mode::Dark, color: None, center: Center::Direct, settings: None, size: NORMAL },
    Scene { name: "13-mensagem-direta-pessoa", mode: Mode::Light, color: None, center: Center::DirectProfile, settings: None, size: NORMAL },
    Scene { name: "14-painel-de-figurinhas", mode: Mode::Dark, color: None, center: Center::Stickers, settings: None, size: NORMAL },
    Scene { name: "15-notificacoes", mode: Mode::Dark, color: None, center: Center::Notices, settings: None, size: NORMAL },
    Scene { name: "16-mixer-rapido", mode: Mode::Light, color: None, center: Center::Mixer, settings: None, size: NORMAL },
    Scene { name: "17-atualizacoes", mode: Mode::Dark, color: None, center: Center::Home, settings: Some(Nav::Updates), size: NORMAL },
    Scene { name: "18-atualizacao-baixando", mode: Mode::Light, color: None, center: Center::Toasts, settings: Some(Nav::Updates), size: NORMAL },
    Scene { name: "19-atualizacoes-janela-pequena", mode: Mode::Dark, color: None, center: Center::Home, settings: Some(Nav::Updates), size: SMALL },
    Scene { name: "20-configuracoes-janela-pequena", mode: Mode::Dark, color: None, center: Center::Home, settings: Some(Nav::Stream), size: SMALL },
    Scene { name: "21-canal-vazio", mode: Mode::Dark, color: None, center: Center::Empty, settings: None, size: NORMAL },
    Scene { name: "22-sala-desligada", mode: Mode::Dark, color: None, center: Center::Blocked, settings: None, size: NORMAL },
    Scene { name: "23-escrevendo", mode: Mode::Light, color: None, center: Center::Writing, settings: None, size: SMALL },
];

/// O que as cenas dividem: as figurinhas de exemplo, os avisos e a fonte de ícones do sistema.
struct Props {
    library: StickerLibrary,
    /// O pacote de reações (a aba aberta na foto das figurinhas).
    reactions: Option<uuid::Uuid>,
    now: i64,
    notices: Vec<screenflow_room::notifications::NotificationRecord>,
    icons: Option<Vec<u8>>,
}

/// Fotografa em `dir` as cenas cujo nome tem algum dos pedaços em `only` (vazio: todas), na escala 2, como as fotos da
/// 1.8.5. `icons`: a fonte de ícones do sistema.
pub fn run(dir: &Path, only: &[&str], icons: Option<Vec<u8>>) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // As figurinhas de exemplo numa pasta temporária (como o modo de exemplo da versão em C#).
    let folder = std::env::temp_dir().join(format!("ScreenFlow-capturas-figurinhas-{}", std::process::id()));
    let library = StickerLibrary::new(&folder);
    let reactions = demo_stickers::fill(&library);
    let now = screenflow_room::net_time::NetTime::now().utc_ticks;
    let props = Props { library, reactions, now, notices: demo::notices(now), icons };
    let scenes: Vec<&Scene> = SCENES.iter().filter(|s| only.is_empty() || only.iter().any(|part| s.name.contains(part))).collect();
    // Cada cena tem o seu contexto do egui: dá para fotografar várias ao mesmo tempo.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(scenes.len().max(1));
    let problems: Vec<String> = std::thread::scope(|scope| {
        let work = || -> Option<String> {
            while let Some(scene) = scenes.get(next.fetch_add(1, std::sync::atomic::Ordering::SeqCst)) {
                let image = photograph(scene, &props);
                if let Err(problem) = save_png(&image, &dir.join(format!("{}.png", scene.name))) {
                    return Some(problem);
                }
            }
            None
        };
        let handles: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        handles.into_iter().filter_map(|h| h.join().unwrap_or_else(|_| Some("uma cena quebrou no meio do desenho".into()))).collect()
    });
    let _ = std::fs::remove_dir_all(&folder);
    match problems.into_iter().next() {
        Some(problem) => Err(problem),
        None => Ok(scenes.len()),
    }
}

fn photograph(scene: &Scene, props: &Props) -> egui::ColorImage {
    let ctx = egui::Context::default();
    let mut shell = Shell::new(&ctx, Theme::new(scene.mode, scene.color), props.icons.clone());
    // As animações já no fim (a barra de rolagem aparece aos poucos).
    ctx.global_style_mut(|style| style.animation_time = 0.0);
    let mut model = demo::model();
    match scene.center {
        Center::Home | Center::Stickers | Center::Notices | Center::Toasts => {}
        Center::Server | Center::Mixer | Center::Empty | Center::Blocked | Center::Writing => {
            model.showing_direct = false;
            model.voice = Some(demo::voice_dock());
            if let Some(room) = model.servers.first_mut() {
                room.selected = true;
            }
        }
        Center::Direct | Center::DirectProfile => {
            model.voice = Some(demo::voice_dock());
            if let Some(row) = model.direct.first_mut() {
                row.selected = true;
                row.unread = 0;
                let row = row.clone();
                model.direct_chat = demo::direct_chat(&row, &model.me);
                model.columns.people = Some(scene.center == Center::DirectProfile);
            }
        }
    }
    match scene.center {
        Center::Empty => {
            model.chat.messages.clear();
            let (title, text) = crate::room::rows::empty_channel("geral", false);
            model.chat.empty = Some(Card { title, text: text.into() });
        }
        Center::Blocked => {
            model.chat.blocked = Some(Blocked {
                connect: false,
                edit: None,
                remove: false,
                card: Card {
                title: "A sala da rede está desligada".into(),
                text: "A porta UDP 47802 já está em uso por outro programa. Feche o programa que está usando a porta UDP 47802 (ou mude a porta de descoberta em Configurações) e abra o ScreenFlow de novo.".into(),
                },
            });
        }
        Center::Writing => {
            model.chat.composer = "Uma mensagem comprida o bastante para ocupar várias linhas da caixa. ".repeat(6);
            model.chat.hint = "2 pessoas estão numa versão antiga do ScreenFlow e só veem o #geral".into();
            model.chat.follow = Follow { at_end: false, jump: false, fresh: true };
        }
        _ => {}
    }
    let mut images = crate::pages::settings::Images::default();
    if let Some(nav) = scene.settings {
        let mut current = AppSettings::with_machine_name("PC-SALA");
        current.theme = i32::from(scene.mode == Mode::Light);
        current.color_theme = scene.color.map(String::from);
        model.settings.open_with(&current, nav, "PC-SALA");
        model.settings.set_networks(&demo::networks());
        model.settings.updates = demo::updates(scene.center == Center::Toasts);
    }
    let mut toasts: Toasts<()> = Toasts::default();
    toasts.still = true;
    if scene.center == Center::Toasts {
        toasts.push(ToastKind::Success, "Portas liberadas no firewall.");
        toasts.push(ToastKind::Warning, "As regras do firewall não foram criadas (a permissão foi recusada?).");
        toasts.push_with(ToastKind::Info, "Saiu a versão 2.1.0 do ScreenFlow.", "Ver novidades", ());
    }
    let mut art = ArtCache::default();
    let mut sticker_item = None;
    snapshot::capture(&ctx, scene.size, 2.0, 4, |ui| {
        shell.show(ui, &mut model, |ui, theme, gradients, model| {
            if !model.showing_direct {
                crate::pages::chat::show(ui, theme, gradients, &mut model.chat);
            } else if model.direct.iter().any(|row| row.selected) {
                crate::pages::chat::show(ui, theme, gradients, &mut model.direct_chat);
            } else {
                crate::pages::home::show(ui, theme, gradients, &mut model.home);
            }
        });
        sticker_item = sticker_item.or(shell.sticker_item);
        if scene.center == Center::Stickers
            && let Some(item) = sticker_item
        {
            if !model.stickers.open {
                model.stickers.open_at(ui.ctx(), item.right_top() + egui::vec2(22.0, -26.0));
                model.stickers.tab = props.reactions.map(|id| id.simple().to_string());
                let heart = props.library.favorites().into_iter().find(|s| s.name == "coração batendo");
                model.stickers.preview = heart.map(|s| (s.id, 0.0));
            }
            shell.overlay(ui, |ui, theme, gradients| crate::pages::stickers::show(ui, theme, gradients, &mut model.stickers, &props.library, &mut art));
        }
        if scene.center == Center::Notices
            && let Some(bell) = shell.bell
        {
            if !model.notices.open {
                model.notices.toggle(ui.ctx(), bell);
            }
            // A hora fixa no UTC (a foto sai igual em qualquer fuso).
            let list = crate::pages::notices::List {
                records: &props.notices,
                button: &|id| (id == "update").then_some("Atualizar agora"),
                now: props.now,
                to_local: &|t| t,
            };
            shell.overlay(ui, |ui, theme, _| crate::pages::notices::show(ui, theme, &mut model.notices, &list));
        }
        if scene.center == Center::Mixer
            && let Some(button) = shell.mixer_button
        {
            if !model.quick_mixer.open {
                let mixer = screenflow_settings::settings::AudioMixerSettings { streams_percent: 80, app_sounds_muted: true, ..Default::default() };
                model.quick_mixer.toggle(ui.ctx(), button, &mixer);
            }
            shell.overlay(ui, |ui, theme, gradients| crate::pages::quick_mixer::show(ui, theme, gradients, &mut model.quick_mixer));
        }
        if model.settings.open {
            shell.overlay(ui, |ui, theme, gradients| crate::pages::settings::show(ui, theme, gradients, &mut images, &mut model.settings));
        }
        shell.overlay(ui, |ui, theme, _| toasts.show(ui, theme));
    })
}
