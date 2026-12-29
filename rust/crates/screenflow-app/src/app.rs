//! O app por trás da janela: guarda o estado das telas, trata o que elas pedem e liga os serviços. Não sabe nada do
//! Windows (o que é dele vem pelo [`Platform`]), então a janela inteira roda também nos testes.

mod asks;
mod chat;
mod files;
mod forward;
mod transcribe;
mod default_server;
pub mod terms;
mod gifs;
mod live_preview;
mod viewer;
mod calls;
mod desk;
mod diagnostics;
mod mic_test;
mod monitor;
mod preferences;
mod relay;
mod vpn;
mod embeds;
mod direct;
mod jobs;
mod menus;
mod notices;
mod photos;
mod private_calls;
mod roles;
mod rooms;
mod servers;
mod transmit;
mod sticker_editor;
mod stickers;
mod voice;
mod voice_notes;
mod watch;
mod channel_menus;
mod people;
mod polls;
mod web_media;
mod windows;

pub(crate) use chat::PENDING_PICTURE;
pub(crate) use files::card as file_card;

use crate::model::{Center, Columns, Model};
use crate::pages::notices::NoticeAction;
use crate::pages::quick_mixer::QuickMixerAction;
use crate::pages::settings::{self, Nav, SettingsAction, VpnButton};
use crate::pages::stickers as sticker_panel;
use crate::pages::updates::{UpdatesAction, UpdatesView, friendly};
use crate::platform::Platform;
use crate::room::direct::DirectService;
use crate::room::service::{Network, RoomService, RoomSetup};
use crate::shell::{Action, Shell};
use crate::sounds::SoundPlayer;
use crate::theme::{Mode, Theme, tokens};
use crate::ui::dialog::Dialog;
use crate::ui::toast::{ToastKind, Toasts};
use crate::updates::{self, Source, UpdateEvent, UpdateService, current_version};
use egui::{CursorIcon, Pos2, Rect, ResizeDirection, ViewportCommand};
use screenflow_media::sticker_library::StickerLibrary;
use screenflow_room::log;
use screenflow_room::net_time::NetTime;
use screenflow_room::notifications::{
    NotificationCenter, NotificationKind, NotificationPersistence, NotificationRecord, NotificationStore, NotificationTargetType, PopupLimiter,
};
use screenflow_session::speaker_output::{AudioRole, OutputRole};
use screenflow_settings::settings::SettingsStore;
use screenflow_settings::startup::StartupOptions;
use screenflow_update::release::ReleaseInfo;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use uuid::Uuid;

/// Abrir a tela "Atualizações" procura de novo se a última vez foi há mais que isto.
const STALE_CHECK_MS: i64 = 30 * 60 * 1000;
/// O aviso da versão nova no sininho (um só, trocado a cada versão).
const UPDATE_NOTICE: &str = "update";

/// O que o app recebe de quem o abre.
pub struct Setup {
    /// A pasta de dados (`%LOCALAPPDATA%\ScreenFlow`, a mesma da versão em C#).
    pub data: PathBuf,
    pub platform: Box<dyn Platform>,
    /// De onde vêm as versões novas.
    pub updates: Box<dyn Source>,
    /// A fonte de ícones do Windows.
    pub icons: Option<Vec<u8>>,
    /// Até onde as salas vão.
    pub network: Network,
    pub startup: Startup,
}

/// Como o programa foi aberto.
#[derive(Clone, Debug, Default)]
pub struct Startup {
    /// O que o instalador ou a linha de comando pediram.
    pub options: StartupOptions,
    /// Aberto junto com o Windows: fica só no ícone perto do relógio.
    pub in_tray: bool,
}

/// O que o link de um aviso (rápido ou do sininho) faz.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Command {
    OpenUpdates,
    InstallUpdate,
    /// Uma tela das Configurações.
    Settings(Nav),
    /// O destino de um aviso do sininho.
    Notice(String),
    /// Assistir a transmissão de alguém da sala.
    Watch(Uuid),
    /// A tela "Transmissão".
    Transmit,
    /// Um site, no navegador.
    Open(&'static str),
    /// "Cargos" de um servidor.
    Roles(Uuid),
    /// Mostrar na pasta um arquivo do chat.
    ShowFile(String),
    /// Liberar as portas no firewall.
    OpenFirewall,
    OpenTailscale,
}

pub struct App {
    shell: Shell,
    model: Model,
    /// O `settings.json` de sempre (o mesmo da versão em C#).
    store: SettingsStore,
    platform: Box<dyn Platform>,
    data: PathBuf,
    images: settings::Images,
    machine: String,
    /// As salas de verdade: quem está na rede, os canais e as conversas.
    rooms: RoomService,
    direct: DirectService,
    /// O que ficou escrito pela metade em cada conversa privada.
    drafts: HashMap<Uuid, chat::Compose>,
    /// O que ficou escrito em cada servidor (nada: a sala da rede).
    server_drafts: HashMap<Option<Uuid>, chat::Compose>,
    /// A mensagem do cartão cujo menu vai abrir (áudio, figurinha, arquivo).
    card_message: Option<String>,
    /// O que está pronto para mandar no canal e na conversa privada abertos.
    compose: [chat::Compose; 2],
    pictures: chat::ChatPictures,
    files: files::Files,
    gifs: gifs::Gifs,
    voices: voice_notes::VoiceNotes,
    transcripts: transcribe::Transcripts,
    chat_stickers: stickers::ChatStickers,
    thumbs: web_media::Thumbs,
    embeds: embeds::Embeds,
    /// Os arquivos soltos na janela com outra por cima.
    dropped: Vec<PathBuf>,
    /// Quando o aviso de um castigo foi refeito pela última vez.
    restriction_at: Option<Instant>,
    polls_at: Option<Instant>,
    menu: Option<menus::OpenMenu>,
    /// As janelas com conteúdo próprio, a de cima por último.
    windows: Vec<Box<dyn windows::Window>>,
    calls: private_calls::PrivateCalls,
    /// O chat estava na frente de quem usa no último quadro (para marcar como lido ao voltar para ele).
    chat_in_front: bool,
    /// (2.0.2) Sem "chat geral": a sala da rede continua ligada (é por ela que os amigos aparecem), mas não vai à tela.
    hide_network_room: bool,
    /// As figurinhas deste PC (a mesma pasta da versão em C#) e as já abertas para a tela.
    stickers: Arc<StickerLibrary>,
    art: crate::sticker_art::ArtCache,
    /// A central de notificações e o histórico dela (cifrado, o mesmo arquivo da versão em C#).
    center: Arc<NotificationCenter>,
    persistence: Option<NotificationPersistence>,
    /// O botão próprio de um aviso do sininho (o texto e o que ele faz); só vale enquanto o app está aberto.
    notice_buttons: HashMap<String, (&'static str, Command)>,
    toasts: Toasts<Command>,
    updates: UpdateService,
    /// Quando procurar uma versão nova sozinho de novo.
    next_update_check: Instant,
    /// A tela das Configurações aberta no último quadro (para saber quando ela acabou de aparecer).
    /// Quando olhar de novo o misturador do Windows.
    mixer_read_at: Instant,
    shown_nav: Option<Nav>,
    desk: desk::DeskState,
    jobs: jobs::Jobs,
    /// Quantos sons e avisos podem aparecer seguidos.
    popups: PopupLimiter,
    /// Os sons dos avisos, na caixa de som escolhida para eles.
    sounds: SoundPlayer,
    /// Os trechos que você toca no chat (mensagens de voz, figurinhas), na caixa de som da voz.
    clips: SoundPlayer,
    voice_keys: voice::VoiceKeys,
    photos: photos::PhotoCache,
    /// As perguntas esperando resposta, uma de cada vez.
    asks: Vec<asks::Ask>,
    watching: watch::Watching,
    transmit: transmit::Transmit,
    /// O app fala com a rede de verdade (falso nos testes e na demonstração).
    online: bool,
    relay: relay::Relay,
    vpn: vpn::Vpn,
    mic: mic_test::MicTest,
    setup: diagnostics::Diagnostics,
    telemetry: monitor::Telemetry,
    /// Quem assina por este PC (a chave é criada na primeira vez).
    /// Gravar as configurações daqui a pouco (o que muda a cada pixel arrastado).
    save_at: Option<Instant>,
}

/// A chave que cifra neste PC a lista de arquivos do chat. Na primeira vez, sorteia uma.
fn files_key(store: &mut SettingsStore) -> Vec<u8> {
    use rand_core::RngCore;
    if let Some(key) = store.current.files_key.as_ref().filter(|key| key.len() == 32) {
        return key.clone();
    }
    let mut key = vec![0; 32];
    rand_core::OsRng.fill_bytes(&mut key);
    store.current.files_key = Some(key.clone());
    if let Err(error) = store.save() {
        log::warn(&format!("A chave dos arquivos do chat não foi guardada: {error}"));
    }
    key
}

impl App {
    pub fn new(ctx: &egui::Context, setup: Setup) -> Self {
        let mut store = SettingsStore::open(&setup.data.join("settings.json"));
        let startup = setup.startup;
        // Antes do pedido do instalador: o que a pessoa escolher nele vale mais.
        default_server::connect_new_install(&mut store);
        default_server::reset_hidden_options(&mut store);
        // O idioma escolhido no instalador (o arquivo é apagado depois de lido).
        let language = setup.data.join("idioma.txt");
        if let Ok(chosen) = std::fs::read_to_string(&language) {
            let _ = std::fs::remove_file(&language);
            store.current.english = chosen.trim() == "en";
            if let Err(error) = store.save() {
                log::warn(&format!("O idioma não foi guardado: {error}"));
            }
        }
        // (2.1.2) Quem estava no limite padrão antigo (20) passa a aceitar 1000; um número escolhido fica.
        if store.current.max_viewers == 20 {
            store.current.max_viewers = 1000;
            if let Err(error) = store.save() {
                log::warn(&format!("O limite de pessoas não foi guardado: {error}"));
            }
        }
        apply_shortcuts(&store.current);
        // Só liga: nos testes, que dividem o processo, o padrão continua sendo português.
        if store.current.english {
            crate::i18n::set_english(true);
        }
        if startup.options.apply(&mut store.current) {
            let role = store.current.server_role;
            match store.save() {
                Ok(()) => log::info(&format!("Instalador: servidor {role:?}.")),
                Err(error) => log::warn(&format!("O pedido do instalador não foi guardado: {error}")),
            }
        }
        let mode = if store.current.theme == 1 { Mode::Light } else { Mode::Dark };
        let theme = Theme::new(mode, store.current.color_theme.as_deref());
        let shell = Shell::new(ctx, theme, setup.icons);
        let version = current_version().display();
        let model = Model {
            version: format!("v{version}"),
            // O app abre no Início.
            showing_direct: true,
            columns: Columns { channels: store.current.chat_channels_width, members: store.current.chat_members_width, people: None },
            ..Default::default()
        };
        let center = Arc::new(NotificationCenter::default());
        let persistence = open_history(&setup.data, &mut store, &center);
        let stickers = Arc::new(StickerLibrary::new(setup.data.join("figurinhas")));
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let direct = if setup.network == Network::Off { DirectService::off() } else { DirectService::open(crate::room::service::self_id(&store.current), &setup.data, &mut store) };
        let self_id = crate::room::service::self_id(&store.current);
        let room = RoomSetup {
            network: setup.network,
            version,
            data: setup.data.clone(),
            stickers: stickers.clone(),
            identity_key: direct.public_key(),
            routes: direct.routes().clone(),
            speaker: setup.platform.output(OutputRole::VOICE),
            microphone: setup.platform.microphone(),
            wake: wake.clone(),
        };
        default_server::prefer_official_server(&setup.data, &store);
        let rooms = RoomService::new(room, &mut store);
        let jobs = jobs::Jobs::new(wake.clone());
        let (files, voices) = if setup.network == Network::Off {
            Default::default()
        } else {
            let key = files_key(&mut store);
            let voices = voice_notes::VoiceNotes::open(&setup.data, &key);
            (files::Files::open(&setup.data, key, store.current.file_port, direct.routes().clone(), &jobs.post()), voices)
        };
        let accepted = terms::accepted_in_installer(&setup.data);
        if accepted > store.current.accepted_terms {
            store.current.accepted_terms = accepted;
            if let Err(error) = store.save() {
                log::warn(&format!("Não deu para gravar o aceite dos termos: {error}"));
            }
        }
        let engine = (setup.network == Network::Real).then(|| Arc::new(transcribe::Helper::new(&setup.data)) as Arc<dyn transcribe::Speech>);
        let store_color = store.current.color_theme.clone();
        let mut app = App {
            shell,
            model,
            store,
            jobs,
            popups: PopupLimiter::default(),
            sounds: SoundPlayer::new(setup.platform.output(OutputRole::app_sounds("Som de aviso", AudioRole::Notifications))),
            clips: SoundPlayer::new(setup.platform.output(OutputRole::app_sounds("Som do chat", AudioRole::Notifications))),
            voice_keys: Default::default(),
            photos: Default::default(),
            asks: Vec::new(),
            watching: watch::Watching::new(store_color.as_deref()),
            save_at: None,
            transmit: transmit::Transmit::new(setup.platform.studio()),
            platform: setup.platform,
            online: setup.network == Network::Real,
            relay: Default::default(),
            vpn: Default::default(),
            mic: Default::default(),
            setup: Default::default(),
            telemetry: Default::default(),
            images: settings::Images::default(),
            machine: screenflow_settings::dotnet::machine_name(),
            rooms,
            calls: private_calls::PrivateCalls::new(self_id, &direct),
            direct,
            drafts: HashMap::new(),
            server_drafts: HashMap::new(),
            card_message: None,
            compose: Default::default(),
            pictures: Default::default(),
            files,
            gifs: Default::default(),
            voices,
            transcripts: transcribe::Transcripts::new(engine),
            chat_stickers: Default::default(),
            thumbs: Default::default(),
            embeds: Default::default(),
            dropped: Vec::new(),
            restriction_at: None,
            polls_at: None,
            menu: None,
            windows: Vec::new(),
            chat_in_front: false,
            hide_network_room: true,
            stickers,
            data: setup.data,
            art: crate::sticker_art::ArtCache::background(),
            center,
            persistence,
            notice_buttons: HashMap::new(),
            toasts: Toasts::default(),
            updates: UpdateService::new(setup.updates, move || wake()),
            next_update_check: Instant::now(),
            shown_nav: None,
            mixer_read_at: Instant::now(),
            desk: desk::DeskState::new(startup.in_tray),
        };
        app.rooms.system_mixer = app.apply_mixer();
        app.sounds_changed();
        app.start_desk();
        app.trim_gifs();
        app.start_setup(startup.options);
        app.fetch_speech_in_background();
        app
    }

