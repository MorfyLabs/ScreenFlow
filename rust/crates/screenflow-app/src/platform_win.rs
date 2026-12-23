//! O Windows de verdade por trás do [`Platform`].

use crate::desk::{DeskEvent, FileDialog, Hotkeys, NativeNotice, Picked, Tray, Watch};
use crate::pages::settings::Device;
use crate::platform::{CaptureNote, FirewallTools, Frame, KeyWatch, Platform, RemoteCapture};
use crate::startup_win;
use crate::studio::Studio;
use crate::studio_win::WindowsStudio;
use crate::win::shell::{Events, Shell};
use crate::win::window::{self, Handle};
use crate::win::{clipboard, dialogs, pads, remote, taskbar};
use screenflow_net::local_networks::{self, LocalNetworkAddress};
use screenflow_netroom::room::MicrophoneOpener;
use screenflow_room::log;
use screenflow_session::media::PlaybackBackend;
use screenflow_session::microphone::MicrophoneInput;
use screenflow_session::speaker_output::{AudioRole, OutputRole, output_opener};
use screenflow_session::stream_audio::OutputOpener;
use screenflow_session::viewer::ViewerSession;
use screenflow_session::voice_engine::VoiceInput;
use screenflow_update::updater::{self, UpdateError};
use screenflow_winaudio::{WindowsMicrophones, WindowsSpeakers};
use screenflow_windows::backend::WindowsPlayback;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub struct Windows {
    window: Option<Handle>,
    data: PathBuf,
    events: Events,
    shell: Shell,
    playback: Arc<WindowsPlayback>,
    studio: Arc<WindowsStudio>,
}

impl Windows {
    /// `window`: a janela do app; `data`: a pasta de dados; `events`: por onde chega o que vem de fora da janela.
    pub fn new(window: Option<Handle>, data: PathBuf, events: Events) -> Self {
        Windows { window, data, shell: Shell::start(events.clone()), events, playback: Arc::default(), studio: Arc::default() }
    }
}

fn shell_execute(file: &str, arguments: Option<&str>) -> Result<(), String> {
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain(Some(0)).collect() };
    let (file, arguments) = (wide(file), arguments.map(wide));
    // SAFETY: os textos terminam em zero e vivem durante a chamada; os outros ponteiros são opcionais.
    let code =
        unsafe { ShellExecuteW(null_mut(), null(), file.as_ptr(), arguments.as_ref().map_or(null(), |a| a.as_ptr()), null(), SW_SHOWNORMAL) } as usize;
    // Acima de 32 deu certo (a resposta é um número, e não uma janela).
    if code > 32 { Ok(()) } else { Err(format!("o Windows respondeu {code}")) }
}

impl Platform for Windows {
    fn starts_with_windows(&self) -> bool {
        startup_win::is_enabled()
    }

    fn set_starts_with_windows(&self, on: bool) -> Option<String> {
        startup_win::set(on)
    }

    fn microphones(&self) -> Vec<Device> {
        screenflow_winaudio::devices::microphones().into_iter().map(|d| Device { id: d.id, name: d.name }).collect()
    }

    fn speakers(&self) -> Vec<Device> {
        screenflow_winaudio::devices::speakers().into_iter().map(|d| Device { id: d.id, name: d.name }).collect()
    }

    fn networks(&self) -> Vec<LocalNetworkAddress> {
        local_networks::list().into_iter().filter(|a| a.is_up).collect()
    }

    fn open(&self, target: &str) -> Result<(), String> {
        // Como administrador, um link ou um arquivo recebido pelo chat abriria com a mesma permissão: quem abre é o
        // Explorer, que está na conta sem ela.
        if screenflow_update::elevation::is_elevated() && !target.contains('"') {
            return shell_execute("explorer.exe", Some(&format!("\"{target}\"")));
        }
        shell_execute(target, None)
    }

    fn launch_installer(&self, path: &Path) -> Result<(), UpdateError> {
        updater::launch_installer(path)
    }

    fn reveal(&self, path: &Path) -> Result<(), String> {
        shell_execute("explorer.exe", Some(&format!("/select,\"{}\"", path.display())))
    }

    fn events(&self) -> Vec<DeskEvent> {
        self.events.take()
    }

    fn set_tray(&self, tray: Option<Tray>) -> bool {
        self.shell.set_tray(tray);
        true
    }

    fn set_hotkeys(&self, keys: Hotkeys) {
        self.shell.set_hotkeys(keys);
    }

    fn notify(&self, notice: NativeNotice) {
        self.shell.notify(notice);
    }

    fn withdraw(&self, id: &str) {
        self.shell.withdraw(id.to_owned());
    }

    fn watch(&self) -> Watch {
        self.shell.watch()
    }

    fn watch_activity(&self, on: bool) {
        self.shell.set_activity(on);
    }

    fn set_frame(&self, frame: Frame) {
        if let Some(window) = self.window {
            window::apply_frame(window, frame.dark, frame.border);
            window::set_icons(window, frame.accent);
        }
        taskbar::update(self.window, &self.data, frame.accent);
    }

