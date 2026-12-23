
<div align="center">
  <img src="./.github/assets/screenflow-overview-v4.webp" alt="ScreenFlow para Windows e Android: compartilhe tela, câmera ou música; assista e transmita; controle remoto do PC com permissão; chat, salas, arquivos e voz; atualizações pelo app." width="100%" />

  <p><strong>Compartilhe a tela, a câmera e o som com os amigos, com chat e voz na mesma sala.<br />Para PC (Windows) e celular (Android).</strong></p>

  <p>
    <a href="https://github.com/MorfyLabs/ScreenFlow/releases/latest"><img src="https://img.shields.io/github/v/release/MorfyLabs/ScreenFlow?style=for-the-badge&logo=github&color=16a6a0" alt="Última versão" /></a>
    <a href="https://github.com/MorfyLabs/ScreenFlow/actions/workflows/rust-windows.yml"><img src="https://img.shields.io/github/actions/workflow/status/MorfyLabs/ScreenFlow/rust-windows.yml?branch=main&style=for-the-badge&label=Windows" alt="Windows CI" /></a>
    <img src="https://img.shields.io/badge/Rust-stable-000000?style=for-the-badge&logo=rust&logoColor=white" alt="Rust" />
    <img src="https://img.shields.io/badge/Windows-10%20%2F%2011-0078D4?style=for-the-badge&logo=windows&logoColor=white" alt="Windows 10 e 11" />
    <img src="https://img.shields.io/badge/Android-8%2B-3DDC84?style=for-the-badge&logo=android&logoColor=white" alt="Android 8 ou mais novo" />
    <img src="https://img.shields.io/badge/license-free%20to%20use%2C%20closed-2EE6A6?style=for-the-badge" alt="Uso grátis, código fechado" />
  </p>

  <p>
    <a href="https://github.com/MorfyLabs/ScreenFlow/releases/latest/download/ScreenFlow-Setup-win-x64.exe"><img src="./.github/assets/baixar-windows.svg" alt="Baixar para Windows" width="240" /></a>
    &nbsp;
    <a href="https://github.com/MorfyLabs/ScreenFlow/releases/latest/download/ScreenFlow-Android.apk"><img src="./.github/assets/baixar-android.svg" alt="Baixar para Android" width="240" /></a>
    &nbsp;
    <a href="https://github.com/MorfyLabs/ScreenFlow/releases"><img src="./.github/assets/todas-as-versoes.svg" alt="Ver todas as versões" width="240" /></a>
  </p>
</div>

---

## O que faz

**No PC (Windows)**

- **Transmitir** tela, janela, câmera ou só o som (festa de música), até 4K conforme o PC e a rede.
- **Assistir** várias transmissões ao mesmo tempo.
- **Controle remoto**, só quando quem transmite libera: mouse, teclado e controle de videogame (Xbox, PS4, PS5 e genéricos, com vibração nos de Xbox e PlayStation). O modo de jogo (Ctrl+Alt+G) faz a câmera do jogo seguir o seu mouse. Funciona direto ou pelo servidor.
- **Salas**: servidores que você cria ou entra por convite, com canais de texto e de voz, arquivos, figurinhas e mensagens de voz.
- **Amigos**: conversas privadas cifradas e chamadas de voz.
- **Mixer** com volumes separados, também no misturador do Windows.

**No celular (Android)**

- **Assistir** o PC e **controlar** com permissão (o controle pelo celular só funciona em conexão direta).
- **Transmitir** a tela ou a câmera do celular, com aprovação de quem entra.
- **Salas e conversas**: canais, mensagens diretas, voz, chamadas de voz e arquivos.
- Os mesmos temas do PC.

O app Android é mais novo que o do PC e algumas partes ainda precisam de mais teste em aparelho. O que funciona e o que falta está em [MOBILE_CHECKLIST.md](./docs/MOBILE_CHECKLIST.md).

## Como os aparelhos se encontram

- Pela mesma rede: **Radmin VPN**, **Tailscale** ou rede local.
- Ou por um **[servidor ScreenFlow](./docs/SERVIDOR.md)** (um PC ou uma VPS onde todos entram). Para servidor Linux, cada release traz o pacote e o script `atualizar-servidor.sh`.

## Instalar

**Windows** (10 2004 ou mais novo, 64 bits)

1. Baixe o [ScreenFlow-Setup-win-x64.exe](https://github.com/MorfyLabs/ScreenFlow/releases/latest/download/ScreenFlow-Setup-win-x64.exe).
2. Execute e aceite liberar as portas no firewall.

Quem já tem uma versão anterior instala por cima e mantém as configurações. Para o controle de videogame, o PC de quem transmite precisa do driver [ViGEmBus](https://github.com/nefarius/ViGEmBus/releases).

**Android** (8.0 ou mais novo)

1. No celular, baixe o [ScreenFlow-Android.apk](https://github.com/MorfyLabs/ScreenFlow/releases/latest/download/ScreenFlow-Android.apk).
2. Abra o arquivo e permita a instalação quando o Android perguntar.

Depois, dá para atualizar pelo próprio app, em **Mais → Configurações → Aplicativo**. Detalhes em [android/README.md](./android/README.md).

## Documentação

[Servidor](./docs/SERVIDOR.md) · [Rede e portas](./docs/REDE.md) · [Segurança](./docs/SEGURANCA.md) · [Solução de problemas](./docs/TROUBLESHOOTING.md) · [Controle remoto](./docs/CONTROLE-REMOTO.md) · [Chamadas](./docs/CHAMADAS.md) · [Desenvolvimento](./docs/DEVELOPMENT.md) · [Componentes de terceiros](./docs/TERCEIROS.md)

## Créditos

Desenvolvido por **KaykyFerro**. O repositório oficial é o da **MorfyLabs**.

- Repositório: [github.com/MorfyLabs/ScreenFlow](https://github.com/MorfyLabs/ScreenFlow)
- Releases: [versões e downloads](https://github.com/MorfyLabs/ScreenFlow/releases)
- Problemas e sugestões: [GitHub Issues](https://github.com/MorfyLabs/ScreenFlow/issues)

<p align="center">
  <sub>ScreenFlow · sua tela, seu áudio, sua sala.</sub>
</p>

## Termos de uso

Ao instalar ou usar o ScreenFlow você concorda com os [Termos de Uso e Privacidade](TERMOS.md).

## Licença

Uso gratuito, código fechado: veja [LICENSE](LICENSE). © 2026 MorfyLabs.
