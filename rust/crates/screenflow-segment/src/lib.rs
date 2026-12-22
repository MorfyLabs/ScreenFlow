//! O fundo da câmera (1.7.0, `CameraBackground.cs` e `CameraBackgroundImage.cs`): recorta a pessoa do fundo **neste
//! PC**, sem serviço externo, e troca o fundo por um desfoque ou por uma imagem.
//!
//! - [`effect`]: o efeito escolhido e o processamento de cada quadro (sem o modelo: testado com um modelo falso);
//! - [`onnx`]: o modelo MediaPipe Selfie Segmentation (Apache-2.0, guardado dentro do programa) no ONNX Runtime,
//!   carregado em tempo de execução;
//! - [`image`]: a imagem de fundo ajustada ao tamanho do quadro.

pub mod effect;
pub mod image;
pub mod onnx;
