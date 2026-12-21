# ScreenFlow no celular (Android)

Aplicativo nativo Android (.NET 10) com painel mobile, temas completos, player com controles sobre o vídeo, visualizador das transmissões do ScreenFlow Desktop e atualizador in-app.

## Estado desta versão

**Versão em desenvolvimento: 0.6.0.**

### Recursos funcionais no APK

- **Assistir transmissões do PC:** vídeo H.264/HEVC pelo MediaCodec, áudio Opus pelo AudioTrack e sessão ViewerSession compartilhada com o desktop.
- **Descoberta LAN automática:** recebe anúncios UDP 47802 e procura computadores que aceitam conexões na porta TCP 47801.
- **Conexão direta:** IP/hostname, porta e PIN, com persistência dos últimos dados usados.
- **Identidade do host:** impressão digital e chave pública conhecidas são persistidas no Android. Mudanças de identidade pedem confirmação.
- **Player sobre o vídeo:** painel inferior com estado da transmissão, volume local, seletor de qualidade, controles de mídia e barra de posição quando o host publica uma sessão de mídia que permite busca.
- **Qualidade remota:** usa as opções anunciadas pelo host. A qualidade é escolhida pelo computador transmissor e pode afetar todos os espectadores da mesma transmissão.
- **Controles de mídia do host:** play/pause, faixa anterior/próxima, voltar/avançar 10 segundos e busca aparecem apenas quando o host oferece esses controles e a sessão de mídia permite a operação. Isso controla a mídia do computador (por exemplo, um vídeo do navegador), não pausa o transporte ao vivo do ScreenFlow.
- **Volume local:** altera o volume do áudio reproduzido neste celular, sem mudar o volume dos demais espectadores.
- **Temas oficiais:** as dez cores do desktop (Menta, Ciano, Azul, Violeta, Roxo, Rosa, Vermelho, Laranja, Amarelo e Verde), com modo claro e escuro. A logo e os destaques acompanham a cor selecionada.
- **Atualizador in-app:** consulta a última GitHub Release, mostra a versão instalada e a disponível, baixa o APK publicado, confere o SHA-256, verifica package id/versão e prepara uma atualização pelo PackageInstaller do Android.
- **Painel mobile:** navegação entre Início, Conexões, Mídia e Ajustes.
- **Consulta USB:** lista dispositivos USB conectados para diagnóstico inicial de compatibilidade com capturadoras.

## Atualizações pelo aplicativo

Na tela **Ajustes → Atualizações**:

1. Toque em **Verificar atualizações**. O app consulta a última release pública de `Morfy3D/ScreenFlow`.
2. Se existir uma versão superior, o app mostra a versão e o tamanho publicados.
3. Toque em **Baixar e instalar**. O download é feito por HTTPS e comparado com o asset `ScreenFlow-Android.apk.sha256`.
4. Depois da validação do hash, package id e versão interna, o app abre a instalação oficial do Android.
5. Confirme a atualização na janela do sistema. O Android pode pedir uma vez que o usuário permita instalações originadas pelo ScreenFlow nas configurações do aparelho.

O atualizador usa os três assets publicados na release mais recente:

- `ScreenFlow-Android.apk`
- `ScreenFlow-Android.apk.sha256`
- `ScreenFlow-Android-version.json`

### Limitações obrigatórias do Android

- O ScreenFlow não desinstala a si mesmo nem instala APK silenciosamente. Um app comum usa o PackageInstaller e o Android apresenta a confirmação do sistema.
- A atualização é feita **por cima** da instalação atual. O Android preserva os dados quando package id, versionCode crescente e certificado de assinatura correspondem.
- Todas as versões distribuídas precisam usar o mesmo keystore de release. Se a chave for perdida ou trocada, o Android não aceita atualizar a instalação existente.
- A chave de release é configurada em GitHub Actions Secrets; nunca deve ser commitada no repositório.

### Configurar a assinatura fixa no GitHub

No repositório `Morfy3D/ScreenFlow`, abra **Settings → Secrets and variables → Actions** e crie os quatro repository secrets:

