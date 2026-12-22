//! (1.7.0) Cancelamento de ruído do microfone com o RNNoise (porta do `NoiseSuppressor.cs` da 1.8.5): Xiph, licença
//! BSD-3, rede neural pequena que roda na CPU, sem serviço externo. Trabalha em blocos de 10 ms a 48 kHz mono, o mesmo
//! formato da voz, então um quadro de 20 ms são dois blocos. A biblioteca é a mesma que a versão em C# usa (a do pacote
//! YellowDogMan.RRNoise.NET: `rnnoise.dll` no Windows, `librnnoise.so` no Linux), carregada em tempo de execução da
//! pasta `SCREENFLOW_RNNOISE_DIR`, se existir, ou da pasta do programa. Se não carregar, o microfone segue sem o filtro
//! e o motivo vai para o log.

use libloading::Library;
use screenflow_room::log;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Amostras por bloco do RNNoise (10 ms a 48 kHz).
pub const BLOCK_SAMPLES: usize = 480;

/// O RNNoise espera amostras na escala de 16 bits (±32768), não de −1 a 1.
const SCALE: f32 = 32768.0;

#[cfg(windows)]
const LIBRARY_NAME: &str = "rnnoise.dll";
#[cfg(target_os = "macos")]
const LIBRARY_NAME: &str = "librnnoise.dylib";
#[cfg(all(not(windows), not(target_os = "macos")))]
const LIBRARY_NAME: &str = "librnnoise.so";

type Create = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type Destroy = unsafe extern "C" fn(*mut c_void);
type ProcessFrame = unsafe extern "C" fn(*mut c_void, *mut f32, *const f32) -> f32;

struct Api {
    create: Create,
    destroy: Destroy,
    process_frame: ProcessFrame,
    _library: Library,
}

static LOADED: OnceLock<Result<Api, String>> = OnceLock::new();

/// A pasta da biblioteca: `SCREENFLOW_RNNOISE_DIR`, se existir; senão a do programa.
pub fn default_folder() -> PathBuf {
    if let Some(dir) = std::env::var_os("SCREENFLOW_RNNOISE_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
}

fn load(folder: &Path) -> Result<Api, String> {
    // O `librnnoise.so` do pacote usa a libm sem declarar a dependência (no .NET ela já está carregada): carrega antes,
    // visível para as outras bibliotecas.
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use libloading::os::unix::{Library as UnixLibrary, RTLD_GLOBAL, RTLD_NOW};
        static LIBM: OnceLock<Option<UnixLibrary>> = OnceLock::new();
        // SAFETY: a libm do sistema; carregá-la não roda nada além da inicialização dela.
        LIBM.get_or_init(|| unsafe { UnixLibrary::open(Some("libm.so.6"), RTLD_NOW | RTLD_GLOBAL) }.ok());
    }
    let path = folder.join(LIBRARY_NAME);
    // SAFETY: a biblioteca é a do RNNoise que vem com o programa; carregá-la só roda a inicialização dela.
    let library = unsafe { Library::new(&path) }.map_err(|e| format!("{}: {e}", path.display()))?;
    // SAFETY: os tipos são os da API C do RNNoise (`rnnoise.h`), os mesmos do `DllImport` da versão em C#.
    unsafe {
        let create = *library.get::<Create>(b"rnnoise_create\0").map_err(|e| e.to_string())?;
        let destroy = *library.get::<Destroy>(b"rnnoise_destroy\0").map_err(|e| e.to_string())?;
        let process_frame = *library.get::<ProcessFrame>(b"rnnoise_process_frame\0").map_err(|e| e.to_string())?;
        Ok(Api { create, destroy, process_frame, _library: library })
    }
}

fn api() -> Option<&'static Api> {
    LOADED.get_or_init(|| load(&default_folder())).as_ref().ok()
}

pub struct NoiseSuppressor {
    state: *mut c_void,
    block: Vec<f32>,
}

// SAFETY: o estado do RNNoise é de quem o criou e só é usado por `&mut self` (uma thread de cada vez).
unsafe impl Send for NoiseSuppressor {}

impl Default for NoiseSuppressor {
    fn default() -> Self {
        Self::new()
    }
}

impl NoiseSuppressor {
    pub fn new() -> Self {
        let state = match LOADED.get_or_init(|| load(&default_folder())) {
            // SAFETY: modelo nulo = o modelo que vem dentro da biblioteca.
            Ok(api) => unsafe { (api.create)(std::ptr::null_mut()) },
            Err(error) => {
                log::warn(&format!("Cancelamento de ruído indisponível (RNNoise não carregou): {error}"));
                std::ptr::null_mut()
            }
        };
        Self { state, block: vec![0.0; BLOCK_SAMPLES] }
    }

    /// O filtro está funcionando (a biblioteca carregou).
    pub fn available(&self) -> bool {
        !self.state.is_null()
    }

    /// Limpa o quadro no lugar. O tamanho tem de ser múltiplo de [`BLOCK_SAMPLES`]; o que sobrar no fim (nunca acontece
    /// com os quadros da voz) fica como está. Devolve a chance de ser voz (0 a 1) do último bloco, ou 0.
    pub fn process(&mut self, frame: &mut [f32]) -> f32 {
        let Some(api) = api().filter(|_| self.available()) else { return 0.0 };
        let mut voice = 0.0;
        for slice in frame.as_chunks_mut::<BLOCK_SAMPLES>().0 {
            for (block, sample) in self.block.iter_mut().zip(slice.iter()) {
                *block = sample.clamp(-1.0, 1.0) * SCALE;
            }
            let block = self.block.as_mut_ptr();
            // SAFETY: o bloco tem 480 amostras (o que o RNNoise lê e escreve) e o estado é deste filtro; entrada e saída
            // no mesmo lugar, como na versão em C#.
            voice = unsafe { (api.process_frame)(self.state, block, block) };
            for (sample, block) in slice.iter_mut().zip(self.block.iter()) {
                *sample = block * (1.0 / SCALE);
            }
        }
        voice
    }
}

impl Drop for NoiseSuppressor {
    fn drop(&mut self) {
        let state = std::mem::replace(&mut self.state, std::ptr::null_mut());
        if let (false, Some(api)) = (state.is_null(), api()) {
            // SAFETY: o estado foi criado por `rnnoise_create` e não é usado depois daqui.
            unsafe { (api.destroy)(state) };
        }
    }
}
