//! O FFmpeg 7.1 do ScreenFlow (porta de `FFmpegLoader.cs`, `FFmpegLog.cs`, `VideoEncoder.cs`, `VideoDecoder.cs`, do
//! Opus e da reamostragem de `AudioPipeline.cs`/`VoiceMedia.cs` e do WebP de `StickerMedia.cs`). As bibliotecas são as
//! mesmas da versão em C# (a build LGPL compartilhada do BtbN, na pasta `ffmpeg` ao lado do programa) e são carregadas
//! em tempo de execução: o programa abre mesmo sem elas, e o vídeo avisa o motivo.
//!
//! Nada aqui conhece o Direct3D: as texturas chegam e saem como ponteiros (`ID3D11Device*`, `ID3D11Texture2D*`), e
//! quem captura e quem desenha fazem as cópias na GPU.

pub mod audio;
pub mod image;
pub mod log;
pub mod sys;
pub mod video;

use std::ffi::{CStr, c_char, c_int};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub use sys::Api;

static LOADED: OnceLock<Result<(Api, String, PathBuf), String>> = OnceLock::new();

/// A pasta das bibliotecas: `SCREENFLOW_FFMPEG_DIR`, se existir; senão a pasta `ffmpeg` ao lado do programa; senão a
/// do próprio programa.
pub fn default_folder() -> PathBuf {
    if let Some(dir) = std::env::var_os("SCREENFLOW_FFMPEG_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
    let folder = exe_dir.join("ffmpeg");
    if folder.is_dir() { folder } else { exe_dir }
}

/// Carrega o FFmpeg uma vez (as chamadas seguintes devolvem o mesmo resultado).
pub fn ensure_loaded() -> Result<&'static Api, String> {
    match LOADED.get_or_init(|| load(&default_folder())) {
        Ok((api, _, _)) => Ok(api),
        Err(error) => Err(error.clone()),
    }
}

fn load(folder: &Path) -> Result<(Api, String, PathBuf), String> {
    match Api::load(folder) {
        Ok(api) => {
            let version = unsafe { text((api.av_version_info)()) };
            unsafe { (api.av_log_set_level)(sys::AV_LOG_ERROR) };
            screenflow_room::log::info(&format!("FFmpeg {version} carregado de {}", folder.display()));
            Ok((api, version, folder.to_path_buf()))
        }
        Err(error) => {
            let message = format!("FFmpeg não encontrado em {}: {error}", folder.display());
            screenflow_room::log::error(&message);
            Err(message)
        }
    }
}

/// A versão carregada ("n7.1.1-…"), ou "não carregado".
pub fn version() -> String {
    match LOADED.get() {
        Some(Ok((_, version, _))) => version.clone(),
        _ => "não carregado".into(),
    }
}

/// O motivo de o FFmpeg não ter carregado (vazio se carregou ou se ainda não tentou).
pub fn load_error() -> String {
    match LOADED.get() {
        Some(Err(error)) => error.clone(),
        _ => String::new(),
    }
}

/// Um texto C (UTF-8) para `String` (vazio se nulo).
///
/// # Safety
/// `pointer` é nulo ou aponta para um texto terminado em zero.
pub(crate) unsafe fn text(pointer: *const c_char) -> String {
    if pointer.is_null() { String::new() } else { unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned() }
}

/// O texto de um código de erro do FFmpeg (`av_strerror`).
pub fn error_text(api: &Api, code: c_int) -> String {
    let mut buffer = [0 as c_char; 256];
    unsafe {
        (api.av_strerror)(code, buffer.as_mut_ptr(), buffer.len());
        let message = text(buffer.as_ptr());
        if message.is_empty() { code.to_string() } else { message }
    }
}

/// Um resultado negativo vira erro com o nome da chamada (`FFmpegLoader.Check`).
pub fn check(api: &Api, result: c_int, what: &str) -> Result<(), String> {
    if result < 0 { Err(format!("{what}: {}", error_text(api, result))) } else { Ok(()) }
}

/// Um texto Rust para C (sem zeros no meio: o que vier depois de um zero é cortado).
pub(crate) fn c_string(value: &str) -> std::ffi::CString {
    let cut = value.split('\0').next().unwrap_or_default();
    std::ffi::CString::new(cut).unwrap_or_default()
}