    // ───────────────────────── A cada volta ─────────────────────────

    /// O que não depende da tela: os relógios e o que os serviços avisaram. Roda também com a janela escondida.
    pub fn logic(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        if now >= self.next_update_check {
            self.next_update_check = now + updates::INTERVAL;
            if self.store.current.check_updates_on_start {
                self.updates.check(false);
            }
        }
        ctx.request_repaint_after(self.next_update_check - now);
        for event in self.updates.take_events() {
            self.update_event(ctx, event);
        }
        self.finish_jobs(ctx);
        self.sync_voice(ctx);
        self.sync_watch(ctx);
        self.sync_transmit(ctx);
        self.sync_telemetry();
        if self.save_at.is_some_and(|at| now >= at) {
            self.save("as escolhas do player");
        }
        self.sync_rooms(ctx);
        self.sync_calls(ctx);
        self.sync_desk(ctx);
        self.sync_relay(ctx);
        self.sync_mixer(ctx);
        self.sync_mic_test();
    }

    /// Desenha a janela inteira e trata o que foi pedido nela.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // Escondida perto do relógio, a janela não gasta a placa de vídeo: o resto do trabalho é do `logic`.
        self.show_player_windows(&ctx);
        self.show_call_window(&ctx);
        self.show_web_windows(&ctx);
        if self.desk.hidden {
            self.close_embed();
            return self.sync_control();
        }
        self.mark_embed();
        if self.show_fullscreen(ui, &ctx) {
            self.place_embed(&ctx);
            self.sync_control();
            self.show_asks(ui, &ctx);
            return self.show_toasts(ui, &ctx);
        }
        resize_borders(&ctx);
        if self.model.center() == Center::Watch {
            self.fill_watch(&ctx);
        }
        match self.model.center() {
            Center::Transmit => self.fill_transmit(&ctx),
            _ => self.transmit_hidden(),
        }
        let mut transmit = Vec::new();
        let (mut chat, mut home, mut call, mut watch, mut player) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (me, watching, studio) = (self.rooms.self_id().to_string(), &mut self.watching, &mut self.transmit);
        // Com uma janela por cima, os arquivos soltos são dela, e não da conversa de baixo.
        self.dropped.clear();
        if !self.windows.is_empty() {
            let files = ui.input_mut(|i| std::mem::take(&mut i.raw.dropped_files));
            self.dropped = files.into_iter().map(|file| file.path().to_path_buf()).filter(|path| !path.as_os_str().is_empty()).collect();
        }
        self.shell.show(ui, &mut self.model, |ui, theme, gradients, model| match model.center() {
            Center::Home => {
                home = crate::pages::home::show(ui, theme, gradients, &mut model.home);
            }
            Center::Call => {
                let (streams, focus) = (watching.streams(), model.call.focus.clone());
                let mut draw = |ui: &mut egui::Ui, index: usize, rect: Rect, part| watching.draw(ui, index, rect, part, focus.as_deref(), &mut player);
                call = crate::pages::call::show(ui, theme, gradients, model, &me, &streams, &mut draw);
            }
            Center::Watch => watch = crate::pages::watch::show(ui, theme, gradients, &mut model.watch),
            Center::Transmit => transmit = studio.show(ui, theme, gradients),
            Center::Direct => chat = crate::pages::chat::show(ui, theme, gradients, &mut model.direct_chat),
            Center::Channel => chat = crate::pages::chat::show(ui, theme, gradients, &mut model.chat),
        });
        for action in chat {
            self.chat_action(&ctx, action);
        }
        for action in home {
            self.home_action(&ctx, action);
        }
        for action in call {
            self.call_action(&ctx, action);
        }
        for action in watch {
            self.watch_action(&ctx, action);
        }
        for (id, action) in player {
            self.player_action(&ctx, id, action);
        }
        for action in transmit {
            self.transmit_action(&ctx, action);
        }
        self.sync_control();
        self.model.notifications_unread = self.center.unread_count().max(0) as u32;
        self.show_notices(ui, &ctx);
        self.show_mixer(ui, &ctx);
        self.show_device_menu(ui, &ctx);
        if self.model.stickers.open {
            // Com um menu ou uma pergunta por cima, clicar fora não fecha o painel.
            self.model.stickers.held = self.menu.is_some() || !self.asks.is_empty() || !self.windows.is_empty();
            self.model.stickers.sound = self.panel_sound();
            let (panel, library, art) = (&mut self.model.stickers, &self.stickers, &mut self.art);
            let actions = self.shell.overlay(ui, |ui, theme, gradients| sticker_panel::show(ui, theme, gradients, panel, library, art));
            for action in actions {
                self.sticker_action(&ctx, action);
            }
        }
        self.show_settings(ui, &ctx);
        self.show_picker(ui, &ctx);
        self.show_remote_control(ui, &ctx);
        self.show_windows(ui, &ctx);
        self.show_menu(ui, &ctx);
        self.show_asks(ui, &ctx);
        self.show_terms(ui, &ctx);
        self.show_toasts(ui, &ctx);
        self.place_embed(&ctx);
        for action in std::mem::take(&mut self.shell.actions) {
            self.shell_action(&ctx, action);
        }
        // O que foi pedido neste quadro já aparece no próximo.
        self.sync_rooms(&ctx);
    }

    /// Os avisos rápidos por cima de tudo, até das Configurações.
    fn show_toasts(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let toasts = &mut self.toasts;
        for command in self.shell.overlay(ui, |ui, theme, _| toasts.show(ui, theme)) {
            self.run(ctx, command);
        }
    }

    /// Avisa as salas que saiu e grava o que faltou do histórico das notificações ao fechar.
    pub fn on_exit(&mut self) {
        self.platform.set_tray(None);
        self.stop_watching();
        self.close_broadcast();
        self.close_embeds();
        if self.save_at.is_some() {
            self.save("as escolhas do player");
        }
        self.end_calls();
        self.files.stop();
        self.close_voices();
        self.transcripts.cancel();
        self.rooms.stop(&self.store.current);
        self.close_relay();
        if let Some(persistence) = &mut self.persistence {
            persistence.close();
        }
    }

