//! A captura da tela no Windows: as partes de `ScreenFlow.Infrastructure/Capture` da versão em C# 1.8.5 que falam com o
//! sistema (o device da GPU, o corte e as áreas tapadas, o conversor para NV12, a Desktop Duplication, o
//! Windows.Graphics.Capture, "Todos os monitores" e a lista de monitores e janelas). A escolha da captura (qual abrir e
//! quando cair para outra) fica em [`plan`], que existe em todo sistema e é testada no Linux.
//!
//! Fora do Windows só o [`plan`] existe.

pub mod camera_format;
pub mod names;
pub mod plan;

#[cfg(windows)]
pub mod convert;
#[cfg(windows)]
pub mod crop;
#[cfg(windows)]
pub mod gpu;
#[cfg(windows)]
pub mod dxgi;
#[cfg(windows)]
pub mod source;
#[cfg(windows)]
pub mod wgc;
#[cfg(windows)]
pub mod discovery;
#[cfg(windows)]
pub mod multi;
#[cfg(windows)]
pub mod screen;
#[cfg(windows)]
pub mod camera;
