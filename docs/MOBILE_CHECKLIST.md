# ScreenFlow Android 2.0.0: o que funciona

**Como ler:** "testado" = coberto pelos testes automáticos da lógica, no Linux. "Sem teste em aparelho" = compila e está ligado à tela, mas ninguém usou num celular ainda. **Nada foi testado em um aparelho físico.**

## Pronto (lógica testada, tela sem teste em aparelho)

- Assistir o PC: conexão, PIN, identidade do computador, reconexão, qualidade, volume.
- Controle remoto com permissão do PC (só em conexão direta).
- Transmitir o celular com aprovação de quem entra.
- Sala da rede, salas privadas e servidores por convite: canais, mensagens, reações, respostas, menções, imagens, voz.
- Mensagens diretas (responder, encaminhar, apagar, voz, foto) e amizade; chamadas de voz; arquivos com conferência SHA-256.
- Os 10 temas do PC (claro e escuro), Ocean e Violet; configurações, links `screenflow://` com confirmação.

## Pronto, mas só dá para conferir no aparelho

- Decodificação e codificação de vídeo (MediaCodec), captura de tela e câmera, microfone e alto-falante.
- Gestos de touchpad e toque direto, teclado.
- Notificações e ações, serviços em segundo plano, troca do ícone por tema.
- Atualização pelo app.

## Parcial

- Figurinhas: recebe e mostra o primeiro quadro (e toca o som); não anima nem envia.
- Câmera junto com a tela na mesma transmissão: o motor aceita, a tela ainda não oferece.
- Som dos apps: Android 10 ou mais novo, e só dos apps que permitem captura.
- Controle remoto através do servidor: não disponível (o PC só aceita na conexão direta).
- Rotas de áudio: alto-falante na chamada; sem escolha de fone Bluetooth dentro do app.
- Administração de servidor (cargos, expulsar, banir), emojis personalizados e enquetes: use o PC.

## Não existe

- Chamada de vídeo (não há infraestrutura no ScreenFlow).
- Notificação push com o app fechado, sem "Continuar conectado".
- Entrar na rede privada SF-NET (exigiria um `VpnService` compatível).
- Captura por capturadora USB/HDMI; controle de gamepad pelo celular.

## Roteiro de teste no celular

1. Instalar, abrir, escolher o nome; passar pelas cinco abas.
2. Assistir o PC (com PIN), girar, dar zoom, fechar.
3. Pedir controle, mover o ponteiro, clicar, digitar, soltar.
4. Transmitir a tela e a câmera para o PC; pausar e parar pelo aviso.
5. Entrar num servidor por convite, mandar texto, imagem, arquivo e voz; falar no canal de voz.
6. Ligar do PC para o celular com o app em segundo plano.
7. Trocar o tema, sair do app e conferir o ícone.
