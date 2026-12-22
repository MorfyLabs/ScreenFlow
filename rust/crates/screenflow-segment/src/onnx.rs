//! O modelo de recorte de pessoa (MediaPipe Selfie Segmentation, Apache-2.0, 450 KB, guardado dentro do programa) na
//! CPU pelo ONNX Runtime, com as mesmas opções da 1.8.5: uma thread, execução sequencial e todas as otimizações do grafo.
//! A biblioteca (a mesma 1.29 da versão em C#) é carregada em tempo de execução: sem ela, só o fundo da câmera não liga.

use crate::effect::{SIDE, Segmenter};
use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// O modelo, dentro do programa como na 1.8.5 (recurso `selfie_segmentation.onnx`).
pub static MODEL: &[u8] = include_bytes!("../assets/selfie_segmentation.onnx");

#[cfg(windows)]
const LIBRARY: &str = "onnxruntime.dll";
#[cfg(not(windows))]
const LIBRARY: &str = "libonnxruntime.so";

/// Onde está a biblioteca: `SCREENFLOW_ONNXRUNTIME_DIR`, se existir; senão a pasta do programa (onde o instalador da
/// 1.8.5 também a deixa).
pub fn default_library() -> PathBuf {
    let folder = std::env::var_os("SCREENFLOW_ONNXRUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default());
    folder.join(LIBRARY)
}

static ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();

/// O ONNX Runtime do processo (só um por processo; a primeira chamada carrega a biblioteca).
fn environment() -> Result<&'static Environment, String> {
    ENVIRONMENT
        .get_or_init(|| {
            let library = default_library();
            if !library.is_file() {
                return Err(format!("{} não encontrado", library.display()));
            }
            ort::init_from(&library).map_err(|e| e.to_string())?.with_name("ScreenFlow").build().map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub struct OnnxSegmenter {
    session: Session,
    input_name: String,
}

impl OnnxSegmenter {
    /// Abre o modelo guardado no programa.
    pub fn open() -> Result<Self, String> {
        Self::open_model(MODEL)
    }

    pub fn open_model(model: &[u8]) -> Result<Self, String> {
        let environment = environment()?;
        let session = Session::builder(environment)
            .map_err(|e| e.to_string())?
            .with_intra_threads(1)
            .map_err(|e| e.to_string())?
            .with_inter_threads(1)
            .map_err(|e| e.to_string())?
            .with_parallel_execution(false)
            .map_err(|e| e.to_string())?
            .with_optimization_level(GraphOptimizationLevel::All)
            .map_err(|e| e.to_string())?
            .commit_from_memory(model)
            .map_err(|e| e.to_string())?;
        let input_name = session.inputs().first().map(|i| i.name().to_string()).unwrap_or_else(|| "pixel_values".into());
        Ok(OnnxSegmenter { session, input_name })
    }
}

impl Segmenter for OnnxSegmenter {
    fn segment(&mut self, input: &[f32]) -> Result<Vec<f32>, String> {
        let tensor = Tensor::from_array(([1usize, 3, SIDE, SIDE], input.to_vec().into_boxed_slice())).map_err(|e| e.to_string())?;
        let outputs = self.session.run(ort::inputs![self.input_name.as_str() => tensor]).map_err(|e| e.to_string())?;
        let (_, data) = outputs[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        Ok(data.to_vec())
    }
}
