# Android 2.2.0 (versionCode 9)

- **Voz do celular para o PC**: a captura do microfone agora mede o ritmo real (amostras por segundo) e entrega sempre 48 kHz, mono, quadros de 960 amostras (20 ms), o que o SFV1 e o PC esperam. Se o aparelho entrega outra taxa ou estéreo intercalado dizendo ser mono, o app corrige. O log mostra `Microfone: informado … medido …`. Teste: `MicCaptureTests` e `VoiceNoteEndToEndTests`.
- **Player**: qualidade da câmera, qualidade atual no menu, volume do app que toca no PC, tempo da mídia e avisos de busca.
- **Controle do PC**: só na conexão direta (Tailscale, Radmin, rede local), com o mesmo protocolo do PC. Pelo servidor aparece um aviso explicando. As respostas do PC (recusou, não permitido) viram frases; o pedido sem resposta expira em 45 s.
- **Vídeo que não chega**: em vez da tela preta, diz onde parou (rede, vídeo, quadros ou decoder) e oferece "Tentar de novo". O `PathProbe` continua.
- **Sem chat geral**: a sala da rede aberta não mostra mais chat nem conta mensagens; servidores só por convite. Nada é apagado no servidor.
- **Atualização**: aponta para `MorfyLabs/ScreenFlow` (o mesmo do app do PC). Servidor, login e senha ficam em `settings.json` e no Keystore do app e sobrevivem à atualização desde que a assinatura seja a mesma (guia dos quatro secrets no README).
