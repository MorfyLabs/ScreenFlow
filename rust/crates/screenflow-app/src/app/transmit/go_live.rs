//! A janela antes de entrar ao vivo: as listas, as miniaturas (uma por vez, numa thread) e o que fazer com a escolha.

use super::super::App;
use super::{camera_qualities, fill};
use crate::pages::go_live::{self, GoLiveAction, GoLiveView, Source, THUMB};
use crate::pages::transmit::Choice;
use crate::ui::toast::ToastKind;
use egui::Context;
use screenflow_media::app_audio::{self, CaptureKind, MutedApp, StreamSound};
use screenflow_media::display::CaptureTarget;
use screenflow_media::quality::{FRAME_RATES, Resolution};
use screenflow_media::stream_mode::StreamMode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct Picker {
    view: GoLiveView,
    targets: Vec<CaptureTarget>,
    sounds: Vec<StreamSound>,
    apps: Vec<(MutedApp, bool)>,
    per_app: bool,
    /// O som foi escolhido por você: o app não sugere mais.
    touched: bool,
    /// Fechou: a thread das miniaturas para.
    closed: Arc<AtomicBool>,
}

impl Drop for Picker {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

/// "Monitor · DELL (principal)" vira "DELL (principal)".
fn short_name(target: &CaptureTarget, primary: bool) -> String {
    let name = ["Monitor · ", "Janela · "].iter().find_map(|start| target.label.strip_prefix(start)).unwrap_or(&target.label);
    if primary && !name.contains("principal") { format!("{name} (principal)") } else { name.to_owned() }
}

impl Picker {
    fn is(&self, closed: &Arc<AtomicBool>) -> bool {
        Arc::ptr_eq(&self.closed, closed)
    }

    fn set_sounds(&mut self, wanted: &StreamSound) {
        let mut running = self.apps.clone();
        // O app salvo continua na lista mesmo fechado.
        if let Some(app) = &wanted.only_app
            && !running.iter().any(|(known, _)| known.exe == app.exe)
        {
            running.push((app.clone(), false));
        }
        let party = self.view.mode == StreamMode::AudioOnly;
        self.sounds = app_audio::sound_options(&running, self.per_app, !party);
        let same = |s: &StreamSound| s.on == wanted.on && s.only_app.as_ref().map(|a| &a.exe) == wanted.only_app.as_ref().map(|a| &a.exe);
        let whole = self.sounds.iter().position(|s| s.on && s.only_app.is_none()).unwrap_or(0);
        self.view.sound = Choice {
            options: self.sounds.iter().map(|s| if party { fill::party_label(s, None) } else { s.label() }).collect(),
            selected: self.sounds.iter().position(same).unwrap_or(whole),
        };
    }

    fn sound(&self) -> StreamSound {
        self.sounds.get(self.view.sound.selected).cloned().unwrap_or_else(StreamSound::whole_pc)
    }
}

impl App {
    /// Abre a janela para escolher o que vai antes de entrar ao vivo.
    /// O botão Transmitir do Início: para o app todo, com senha se quiser.
    pub(in crate::app) fn broadcast_to_everyone(&mut self, ctx: &Context) {
        self.open_picker(ctx, StreamMode::Screen);
        if let Some(picker) = &mut self.transmit.picker {
            picker.view.password = Some(self.store.current.pin.clone().unwrap_or_default());
            picker.view.camera_with = Some(self.store.current.camera_with_screen);
            self.transmit.public_next = true;
        }
        if self.store.current.camera_with_screen {
            self.load_cameras();
        }
    }

