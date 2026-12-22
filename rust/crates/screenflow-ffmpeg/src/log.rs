//! As mensagens de erro e de aviso do FFmpeg enquanto um encoder é testado, para dizer por que ele não abriu
//! (`FFmpegLog.cs`). Fora desses testes o FFmpeg volta para o log padrão dele.

use crate::sys::{self, Api, Ptr};
use std::ffi::{c_char, c_int};
use std::sync::Mutex;

const MAX_LINES: usize = 24;

/// Só um teste por vez troca o log; as linhas ficam aqui enquanto ele roda.
static GATE: Mutex<()> = Mutex::new(());
static LINES: Mutex<Option<Vec<String>>> = Mutex::new(None);

/// Roda `action` guardando as mensagens do FFmpeg (até 24 linhas de aviso ou erro).
pub fn capture<T>(api: &Api, action: impl FnOnce() -> T) -> (T, Vec<String>) {
    let _gate = GATE.lock().unwrap_or_else(|e| e.into_inner());
    *LINES.lock().unwrap_or_else(|e| e.into_inner()) = Some(Vec::new());
    unsafe { (api.av_log_set_callback)(Some(on_log)) };
    let result = action();
    unsafe { (api.av_log_set_callback)(Some(api.av_log_default_callback)) };
    let lines = LINES.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    (result, lines)
}

unsafe extern "C" fn on_log(context: Ptr, level: c_int, format: *const c_char, arguments: Ptr) {
    // Nada pode escapar daqui: um pânico voltando para o código nativo derruba o app.
    let _ = std::panic::catch_unwind(|| {
        if level > sys::AV_LOG_WARNING || format.is_null() {
            return;
        }
        let Ok(api) = crate::ensure_loaded() else { return };
        let mut buffer = [0 as c_char; 1024];
        let mut prefix: c_int = 1;
        let line = unsafe {
            (api.av_log_format_line)(context, level, format, arguments, buffer.as_mut_ptr(), buffer.len() as c_int, &mut prefix);
            crate::text(buffer.as_ptr())
        };
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let mut lines = LINES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(lines) = lines.as_mut()
            && lines.len() < MAX_LINES
        {
            lines.push(line.to_string());
        }
    });
}
