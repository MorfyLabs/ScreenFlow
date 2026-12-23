//! As sessões de mídia do ScreenFlow: quem transmite ([`host::HostSession`]) e quem assiste. A conversa com quem está
//! do outro lado (handshake, PIN, aprovação, codec, NACK, quadros-chave, servidor) é a mesma da versão em C# 1.8.5, montada
//! sobre o protocolo e a segurança já conferidos com ela (`screenflow-protocol`, `screenflow-security`): uma pessoa com o
//! app antigo e outra com este assistem e transmitem uma para a outra.
//!
//! A captura da tela, da câmera e do som fica atrás de [`media::MediaBackend`]: no Windows, DXGI/WGC e WASAPI; nos testes,
//! uma imagem sintética pelo mesmo encoder do FFmpeg.

pub mod app_mixer;
pub mod discovery;
pub mod host;
pub mod media;
pub mod microphone;
pub mod noise;
pub mod speaker_output;
pub mod stream_audio;
pub mod system_audio;
pub mod viewer;
pub mod voice_engine;
mod signal;

pub use signal::Signal;

use std::sync::OnceLock;
use std::time::Instant;

/// A versão deste programa (a mesma do `screenflow-app`; o scripts/pack-rust.ps1 confere), mostrada para a outra ponta (no Hello, no Publish e nas mensagens de versão diferente).
pub const DISPLAY_VERSION: &str = "2.0.4";

static ORIGIN: OnceLock<Instant> = OnceLock::new();

thread_local! {
    /// Esta thread é de uma sessão: `stop` chamado daqui (de dentro de um aviso) não pode esperar as threads dela.
    static SESSION_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marca a thread atual como de uma sessão.
pub(crate) fn mark_session_thread() {
    SESSION_THREAD.with(|flag| flag.set(true));
}

/// A thread atual é de uma sessão (então `stop` só avisa, sem esperar).
pub(crate) fn on_session_thread() -> bool {
    SESSION_THREAD.with(|flag| flag.get())
}

/// Relógio monotônico em milissegundos (o `Environment.TickCount64` do C#).
pub fn tick_ms() -> i64 {
    ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as i64
}

/// Bytes aleatórios do sistema (sal da sessão, chave de quem vê a própria tela).
pub fn random_bytes<const N: usize>() -> [u8; N] {
    use rand_core::RngCore;
    let mut bytes = [0u8; N];
    rand_core::OsRng.fill_bytes(&mut bytes);
    bytes
}
