# Auditoria do app Android (antes da versão 2.0.0)

## O que existia (0.5.0)

- Uma `MainActivity` de ~1350 linhas com tudo: assistir o PC (H.264/HEVC, Opus), busca na rede, PIN e identidade do host, controles de mídia, volume, temas por cor e atualizador pelo GitHub.
- Sem transmissão do celular, controle remoto, salas, mensagens, voz, arquivos ou notificações.

## Contratos preservados

- Protocolo do `ScreenFlow.Core` (compatível com o PC 2.x em Rust): portas 47800 (mídia), 47801 (controle), 47802 (sala), 47803 (arquivos); servidor 47810 a 47812. Nenhum protocolo paralelo foi criado.
- Pacote `com.morfy3d.screenflow`, atividade `com.morfy3d.screenflow.MainActivity`, nomes dos arquivos da release que o atualizador usa.
- Preferências antigas (nome, último computador, identidades confiadas, tema) são migradas na primeira abertura.

## Decisões

- Mesma pilha: C#/.NET 10, telas em código, sem WebView.
- A lógica saiu da tela para `ScreenFlow.Mobile`, testável sem aparelho.
- Sem `VpnService`: fora de casa o app usa o servidor ScreenFlow ou uma VPN que a pessoa já tenha.
- Sem push: não há serviço de avisos no projeto. "Continuar conectado" mantém um serviço com aviso fixo.
