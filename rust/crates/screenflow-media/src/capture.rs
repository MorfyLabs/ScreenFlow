//! Quantas vezes recriar a captura depois de uma falha antes de desistir. Porta de `Media/CaptureRecovery.cs`.

use std::time::Duration;

/// O que fazer depois de uma falha da captura.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureRecoveryStep {
    /// Desistir: avisar quem assiste e parar o pipeline de forma limpa.
    pub give_up: bool,
    /// Quanto esperar antes de tentar de novo (zero quando desiste).
    pub wait: Duration,
    /// Quantas falhas seguidas já houve (esta incluída).
    pub failures: i32,
}

/// Tentativas seguidas aceitas numa janela (se ela fechou, não volta).
pub const WINDOW_MAX_FAILURES: i32 = 4;
/// Tentativas seguidas aceitas num monitor ou na câmera (podem voltar: cabo, driver, bloqueio de tela).
pub const SCREEN_MAX_FAILURES: i32 = 10;
/// Uma captura que ficou no ar por este tempo sem falhar zera a contagem.
pub const STABLE_AFTER: Duration = Duration::from_secs(5);
const BACKOFF_SECONDS: [u64; 5] = [1, 1, 2, 3, 5];

/// Conta as falhas seguidas de recriar a captura para o pipeline não tentar para sempre. O tempo entra por parâmetro.
#[derive(Clone, Debug)]
pub struct CaptureRecoveryPolicy {
    max_failures: i32,
    started_ms: Option<i64>,
    failures: i32,
}

impl CaptureRecoveryPolicy {
    pub fn new(max_failures: i32) -> Self {
        CaptureRecoveryPolicy { max_failures: max_failures.max(1), started_ms: None, failures: 0 }
    }

    /// O limite certo para o que está sendo capturado.
    pub fn for_target(window: bool) -> Self {
        Self::new(if window { WINDOW_MAX_FAILURES } else { SCREEN_MAX_FAILURES })
    }

    pub fn failures(&self) -> i32 {
        self.failures
    }

    pub fn max_failures(&self) -> i32 {
        self.max_failures
    }

    /// A captura foi criada agora (milissegundos de um relógio monotônico).
    pub fn started(&mut self, now_ms: i64) {
        self.started_ms = Some(now_ms);
    }

    /// Zera a contagem (alguém novo entrou, o host trocou de alvo).
    pub fn reset(&mut self) {
        self.failures = 0;
        self.started_ms = None;
    }

    /// Registra uma falha e diz se vale tentar de novo.
    pub fn failed(&mut self, now_ms: i64) -> CaptureRecoveryStep {
        if self.started_ms.is_some_and(|start| start >= 0 && now_ms - start >= STABLE_AFTER.as_millis() as i64) {
            self.failures = 0;
        }
        self.started_ms = None;
        self.failures += 1;
        if self.failures >= self.max_failures {
            return CaptureRecoveryStep { give_up: true, wait: Duration::ZERO, failures: self.failures };
        }
        let seconds = BACKOFF_SECONDS[((self.failures - 1) as usize).min(BACKOFF_SECONDS.len() - 1)];
        CaptureRecoveryStep { give_up: false, wait: Duration::from_secs(seconds), failures: self.failures }
    }
}
