//! (2.0.3) Controle remoto assistindo pelo servidor: um canal cifrado direto com quem transmite, que o servidor só
//! repassa ([`screenflow_security::remote_link`]). Só é aberto quando a pessoa pede o controle.

use super::{lock, Inner, ViewerEvent};
use screenflow_control::gate::RemoteControlScope;
use screenflow_net::conn::Conn;
use screenflow_protocol::control::{ControlGrant, ControlMessage, ControlRequest, Ping, Tunnel};
use screenflow_room::log;
use screenflow_security::remote_link::{Channel, Frame, Offer};
use screenflow_security::signer;
use std::sync::Arc;

/// Existe enquanto o servidor e quem transmite aceitarem o controle repassado.
#[derive(Default)]
pub(crate) struct Relayed {
    offer: Option<Offer>,
    channel: Option<Channel>,
    /// O pedido que sai assim que o canal abrir.
    wanted: Option<ControlRequest>,
}

fn send_frame(conn: &Conn, frame: &Frame) -> bool {
    conn.send(&ControlMessage::Tunnel(Tunnel { peer: String::new(), data: frame.encode() }))
}

impl Relayed {
    /// Cifra e manda pelo canal aberto. Se não der para mandar, o canal não serve mais (o outro lado veria a falta).
    fn send(&mut self, conn: &Conn, message: &ControlMessage) -> bool {
        let Some(channel) = &mut self.channel else { return false };
        let sent = serde_json::to_vec(message).ok().and_then(|plain| channel.seal(&plain)).is_some_and(|frame| send_frame(conn, &frame));
        if !sent {
            self.channel = None;
        }
        sent
    }
}

impl Inner {
    pub(super) fn relay_available(&self) -> bool {
        lock(&self.relayed).is_some()
    }

    /// Pede o controle pelo servidor: abre o canal, se ainda não houver, e manda o pedido.
    pub(super) fn relay_request(&self, conn: &Conn, request: ControlRequest) -> bool {
        let mut guard = lock(&self.relayed);
        let Some(relayed) = guard.as_mut() else { return false };
        if relayed.channel.is_some() && relayed.send(conn, &ControlMessage::ControlRequest(request.clone())) {
            return true;
        }
        let (Some(me), Some(stream)) = (self.options.signer.as_ref(), self.options.stream_id.as_deref()) else { return false };
        let (offer, open) = Offer::new(stream, me);
        relayed.offer = Some(offer);
        relayed.wanted = Some(request);
        send_frame(conn, &Frame::Open(open))
    }

    /// Manda pelo canal aberto. `None`: não se assiste pelo servidor (vale o caminho direto).
    pub(super) fn relay_send(&self, conn: &Conn, message: &ControlMessage) -> Option<bool> {
        let mut guard = lock(&self.relayed);
        let relayed = guard.as_mut()?;
        let open = relayed.channel.is_some();
        let sent = relayed.send(conn, message);
        drop(guard);
        // O canal caiu agora: sem isto o teclado e o mouse continuariam presos, mandando para o nada.
        if open && !sent {
            self.set_control_grant(&ControlGrant::default());
        }
        Some(sent)
    }

    /// Um sinal por segundo: sem ele, quem transmite solta tudo e fecha o canal.
    pub(crate) fn relay_heartbeat(&self, conn: &Conn, now_us: i64) {
        self.relay_send(conn, &ControlMessage::Ping(Ping { viewer_time_us: now_us }));
    }

    pub(crate) fn on_tunnel(&self, conn: &Arc<Conn>, tunnel: Tunnel) {
        let Some(frame) = Frame::decode(&tunnel.data) else { return };
        let mut guard = lock(&self.relayed);
        let Some(relayed) = guard.as_mut() else { return };
        match frame {
            Frame::Accept(accept) => {
                let (Some(offer), Some(me)) = (relayed.offer.take(), self.options.signer.as_ref()) else { return };
                // Quem este PC já conhece tem de responder com a mesma chave. Um desconhecido aparece para quem transmite
                // com o código da chave, para conferirem.
                let Some(host) = self.options.host_key.clone().or_else(|| signer::decode_public_key(Some(&accept.identity))) else { return };
                let Some((channel, mut confirm)) = offer.finish(&accept, &host, me) else {
                    log::warn("Controle remoto: a resposta não veio de quem transmite. Nada foi enviado.");
                    relayed.wanted = None;
                    drop(guard);
                    return self.emit(ViewerEvent::ControlChanged(RemoteControlScope::NONE, Some(ControlGrant::NOTE_KEY_CHANGED.into())));
                };
                confirm.name = self.options.device_name.clone();
                if !send_frame(conn, &Frame::Confirm(confirm)) {
                    return;
                }
                relayed.channel = Some(channel);
                if let Some(request) = relayed.wanted.take() {
                    relayed.send(conn, &ControlMessage::ControlRequest(request));
                }
            }
            Frame::Sealed { sequence, data } => {
                let Some(channel) = relayed.channel.as_mut() else { return };
                match channel.open(sequence, &data).and_then(|plain| serde_json::from_slice::<ControlMessage>(&plain).ok()) {
                    Some(ControlMessage::ControlGrant(grant)) => {
                        drop(guard);
                        self.set_control_grant(&grant);
                    }
                    Some(ControlMessage::Rumble(rumble)) => {
                        drop(guard);
                        self.set_rumble(rumble);
                    }
                    Some(_) => {}
                    None => {
                        relayed.channel = None;
                        send_frame(conn, &Frame::Close);
                        drop(guard);
                        self.set_control_grant(&ControlGrant::default());
                    }
                }
            }
            Frame::Close => {
                *relayed = Relayed::default();
                drop(guard);
                self.set_control_grant(&ControlGrant::default());
            }
            Frame::Open(_) | Frame::Confirm(_) => {}
        }
    }

    /// Ao conectar (`enabled`) e ao sair.
    pub(super) fn reset_relayed(&self, enabled: bool) {
        *lock(&self.relayed) = enabled.then(Relayed::default);
    }
}
