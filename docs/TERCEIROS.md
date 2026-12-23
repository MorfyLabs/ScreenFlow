# Componentes de terceiros

| Componente | Para que serve | Licença |
| --- | --- | --- |
| FFmpeg 7.1 (build compartilhada BtbN) | Codificar e decodificar áudio e vídeo | LGPL; DLLs sem modificação, com `LICENSE.txt` e `SOURCE.txt` |
| RNNoise (Xiph.Org), do pacote `YellowDogMan.RRNoise.NET` 0.1.9 | Cancelamento de ruído do microfone | BSD-3-Clause |
| ONNX Runtime 1.29.0 | Roda o recorte de pessoa na CPU | MIT |
| MediaPipe Selfie Segmentation (ONNX) | Separa a pessoa do fundo da câmera | Apache-2.0 (Google) |
| Inter | Fonte da interface | SIL Open Font License 1.1 (`licenses/Inter-OFL.txt`) |
| sherpa-onnx | Motor da transcrição de voz | Apache-2.0 (`licenses/sherpa-onnx-LICENSE.txt`) |
| Parakeet TDT 0.6b v3 (NVIDIA) | Modelo de fala, baixado na primeira transcrição | CC-BY-4.0 |

O recorte e o filtro de ruído rodam no PC; nada disso envia dados para fora. As bibliotecas Rust estão em
`rust/Cargo.lock`, cada uma com a própria licença.

No app Android (`android/`):

| Componente | Para que serve | Licença |
| --- | --- | --- |
| Concentus 2.2.2 | Opus em C# (voz e som) | BSD-3-Clause |
| .NET e .NET for Android | Plataforma do app | MIT |
| Inter | Fonte da interface (`assets/fonts`, com `OFL.txt`) | SIL Open Font License 1.1 |
