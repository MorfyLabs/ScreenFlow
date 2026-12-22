//! O player como um player de música do Windows (`SystemMediaSession.cs`): aparece no painel do volume e na tela de
//! bloqueio, e responde às teclas de mídia do teclado e do fone. Usa os controles de mídia da janela do app.

use super::window::Handle;
use crate::desk::{MediaButton, NowPlaying, SystemMedia};
use base64::Engine;
use screenflow_room::log;
use std::sync::{Arc, Mutex, PoisonError};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs, SystemMediaTransportControls, SystemMediaTransportControlsButton,
    SystemMediaTransportControlsButtonPressedEventArgs, SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference};
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::core::{HSTRING, Result, factory};

pub struct Session {
    controls: SystemMediaTransportControls,
    pressed: Arc<Mutex<Vec<MediaButton>>>,
    tokens: (i64, i64),
    shown: Option<NowPlaying>,
}

impl Session {
    /// Liga os controles de mídia para a janela. Nada se o Windows não deixar.
    pub fn new(window: Handle, wake: Arc<dyn Fn() + Send + Sync>) -> Option<Self> {
        Self::create(window, wake).inspect_err(|error| log::warn(&format!("Controles de mídia do Windows indisponíveis para o player: {error}"))).ok()
    }

    fn create(window: Handle, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        let interop = factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        // SAFETY: a janela é deste processo e vive tanto quanto o app.
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(window.hwnd()) }?;
        controls.SetIsEnabled(true)?;
        let pressed: Arc<Mutex<Vec<MediaButton>>> = Arc::default();
        let push = move |queue: &Mutex<Vec<MediaButton>>, button| {
            queue.lock().unwrap_or_else(PoisonError::into_inner).push(button);
            wake();
        };
        let (queue, tell) = (pressed.clone(), push.clone());
        let button = controls.ButtonPressed(&TypedEventHandler::new(move |_, args: windows::core::Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
            let button = match args.ok()?.Button()? {
                SystemMediaTransportControlsButton::Play => MediaButton::Play,
                SystemMediaTransportControlsButton::Pause | SystemMediaTransportControlsButton::Stop => MediaButton::Pause,
                SystemMediaTransportControlsButton::Next => MediaButton::Next,
                SystemMediaTransportControlsButton::Previous => MediaButton::Previous,
                _ => return Ok(()),
            };
            tell(&queue, button);
            Ok(())
        }))?;
        let queue = pressed.clone();
        let seek = controls.PlaybackPositionChangeRequested(&TypedEventHandler::new(move |_, args: windows::core::Ref<PlaybackPositionChangeRequestedEventArgs>| {
            push(&queue, MediaButton::Seek(args.ok()?.RequestedPlaybackPosition()?.Duration as f64 / 1e7));
            Ok(())
        }))?;
        Ok(Session { controls, pressed, tokens: (button, seek), shown: None })
    }

    fn show(&self, state: &NowPlaying) -> Result<()> {
        let c = &self.controls;
        c.SetIsPlayEnabled(state.can_play_pause)?;
        c.SetIsPauseEnabled(state.can_play_pause)?;
        c.SetIsNextEnabled(state.can_next)?;
        c.SetIsPreviousEnabled(state.can_previous)?;
        c.SetIsStopEnabled(false)?;
        c.SetPlaybackStatus(match (state.connecting, state.playing) {
            (true, _) => MediaPlaybackStatus::Changing,
            (_, true) => MediaPlaybackStatus::Playing,
            _ => MediaPlaybackStatus::Paused,
        })?;
        let before = self.shown.as_ref();
        let new_cover = before.is_none_or(|b| b.cover != state.cover);
        if new_cover || before.is_none_or(|b| (&b.title, &b.artist, &b.album) != (&state.title, &state.artist, &state.album)) {
            let display = c.DisplayUpdater()?;
            display.SetType(MediaPlaybackType::Music)?;
            display.SetAppMediaId(&HSTRING::from("ScreenFlow"))?;
            let music = display.MusicProperties()?;
            music.SetTitle(&HSTRING::from(&state.title))?;
            music.SetArtist(&HSTRING::from(&state.artist))?;
            music.SetAlbumTitle(&HSTRING::from(&state.album))?;
            music.SetAlbumArtist(&HSTRING::from(&state.album))?;
            if new_cover {
                let picture = state.cover.as_ref().and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok()).filter(|bytes| !bytes.is_empty());
                let stream = picture.and_then(|bytes| cover(&bytes).inspect_err(|error| log::debug(&format!("Capa nos controles de mídia: {error}"))).ok());
                display.SetThumbnail(stream.as_ref())?;
            }
            display.Update()?;
        }
        let ticks = |seconds: f64| TimeSpan { Duration: (seconds.max(0.0) * 1e7) as i64 };
        let timeline = SystemMediaTransportControlsTimelineProperties::new()?;
        timeline.SetStartTime(ticks(0.0))?;
        timeline.SetMinSeekTime(ticks(0.0))?;
        timeline.SetEndTime(ticks(state.duration))?;
        timeline.SetMaxSeekTime(ticks(if state.can_seek { state.duration } else { 0.0 }))?;
        timeline.SetPosition(ticks(state.position.min(state.duration)))?;
        c.UpdateTimelineProperties(&timeline)
    }

    fn close(&self) -> Result<()> {
        self.controls.RemoveButtonPressed(self.tokens.0)?;
        self.controls.RemovePlaybackPositionChangeRequested(self.tokens.1)?;
        self.controls.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;
        let display = self.controls.DisplayUpdater()?;
        display.ClearAll()?;
        display.Update()?;
        self.controls.SetIsEnabled(false)
    }
}

/// A capa num pedaço da memória (o Windows lê quando precisa mostrar).
fn cover(bytes: &[u8]) -> Result<RandomAccessStreamReference> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream.GetOutputStreamAt(0)?)?;
    writer.WriteBytes(bytes)?;
    writer.StoreAsync()?.join()?;
    writer.FlushAsync()?.join()?;
    writer.DetachStream()?;
    RandomAccessStreamReference::CreateFromStream(&stream)
}

impl SystemMedia for Session {
    fn update(&mut self, state: NowPlaying) {
        if self.shown.as_ref() == Some(&state) {
            return;
        }
        if let Err(error) = self.show(&state) {
            log::debug(&format!("Controles de mídia do player: {error}"));
        }
        self.shown = Some(state);
    }

    fn take(&mut self) -> Vec<MediaButton> {
        std::mem::take(&mut self.pressed.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Err(error) = self.close() {
            log::debug(&format!("Controles de mídia do player ao fechar: {error}"));
        }
    }
}
