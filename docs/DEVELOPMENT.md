# Desenvolvimento

O ScreenFlow para Windows é um workspace Rust em `rust/`. O app de Android (em `android/`) é em C#/.NET e tem a própria
cópia do núcleo de protocolo (`android/ScreenFlow.Core`).

## Pastas

| Pasta | Conteúdo |
|---|---|
| `rust/crates/screenflow-app` | Interface (egui) e a cola entre os demais; gera `ScreenFlow.exe` |
| `screenflow-protocol`, `-security`, `-net` | Protocolo, cifra e rede |
| `screenflow-session`, `-media`, `-ffmpeg`, `-segment` | Transmitir, assistir, áudio e vídeo |
| `screenflow-room`, `-netroom` | Sala, chat, voz, servidores |
| `screenflow-server` | O servidor dedicado (`screenflow-servidor`) |
| `screenflow-windows`, `-wincapture`, `-winaudio`, `-wincontrol` | O que é só do Windows |
| `screenflow-settings`, `-control`, `-update` | Configurações, controle remoto, atualização |
| `installer/` | Instalador (Inno Setup) |
| `scripts/` | Baixa o FFmpeg e as DLLs; monta o pacote |

## Compilar e testar

```powershell
./scripts/fetch-ffmpeg.ps1
./scripts/fetch-native.ps1
cd rust
cargo build --release -p screenflow-app
cargo test --workspace --release
```

Os testes vão em `--release`. No Linux compilam e rodam as partes que não dependem do Windows. Os testes que precisam
do FFmpeg, do RNNoise ou do ONNX Runtime usam `SCREENFLOW_FFMPEG_DIR`, `SCREENFLOW_RNNOISE_DIR` e
`SCREENFLOW_ONNXRUNTIME_DIR`.

Os testes `*_compat` e os arquivos em `tests/data` foram gerados pela versão 1.8.5 e protegem o formato de rede e das
configurações: não os altere para fazer um teste passar.

## Lançar uma versão

1. Suba o número da versão no código (o `scripts/pack-rust.ps1` diz onde e confere).
2. Espere o workflow **Rust (Windows)** ficar verde.
3. No GitHub, publique uma release com a tag `vX.Y.Z`. O workflow **Release** gera e anexa o instalador.
