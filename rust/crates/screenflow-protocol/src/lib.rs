//! Formatos de rede do ScreenFlow em Rust. Cada módulo é uma porta de um arquivo de `src/ScreenFlow.Core/Protocol`
//! e precisa produzir os mesmos bytes, para a versão em Rust conversar com a versão em C# durante a migração.

pub mod clock;
pub mod control;
pub mod discovery;
pub mod endpoints;
pub mod keyframe_gate;
pub mod media;
pub mod modes;
pub mod pacing;
pub mod reassembler;
pub mod remote;
pub mod retransmit;
pub mod seek;
