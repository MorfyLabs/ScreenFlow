//! O controle remoto do ScreenFlow (porta de `ScreenFlow.Core/Control`): o formato dos eventos que quem assiste manda,
//! a porta de entrada de cada pessoa (escopo, ritmo e teclas proibidas), a área onde o mouse pode andar, as contas do
//! lado de quem assiste, as cores das setas, os pedidos de controle e o lado de quem transmite. O selo dos eventos
//! (AES-GCM) fica em `screenflow_security::input_sealer`. Nada aqui mexe no Windows: quem injeta a entrada e cria os
//! controles virtuais implementa [`host::InputInjector`] e [`host::VirtualPadFactory`].

pub mod area;
pub mod clipboard;
pub mod event;
pub mod gate;
pub mod host;
pub mod mapping;
pub mod pads;
pub mod palette;
pub mod requests;
pub mod shortcut;