    fn run(&mut self, ctx: &egui::Context, command: Command) {
        match command {
            Command::OpenUpdates => self.open_settings(Nav::Updates),
            Command::InstallUpdate => self.install_update(),
            // Notificações e Privacidade têm janela própria: como página das Configurações, ficariam em branco.
            Command::Settings(Nav::Notifications | Nav::Privacy) => self.open_presence_settings(),
            Command::Settings(nav) => self.open_settings(nav),
            Command::Notice(id) => self.open_notice(ctx, &id),
            Command::Watch(person) => self.watch_person(ctx, person),
            Command::Transmit => self.open_transmit(ctx),
            Command::Open(site) => self.open_link(site),
            Command::ShowFile(share) => self.show_file(&share),
            Command::OpenFirewall => self.open_firewall(),
            Command::OpenTailscale => self.open_tailscale(),
            Command::Roles(id) => self.open_roles(id, roles::Section::Server),
        }
    }

    /// As caixas de som e os volumes dos sons do app, como estão nas configurações.
    fn sounds_changed(&self) {
        let settings = &self.store.current;
        // No Windows o volume é o da sessão de som: aqui vai inteiro.
        let gain = if self.rooms.system_mixer { 1.0 } else { settings.mixer.app_sounds_gain() };
        self.sounds.configure(settings.resolve_notification_speaker(), gain);
        self.clips.configure(settings.speaker_id.as_deref(), gain);
    }

    /// Os três volumes do mixer vão para as sessões de som do sistema. `false`: quem aplica é o próprio app.
    fn apply_mixer(&self) -> bool {
        let m = &self.store.current.mixer;
        let lines = [(AudioRole::Voice, m.voip_percent, m.voip_muted), (AudioRole::Streams, m.streams_percent, m.streams_muted), (AudioRole::Notifications, m.app_sounds_percent, m.app_sounds_muted)];
        lines.into_iter().fold(false, |handled, (role, percent, muted)| self.platform.mixer_set(role, percent, muted) || handled)
    }

    /// O que a pessoa mudou no misturador do Windows volta para o mixer do ScreenFlow (olhado uma vez por segundo).
    fn sync_mixer(&mut self, ctx: &egui::Context) {
        if !self.rooms.system_mixer {
            return;
        }
        let now = Instant::now();
        let every = std::time::Duration::from_secs(1);
        if now >= self.mixer_read_at {
            self.mixer_read_at = now + every;
            let mut mixer = self.store.current.mixer.clone();
            for role in [AudioRole::Voice, AudioRole::Streams, AudioRole::Notifications] {
                let Some((percent, muted)) = self.platform.mixer_changed(role) else { continue };
                let line = match role {
                    AudioRole::Voice => (&mut mixer.voip_percent, &mut mixer.voip_muted),
                    AudioRole::Streams => (&mut mixer.streams_percent, &mut mixer.streams_muted),
                    AudioRole::Notifications => (&mut mixer.app_sounds_percent, &mut mixer.app_sounds_muted),
                };
                (*line.0, *line.1) = (percent, muted);
            }
            if mixer != self.store.current.mixer {
                self.model.settings.draft.mixer = mixer.clone();
                self.model.quick_mixer.mixer = mixer.clone();
                self.store.current.mixer = mixer;
                self.save_soon();
                self.rooms.mixer_changed(&self.store.current);
                ctx.request_repaint();
            }
        }
        // Só há o que olhar com som tocando: numa chamada ou assistindo.
        if self.rooms.voice_server().is_some() || !self.watching.is_empty() {
            ctx.request_repaint_after(every);
        }
    }

    /// Grava as configurações; o que não deu certo vai para o log com o que se queria guardar.
    fn save(&mut self, what: &str) -> bool {
        self.save_at = None;
        let saved = self.store.save();
        if let Err(error) = &saved {
            log::warn(&format!("Não deu para guardar {what}: {error}"));
        }
        saved.is_ok()
    }

    /// Grava daqui a meio segundo: o volume e a câmera do player mudam muitas vezes seguidas.
    fn save_soon(&mut self) {
        self.save_at.get_or_insert_with(|| Instant::now() + std::time::Duration::from_millis(500));
    }

    fn open_link(&self, target: &str) {
        if let Err(error) = self.platform.open(target) {
            log::warn(&format!("Não foi possível abrir {target}: {error}"));
        }
    }

    // ───────────────────────── Atualizações ─────────────────────────

    fn update_event(&mut self, ctx: &egui::Context, event: UpdateEvent) {
        match event {
            UpdateEvent::Checked { release, manual } => {
                self.store.current.last_update_check = Some(NetTime::now_local());
                self.save("a hora da última verificação");
                match release {
                    Some(release) if manual || self.store.current.skipped_version.as_deref() != Some(release.tag.as_str()) => self.announce_update(&release),
                    None if manual => {
                        self.toasts.push(ToastKind::Success, format!("Tudo certo: a {} é a versão mais recente.", current_version().display()));
                    }
                    _ => {}
                }
            }
            // O instalador fecha o ScreenFlow e abre a versão nova no fim.
            UpdateEvent::FilesOk(checked) => {
                self.toasts.push(ToastKind::Success, format!("Nenhum problema: {checked} arquivos do programa conferidos."));
            }
            UpdateEvent::Ready(path) => match self.platform.launch_installer(&path) {
                Ok(()) => self.exit(ctx),
                Err(error) => self.updates.failed_to_launch(&error),
            },
        }
    }

    fn announce_update(&mut self, release: &ReleaseInfo) {
        let version = release.version.display();
        self.notice_buttons.insert(UPDATE_NOTICE.into(), ("Atualizar agora", Command::InstallUpdate));
        let _ = self.center.post(NotificationRecord {
            id: UPDATE_NOTICE.into(),
            kind: NotificationKind::UPDATE,
            title: format!("Versão {version} disponível"),
            body: "Atualize com um clique: o ScreenFlow baixa o instalador oficial, confere e reabre sozinho.".into(),
            target_type: NotificationTargetType::UPDATES,
            ..Default::default()
        });
        self.toasts.push_with(ToastKind::Info, format!("Saiu a versão {version} do ScreenFlow."), "Ver novidades", Command::OpenUpdates);
    }

    /// Baixa e instala a versão encontrada, com a tela "Atualizações" aberta para mostrar o andamento.
    fn install_update(&mut self) {
        self.open_settings(Nav::Updates);
        if !self.transmit.is_live() {
            return self.updates.install();
        }
        let text = "A transmissão vai ser encerrada e o ScreenFlow reabre na versão nova em alguns segundos.";
        self.confirm(Dialog::confirm("Atualizar agora?", text, "Atualizar", false), |app, _| app.updates.install());
    }

