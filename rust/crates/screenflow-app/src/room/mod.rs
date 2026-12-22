//! A sala de verdade por trás das telas (`RoomService.cs`, `RoomServer.cs` e `RoomRows.cs`), sem a tela e sem o Windows:
//! as linhas que a tela mostra, os servidores, as mensagens e quem está neles.

pub mod archive;
pub mod direct;
pub mod private;
pub mod polls;
pub mod rows;
pub mod server;
pub mod service;
pub mod public;
pub mod space;
pub mod social;
pub mod spaces;
#[cfg(test)]
pub mod testing;
pub mod view;
