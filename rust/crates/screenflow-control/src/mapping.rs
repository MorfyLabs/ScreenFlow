//! Contas do controle remoto que não dependem do Windows (1.6.3, `RemoteInputMapping.cs`): onde o mouse de quem
//! assiste cai sobre o vídeo, como uma tecla vira entrada no PC de quem transmite e o que o controle de jogo manda.

use crate::area::ScreenRect;
use crate::event::{GamepadState, RemoteInputEvent};
use screenflow_media::fmt;

/// (2.0.3) O que foi pego e ainda não saiu. No modo de jogo os movimentos se somam (nunca vale só o último), e o que
/// andou vai sempre antes do clique ou da tecla que veio depois.
#[derive(Debug, Default)]
pub struct InputQueue {
    events: std::collections::VecDeque<RemoteInputEvent>,
    moved: (i32, i32),
}

impl InputQueue {
    pub fn movement(&mut self, dx: i32, dy: i32) {
        self.moved = (self.moved.0.saturating_add(dx), self.moved.1.saturating_add(dy));
    }

    pub fn push(&mut self, event: RemoteInputEvent) {
        self.settle();
        self.events.push_back(event);
    }

    pub fn take(&mut self) -> Vec<RemoteInputEvent> {
        self.settle();
        self.events.drain(..).collect()
    }

    pub fn clear(&mut self) {
        self.events.clear();
        self.moved = (0, 0);
    }

    fn settle(&mut self) {
        let limit = i32::from(i16::MAX);
        while self.moved != (0, 0) {
            let step = (self.moved.0.clamp(-limit, limit), self.moved.1.clamp(-limit, limit));
            self.events.push_back(RemoteInputEvent::mouse_delta(step.0 as i16, step.1 as i16));
            self.moved = (self.moved.0 - step.0, self.moved.1 - step.1);
        }
    }
}

/// A posição do mouse na tela de quem assiste (pixels físicos) vira 0..65535 sobre o vídeo. `view` é a área do player;
/// o vídeo fica centralizado nela mantendo a proporção, com faixas pretas nas sobras. `None`: fora do vídeo.
pub fn video_point(screen_x: i32, screen_y: i32, view: ScreenRect, video_width: i32, video_height: i32) -> Option<(u16, u16)> {
    if view.is_empty() {
        return None;
    }
    // As contas são em int, como no C# (que não confere estouro).
    let (mut x, mut y, mut w, mut h) = (view.x, view.y, view.width, view.height);
    if video_width > 0 && video_height > 0 {
        let scale = (w as f64 / video_width as f64).min(h as f64 / video_height as f64);
        let vw = fmt::to_int(fmt::round(video_width as f64 * scale));
        let vh = fmt::to_int(fmt::round(video_height as f64 * scale));
        x = x.wrapping_add(w.wrapping_sub(vw) / 2);
        y = y.wrapping_add(h.wrapping_sub(vh) / 2);
        (w, h) = (vw, vh);
        if w <= 0 || h <= 0 {
            return None;
        }
    }
    if screen_x < x || screen_y < y || screen_x >= x.wrapping_add(w) || screen_y >= y.wrapping_add(h) {
        return None;
    }
    let dx = screen_x.wrapping_sub(x) as i64;
    let dy = screen_y.wrapping_sub(y) as i64;
    Some(((dx * 65535 / (w - 1).max(1) as i64) as u16, (dy * 65535 / (h - 1).max(1) as i64) as u16))
}

/// Como uma tecla vai para o `SendInput` no PC de quem transmite: `(pelo código de varredura, código, estendida)`.
/// `scan_ex` é o `MapVirtualKey` com `MAPVK_VK_TO_VSC_EX` do host (o byte alto 0xE0 ou 0xE1 marca o prefixo). Sem
/// código de varredura, ou com o prefixo 0xE1 (Pause), vai pelo código virtual.
pub fn key_plan(virtual_key: u16, scan_ex: u32, extended: bool) -> (bool, u16, bool) {
    let prefix = scan_ex & 0xFF00;
    if prefix == 0xE100 {
        return (false, virtual_key, false);
    }
    if scan_ex & 0xFF == 0 {
        return (false, virtual_key, extended);
    }
    (true, (scan_ex & 0xFF) as u16, prefix == 0xE000 || extended)
}

/// O controle de jogo de quem assiste (1.6.3): só manda quando o estado muda e, quando o controle é desligado com algo
/// apertado, manda o controle parado uma vez.
#[derive(Clone, Debug, Default)]
pub struct GamepadSampler {
    last: GamepadState,
}

impl GamepadSampler {
    /// O que mandar agora (`None`: nada mudou). `read` `None`: nenhum controle ligado.
    pub fn next(&mut self, read: Option<GamepadState>) -> Option<GamepadState> {
        let now = read.unwrap_or(GamepadState::NEUTRAL);
        if now == self.last {
            return None;
        }
        self.last = now;
        Some(now)
    }

    /// Esquece o último estado (o host já soltou tudo).
    pub fn reset(&mut self) {
        self.last = GamepadState::NEUTRAL;
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    #[test]
    fn movement_adds_up_and_stays_before_what_came_after() {
        let mut queue = InputQueue::default();
        queue.movement(3, -1);
        queue.movement(4, -1);
        queue.push(RemoteInputEvent::mouse_button(0, true));
        queue.movement(40_000, 0);
        assert_eq!(
            queue.take(),
            [
                RemoteInputEvent::mouse_delta(7, -2),
                RemoteInputEvent::mouse_button(0, true),
                RemoteInputEvent::mouse_delta(i16::MAX, 0),
                RemoteInputEvent::mouse_delta(7233, 0),
            ]
        );
        assert!(queue.take().is_empty());
    }
}
