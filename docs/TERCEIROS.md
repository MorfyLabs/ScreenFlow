# Componentes de terceiros

| Componente | Para que serve | Licença |
| --- | --- | --- |
| FFmpeg 7.1 (build compartilhada BtbN) | Codificar e decodificar áudio e vídeo | LGPL; DLLs sem modificação, com `LICENSE.txt` e `SOURCE.txt` |
| RNNoise (Xiph.Org), do pacote `YellowDogMan.RRNoise.NET` 0.1.9 | Cancelamento de ruído do microfone | BSD-3-Clause |
| ONNX Runtime 1.29.0 | Roda o recorte de pessoa na CPU | MIT |
| MediaPipe Selfie Segmentation (ONNX) | Separa a pessoa do fundo da câmera | Apache-2.0 (Google) |
| Inter | Fonte da interface | SIL Open Font License 1.1 (`licenses/Inter-OFL.txt`) |

O recorte e o filtro de ruído rodam no PC; nada disso envia dados para fora. As bibliotecas Rust estão em
`rust/Cargo.lock`, cada uma com a própria licença.