| Secret | Conteúdo |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | Keystore PKCS#12 em Base64, em uma única linha |
| `ANDROID_KEYSTORE_PASSWORD` | Senha da keystore |
| `ANDROID_KEY_ALIAS` | Alias da chave |
| `ANDROID_KEY_PASSWORD` | Senha da chave |

O workflow Android valida a keystore antes de publicar. Builds de Pull Request podem usar a chave temporária do runner apenas para teste; builds de `main`, release e workflow_dispatch exigem os quatro secrets e publicam APK assinado com a chave fixa.

**Migração inicial da versão 0.3.0:** ela foi distribuída com uma assinatura temporária do CI. Ela não tem o certificado da nova keystore permanente. Portanto, para instalar a primeira versão assinada permanentemente, é necessário desinstalar a 0.3.0 e instalar a nova 0.4.0. Essa primeira remoção apaga os dados locais do app; depois que a 0.4.0 assinada estiver instalada, as atualizações seguintes serão feitas por cima e preservarão os dados.

Guarde uma cópia privada do arquivo PKCS#12 e de suas senhas. Não envie o keystore ao GitHub como arquivo do repositório e não o inclua nos artefatos públicos.


### Correções do player v0.5.0

- O decoder MediaCodec recebe largura, altura e FPS reais enviados pelo host, e é recriado quando o perfil de vídeo muda.
- A entrada do decoder não espera mais até 20 ms por um buffer, evitando que uma espera isolada ultrapasse o intervalo de um frame de 60 FPS.
- A fila de frames continua descartando os mais antigos quando o decoder fica atrasado, em vez de criar uma fila de latência acumulada.
- Play/pause local congela a imagem e silencia o áudio somente neste celular; a transmissão original e os demais espectadores continuam ao vivo. Retomar solicita um novo keyframe.
- Quando o host publica uma mídia do Windows controlável, os comandos de play/pause, faixa e busca vão para essa mídia. A timeline aparece somente quando o host informa duração e permissão de seek. Hosts sem resposta moderna recebem seek direto em vez do comando SkipBy incompatível.
- A qualidade agora é escolhida em campos separados de resolução e FPS, conforme as opções anunciadas pelo host, e a solicitação é fixa/manual (adaptive=false).
- Barra inferior reorganizada em linhas dedicadas, com botões de transporte centralizados e volume separado.
- Logo recolorida por tema sem tingir o fundo escuro do ícone.
- O limite de FPS da sessão considera a taxa de atualização reportada pelo display do aparelho.
- O diagnóstico do player mostra atraso de vídeo (latência unidirecional estimada) e ping (RTT) em campos distintos.

**Limite técnico:** uma transmissão de tela ao vivo não tem histórico/DVR no protocolo atual. A pausa local congela somente o aparelho; a busca e os controles globais da mídia dependem de o Windows publicar uma sessão de mídia que aceite esses comandos.

### Ajustes de interface e descoberta v0.6.0

- O vídeo abre limpo, sem painel flutuante ou botão X permanente. Um toque mostra os controles e eles se escondem automaticamente depois de cinco segundos; Voltar no Android encerra a visualização.
- A logo fica visível mesmo se a transformação por tema falhar. O símbolo é recolorido para o accent ativo e o tile recebe contorno do mesmo tema.
- A barra inferior usa quatro áreas de largura idêntica e altura fixa, com ícone e texto centralizados.
- A descoberta examina todas as interfaces IPv4 ativas que o Android expõe, incluindo Wi-Fi/Ethernet, faixas privadas e IPs Tailscale 100.64.0.0/10.
- O cliente também lê rotas de cada rede pelo ConnectivityManager. Rotas específicas /32 e sub-redes /24 a /30 são testadas na porta TCP 47801. A lista mostra a origem (Wi-Fi, Ethernet, VPN ou Tailscale) e a busca repete-se periodicamente.
- Para evitar varrer milhões de endereços, rotas muito amplas como 100.64.0.0/10 não são varridas inteiras. Em interfaces VPN com máscara /32 é usado o /24 do IP local como fallback; peers Tailscale fora desse bloco podem precisar de conexão direta ou de uma rota de sub-rede mais específica anunciada pelo tailnet.

## Conectar ao PC

