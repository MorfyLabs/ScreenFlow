//! O controle remoto no PC de quem transmite, no Windows (`ScreenFlow.Infrastructure/Control` da 1.8.5):
//!
//! - [`plan`]: como cada evento vira um `SendInput` e onde o mouse pode andar (sem o Windows, testado no Linux);
//! - `areas`: a área de trabalho e a área transmitida (monitor ou janela);
//! - `input`: o [`InputInjector`](screenflow_control::host::InputInjector) pelo `SendInput`;
//! - `virtual_mouse`: o mouse e o teclado à parte de cada pessoa;
//! - `clipboard`: o que quem controla copiou, posto na área de transferência daqui;
//! - `owner`: a prioridade do dono do PC no teclado;
//! - `hotkey`: a tecla de pânico (Ctrl+Alt+F12);
//! - `gamepad`: o controle virtual de Xbox 360 pelo ViGEmBus.

pub mod plan;

#[cfg(windows)]
pub mod areas;
#[cfg(windows)]
pub mod clipboard;
#[cfg(windows)]
pub mod gamepad;
#[cfg(windows)]
pub mod hotkey;
#[cfg(windows)]
pub mod input;
#[cfg(windows)]
mod owner;
#[cfg(windows)]
pub mod virtual_mouse;