    fn updates_action(&mut self, action: UpdatesAction) {
        match action {
            UpdatesAction::Check => self.updates.check(true),
            UpdatesAction::Install => self.install_update(),
            UpdatesAction::Cancel => self.updates.cancel(),
            UpdatesAction::Skip => {
                let Some(release) = self.updates.state().available else { return };
                self.store.current.skipped_version = Some(release.tag.clone());
                self.save("a versão pulada");
                self.remove_notice(UPDATE_NOTICE);
                let version = release.version.display();
                self.toasts.push(ToastKind::Info, format!("Ok, a versão {version} não vai mais aparecer no sininho. Dá para atualizar por aqui quando quiser."));
            }
            UpdatesAction::Auto(on) => {
                self.store.current.check_updates_on_start = on;
                self.save("a escolha de procurar sozinho");
            }
            UpdatesAction::OpenReleases => self.open_link(screenflow_update::RELEASES_PAGE),
            UpdatesAction::OpenTerms => self.open_link(terms::TERMS_URL),
            UpdatesAction::Repair => {
                if let Some(folder) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
                    // O reconhecimento de fala também: se faltar algum pedaço dele, baixa de novo.
                    self.fetch_speech_in_background();
                    self.updates.repair(folder);
                }
            }
        }
    }

    /// O que a tela "Atualizações" mostra agora.
    fn updates_view(&self) -> UpdatesView {
        let settings = &self.store.current;
        let last_check = settings
            .last_update_check
            .as_ref()
            .and_then(|when| chrono::DateTime::from_timestamp_millis(when.to_unix_ms()))
            .map(|when| friendly(when.with_timezone(&chrono::Local).naive_local(), chrono::Local::now().naive_local()));
        UpdatesView {
            state: self.updates.state(),
            version: current_version().display(),
            auto: settings.check_updates_on_start,
            skipped: settings.skipped_version.clone(),
            last_check: last_check.unwrap_or_default(),
        }
    }

    // ───────────────────────── Configurações ─────────────────────────

    /// Abre as Configurações no item dado, com o que é lido do PC (abrir com o Windows, dispositivos de som, redes).
    fn open_settings(&mut self, nav: Nav) {
        let machine = self.machine.clone();
        let view = &mut self.model.settings;
        view.open_with(&self.store.current, nav, &machine);
        view.official_server = default_server::is_official(&self.store);
        view.start_with_windows = self.platform.starts_with_windows();
        view.microphones = self.platform.microphones();
        view.speakers = self.platform.speakers();
        view.set_networks(&self.platform.networks());
        self.shown_nav = None;
    }

    fn show_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !self.model.settings.open {
            self.shown_nav = None;
            return;
        }
        // A tela acabou de aparecer (aberta de fora ou escolhida na lista): o `OnShown` da 1.8.5.
        let nav = self.model.settings.nav;
        if self.shown_nav != Some(nav) {
            self.shown_nav = Some(nav);
            if nav == Nav::Updates && self.update_check_is_stale() {
                self.updates.check(false);
            }
            self.settings_shown(nav);
        }
        if nav == Nav::Updates {
            self.model.settings.updates = self.updates_view();
        }
        self.fill_settings(ctx);
        let (view, images) = (&mut self.model.settings, &mut self.images);
        let actions = self.shell.overlay(ui, |ui, theme, gradients| settings::show(ui, theme, gradients, images, view));
        for action in actions {
            self.settings_action(ctx, action);
        }
    }

    fn update_check_is_stale(&self) -> bool {
        self.store.current.last_update_check.as_ref().is_none_or(|last| NetTime::now().to_unix_ms() - last.to_unix_ms() > STALE_CHECK_MS)
    }

    fn settings_action(&mut self, ctx: &egui::Context, action: SettingsAction) {
        match action {
            SettingsAction::Close => self.model.settings.open = false,
            SettingsAction::Save(settings) => {
                let start = self.model.settings.start_with_windows;
                let problem = if start == self.platform.starts_with_windows() { None } else { self.platform.set_starts_with_windows(start) };
                let ports = |s: &screenflow_settings::settings::AppSettings| (s.media_port, s.control_port, s.discovery_port, s.file_port);
                let (old_ports, file_port) = (ports(&self.store.current), self.store.current.file_port);
                settings::merge(*settings, &mut self.store.current);
                apply_shortcuts(&self.store.current);
                if self.store.current.file_port != file_port {
                    let post = self.jobs.post();
                    self.files.listen(self.store.current.file_port, &post);
                }
                let saved = self.save("as configurações");
                self.model.settings.saved_text = if saved { format!("Salvo às {}", now_hh_mm()) } else { "Não deu para salvar".into() };
                if saved {
                    self.rooms.settings_saved(&self.store.current);
                    self.presence_settings_saved();
                    self.sounds_changed();
                    self.stream_speaker_changed();
                    self.audio_options_changed();
                    self.update_relay();
                    if ports(&self.store.current) != old_ports {
                        self.ports_changed();
                    }
                    if self.transmit.is_live() {
                        self.quality_changed(None);
                    }
                }
                if let Some(problem) = problem {
                    self.model.settings.start_with_windows = !start;
                    self.model.settings.saved_text = problem;
                }
            }
            SettingsAction::Warning(text) => self.model.settings.saved_text = text,
            SettingsAction::Appearance { light, color } => {
                let mode = if light { Mode::Light } else { Mode::Dark };
                self.set_theme(ctx, Theme::new(mode, color.as_deref()));
                // Como na 1.8.5: o tema e a cor gravam na hora, sem esperar o "Salvar alterações".
                self.store.current.theme = i32::from(light);
                self.store.current.color_theme = color;
                self.save("o tema");
            }
            SettingsAction::Language(english) => {
                crate::i18n::set_english(english);
                self.store.current.english = english;
                self.save("o idioma");
                ctx.request_repaint();
            }
            SettingsAction::Mixer(mixer) => {
                // O mixer vale e grava na hora (o `MixerPanel`), sem esperar "Salvar alterações".
                self.store.current.mixer = mixer;
                self.save("o mixer");
                self.apply_mixer();
                self.sounds_changed();
                self.rooms.mixer_changed(&self.store.current);
            }
            SettingsAction::RefreshMicrophones => self.model.settings.microphones = self.platform.microphones(),
            SettingsAction::RefreshSpeakers => self.model.settings.speakers = self.platform.speakers(),
            SettingsAction::RefreshServer => {
                self.read_networks(true);
                self.read_tailscale(true);
                self.retry_relay();
            }
            SettingsAction::OpenLogs => {
                let dir = self.data.join("logs");
                let _ = std::fs::create_dir_all(&dir);
                self.open_link(&dir.to_string_lossy());
            }
            SettingsAction::Updates(action) => self.updates_action(action),
            SettingsAction::ChoosePhoto => self.choose_photo(),
            SettingsAction::RemovePhoto => self.remove_photo(),
            SettingsAction::OpenTransmit => {
                self.model.settings.open = false;
                self.open_transmit(ctx);
            }
            SettingsAction::OpenWatch => self.open_watch(),
            SettingsAction::Overview(action) => self.overview_action(ctx, action),
            SettingsAction::OpenPresence => self.open_presence_settings(),
            SettingsAction::AutoConfigure => self.auto_configure(),
            SettingsAction::MicTest => self.toggle_mic_test(),
            SettingsAction::MicMonitor => self.toggle_mic_monitor(),
            SettingsAction::Archive(on) => self.set_archive(on, self.store.current.chat_archive_folder.clone()),
            SettingsAction::ArchiveChoose => self.choose_archive(),
            SettingsAction::ArchiveDrive => self.set_archive(true, None),
            SettingsAction::ArchiveOpen => self.open_archive(),
            SettingsAction::Private(action) => self.private_action(ctx, action),
            SettingsAction::RefreshDiagnostics => self.write_diagnostics(true),
            SettingsAction::CopyDiagnostics => self.copy_diagnostics(ctx),
            SettingsAction::OpenFirewall => self.open_firewall(),
            SettingsAction::CopyAddress(address) => {
                ctx.copy_text(address.clone());
                self.toasts.push(ToastKind::Success, format!("Endereço {address} copiado. É só mandar para quem vai entrar no servidor."));
            }
            SettingsAction::Tailscale(button) => match button {
                VpnButton::Main => self.tailscale_main(),
                VpnButton::Cancel => self.cancel_vpn(true),
                VpnButton::Open => self.open_tailscale(),
                VpnButton::Guide => self.open_server_guide(),
            },
            SettingsAction::Radmin(button) => match button {
                VpnButton::Cancel => self.cancel_vpn(false),
                _ => self.open_radmin(),
            },
        }
    }

    // ───────────────────────── Sininho, mixer e figurinhas ─────────────────────────

    fn show_notices(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !self.model.notices.open {
            return;
        }
        let records = self.center.snapshot();
        let (panel, buttons) = (&mut self.model.notices, &self.notice_buttons);
        let list = crate::pages::notices::List {
            records: &records,
            button: &|id| buttons.get(id).map(|(text, _)| *text),
            now: NetTime::now().utc_ticks,
            to_local: &screenflow_room::notifications::utc_to_local,
        };
        for action in self.shell.overlay(ui, |ui, theme, _| crate::pages::notices::show(ui, theme, panel, &list)) {
            match action {
                NoticeAction::MarkAllRead => {
                    self.center.mark_all_read();
                }
                NoticeAction::Clear => {
                    self.center.clear(true);
                }
                NoticeAction::Remove(id) => self.remove_notice(&id),
                NoticeAction::Open(id) => self.open_notice(ctx, &id),
            }
        }
    }

    fn show_mixer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !self.model.quick_mixer.open {
            return;
        }
        let panel = &mut self.model.quick_mixer;
        for action in self.shell.overlay(ui, |ui, theme, gradients| crate::pages::quick_mixer::show(ui, theme, gradients, panel)) {
            match action {
                QuickMixerAction::Changed(mixer) => self.settings_action(ctx, SettingsAction::Mixer(mixer)),
                QuickMixerAction::More => self.open_settings(Nav::Voice),
            }
        }
    }

    // ───────────────────────── A moldura ─────────────────────────

    fn shell_action(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::ToggleTheme => {
                let mode = if self.shell.mode() == Mode::Dark { Mode::Light } else { Mode::Dark };
                let color = self.shell.theme.color.id;
                self.set_theme(ctx, Theme::new(mode, Some(color)));
                self.store.current.theme = i32::from(mode == Mode::Light);
                self.save("o tema");
            }
            Action::OpenDirect => self.show_home(crate::model::HomeTab::Available),
            Action::OpenConversation(id) => {
                if let Ok(peer) = id.parse() {
                    self.open_conversation(ctx, peer);
                }
            }
            Action::ConversationMenu(id) => {
                if let Ok(peer) = id.parse() {
                    self.conversation_menu(ctx, peer);
                }
            }
            Action::EditProfile => self.status_menu(ctx),
            Action::NewConversation => self.new_conversation(ctx),
            Action::HomeSection(crate::model::HomeSection::Stickers) => {
                if let Some(item) = self.shell.sticker_item {
                    self.model.stickers.open_at(ctx, item.right_top() + egui::vec2(8.0 + 14.0, -40.0 + 14.0));
                }
            }
            Action::HomeSection(section) => {
                self.show_conversation(None);
                let model = &mut self.model;
                model.page = None;
                crate::pages::home::select_section(&mut model.home, &mut model.home_section, section);
            }
            Action::OpenServer(id) => self.show_server(id.parse().ok()),
            Action::OpenMixer => {
                if let Some(button) = self.shell.mixer_button {
                    self.model.quick_mixer.toggle(ctx, button, &self.store.current.mixer);
                }
            }
            Action::Notifications => {
                if let Some(bell) = self.shell.bell {
                    self.model.notices.toggle(ctx, bell);
                }
            }
            Action::OpenSettings => self.open_settings(Nav::Stream),
            Action::SaveColumns => {
                let columns = self.model.columns;
                self.store.current.chat_channels_width = columns.channels;
                self.store.current.chat_members_width = columns.members;
                self.save("a largura das colunas");
            }
            Action::ToggleMute => {
                self.rooms.toggle_microphone(&mut self.store);
                self.mic_cue();
            }
            Action::ToggleDeafen => {
                self.rooms.set_deafened(&mut self.store, !self.rooms.deafened());
                self.mic_cue();
            }
            Action::MicMenu => self.device_menu(ctx, true),
            Action::SoundMenu => self.device_menu(ctx, false),
            Action::StopLive => self.stop_broadcast(ctx),
            Action::Channel(action) => self.channel_action(ctx, action),
            Action::Dock(action) => self.dock_action(ctx, action),
            Action::ServerMenu(id) => self.server_menu(ctx, id.parse().ok()),
            Action::AddServer => self.add_server_menu(ctx),
            Action::DiscoverServers => self.discover_servers(),
        }
    }
}

/// Abre o histórico das notificações (gera a chave na primeira vez, como a versão em C#). Sem ele, a central funciona só
/// nesta sessão.
fn open_history(data: &Path, store: &mut SettingsStore, center: &Arc<NotificationCenter>) -> Option<NotificationPersistence> {
    if store.current.notification_history_key.as_ref().is_none_or(|k| k.len() != 32) {
        let mut key = vec![0u8; 32];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut key);
        store.current.notification_history_key = Some(key);
        if let Err(error) = store.save() {
            log::warn(&format!("A chave do histórico de notificações não foi guardada: {error}"));
        }
    }
    let key = store.current.notification_history_key.clone()?;
    match NotificationStore::new(data.join(NotificationStore::FILE_NAME), &key) {
        Ok(history) => Some(NotificationPersistence::new(Arc::clone(center), history)),
        Err(problem) => {
            log::warn(&format!("O histórico de notificações não abriu: {problem}"));
            None
        }
    }
}

/// A hora local "HH:mm" (o "Salvo às" da 1.8.5).
fn now_hh_mm() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

/// As bordas que redimensionam a janela sem moldura (`ResizeBorderThickness="6"`).
fn resize_borders(ctx: &egui::Context) {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let Some(pointer) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    let screen = ctx.content_rect();
    let Some(direction) = edge(screen, pointer, tokens::RESIZE_BORDER) else { return };
    ctx.set_cursor_icon(match direction {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
    });
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}

fn edge(screen: Rect, p: Pos2, border: f32) -> Option<ResizeDirection> {
    let (left, right) = (p.x - screen.min.x < border, screen.max.x - p.x < border);
    let (top, bottom) = (p.y - screen.min.y < border, screen.max.y - p.y < border);
    Some(match (left, right, top, bottom) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (_, true, true, _) => ResizeDirection::NorthEast,
        (true, _, _, true) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::West,
        (_, true, ..) => ResizeDirection::East,
        (_, _, true, _) => ResizeDirection::North,
        (_, _, _, true) => ResizeDirection::South,
        _ => return None,
    })
}