1. Coloque o celular e o PC na mesma rede local ou garanta uma rota IP entre eles.
2. Inicie uma transmissão no ScreenFlow Desktop.
3. Abra **Conexões** no celular. O app procura anúncios e também verifica a porta 47801 nos endereços locais.
4. Toque em **Assistir**. Quando o PC exigir PIN, informe o PIN exibido pelo desktop.
5. Caso a busca automática não encontre o PC, use **Conexão direta** e informe IP/hostname, porta e PIN.

O app também pode usar uma rota fornecida por Radmin VPN, Tailscale ou outra VPN Android instalada separadamente, desde que o aparelho realmente consiga alcançar o IP do desktop. O APK não instala nem administra esses clientes VPN.

## O que ainda não está implementado no Android

Estes módulos continuam pendentes e não devem ser confundidos com os recursos do player e do atualizador:

- **ScreenFlow Network nativo (SF-NET):** falta o cliente Android do protocolo, sinalização/ICE e integração com VpnService. A rede privada atual do Windows usa ScreenFlow.NetworkService e Wintun. O APK ainda não entra nessa rede por convite.
- **Transmitir a tela do celular para o PC:** falta a implementação host mobile com consentimento MediaProjection, captura, encoder H.264/HEVC, áudio opcional e envio pelo protocolo ScreenFlow.
- **Câmera do celular como fonte de transmissão:** falta integração de câmera/captura no host mobile.
- **HDMI de entrada:** o cabo HDMI comum não é entrada de vídeo em celulares. É necessária uma capturadora HDMI para USB UVC compatível com OTG; este APK ainda não contém captura/decodificação UVC. A listagem USB é apenas diagnóstico.
- **HDMI/USB-C de saída:** depende de suporte físico do aparelho, como DisplayPort Alt Mode. O app não pode habilitar essa função em aparelhos sem o hardware.
- **Chat, canais, voz, arquivos, figurinhas, enquetes, chamadas e administração da rede:** ainda não existem no cliente Android.
- **Controle remoto do PC e AV1:** não estão implementados no APK.

scrcpy é uma ferramenta executada no computador para espelhar/controlar o Android via USB ou TCP/IP. Não é um serviço que o APK do ScreenFlow possa usar como cliente no próprio celular. Documentação: https://github.com/Genymobile/scrcpy

## Arquitetura

O app referencia ScreenFlow.Core e compila/linka o mesmo ViewerSession usado pelo cliente desktop. As implementações específicas de plataforma ficam em Platform/:

- VideoDecoder.cs: decodificação Android por MediaCodec e renderização direta na SurfaceView.
- AudioPlayer.cs: decodificação Opus com Concentus e saída pelo AudioTrack.
- LanScanner.cs: descoberta por anúncio UDP e teste de porta TCP na sub-rede.
- MainActivity.cs: interface, player overlay, controles remotos, temas, tela de atualização e instalação Android.
- AndroidUpdater.cs: consulta da release, download e verificação SHA-256.
- AndroidInstallStatusReceiver.cs: encaminha a confirmação e o resultado da instalação via PackageInstaller.

A interface não cria um túnel de rede por conta própria. Para a rede privada nativa funcionar no Android será necessário um VpnService e uma implementação Android interoperável com o protocolo e as regras de segurança do ScreenFlow Network.

## Compilação e teste

O workflow Android executa:

1. Instalação do workload Android do .NET 10.
2. Configuração da keystore fixa (obrigatória em main/release).
3. Publicação do APK Release, checksum SHA-256 e metadados da versão.
4. Instalação e abertura em emulador Android API 34.
5. Captura da tela e coleta de logcat para identificar encerramentos inesperados.

Builds de Pull Request podem ser assinadas temporariamente para smoke test. Essas builds não são adequadas para atualização in-app. O smoke test no emulador não substitui teste em celular físico, rede real, PackageInstaller com confirmação do usuário, capturadora UVC ou P2P.

Para compilar localmente, com .NET 10, Java 17 e workload Android instalados:

    dotnet workload install android
    dotnet publish android/ScreenFlow.Android/ScreenFlow.Android.csproj -c Release -f net10.0-android -o out