    fn bring_to_front(&self) {
        if let Some(window) = self.window {
            window::bring_to_front(window);
        }
    }

    fn leave_top(&self) {
        if let Some(window) = self.window {
            window::leave_top(window);
        }
    }

    fn session_done(&self) {
        self.shell.session_done();
    }

    fn pick(&self, dialog: FileDialog, picked: Picked) {
        dialogs::pick(self.window, dialog, picked);
    }

    fn output(&self, role: OutputRole) -> Option<OutputOpener> {
        Some(output_opener(Arc::new(WindowsSpeakers), role))
    }

    fn mixer_set(&self, role: AudioRole, percent: i32, muted: bool) -> bool {
        screenflow_winaudio::mixer::set(role, percent, muted);
        true
    }

    fn mixer_changed(&self, role: AudioRole) -> Option<(i32, bool)> {
        screenflow_winaudio::mixer::changed(role)
    }

    fn microphone(&self) -> Option<MicrophoneOpener> {
        Some(Arc::new(|device: Option<&str>| {
            let input = MicrophoneInput::new(Arc::new(WindowsMicrophones), device)?;
            Ok(Box::new(input) as Box<dyn VoiceInput>)
        }))
    }

    fn playback(&self) -> Option<Arc<dyn PlaybackBackend>> {
        Some(self.playback.clone())
    }

    fn studio(&self) -> Option<Arc<dyn Studio>> {
        Some(self.studio.clone())
    }

    fn capture_input(&self, session: Arc<ViewerSession>, gamepad_only: bool, notify: Arc<dyn Fn(CaptureNote) + Send + Sync>) -> Option<Box<dyn RemoteCapture>> {
        remote::Capture::start(session, gamepad_only, notify).map(|capture| Box::new(capture) as Box<dyn RemoteCapture>)
    }

    fn gamepad_connected(&self) -> bool {
        pads::connected()
    }

    fn screen(&self) -> Option<(i32, i32, i32)> {
        let screens = screenflow_wincapture::discovery::monitors();
        screens.iter().map(|m| (m.width, m.height, m.refresh_rate_hz)).reduce(|a, b| (a.0.max(b.0), a.1.max(b.1), a.2.max(b.2)))
    }

    fn watch_key(&self, key: u16, changed: Arc<dyn Fn(bool) + Send + Sync>) -> Option<KeyWatch> {
        KeyPoll::start(key, changed).map(|poll| Box::new(poll) as KeyWatch)
    }

    fn paste(&self) -> Option<crate::desk::Pasted> {
        clipboard::read()
    }

    fn video_preview(&self) -> Option<crate::platform::VideoPreview> {
        Some(crate::win::media_info::video_preview)
    }

    fn system_media(&self) -> Option<Box<dyn crate::desk::SystemMedia>> {
        let session = crate::win::system_media::Session::new(self.window?, self.events.waker())?;
        Some(Box::new(session))
    }

    fn web_view(&self, parent: &crate::web_player::WebParent, content: &crate::web_player::WebContent, wake: Box<dyn Fn()>) -> Option<Box<dyn crate::web_player::WebView>> {
        crate::win::web_view::open(self.window, parent, content, wake)
    }

    fn firewall(&self) -> Option<FirewallTools> {
        use screenflow_update::firewall::{create_rules, legacy_rule_exists, rules_exist};
        Some(FirewallTools { exist: rules_exist, legacy: legacy_rule_exists, create: create_rules })
    }

    fn capture_name(&self) -> &'static str {
        if screenflow_wincapture::wgc::is_supported() { "Windows.Graphics.Capture" } else { "DXGI Desktop Duplication" }
    }

    fn country(&self) -> Option<String> {
        crate::win::country()
    }

    fn media_reader(&self) -> Option<crate::sticker_source::MediaReader> {
        Some(crate::win::media_reader::READER)
    }

    fn copy_image(&self, image: &image::RgbaImage) -> bool {
        match clipboard::set_image(image) {
            Ok(()) => true,
            Err(error) => {
                log::warn(&format!("A imagem não foi copiada: {error}"));
                false
            }
        }
    }
}

/// Olha uma tecla a cada 15 ms, em qualquer programa (`PushToTalkKeyWatcher`): um atalho global não avisa quando a tecla
/// sobe, e um gancho de teclado seria pesado e mal visto pelos antitrapaças.
struct KeyPoll {
    stop: Arc<AtomicBool>,
}

impl KeyPoll {
    fn start(key: u16, changed: Arc<dyn Fn(bool) + Send + Sync>) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let spawned = std::thread::Builder::new().name("ScreenFlow apertar para falar".into()).spawn(move || {
            let mut down = false;
            while !stopped.load(Ordering::SeqCst) {
                // SAFETY: só lê o estado da tecla.
                let now = unsafe { GetAsyncKeyState(i32::from(key)) } < 0;
                if now != down {
                    down = now;
                    changed(now);
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            if down {
                changed(false);
            }
        });
        spawned.map(|_| KeyPoll { stop }).map_err(|error| log::warn(&format!("Apertar para falar: {error}"))).ok()
    }
}

impl Drop for KeyPoll {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}