    pub(in crate::app) fn open_picker(&mut self, _ctx: &Context, mode: StreamMode) {
        self.transmit.public_next = false;
        if self.transmit.picker.is_some() || self.transmit.starting {
            return;
        }
        let Some(studio) = self.transmit.studio.clone() else {
            return self.toasts.push(ToastKind::Warning, "Transmitir só funciona no Windows.");
        };
        let settings = &self.store.current;
        let wanted = match mode {
            StreamMode::AudioOnly => settings.party_app.clone().map_or_else(StreamSound::whole_pc, StreamSound::app),
            _ if !settings.audio_enabled => StreamSound::off(),
            _ => settings.stream_audio_app.clone().map_or_else(StreamSound::whole_pc, StreamSound::app),
        };
        let resolutions = Resolution::all();
        let position = |label: &str| resolutions.iter().position(|r| r.label == Resolution::from_label(Some(label)).label).unwrap_or(1);
        let mut view = GoLiveView {
            mode,
            resolutions: Choice { options: resolutions.iter().map(fill::resolution_label).collect(), selected: position(&settings.resolution) },
            frame_rates: fill::frame_rates(settings.fps),
            camera_qualities: fill::camera_quality(settings),
            ..Default::default()
        };
        let mut targets = Vec::new();
        if mode == StreamMode::Screen {
            self.refresh_sources();
            targets = self.transmit.sources.clone();
            let primary = self.transmit.monitors.iter().find(|m| m.is_primary).map(|m| m.device_name.clone());
            view.sources = targets
                .iter()
                .map(|target| {
                    let window = target.kind == CaptureKind::Window;
                    let mut detail = format!("{} × {}", target.width, target.height);
                    if !window && target.refresh_rate_hz > 0 {
                        detail += &format!(" · {} Hz", target.refresh_rate_hz);
                    }
                    Source { window, name: short_name(target, !window && Some(&target.id) == primary.as_ref()), detail, picture: None }
                })
                .collect();
            let of = |id: Option<&String>| id.and_then(|id| targets.iter().position(|t| &t.id == id));
            view.source = of(self.transmit.source.as_ref()).or_else(|| of(primary.as_ref())).or((!targets.is_empty()).then_some(0));
            view.windows_tab = view.source.is_some_and(|i| view.sources[i].window);
        }
        let closed = Arc::new(AtomicBool::new(false));
        let per_app = studio.separates_apps();
        let mut picker = Picker { view, targets, sounds: Vec::new(), apps: Vec::new(), per_app, touched: false, closed: closed.clone() };
        picker.set_sounds(&wanted);
        self.transmit.picker = Some(picker);
        self.suggest_sound();
        if mode == StreamMode::Camera {
            self.picker_cameras();
            self.load_cameras();
        }
        if per_app {
            let (studio, closed) = (studio.clone(), closed.clone());
            self.jobs.run("listar os apps com som", move || studio.apps(false), move |app, _, running| {
                let Some(picker) = app.transmit.picker.as_mut().filter(|p| p.is(&closed)) else { return };
                let wanted = picker.sound();
                picker.apps = running.into_iter().map(|a| (MutedApp::new(&a.exe, &a.name), a.playing)).collect();
                picker.set_sounds(&wanted);
                app.suggest_sound();
            });
        }
        if mode == StreamMode::Screen {
            self.load_thumbnails(closed);
        }
    }

    fn load_thumbnails(&self, closed: Arc<AtomicBool>) {
        let (Some(studio), Some(picker)) = (self.transmit.studio.clone(), &self.transmit.picker) else { return };
        let targets: Vec<_> = picker.targets.iter().map(|t| (t.clone(), self.transmit.monitor_of(t))).collect();
        let post = self.jobs.post();
        let work = move || {
            for (index, (target, monitor)) in targets.into_iter().enumerate() {
                if closed.load(Ordering::SeqCst) {
                    return;
                }
                let Some(image) = studio.thumbnail(&target, monitor.as_ref(), (THUMB.0 * 2, THUMB.1 * 2)) else { continue };
                let closed = closed.clone();
                post.send(move |app, ctx| {
                    let picker = app.transmit.picker.as_mut().filter(|p| p.is(&closed));
                    if let Some(source) = picker.and_then(|p| p.view.sources.get_mut(index)) {
                        source.picture = Some(fill::texture(ctx, &format!("miniatura-{index}"), &image));
                    }
                });
            }
        };
        self.jobs.run("miniaturas das telas", work, |_, _, ()| {});
    }

