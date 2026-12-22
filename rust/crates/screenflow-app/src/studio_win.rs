//! O Windows de verdade por trás do [`Studio`].

use crate::studio::{AreaPicked, AreaRequest, BadgeWindow, Camera, LiveSound, MediaRemote, Studio};
use crate::win::overlays;
use screenflow_control::area::ScreenRect;
use screenflow_control::host::RemoteControlHost;
use screenflow_media::app_audio::{CaptureKind, RunningApp, SmallImage};
use screenflow_media::display::{CaptureTarget, DisplayMonitor};
use screenflow_media::media_apps::{MediaKey, MediaSession};
use screenflow_segment::effect::{CAMERA_EFFECTS, CameraEffectMode};
use screenflow_segment::image::{EXTENSIONS, MAX_FILE_BYTES};
use screenflow_session::host::HostSession;
use screenflow_session::media::MediaBackend;
use screenflow_session::system_audio::SystemAudioOptions;
use screenflow_settings::auto_config::HardwareProfile;
use screenflow_wincontrol::areas::window_rect;
use screenflow_wincontrol::gamepad::ViGEmGamepadFactory;
use screenflow_wincontrol::hotkey::PanicHotkey;
use screenflow_wincontrol::input::SendInputInjector;
use screenflow_windows::backend::WindowsMedia;
use screenflow_windows::media_controls::MediaControls;
use screenflow_windows::{apps, hardware, thumbnails};
use std::any::Any;
use std::sync::Arc;

#[derive(Default)]
pub struct WindowsStudio {
    media: Arc<WindowsMedia>,
}

impl MediaRemote for MediaControls {
    fn sessions(&self) -> (Vec<MediaSession>, Option<String>) {
        MediaControls::sessions(self)
    }

    fn key(&self, id: &str, key: MediaKey) {
        MediaControls::key(self, id, key);
    }

    fn seek(&self, id: &str, position: f64, done: Box<dyn FnOnce(&'static str) + Send>) {
        MediaControls::seek(self, id, position, done);
    }
}

impl Studio for WindowsStudio {
    fn backend(&self) -> Arc<dyn MediaBackend> {
        self.media.clone()
    }

    fn set_sound(&self, options: SystemAudioOptions) {
        self.media.set_audio_options(options);
    }

    fn sound(&self) -> Option<LiveSound> {
        self.media.sound().map(|s| LiveSound { separation: s.separation, separated: s.separated, only_app: s.only_app, meter: s.meter })
    }

    fn set_monitor(&self, monitor: Option<DisplayMonitor>) {
        self.media.set_monitor(monitor);
    }

    fn monitors(&self) -> Vec<DisplayMonitor> {
        screenflow_wincapture::discovery::monitors()
    }

    fn windows(&self) -> Vec<CaptureTarget> {
        screenflow_wincapture::discovery::windows()
    }

    fn cameras(&self) -> Vec<Camera> {
        screenflow_wincapture::camera::cameras().into_iter().map(|c| Camera { id: c.id, name: c.name }).collect()
    }

    fn apps(&self, with_sound: bool) -> Vec<RunningApp> {
        if with_sound { apps::list_with_sound() } else { apps::list() }
    }

    fn window_exe(&self, handle: isize) -> Option<String> {
        apps::window_exe(handle)
    }

    fn thumbnail(&self, target: &CaptureTarget, monitor: Option<&DisplayMonitor>, max: (i32, i32)) -> Option<SmallImage> {
        thumbnails::capture(target, monitor, max)
    }

    fn separates_apps(&self) -> bool {
        screenflow_winaudio::processes::process_loopback_supported()
    }

    fn set_camera_effect(&self, effect: &str, image: Option<&str>) {
        CAMERA_EFFECTS.set_image_path(image.map(str::to_owned));
        CAMERA_EFFECTS.set_mode(match effect {
            "blur" => CameraEffectMode::Blur,
            "image" => CameraEffectMode::Image,
            _ => CameraEffectMode::None,
        });
    }

    fn is_background(&self, path: &str) -> bool {
        let path = std::path::Path::new(path);
        let extension = path.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
        EXTENSIONS.contains(&extension.as_str()) && std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_FILE_BYTES)
    }

    fn hardware(&self, refresh: bool) -> HardwareProfile {
        hardware::detect(refresh)
    }

    fn media(&self) -> Option<Box<dyn MediaRemote>> {
        Some(Box::new(MediaControls::start()))
    }

    fn control(&self, session: &Arc<HostSession>) -> Option<Arc<RemoteControlHost>> {
        // Fraco: a sessão guarda o controle, e o controle só pergunta a ela onde o mouse pode andar.
        let session = Arc::downgrade(session);
        let area = Box::new(move || session.upgrade()?.input_area());
        Some(Arc::new(RemoteControlHost::new(Box::new(SendInputInjector::default()), Box::new(ViGEmGamepadFactory::default()), None, Some(area))))
    }

    fn panic_key(&self, pressed: Box<dyn Fn() + Send>) -> Option<Box<dyn Any>> {
        let key = PanicHotkey::new(pressed);
        key.registered().then(|| Box::new(key) as Box<dyn Any>)
    }

    fn pointers(&self, control: Arc<RemoteControlHost>) -> Option<Box<dyn Any>> {
        overlays::Pointers::start(control).map(|p| Box::new(p) as Box<dyn Any>)
    }

    fn bounds(&self, target: &CaptureTarget, monitor: Option<&DisplayMonitor>) -> Option<ScreenRect> {
        if target.kind == CaptureKind::Window && target.handle != 0 {
            return window_rect(target.handle);
        }
        monitor.filter(|m| m.width > 0 && m.height > 0).map(|m| ScreenRect::new(m.x, m.y, m.width, m.height))
    }

    fn pick_area(&self, request: AreaRequest, picked: AreaPicked) {
        overlays::pick_area(request, picked);
    }

    fn live_badge(&self, area: ScreenRect) -> Option<Box<dyn BadgeWindow>> {
        overlays::live_badge(area).map(|b| Box::new(b) as Box<dyn BadgeWindow>)
    }
}
