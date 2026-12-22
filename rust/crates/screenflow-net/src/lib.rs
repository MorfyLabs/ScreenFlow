//! Rede do ScreenFlow em Rust: os sockets de mídia (UDP), o envio cifrado dos pacotes, as redes do PC (Radmin VPN,
//! Tailscale, rede local), a ordem dos endereços para conectar e as regras do firewall. Porta de `MediaSender.cs`, da
//! sondagem de IPv6 de `MediaEndpoints.cs` e de `Network/*.cs`.

pub mod backoff;
pub mod candidates;
pub mod conn;
mod dotnet_version;
pub mod firewall;
pub mod gate;
pub mod local_networks;
pub mod media_socket;
pub mod preference;
pub mod radmin;
pub mod sender;
pub mod tailscale;
pub mod tailscale_cli;
pub mod weblink;
