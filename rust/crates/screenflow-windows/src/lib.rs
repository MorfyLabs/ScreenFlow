//! O Windows por trás da sessão de quem transmite e de quem assiste: o [`MediaBackend`] (a tela pelo
//! `screenflow-wincapture`, o som pelo `screenflow-winaudio`), o [`PlaybackBackend`] (o som das transmissões na saída
//! própria) e o modo de desempenho.
//!
//! [`MediaBackend`]: screenflow_session::media::MediaBackend
//! [`PlaybackBackend`]: screenflow_session::media::PlaybackBackend

pub mod performance;

#[cfg(windows)]
pub mod apps;
#[cfg(windows)]
pub mod backend;
#[cfg(windows)]
mod gdi;
#[cfg(windows)]
pub mod hardware;
#[cfg(windows)]
pub mod media_controls;
#[cfg(windows)]
pub mod thumbnails;
#[cfg(windows)]
pub mod system;