    /// Transmitindo uma janela, sugere só o som dela, até você escolher outro.
    fn suggest_sound(&mut self) {
        let wanted = self.store.current.audio_enabled;
        let (Some(studio), Some(picker)) = (&self.transmit.studio, &mut self.transmit.picker) else { return };
        if picker.touched || picker.view.mode != StreamMode::Screen || self.store.current.stream_audio_app.is_some() {
            return;
        }
        let Some(target) = picker.view.source.and_then(|i| picker.targets.get(i)) else { return };
        let exe = (target.kind == CaptureKind::Window).then(|| studio.window_exe(target.handle)).flatten();
        let apps: Vec<MutedApp> = picker.apps.iter().map(|(app, _)| app.clone()).collect();
        let sound = app_audio::default_sound(target.kind, exe.as_deref(), &apps, picker.per_app, wanted);
        picker.set_sounds(&sound);
    }

    /// A lista das câmeras chegou (ou está sendo procurada).
    pub(super) fn picker_cameras(&mut self) {
        let chosen = self.camera().map(|c| c.id.clone());
        let (cameras, known) = (&self.transmit.cameras, self.transmit.cameras_known);
        let Some(picker) = self.transmit.picker.as_mut().filter(|p| p.view.mode == StreamMode::Camera) else { return };
        picker.view.has_camera = !cameras.is_empty();
        picker.view.cameras = if cameras.is_empty() {
            let text = if known { "Nenhuma câmera encontrada. Conecte uma webcam e tente de novo." } else { "Procurando câmeras…" };
            Choice { options: vec![text.into()], selected: 0 }
        } else {
            let selected = cameras.iter().position(|c| Some(&c.id) == chosen.as_ref()).unwrap_or(0);
            Choice { options: cameras.iter().map(|c| c.name.clone()).collect(), selected }
        };
    }

    /// Desenha a janela, se estiver aberta, e trata a escolha.
    pub(in crate::app) fn show_picker(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let Some(picker) = &mut self.transmit.picker else { return };
        let action = self.shell.overlay(ui, |ui, theme, gradients| go_live::show(ui, theme, gradients, &mut picker.view));
        match action {
            None => {}
            Some(GoLiveAction::Cancel) => self.transmit.picker = None,
            Some(GoLiveAction::Sound(_)) => picker.touched = true,
            Some(GoLiveAction::Source(i)) => {
                picker.view.source = Some(i);
                self.suggest_sound();
            }
            Some(GoLiveAction::Start) => self.picked(ctx),
        }
    }

    fn picked(&mut self, ctx: &Context) {
        let Some(picker) = self.transmit.picker.take() else { return };
        let (view, sound) = (&picker.view, picker.sound());
        let settings = &mut self.store.current;
        if let Some(password) = &view.password {
            let password = password.trim();
            settings.pin = (!password.is_empty()).then(|| password.to_owned());
            self.transmit.pin_from(&settings.pin);
        }
        if let Some(with) = view.camera_with {
            settings.camera_with_screen = with;
        }
        match view.mode {
            StreamMode::AudioOnly => settings.party_app = sound.only_app,
            StreamMode::Camera => {
                settings.camera_id = self.transmit.cameras.get(view.cameras.selected).map(|c| c.id.clone());
                let qualities = camera_qualities();
                let (resolution, fps, _) = &qualities[view.camera_qualities.selected.min(qualities.len() - 1)];
                (settings.camera_resolution, settings.camera_fps) = (resolution.label.clone(), *fps);
                (settings.audio_enabled, settings.stream_audio_app) = (sound.on, sound.only_app);
            }
            StreamMode::Screen => {
                self.transmit.source = view.source.and_then(|i| picker.targets.get(i)).map(|t| t.id.clone());
                settings.resolution = Resolution::all()[view.resolutions.selected.min(3)].label.clone();
                settings.fps = FRAME_RATES[view.frame_rates.selected.min(FRAME_RATES.len() - 1)];
                (settings.audio_enabled, settings.stream_audio_app) = (sound.on, sound.only_app);
            }
        }
        // Servidor e "todo mundo" são transmissões separadas, e só uma por vez: mudar de público encerra a que está no ar.
        if self.transmit.changes_audience(self.wanted_server()) {
            self.stop_broadcast(ctx);
        }
        if self.transmit.is_live() {
            self.switch_broadcast(ctx, picker.view.mode);
        } else {
            self.store.current.mode = picker.view.mode;
            self.start_broadcast(ctx);
        }
    }
}
