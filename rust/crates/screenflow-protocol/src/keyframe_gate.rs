//! Depois de um quadro perdido, os seguintes dependem dele: decodificá-los mostra lixo na tela. O portão segura a última
//! imagem boa até chegar um quadro-chave, por no máximo [`LIMIT_US`] (um host que não mande nenhum não congela a imagem
//! para sempre). Quem usa pede o quadro-chave de novo enquanto [`KeyframeGate::admit`] recusar.

pub const LIMIT_US: i64 = 2_000_000;

#[derive(Default)]
pub struct KeyframeGate {
    since: Option<i64>,
}

impl KeyframeGate {
    /// Um quadro ficou de fora (perdido no caminho ou descartado pela fila).
    pub fn broken(&mut self, now_us: i64) {
        self.since.get_or_insert(now_us);
    }

    /// Verdadeiro: pode decodificar. Falso: fica de fora.
    pub fn admit(&mut self, keyframe: bool, after_gap: bool, now_us: i64) -> bool {
        if keyframe {
            self.since = None;
            return true;
        }
        if after_gap {
            self.broken(now_us);
        }
        match self.since {
            Some(since) if now_us - since < LIMIT_US => false,
            _ => {
                self.since = None;
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_until_a_keyframe_even_after_two_close_losses() {
        let mut gate = KeyframeGate::default();
        assert!(gate.admit(false, false, 0));
        assert!(!gate.admit(false, true, 10_000));
        assert!(!gate.admit(false, false, 43_000));
        assert!(!gate.admit(false, true, 200_000));
        assert!(gate.admit(true, false, 250_000));
        assert!(gate.admit(false, false, 283_000));
    }

    #[test]
    fn gives_up_after_the_limit() {
        let mut gate = KeyframeGate::default();
        gate.broken(0);
        assert!(!gate.admit(false, false, LIMIT_US - 1));
        assert!(gate.admit(false, false, LIMIT_US));
        assert!(gate.admit(false, false, LIMIT_US + 1));
    }
}
