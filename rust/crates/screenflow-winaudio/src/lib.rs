//! O som do Windows (WASAPI) por trás do som do PC de quem transmite: as partes do NAudio 2.2.1 e as classes da versão em
//! C# 1.8.5 que falam com o sistema (`ProcessLoopbackCapture`, o `LowLatencyLoopbackCapture`, `AudioSessions`,
//! `ProcessTable`, `DeviceWatcher`, `SystemVolumeMonitor` e o lado do sistema do `MicrophoneInput`). A lógica (qual captura abrir, a mistura por app, a conversão,
//! o Opus, os reinícios) fica em `screenflow-session` e foi testada sem o Windows; aqui ficam só as chamadas ao sistema,
//! com os mesmos parâmetros da versão em C#.
//!
//! Fora do Windows este crate é vazio.
//!
//! COM: todas as chamadas daqui rodam em threads do modelo multithread (MTA), iniciado por [`com::ensure`] em cada ponto
//! de entrada. Os objetos do WASAPI usados aqui são de threads livres no MTA, por isso podem passar de uma thread para
//! outra (o [`com::Shared`] diz isso ao compilador).

#[cfg(windows)]
pub mod capture;
#[cfg(windows)]
pub mod com;
#[cfg(windows)]
pub mod mixer;
#[cfg(windows)]
pub mod platform;
#[cfg(windows)]
pub mod devices;
#[cfg(windows)]
pub mod processes;
#[cfg(windows)]
pub mod render;
#[cfg(windows)]
pub mod sessions;
#[cfg(windows)]
pub mod watch;

#[cfg(windows)]
pub use platform::{WindowsAudio, WindowsMicrophones, WindowsProcesses};
#[cfg(windows)]
pub use render::WindowsSpeakers;
