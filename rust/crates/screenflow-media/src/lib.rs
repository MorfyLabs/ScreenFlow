//! Regras de mídia do ScreenFlow, sem captura, codificação nem áudio do sistema: o que decide qualidade, ritmo, ordem e
//! posição. Porta de `ScreenFlow.Core/Media`. Os números e textos são os mesmos da versão em C# (conferidos com vetores
//! gerados pela 1.8.5).

pub mod adaptive;
pub mod aggregator;
pub mod app_audio;
pub mod audio;
pub mod capture;
pub mod clip;
pub mod display;
pub mod fmt;
pub mod layout;
pub mod link;
pub mod media_apps;
pub mod meter;
pub mod playback;
pub mod quality;
pub mod sticker;
pub mod sticker_library;
pub mod sticker_pixels;
pub mod stream_mode;
pub mod stretch;
pub mod voice;
pub mod voice_mix;
pub mod voice_note;
pub mod webp;