/// (2.1.2) Os atalhos de quem controla outro PC valem na hora.
fn apply_shortcuts(settings: &screenflow_settings::settings::AppSettings) {
    use screenflow_control::shortcut::{Shortcuts, set_current};
    set_current(Shortcuts::from_saved(&settings.control_menu_shortcut, &settings.control_exit_shortcut, &settings.control_game_shortcut));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;
    use crate::model::Connection;
    use crate::pages::settings::Device;
    use crate::room::testing::Pc;
    use egui::{Event, PointerButton, pos2, vec2};
    use screenflow_net::local_networks::LocalNetworkAddress;
    use screenflow_update::release::Version;
    use screenflow_update::updater::UpdateError;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::time::Duration;

    /// O que o Windows de mentira viu.
    #[derive(Default)]
    struct Seen {
        opened: Mutex<Vec<String>>,
        launched: Mutex<Vec<PathBuf>>,
        refuse_installer: AtomicBool,
    }

    struct FakeWindows(Arc<Seen>);

    impl Platform for FakeWindows {
        fn starts_with_windows(&self) -> bool {
            false
        }
        fn set_starts_with_windows(&self, _: bool) -> Option<String> {
            None
        }
        fn microphones(&self) -> Vec<Device> {
            Vec::new()
        }
        fn speakers(&self) -> Vec<Device> {
            Vec::new()
        }
        fn networks(&self) -> Vec<LocalNetworkAddress> {
            demo::networks()
        }
        fn open(&self, target: &str) -> Result<(), String> {
            self.0.opened.lock().unwrap().push(target.into());
            Ok(())
        }
        fn launch_installer(&self, path: &Path) -> Result<(), UpdateError> {
            if self.0.refuse_installer.load(Ordering::SeqCst) {
                return Err(UpdateError::Failed("recusado".into()));
            }
            self.0.launched.lock().unwrap().push(path.into());
            Ok(())
        }
    }

    /// Um GitHub de mentira com (ou sem) a versão 9.0.0.
    struct FakeGitHub {
        newer: Arc<AtomicBool>,
        checks: Arc<AtomicU32>,
    }

    impl Source for FakeGitHub {
        fn check(&self) -> Result<Option<ReleaseInfo>, UpdateError> {
            self.checks.fetch_add(1, Ordering::SeqCst);
            Ok(self.newer.load(Ordering::SeqCst).then(release))
        }
        fn download(&self, _: &ReleaseInfo, progress: &mut dyn FnMut(f64), _: &AtomicBool) -> Result<PathBuf, UpdateError> {
            progress(0.5);
            Ok("instalador.exe".into())
        }
    }

    fn release() -> ReleaseInfo {
        ReleaseInfo {
            version: Version::new(9, 0, 0),
            tag: "v9.0.0".into(),
            name: "ScreenFlow 9.0.0".into(),
            notes: "- Novidade".into(),
            installer_url: None,
            installer_name: None,
            installer_size: 0,
            sha256_url: None,
        }
    }

    /// O app inteiro com uma pasta de dados só dele.
    struct Bench {
        ctx: egui::Context,
        app: App,
        seen: Arc<Seen>,
        newer: Arc<AtomicBool>,
        checks: Arc<AtomicU32>,
        commands: Vec<ViewportCommand>,
        folder: PathBuf,
        shapes: Vec<egui::epaint::ClippedShape>,
        size: egui::Vec2,
    }

    impl Bench {
        fn new(newer: bool, prepare: impl FnOnce(&mut SettingsStore)) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let folder = std::env::temp_dir().join(format!("screenflow-app-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst)));
            let _ = std::fs::remove_dir_all(&folder);
            let mut store = SettingsStore::open(&folder.join("settings.json"));
            store.current.accepted_terms = terms::TERMS_VERSION;
            prepare(&mut store);
            store.save().unwrap();
            let ctx = egui::Context::default();
            let (seen, newer, checks) = (Arc::new(Seen::default()), Arc::new(AtomicBool::new(newer)), Arc::new(AtomicU32::new(0)));
            let setup = Setup {
                data: folder.clone(),
                platform: Box::new(FakeWindows(Arc::clone(&seen))),
                updates: Box::new(FakeGitHub { newer: Arc::clone(&newer), checks: Arc::clone(&checks) }),
                icons: None,
                network: Network::Loopback,
                startup: Startup::default(),
            };
            let mut app = App::new(&ctx, setup);
            // Os testes de conversa usam a sala da rede; o que a esconde tem o teste dele.
            app.hide_network_room = false;
            Bench { ctx, app, seen, newer, checks, commands: Vec::new(), folder, shapes: Vec::new(), size: vec2(1320.0, 860.0) }
        }

        /// Um quadro inteiro (`logic` e `ui`), como no eframe.
        fn frame(&mut self, events: Vec<Event>) {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), self.size)), events, ..Default::default() };
            let app = &mut self.app;
            let mut output = self.ctx.run_ui(input, |ui| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            });
            for viewport in output.viewport_output.into_values() {
                self.commands.extend(viewport.commands);
            }
            self.shapes = std::mem::take(&mut output.shapes);
            // Sem placa de vídeo nos testes: as texturas pedidas são descartadas de propósito.
            output.textures_delta.clear();
        }

        /// Os textos desenhados à direita de `x`, com a altura de cada um.
        fn words(&self, x: f32) -> Vec<(String, i32)> {
            fn walk(shape: &egui::Shape, x: f32, found: &mut Vec<(String, i32)>) {
                match shape {
                    egui::Shape::Text(text) if text.pos.x > x => found.push((text.galley.text().to_owned(), text.pos.y.round() as i32)),
                    egui::Shape::Vec(list) => list.iter().for_each(|shape| walk(shape, x, found)),
                    _ => {}
                }
            }
            let mut found = Vec::new();
            self.shapes.iter().for_each(|clipped| walk(&clipped.shape, x, &mut found));
            found
        }

        /// O meio de um texto desenhado (o de cima, quando há mais de um igual).
        fn find(&self, wanted: &str) -> Pos2 {
            fn walk(shape: &egui::Shape, wanted: &str, found: &mut Option<Pos2>) {
                match shape {
                    egui::Shape::Text(text) if text.galley.text() == wanted => *found = Some(text.galley.rect.translate(text.pos.to_vec2()).center()),
                    egui::Shape::Vec(list) => list.iter().for_each(|shape| walk(shape, wanted, found)),
                    _ => {}
                }
            }
            let mut found = None;
            self.shapes.iter().for_each(|clipped| walk(&clipped.shape, wanted, &mut found));
            found.unwrap_or_else(|| panic!("\"{wanted}\" não está na tela: {:?}", self.words(0.0)))
        }

        /// Gira a roda do mouse com o ponteiro em `at`.
        fn wheel(&mut self, at: Pos2, points: f32) {
            let turn = Event::MouseWheel { source: egui::MouseWheelSource::Wheel, unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, points), phase: egui::TouchPhase::Move, modifiers: Default::default() };
            self.frame(vec![Event::PointerMoved(at)]);
            self.frame(vec![turn]);
            for _ in 0..30 {
                self.frame(vec![]);
            }
        }

        fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
            let press = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
            self.frame(vec![press(true)]);
            self.frame(vec![press(false)]);
        }

        /// Abre a sala da rede, como clicar nela na coluna dos servidores.
        fn open_room(&mut self) {
            self.frame(vec![]);
            self.app.shell_action(&self.ctx.clone(), Action::OpenServer("rede".into()));
            self.frame(vec![]);
        }

        /// O meio da caixa de escrever.
        fn composer(&self) -> Pos2 {
            self.app.model.chat.composer_row.expect("a conversa na tela").center()
        }

        fn texts(&self) -> Vec<&str> {
            self.app.model.chat.messages.iter().map(|m| m.body.as_str()).collect()
        }

        /// Roda os dois PCs até acontecer.
        fn with(&mut self, other: &mut Pc, what: &str, done: impl Fn(&Bench, &Pc) -> bool) {
            let limit = Instant::now() + Duration::from_secs(10);
            loop {
                self.frame(vec![]);
                other.poll();
                if done(self, other) {
                    return;
                }
                assert!(Instant::now() < limit, "não aconteceu: {what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn click(&mut self, at: Pos2) {
            let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
            self.frame(vec![Event::PointerMoved(at)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
            self.frame(vec![]);
        }

        /// Roda quadros até acontecer (os serviços respondem de outras threads).
        fn until(&mut self, what: &str, done: impl Fn(&Bench) -> bool) {
            let limit = Instant::now() + Duration::from_secs(10);
            while !done(self) {
                assert!(Instant::now() < limit, "não aconteceu: {what}");
                self.frame(vec![]);
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        fn saved(&self) -> SettingsStore {
            SettingsStore::open(&self.folder.join("settings.json"))
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            self.app.on_exit();
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    #[test]
    fn a_new_version_shows_up_on_its_own() {
        let mut bench = Bench::new(true, |_| {});
        bench.until("o aviso da versão nova", |b| b.app.center.get(UPDATE_NOTICE).is_some());
        let notice = bench.app.center.get(UPDATE_NOTICE).unwrap();
        assert_eq!(notice.title, "Versão 9.0.0 disponível");
        assert_eq!(notice.target_type, NotificationTargetType::UPDATES);
        assert!(!bench.app.toasts.is_empty());
        assert!(bench.saved().current.last_update_check.is_some(), "a hora da verificação fica guardada");
        assert_eq!(bench.checks.load(Ordering::SeqCst), 1);

        // Clicar no aviso instala, como o "Atualizar agora" da 1.8.5: baixa, abre o instalador e fecha.
        let ctx = bench.ctx.clone();
        bench.app.open_notice(&ctx, UPDATE_NOTICE);
        assert!(bench.app.model.settings.open && bench.app.model.settings.nav == Nav::Updates);
        bench.until("o instalador abrir", |b| !b.seen.launched.lock().unwrap().is_empty());
        assert_eq!(*bench.seen.launched.lock().unwrap(), vec![PathBuf::from("instalador.exe")]);
        bench.frame(vec![]);
        assert!(bench.commands.contains(&ViewportCommand::Close), "{:?}", bench.commands);
    }

    #[test]
    fn an_installer_that_does_not_open_explains_why() {
        let mut bench = Bench::new(true, |_| {});
        bench.seen.refuse_installer.store(true, Ordering::SeqCst);
        bench.until("a versão nova", |b| b.app.updates.state().available.is_some());
        let ctx = bench.ctx.clone();
        bench.app.run(&ctx, Command::InstallUpdate);
        bench.until("o erro na tela", |b| b.app.model.settings.updates.state.error.is_some());
        assert_eq!(bench.app.model.settings.updates.state.error.as_deref(), Some("A atualização falhou: recusado"));
        assert!(!bench.commands.contains(&ViewportCommand::Close), "o app continua aberto");
    }

    #[test]
    fn a_skipped_version_stays_quiet() {
        let mut bench = Bench::new(true, |store| store.current.skipped_version = Some("v9.0.0".into()));
        bench.until("a resposta", |b| b.app.updates.state().available.is_some() && b.app.store.current.last_update_check.is_some());
        assert!(bench.app.center.get(UPDATE_NOTICE).is_none());
        assert!(bench.app.toasts.is_empty());
        // Procurar de propósito avisa mesmo assim.
        bench.app.updates_action(UpdatesAction::Check);
        bench.until("o aviso", |b| b.app.center.get(UPDATE_NOTICE).is_some());
        // E pular de novo tira do sininho.
        bench.app.updates_action(UpdatesAction::Skip);
        assert!(bench.app.center.get(UPDATE_NOTICE).is_none());
        assert_eq!(bench.saved().current.skipped_version.as_deref(), Some("v9.0.0"));
    }

    #[test]
    fn turned_off_it_only_checks_when_the_page_opens() {
        let mut bench = Bench::new(false, |store| store.current.check_updates_on_start = false);
        for _ in 0..5 {
            bench.frame(vec![]);
        }
        assert_eq!(bench.checks.load(Ordering::SeqCst), 0);
        bench.app.open_settings(Nav::Updates);
        bench.until("a primeira verificação", |b| b.app.store.current.last_update_check.is_some());
        bench.until("a hora na tela", |b| b.app.model.settings.updates.last_check.starts_with("hoje às"));
        assert_eq!(bench.checks.load(Ordering::SeqCst), 1);
        assert!(bench.app.toasts.is_empty(), "sem versão nova e sem pedir, não avisa");
        // Fechar e abrir de novo logo depois não procura outra vez; o botão procura e responde.
        bench.app.settings_action(&bench.ctx.clone(), SettingsAction::Close);
        bench.frame(vec![]);
        bench.app.open_settings(Nav::Updates);
        bench.frame(vec![]);
        assert_eq!(bench.checks.load(Ordering::SeqCst), 1);
        bench.app.updates_action(UpdatesAction::Check);
        bench.until("a resposta do botão", |b| !b.app.toasts.is_empty());
        assert_eq!(bench.checks.load(Ordering::SeqCst), 2);
        // A troca de "Procurar sozinho" grava na hora.
        bench.app.updates_action(UpdatesAction::Auto(true));
        assert!(bench.saved().current.check_updates_on_start);
        bench.newer.store(true, Ordering::SeqCst);
        bench.app.updates_action(UpdatesAction::OpenReleases);
        assert_eq!(*bench.seen.opened.lock().unwrap(), vec![screenflow_update::RELEASES_PAGE.to_string()]);
    }

    #[test]
    fn dragging_a_column_keeps_the_width() {
        let mut bench = Bench::new(false, |store| store.current.check_updates_on_start = false);
        bench.open_room();
        // Com 1320 de largura: canais 236 e membros 240, como na 1.8.5.
        assert_eq!(bench.app.model.chat.people_width, 240.0);
        let button = |at, pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut drag = |from: Pos2, to: Pos2| {
            bench.frame(vec![Event::PointerMoved(from)]);
            bench.frame(vec![button(from, true)]);
            bench.frame(vec![Event::PointerMoved(from + (to - from) / 2.0)]);
            bench.frame(vec![Event::PointerMoved(to)]);
            bench.frame(vec![button(to, false)]);
            bench.frame(vec![]);
            (bench.saved().current.chat_channels_width, bench.saved().current.chat_members_width)
        };
        // Pega 2 px à direita da linha: a divisa anda junto, sem pular.
        assert_eq!(drag(pos2(72.0 + 236.0 + 2.0, 300.0), pos2(72.0 + 300.0 + 2.0, 320.0)), (Some(300.0), None));
        assert_eq!(drag(pos2(1320.0 - 240.0, 300.0), pos2(1320.0 - 330.0, 300.0)), (Some(300.0), Some(330.0)));
        assert_eq!(drag(pos2(72.0 + 300.0, 300.0), pos2(80.0, 300.0)), (Some(180.0), Some(330.0)), "não passa do mínimo");
        // Dois cliques voltam à automática.
        bench.click(pos2(72.0 + 180.0, 300.0));
        bench.click(pos2(72.0 + 180.0, 300.0));
        assert_eq!(bench.saved().current.chat_channels_width, None);
        assert_eq!(bench.app.model.columns.members, Some(330.0));
    }

    #[test]
    fn the_gear_opens_the_settings_and_escape_closes_them() {
        let mut bench = Bench::new(false, |store| store.current.check_updates_on_start = false);
        bench.frame(vec![]);
        // A engrenagem: o último botão do cartão embaixo da coluna da esquerda.
        bench.click(pos2(72.0 + 236.0 - 8.0 - 15.0, 860.0 - 8.0 - 18.0));
        assert!(bench.app.model.settings.open);
        assert_eq!(bench.app.model.settings.addresses.len(), 2, "as redes vêm do PC");
        let escape = Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        bench.frame(vec![escape]);
        assert!(!bench.app.model.settings.open);
    }

    #[test]
    fn the_wheel_scrolls_every_tab_of_the_settings() {
        use crate::pages::settings::Nav;
        let mut bench = quiet();
        bench.frame(vec![]);
        let tabs = [
            Nav::Profile, Nav::Voice, Nav::Stream, Nav::Network, Nav::Themes, Nav::Updates, Nav::Shortcuts, Nav::Notifications, Nav::Privacy,
            Nav::Player, Nav::Server, Nav::Transmit, Nav::Monitor, Nav::Overview,
        ];
        let mut long = 0;
        for tab in tabs {
            bench.app.open_settings(tab);
            bench.frame(vec![]);
            bench.frame(vec![]);
            let before = bench.words(320.0);
            if !before.iter().any(|(_, y)| *y > 815) {
                continue;
            }
            long += 1;
            for at in [pos2(700.0, 420.0), pos2(1150.0, 200.0)] {
                let before = bench.words(320.0);
                bench.wheel(at, -200.0);
                assert!(before != bench.words(320.0), "a roda não desce a aba {} com o ponteiro em {at:?}", tab as u8);
                bench.wheel(at, 2000.0);
            }
        }
        assert!(long >= 3, "as abas compridas: {long}");
    }

    /// Números ao acaso, sempre os mesmos para a mesma semente.
    struct Dice(u64);

    impl Dice {
        fn next(&mut self, below: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % below
        }
    }

    /// Clica, rola, digita e muda o tamanho da janela ao acaso no app inteiro: nada pode derrubar nem travar. Com
    /// `SF_BAGUNCA=sementes:passos` roda mais tempo.
    #[test]
    fn random_use_never_crashes_the_app() {
        let (seeds, steps) = std::env::var("SF_BAGUNCA")
            .ok()
            .and_then(|v| v.split_once(':').map(|(a, b)| (a.parse().unwrap_or(2), b.parse().unwrap_or(400))))
            .unwrap_or((2u64, 400u32));
        let first: u64 = std::env::var("SF_SEMENTE").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
        for seed in first..first + seeds {
            let (mut bench, mut bia) = (quiet(), Pc::open("Bia", |_| {}));
            bench.open_room();
            bia.call(&bench.app.rooms);
            bench.with(&mut bia, "os dois se verem", |_, b| !b.names().is_empty());
            let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let mut log: Vec<String> = Vec::new();
            for step in 0..steps {
                let size = bench.size;
                let at = pos2(dice.next(size.x as u64) as f32, dice.next(size.y as u64) as f32);
                let kind = dice.next(100);
                log.push(format!("{step}: {kind} em {at:?} ({size:?})"));
                if log.len() > 12 {
                    log.remove(0);
                }
                let started = Instant::now();
                let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match kind {
                    0..=54 => bench.click(at),
                    55..=59 => {
                        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Default::default() };
                        bench.frame(vec![Event::PointerMoved(at)]);
                        bench.frame(vec![button(true)]);
                        bench.frame(vec![button(false)]);
                    }
                    60..=69 => bench.wheel(at, if dice.next(2) == 0 { -300.0 } else { 300.0 }),
                    70..=77 => {
                        let text = ["oi", "@Bia ", "https://exemplo.invalido/x.gif", "ç ã é 🎉", "1.2.3.4:47810", "", " ", "/", "a"][dice.next(9) as usize];
                        bench.frame(vec![Event::Text(text.into())]);
                    }
                    78..=85 => {
                        let key = [egui::Key::Escape, egui::Key::Enter, egui::Key::Tab, egui::Key::ArrowUp, egui::Key::ArrowDown, egui::Key::Backspace, egui::Key::Delete, egui::Key::F3, egui::Key::F][dice.next(9) as usize];
                        bench.key(key, Default::default());
                    }
                    86..=89 => {
                        let to = pos2(dice.next(size.x as u64) as f32, dice.next(size.y as u64) as f32);
                        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
                        bench.frame(vec![Event::PointerMoved(at)]);
                        bench.frame(vec![button(at, true)]);
                        bench.frame(vec![Event::PointerMoved(to)]);
                        bench.frame(vec![button(to, false)]);
                    }
                    90..=92 => bench.size = [vec2(1320.0, 860.0), vec2(1100.0, 700.0), vec2(1920.0, 1040.0), vec2(1000.0, 660.0)][dice.next(4) as usize],
                    93..=95 => {
                        use crate::pages::settings::Nav;
                        let tabs = [Nav::Profile, Nav::Voice, Nav::Stream, Nav::Network, Nav::Themes, Nav::Updates, Nav::Shortcuts, Nav::Notifications, Nav::Privacy, Nav::Player, Nav::Server, Nav::Transmit, Nav::Monitor, Nav::Overview];
                        bench.app.open_settings(tabs[dice.next(tabs.len() as u64) as usize]);
                        bench.frame(vec![]);
                    }
                    96..=97 => {
                        let _ = bia.server().send("oi de volta", None, None);
                        std::thread::sleep(Duration::from_millis(30));
                        bia.poll();
                        bench.frame(vec![]);
                    }
                    _ => bench.frame(vec![]),
                }));
                assert!(done.is_ok(), "semente {seed}, passo {step}:\n{}", log.join("\n"));
                assert!(started.elapsed() < Duration::from_secs(5), "travou: semente {seed}, passo {step}:\n{}", log.join("\n"));
            }
        }
    }

    fn free_port() -> i32 {
        std::net::TcpListener::bind("127.0.0.1:0").and_then(|listener| listener.local_addr()).map(|address| i32::from(address.port())).unwrap()
    }

    fn quiet() -> Bench {
        Bench::new(false, |store| {
            store.current.check_updates_on_start = false;
            store.current.device_name = "Ana".into();
        })
    }

    #[test]
    fn without_a_server_of_yours_there_is_no_general_room() {
        let (mut ana, mut bia) = (quiet(), Pc::with_identity("Bia"));
        ana.app.hide_network_room = true;
        bia.call(&ana.app.rooms);
        ana.with(&mut bia, "os dois se verem", |a, b| a.app.model.chat.groups.first().is_some_and(|g| g.members.len() == 2) && !b.names().is_empty());
        assert!(ana.app.model.servers.is_empty() && ana.app.model.showing_direct);
        ana.with(&mut bia, "Bia aparecer em Adicionar amigo", |a, _| !a.app.model.home.suggestions.is_empty());
        // Uma mensagem de quem ainda usa a sala geral não vira aviso nem contagem.
        bia.server().send("oi geral", None, None).unwrap();
        ana.with(&mut bia, "a mensagem chegar", |a, _| a.app.rooms.active().unread() == 1);
        assert_eq!(ana.app.model.notifications_unread, 0);
        assert!(ana.app.model.servers.is_empty() && ana.app.model.showing_direct);
    }

    #[test]
    fn it_opens_on_the_start_page_with_nothing_made_up() {
        let mut bench = quiet();
        bench.frame(vec![]);
        let model = &bench.app.model;
        assert_eq!(model.center(), Center::Home);
        assert_eq!((model.me.name.as_str(), model.me.status_text.as_str()), ("Ana", "Disponível"));
        assert_eq!((model.servers.len(), model.servers[0].connection), (1, Connection::Searching));
        assert!(model.home.friends.is_empty() && model.home.streams.is_empty() && model.direct.is_empty());
        assert!(model.voice.is_none() && model.notifications_unread == 0);
        bench.open_room();
        assert_eq!(bench.app.model.center(), Center::Channel);
        assert_eq!((bench.app.model.chat.title.as_str(), bench.texts().len()), ("geral", 0));
    }

    #[test]
    fn what_is_typed_goes_to_the_others_and_theirs_shows_up() {
        let (mut ana, mut bia) = (quiet(), Pc::open("Bia", |_| {}));
        ana.open_room();
        bia.call(&ana.app.rooms);
        ana.with(&mut bia, "os dois se verem", |a, b| a.app.model.chat.groups[0].members.len() == 2 && !b.names().is_empty());
        assert_eq!(ana.app.model.servers[0].connection, Connection::Online);

        // Escrever e apertar Enter: a caixa fica vazia e a mensagem aparece dos dois lados.
        let at = ana.composer();
        ana.click(at);
        ana.frame(vec![Event::Text("oi".into())]);
        ana.key(egui::Key::Enter, egui::Modifiers::SHIFT);
        ana.frame(vec![Event::Text("tudo bem?".into())]);
        assert_eq!(ana.app.model.chat.composer, "oi\ntudo bem?", "Shift+Enter quebra a linha");
        ana.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(ana.app.model.chat.composer, "");
        assert_eq!(ana.texts(), ["oi\ntudo bem?"]);
        assert!(ana.app.model.chat.messages[0].mine);
        ana.with(&mut bia, "a mensagem chegar", |_, b| b.texts() == ["oi\ntudo bem?"]);
        // Enter com a caixa vazia não manda nada.
        ana.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(ana.texts().len(), 1);

        // No Início, o que chega conta como não lida; abrir a sala marca como lida.
        ana.app.shell_action(&ana.ctx.clone(), Action::OpenDirect);
        ana.frame(vec![]);
        bia.server().send("tudo!", None, None).unwrap();
        ana.with(&mut bia, "a resposta", |a, _| a.texts().len() == 2);
        assert_eq!(ana.app.model.servers[0].unread, 1);
        ana.open_room();
        assert_eq!(ana.app.model.servers[0].unread, 0);
    }

    #[test]
    fn replies_work_in_private_and_forwarding_goes_elsewhere_without_leaving() {
        use crate::pages::chat::ChatAction;
        // Uma porta de arquivos só deste teste: os outros abrem a padrão ao mesmo tempo.
        let mut ana = Bench::new(false, |store| {
            store.current.check_updates_on_start = false;
            store.current.device_name = "Ana".into();
            store.current.file_port = free_port();
        });
        let mut bia = Pc::with_identity("Bia");
        let mut caio = Pc::with_identity("Caio");
        ana.open_room();
        bia.call(&ana.app.rooms);
        caio.call(&ana.app.rooms);
        ana.with(&mut bia, "Bia aparecer", |a, _| a.app.rooms.active().people().iter().any(|p| p.name == "Bia" && p.can_message));
        ana.with(&mut caio, "Caio aparecer", |a, _| a.app.rooms.active().people().iter().any(|p| p.name == "Caio" && p.can_message));
        let id = |bench: &Bench, name: &str| bench.app.rooms.active().people().iter().find(|p| p.name == name).unwrap().id;
        let (bia_id, caio_id) = (id(&ana, "Bia"), id(&ana, "Caio"));
        let ctx = ana.ctx.clone();

        // Na privada: responder a uma mensagem específica.
        ana.app.open_direct(&ctx, caio_id, "Caio");
        ana.app.open_direct(&ctx, bia_id, "Bia");
        ana.frame(vec![]);
        ana.app.chat_action(&ctx, ChatAction::Send("segredo da Bia".into()));
        ana.frame(vec![]);
        let first = ana.app.model.direct_chat.messages[0].id.clone();
        ana.app.chat_action(&ctx, ChatAction::Reply(first.clone()));
        assert_eq!(ana.app.model.direct_chat.reply, Some(("Respondendo a Ana".into(), "segredo da Bia".into())));

        // A citação fica na conversa dela: não vai para a do Caio, e volta quando se volta.
        ana.app.open_direct(&ctx, caio_id, "Caio");
        assert_eq!((ana.app.model.direct_chat.reply.clone(), ana.app.compose(true).reply.clone()), (None, None));
        ana.app.open_direct(&ctx, bia_id, "Bia");
        assert!(ana.app.model.direct_chat.reply.is_some());
        ana.app.chat_action(&ctx, ChatAction::Send("respondendo".into()));
        ana.frame(vec![]);
        assert_eq!(ana.app.model.direct_chat.reply, None);
        let row = ana.app.model.direct_chat.messages.last().unwrap();
        assert_eq!((row.body.as_str(), row.reply.clone(), row.forwarded), ("respondendo", Some(("Ana".into(), "segredo da Bia".into())), false));
        let answer = row.id.clone();

        // A citação leva à mensagem respondida (e a tela rola até ela no quadro seguinte).
        assert_eq!(row.reply_to, first);
        ana.app.chat_action(&ctx, ChatAction::GoTo(first.clone()));
        assert_eq!(ana.app.model.direct_chat.go_to.as_ref(), Some(&first));
        ana.frame(vec![]);
        assert_eq!(ana.app.model.direct_chat.go_to, None);

        // Encaminhar a resposta para o Caio e para o canal, sem sair da conversa com a Bia.
        let message = ana.app.message_at(&answer).unwrap();
        let content = ana.app.forward_content(&answer, &message).unwrap();
        let all = ana.app.forward_destinations();
        let pick = |name: &str| all.iter().find(|d| d.name == name).unwrap_or_else(|| panic!("sem {name}: {:?}", all.iter().map(|d| &d.name).collect::<Vec<_>>())).clone();
        ana.app.forward_to(content, vec![pick("Caio"), pick("#geral")]);
        ana.frame(vec![]);
        assert_eq!(ana.app.direct.current(), Some(bia_id), "continua na conversa de antes");
        assert_eq!(ana.app.model.direct_chat.messages.len(), 2);
        ana.with(&mut bia, "chegar no canal", |_, b| b.texts() == ["respondendo"]);
        let got = &bia.server().current().talk.messages()[0];
        assert!(got.forwarded && got.reply.is_none(), "sem a citação da conversa de onde veio: {got:?}");
        ana.app.open_direct(&ctx, caio_id, "Caio");
        ana.frame(vec![]);
        let row = ana.app.model.direct_chat.messages.last().unwrap();
        assert_eq!((row.body.as_str(), row.reply.clone(), row.forwarded), ("respondendo", None, true));
        ana.frame(vec![]);
        assert!(ana.words(0.0).iter().any(|(text, _)| text == "Encaminhada"), "{:?}", ana.words(0.0));

        // Uma imagem e um arquivo do canal vão para a privada, abertos e cifrados de novo.
        ana.open_room();
        let picture = crate::pictures::make_chat_image(&image::DynamicImage::new_rgb8(64, 48)).unwrap();
        ana.app.compose(false).image = Some(picture.clone());
        ana.app.chat_action(&ctx, ChatAction::Send("olha".into()));
        let attached = ana.folder.join("relatorio.txt");
        std::fs::write(&attached, b"conteudo do arquivo").unwrap();
        ana.app.attach_files(false, vec![attached]);
        ana.until("o arquivo ficar pronto", |b| b.app.compose[0].files.iter().all(|f| f.is_ready()));
        ana.app.chat_action(&ctx, ChatAction::Send(String::new()));
        ana.frame(vec![]);
        let channel: Vec<String> = ana.app.model.chat.messages.iter().map(|m| m.id.clone()).collect();
        assert_eq!(channel.len(), 3, "{:?}", ana.texts());
        let caio_row = vec![ana.app.forward_destinations().into_iter().find(|d| d.name == "Caio").unwrap()];
        for id in &channel[1..] {
            let message = ana.app.message_at(id).unwrap();
            let content = ana.app.forward_content(id, &message).unwrap();
            ana.app.forward_to(content, caio_row.clone());
        }
        ana.app.open_direct(&ctx, caio_id, "Caio");
        ana.until("o arquivo encaminhado", |b| b.app.direct.messages().iter().any(|m| m.file.is_some()));
        let records: Vec<_> = ana.app.direct.messages().to_vec();
        assert!(records.iter().all(|m| m.forwarded && m.reply.is_none()));
        let sent = records.iter().find(|m| m.file.is_none() && m.image.is_some()).unwrap();
        let sealed = sent.image.as_ref().unwrap();
        let opened = screenflow_room::direct::open_blob(&ana.app.rooms.blob(&sealed.blob_id).unwrap(), &sealed.key).unwrap();
        assert_eq!((opened, sent.text.as_str()), (picture.data.to_vec(), "olha"));
        let file = records.iter().find_map(|m| m.file.clone()).unwrap();
        assert_eq!((file.name.as_str(), file.size), ("relatorio.txt", 19));
        assert!(ana.app.files.local(&file.share).is_some() || { ana.frame(vec![]); ana.app.files.local(&file.share).is_some() });
    }

    #[test]
    fn the_forward_window_sends_to_what_was_ticked() {
        use crate::pages::chat::ChatAction;
        let mut ana = Bench::new(false, |store| {
            store.current.check_updates_on_start = false;
            store.current.device_name = "Ana".into();
            store.current.file_port = free_port();
        });
        let mut bia = Pc::open("Bia", |_| {});
        ana.open_room();
        bia.call(&ana.app.rooms);
        ana.with(&mut bia, "os dois se verem", |a, b| a.app.model.chat.groups[0].members.len() == 2 && !b.names().is_empty());
        let ctx = ana.ctx.clone();
        ana.app.chat_action(&ctx, ChatAction::Send("passa adiante".into()));
        ana.frame(vec![]);
        let id = ana.app.model.chat.messages[0].id.clone();
        ana.app.model.chat.composer = "rascunho".into();
        ana.app.start_forward(&id);
        for _ in 0..3 {
            ana.frame(vec![]);
        }
        // Marca o canal e confirma com Enter.
        let at = ana.find("#geral");
        ana.click(at);
        ana.key(egui::Key::Enter, egui::Modifiers::NONE);
        ana.with(&mut bia, "a cópia chegar", |_, b| b.texts().len() == 2);
        assert!(bia.server().current().talk.messages().iter().any(|m| m.forwarded));
        assert_eq!((ana.app.model.chat.composer.as_str(), bia.texts().len()), ("rascunho", 2), "o que estava sendo escrito não vai junto");

        // Um GIF que toca sem ter sido baixado: vale a cópia da pasta dos GIFs.
        let original = ana.folder.join("festa.gif");
        std::fs::write(&original, b"GIF89a de mentira").unwrap();
        ana.app.model.chat.composer.clear();
        ana.app.attach_files(false, vec![original.clone()]);
        ana.until("o GIF ficar pronto", |b| b.app.compose[0].files.iter().all(|f| f.is_ready()));
        ana.app.chat_action(&ctx, ChatAction::Send(String::new()));
        ana.frame(vec![]);
        let row = ana.app.model.chat.messages.last().unwrap();
        let (gif, file) = (row.id.clone(), row.file.as_ref().expect("a mensagem com o GIF").file.clone());
        let message = ana.app.message_at(&gif).unwrap();
        std::fs::rename(&original, ana.folder.join("outro-nome")).unwrap();
        assert!(ana.app.forward_content(&gif, &message).is_err(), "sem cópia nenhuma, não há o que mandar");
        let cached = ana.app.files.gif(&file.share).unwrap().2;
        std::fs::create_dir_all(cached.parent().unwrap()).unwrap();
        std::fs::copy(ana.folder.join("outro-nome"), &cached).unwrap();
        assert!(ana.app.forward_content(&gif, &message).is_ok());
    }

    #[test]
    fn a_hidden_general_room_is_never_a_destination() {
        let mut ana = quiet();
        ana.open_room();
        ana.app.hide_network_room = false;
        assert!(!ana.app.forward_destinations().is_empty());
        ana.app.hide_network_room = true;
        assert_eq!(ana.app.forward_destinations().iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), Vec::<&str>::new());
    }

    /// Um reconhecimento de mentira: "baixa" na primeira vez e, se mandado, só para quando cancelam.
    #[derive(Default)]
    struct FakeSpeech {
        fetched: AtomicBool,
        stuck: AtomicBool,
        heard: AtomicU32,
    }

    impl transcribe::Speech for FakeSpeech {
        fn ready(&self) -> bool {
            self.fetched.load(Ordering::SeqCst)
        }

        fn fetch(&self, status: &dyn Fn(String), _: &transcribe::Stop) -> Result<(), String> {
            status("Baixando… 50%".into());
            self.fetched.store(true, Ordering::SeqCst);
            Ok(())
        }

        fn transcribe(&self, audio: &[f32], stop: &transcribe::Stop) -> Result<String, String> {
            self.heard.store(audio.len() as u32, Ordering::SeqCst);
            while self.stuck.load(Ordering::SeqCst) && !stop.asked() {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok("bom dia, esta é a transcrição".into())
        }
    }

    #[test]
    fn a_voice_note_is_transcribed_on_this_pc_after_asking_to_download() {
        use crate::model::Transcript;
        let mut ana = quiet();
        ana.open_room();
        let mut encoder = screenflow_ffmpeg::audio::OpusEncoder::for_voice(24, 0, "voip").unwrap();
        let packets: Vec<Vec<u8>> = (0..60).filter_map(|_| encoder.encode(&[0.1; 960])).collect();
        let duration_ms = packets.len() as i32 * 20;
        let data = screenflow_media::voice_note::VoiceNote::encode(&packets, &[9; 48]).unwrap();
        ana.app.compose[0].voice = Some(voice_notes::Recorded { data: Arc::new(data), duration_ms, waveform: vec![9; 48] });
        ana.app.send_voice(false);
        let voice_of = |b: &Bench| b.app.model.chat.messages.iter().find_map(|m| m.voice.clone());
        ana.until("o áudio pronto", |b| voice_of(b).is_some_and(|card| card.state == crate::model::VoiceState::Ready));
        let id = voice_of(&ana).unwrap().voice.id;

        let speech = Arc::new(FakeSpeech::default());
        ana.app.transcripts = transcribe::Transcripts::new(Some(speech.clone()));
        ana.app.transcribe_voice(&id);
        ana.frame(vec![]);
        assert!(!transcribe::Speech::ready(&*speech) && ana.app.transcripts.state(&id).is_none(), "antes de baixar, pergunta");
        for _ in 0..3 {
            ana.frame(vec![]);
        }
        let button = ana.find("Baixar");
        ana.click(button);
        let done = Transcript::Done("bom dia, esta é a transcrição".into());
        ana.until("a transcrição na mensagem", |b| voice_of(b).is_some_and(|card| card.transcript == Some(done.clone())));
        ana.frame(vec![]);
        ana.find("bom dia, esta é a transcrição");
        // 60 quadros de 20 ms, a 16 kHz.
        assert!((speech.heard.load(Ordering::SeqCst) as i64 - 19_200).abs() < 400);

        // Ocultar, pedir de novo e cancelar no meio: nada fica na mensagem.
        ana.app.transcripts.hide(&id);
        speech.stuck.store(true, Ordering::SeqCst);
        ana.app.transcribe_voice(&id);
        ana.until("o motor começar", |b| matches!(voice_of(b).and_then(|card| card.transcript), Some(Transcript::Working(_))));
        ana.app.transcripts.cancel();
        ana.until("sumir da mensagem", |b| voice_of(b).is_some_and(|card| card.transcript.is_none()));
    }

    #[test]
    fn the_terms_are_asked_once_and_the_installer_acceptance_counts() {
        let mut bench = Bench::new(false, |store| store.current.accepted_terms = 0);
        for _ in 0..3 {
            bench.frame(vec![]);
        }
        let accept = bench.find("Li e aceito");
        bench.click(accept);
        assert_eq!(bench.app.store.current.accepted_terms, terms::TERMS_VERSION);
        assert_eq!(bench.saved().current.accepted_terms, terms::TERMS_VERSION);
        let folder = bench.folder.clone();
        std::fs::write(folder.join("termos.txt"), "1").unwrap();
        assert_eq!(terms::accepted_in_installer(&folder), 1);
        assert_eq!(terms::accepted_in_installer(&folder), 0, "o aviso do instalador é apagado");
    }

    #[test]
    fn a_refused_message_stays_in_the_box() {
        let mut bench = quiet();
        bench.open_room();
        bench.app.model.chat.composer = "não perca isto".into();
        let settings = bench.app.store.current.clone();
        bench.app.rooms.stop(&settings);
        bench.app.chat_action(&bench.ctx.clone(), crate::pages::chat::ChatAction::Send("não perca isto".into()));
        assert_eq!(bench.app.model.chat.composer, "não perca isto");
        assert!(!bench.app.toasts.is_empty());
        // Com a sala fechada, o aviso dela toma o lugar dos canais e da conversa.
        bench.frame(vec![]);
        assert!(bench.app.model.is_blocked());
        bench.frame(vec![]);
        assert_eq!(bench.app.model.chat.people_width, 0.0);
    }

    #[test]
    fn the_buttons_of_your_card_and_the_theme_are_kept() {
        let mut bench = quiet();
        bench.frame(vec![]);
        let act = |bench: &mut Bench, action| {
            bench.app.shell_action(&bench.ctx.clone(), action);
            bench.frame(vec![]);
            (bench.app.model.me.muted, bench.app.model.me.deafened, bench.saved().current.voice_muted)
        };
        assert_eq!(act(&mut bench, Action::ToggleDeafen), (true, true, false));
        assert_eq!(act(&mut bench, Action::ToggleMute), (false, false, false), "o microfone religa o som");
        assert_eq!(act(&mut bench, Action::ToggleMute), (true, false, true));
        let light = bench.saved().current.theme;
        act(&mut bench, Action::ToggleTheme);
        assert_ne!(bench.saved().current.theme, light);
        // O nome novo das Configurações aparece no cartão e para os outros.
        let mut settings = bench.app.store.current.clone();
        settings.device_name = "Ana Clara".into();
        bench.app.settings_action(&bench.ctx.clone(), SettingsAction::Save(Box::new(settings)));
        bench.frame(vec![]);
        assert_eq!(bench.app.model.me.name, "Ana Clara");
        assert_eq!(bench.app.rooms.active().room().unwrap().local().name, "Ana Clara");
    }

    #[test]
    fn a_click_opens_another_channel_with_the_cursor_in_the_box() {
        let mut bench = Bench::new(false, |store| {
            store.current.check_updates_on_start = false;
            store.current.my_channels = vec![screenflow_room::channels::RoomChannel::new(screenflow_room::channels::RoomChannelKind::Text, "jogos")];
        });
        bench.open_room();
        assert_eq!(bench.app.model.server.text.len(), 2);
        // A segunda linha dos canais de texto.
        bench.click(pos2(150.0, 36.0 + 48.0 + 8.0 + 26.0 + 2.0 + 36.0 + 18.0));
        assert_eq!(bench.app.model.chat.title, "jogos");
        assert_eq!(bench.saved().current.last_text_channel.as_deref(), Some("jogos"));
        bench.frame(vec![Event::Text("bora".into())]);
        assert_eq!(bench.app.model.chat.composer, "bora");
        bench.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(bench.texts(), ["bora"]);
    }
}
