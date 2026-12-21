# A interface da 1.8.5 (inventário para a versão em Rust)

Gerado dos arquivos de `src/ScreenFlow.App` (textos de botões, títulos, dicas e menus). Cada item vira `[x]` quando a
versão em Rust tiver a mesma coisa, com o mesmo texto e o mesmo comportamento. Os ganchos com o Windows que a interface
usa: vídeo D3D11 num HWND filho (`VideoSurface`), WebView2 (`EmbedPlayerView`), janelas transparentes por cima de tudo
(overlay, seta do controle remoto, escolha de área, chamada), bandeja, atalhos globais, arrastar e soltar, área de
transferência, vídeo do chat (`MediaElement`) e DPI por monitor.

## `Controls/EmbedPlayerView.cs`

- [ ] Abrindo o player…

## `Controls/LinkText.cs`

- [ ] Domínio real: {realDomain}\nHost canônico: {url.IdnHost}\n{url.AbsoluteUri}

## `MainWindow.Players.cs`

- [ ] Chamada

## `MainWindow.xaml`

- [ ] ScreenFlow
- [ ] Escolher o status, trocar o nome e a foto
- [ ] Verificando o Radmin…
- [ ] Sair da voz
- [ ] Mixer: volume da voz, das transmissões e dos sons do app
- [ ] Voz da rede
- [ ] Procurando quem está na rede…
- [ ] Microfone desligado
- [ ] Som desligado
- [ ] Entrar na voz da rede
- [ ] Entrar
- [ ] Desligar o microfone
- [ ] Desligar o som de todo mundo
- [ ] Abrir os servidores: os canais de texto e de voz
- [ ] Chat
- [ ] Início e amigos
- [ ] Visão geral
- [ ] Transmissão
- [ ] Assistir
- [ ] Servidores
- [ ] Monitoramento
- [ ] Configurações
- [ ] Atualizações
- [ ] Disponível
- [ ] Notificações
- [ ] Tema claro ou escuro
- [ ] Minimizar
- [ ] Maximizar
- [ ] Fechar
- [ ] Perfil
- [ ] profile
- [ ] Voz e áudio
- [ ] voice
- [ ] Vídeo e transmissão
- [ ] stream
- [ ] Rede (Tailscale / Radmin)
- [ ] network
- [ ] Rede privada
- [ ] privatenet
- [ ] Temas
- [ ] themes
- [ ] updates
- [ ] Atalhos
- [ ] shortcuts
- [ ] notifications
- [ ] Privacidade e status
- [ ] privacy
- [ ] MAIS
- [ ] Assistir e player
- [ ] player
- [ ] Servidor ScreenFlow
- [ ] server
- [ ] Transmitir
- [ ] transmit
- [ ] monitor
- [ ] overview
- [ ] Fechar (Esc)
- [ ] Mais opções de som
- [ ] Mixer
- [ ] Só o som do ScreenFlow: o volume do Windows fica como está.
- [ ] Limpar tudo
- [ ] Apaga todas as notificações (os pedidos que esperam resposta ficam)
- [ ] Marcar todas como lidas
- [ ] Mensagens juntas neste aviso
- [ ] Aguardando resposta
- [ ] Remover esta notificação
- [ ] Tudo em dia
- [ ] Mensagens, menções, amigos e avisos do ScreenFlow aparecem aqui.

## `MainWindow.xaml.cs`

- [ ] Versão {AppInfo.DisplayVersion}
- [ ] ScreenFlow

## `Pages/CallView.xaml`

- [ ] Focar uma transmissão (clique de novo para voltar à grade)
- [ ] Mostrar o chat ao lado da chamada
- [ ] Chamada
- [ ] Você não está numa chamada
- [ ] Entre num canal de voz para falar, mostrar a sua tela e assistir quem está ao vivo, tudo nesta tela.
- [ ] Entrar na voz
- [ ] Chat
- [ ] Enviar
- [ ] Mensagem para o canal
- [ ] Desligar o microfone
- [ ] ✋ Pedir para falar
- [ ] Ligar a câmera
- [ ] Transmitir a tela
- [ ] Começar uma festa de música
- [ ] Efeitos e fundo da câmera
- [ ] Pedir o controle remoto
- [ ] Sair da chamada

## `Pages/CallView.xaml.cs`

- [ ] Entrar em {Room.SuggestedVoiceChannel}
- [ ] O recorte é feito neste PC e vale para a câmera sozinha e junto da tela
- [ ] Assistir

## `Pages/ChatPage.Extras.cs`

- [ ] Reagir
- [ ] Avisos deste canal: {ChannelNotifications.Label(mode)}

## `Pages/ChatPage.Social.cs`

- [ ] Respondendo a {reply.AuthorName}

## `Pages/ChatPage.Stickers.cs`

- [ ] Exportar o pacote de figurinhas
- [ ] Importar figurinhas

## `Pages/ChatPage.Voice.cs`

- [ ] Pausar a gravação
- [ ] Gravando do microfone das Configurações (até 5 minutos) · Enter manda · Esc descarta

## `Pages/ChatPage.WebMedia.cs`

- [ ] Powered by KLIPY
- [ ] Usar a chave do ScreenFlow
- [ ] Minhas figurinhas
- [ ] GIFs e figurinhas da web
- [ ] Os GIFs e figurinhas vêm do KLIPY, uma biblioteca pública e grátis. Ela pede uma chave, que é de graça: crie uma conta de desenvolvedor no KLIPY, crie um app e copie a chave (API key). Cole aqui uma vez só; ela fica só neste PC. Quem recebe o GIF não precisa de chave.
- [ ] Pegar a chave grátis no KLIPY
- [ ] Salvar a chave
- [ ] Isso não parece uma chave do KLIPY (só letras, números, - e _, sem espaços).

## `Pages/ChatPage.xaml`

- [ ] Ouvir do começo
- [ ] Voltar 5 segundos
- [ ] Avançar 5 segundos
- [ ] Clique ou arraste para pular
- [ ] Você ainda não ouviu
- [ ] Salvar num pacote
- [ ] Copiar o nome
- [ ] Tentar de novo
- [ ] Repetir o som (e a animação junto)
- [ ] Transmitindo agora
- [ ] AO VIVO
- [ ] Festa de música
- [ ] Início: amigos, mensagens diretas e transmissões
- [ ] Criar ou entrar em servidor (de uma rede do Radmin, por convite ou um novo)
- [ ] Descobrir servidores da rede
- [ ] Opções do servidor
- [ ] Sala da rede
- [ ] Só você online
- [ ] Recolher ou abrir
- [ ] Criar canal de texto
- [ ] ▾ CANAIS DE TEXTO
- [ ] Criar canal de voz
- [ ] ▾ CANAIS DE VOZ
- [ ] Encontre ou comece uma conversa
- [ ] Amigos
- [ ] Assistir transmissões
- [ ] Pacotes de figurinhas
- [ ] Começar uma conversa
- [ ] MENSAGENS DIRETAS
- [ ] Nenhuma conversa ainda. Clique no + ou no balão ao lado de alguém do servidor.
- [ ] Sair da voz
- [ ] Medindo o ping…
- [ ] Abrir a chamada
- [ ] Voz conectada
- [ ] Transmitir a tela
- [ ] Câmera
- [ ] Controle remoto
- [ ] Configurações
- [ ] Mixer: voz, transmissões e sons do app
- [ ] Desligar o som de todo mundo
- [ ] Desligar o microfone
- [ ] Escolher o status, trocar o nome e a foto
- [ ] 📞 Ligar
- [ ] Ligar para a pessoa (chamada de voz cifrada)
- [ ] 👥 Criar sala privada
- [ ] Cria uma sala privada de voz e convida a pessoa
- [ ] Só você e a pessoa leem esta conversa. Clique para ver o código de segurança.
- [ ] Cifrada de ponta a ponta
- [ ] Guardado na pasta
- [ ] Mensagens fixadas
- [ ] Tópicos: mensagens com respostas
- [ ] Avisos deste canal
- [ ] Lista de membros
- [ ] 🔍 Buscar no servidor
- [ ] Procura no texto e no nome de quem escreveu, em todos os canais (Enter abre a lista; Esc fecha)
- [ ] geral
- [ ] Esta conversa é cifrada com uma chave só de vocês dois.
- [ ] Fixada por você
- [ ] Em resposta a esta mensagem
- [ ] Assistir aqui
- [ ] Fechar
- [ ] Abrir em janela
- [ ] Entrar no servidor
- [ ] Convite de servidor do ScreenFlow
- [ ] Abrir no visualizador
- [ ] Salvar como…
- [ ] Copiar a imagem
- [ ] Baixando a imagem…
- [ ] A imagem não chegou.
- [ ] Mostrar na pasta
- [ ] Parar de compartilhar
- [ ] Copiar o SHA-256
- [ ] Baixar (você escolhe a pasta)
- [ ] Pausar (continua depois de onde parou)
- [ ] Continuar de onde parou
- [ ] Importar figurinhas
- [ ] Põe o pacote nas suas figurinhas (as que você já tem não repetem)
- [ ] Abrir
- [ ] Cancelar (apaga o que já baixou)
- [ ] O SHA-256 bateu: chegou igual ao original.
- [ ] conferido
- [ ] Reagir com um emoji
- [ ] Responder
- [ ] Ninguém escreveu nada ainda
- [ ] Mande um oi: a mensagem vai para todo mundo que está com o ScreenFlow aberto na sua rede.
- [ ] Mensagens novas
- [ ] Sim
- [ ] Não
- [ ] Sim, expulsar
- [ ] Cancelar a resposta (Esc)
- [ ] Aceitar a chave nova
- [ ] Manter a antiga
- [ ] Tirar a imagem
- [ ] Imagem pronta para mandar
- [ ] Tirar
- [ ] Tirar a figurinha (Esc)
- [ ] Figurinha pronta para mandar
- [ ] Descartar a gravação (Esc)
- [ ] Mandar a mensagem de voz (Enter)
- [ ] Pausar a gravação
- [ ] Parar e ouvir antes de mandar
- [ ] Enviar (Enter)
- [ ] Mais: enviar imagem, arquivo ou áudio, ou criar uma enquete (também dá para arrastar arquivos para cá ou colar com Ctrl+V)
- [ ] Gravar uma mensagem de voz (até 5 minutos)
- [ ] GIFs da web (KLIPY)
- [ ] GIF
- [ ] Emojis deste servidor
- [ ] Emojis, GIFs e figurinhas
- [ ] Conversar em #geral
- [ ] Importar: um pacote de figurinhas (.sfpack) ou uma imagem, GIF ou vídeo para virar figurinha
- [ ] Criar uma figurinha de uma imagem, GIF, WebP ou vídeo
- [ ] Criar
- [ ] Procurar pelo nome ou etiqueta
- [ ] Clique para preparar · botão direito para mais opções
- [ ] ATIVIDADE
- [ ] Assistir ou ouvir
- [ ] Assistir
- [ ] Ver perfil
- [ ] Mandar mensagem direta
- [ ] Código de segurança
- [ ] Confira com a pessoa por voz ou pessoalmente: se o código for igual nos dois PCs, ninguém está no meio da conversa.
- [ ] As mensagens vão cifradas só para a pessoa, por qualquer servidor em que vocês dois estejam, e ficam guardadas cifradas neste PC.
- [ ] Apagar a conversa deste PC
- [ ] Arraste para mudar a largura (duplo clique volta ao padrão)
- [ ] A sala da rede está desligada
- [ ] Conectar
- [ ] Editar o servidor
- [ ] Remover da lista

## `Pages/ChatPage.xaml.cs`

- [ ] A sala da rede está desligada
- [ ] Avisos deste canal
- [ ] Sem canal de texto
- [ ] Este servidor ainda não tem canal de texto
- [ ] Crie um canal de texto no botão + ao lado de \
- [ ] Salvar a imagem
- [ ] Ninguém online nas suas salas para conversar agora
- [ ] Mostrar ou esconder quem é a pessoa da conversa
- [ ] A chave de {row!.Name} mudou
- [ ] Acontece quando a pessoa reinstala o ScreenFlow ou usa outro PC, mas também pode ser alguém se passando por ela.

## `Pages/HomePage.xaml`

- [ ] Amigos
- [ ] Available
- [ ] Disponível
- [ ] All
- [ ] Todos
- [ ] Pending
- [ ] Pendente
- [ ] Streams
- [ ] Transmissões
- [ ] Add
- [ ] Adicionar amigo
- [ ] Buscar
- [ ] Mandar mensagem
- [ ] Mais
- [ ] Aceitar
- [ ] Recusar
- [ ] Cancelar pedido
- [ ] Desbloquear
- [ ] AMIGO
- [ ] Enviar pedido
- [ ] Ativo agora
- [ ] AO VIVO
- [ ] Ouvir a festa de música
- [ ] Ninguém ativo agora
- [ ] Quando um amigo transmitir ou entrar na voz, ele aparece aqui, com atalho para assistir.

## `Pages/HomePage.xaml.cs`

- [ ] Pendentes — {list.Count}
- [ ] Transmissões encontradas na rede agora — {list.Count}

## `Pages/MonitorPage.xaml`

- [ ] Transmissão
- [ ] Assistindo
- [ ] Nada ao vivo
- [ ] Monitoramento
- [ ] Desempenho ao vivo, segundo a segundo, dos últimos 90 segundos.
- [ ] Detalhes
- [ ] Conexão de cada pessoa
- [ ] Ninguém assistindo ainda.
- [ ] Nada ao vivo agora
- [ ] Comece uma transmissão ou entre na de alguém: FPS, banda, ping, perda e o som aparecem aqui, segundo a segundo.
- [ ] Transmitir
- [ ] Assistir

## `Pages/MonitorPage.xaml.cs`

- [ ] Desempenho ao vivo, segundo a segundo, dos últimos 90 segundos.
- [ ] Esperando os primeiros números…

## `Pages/OverviewPage.xaml`

- [ ] Visão geral
- [ ] Compartilhe a tela, a câmera ou o som do PC com quem está na sua rede Radmin, ou entre na transmissão de alguém.
- [ ] Tela
- [ ] Câmera
- [ ] Festa de música
- [ ] Compartilhar tela
- [ ] Escolha a qualidade e inicie. Quem estiver na sua rede Radmin entra com o seu IP.
- [ ] Resolução
- [ ] FPS
- [ ] Qualidade
- [ ] Qualidade do som
- [ ] Compartilhar áudio do computador
- [ ] Mandar a câmera junto
- [ ] Quem assiste vê a sua webcam num quadrinho no canto da tela.
- [ ] Iniciar transmissão
- [ ] Ao vivo
- [ ] Conectar a uma sessão
- [ ] Digite o IP do Radmin de quem está transmitindo (26.x.x.x). Tela, câmera ou festa de música: o app descobre sozinho.
- [ ] IP do anfitrião
- [ ] 26.x.x.x
- [ ] Conectar
- [ ] Recentes
- [ ] Ambiente local
- [ ] Monitor atual
- [ ] Perfil de qualidade
- [ ] Placa de vídeo
- [ ] Detectando…
- [ ] Rede Radmin

## `Pages/OverviewPage.xaml.cs`

- [ ] Conectar em {host}
- [ ] Não identificada
- [ ] A detecção falhou. Veja Configurações › Diagnóstico.
- [ ] Com problema: {problem}.
- [ ] Música
- [ ] Opus estéreo · {(kbps > 0 ? kbps : Settings.MusicBitrateKbps)} kbps
- [ ] Câmera · {camera.Value.Resolution.Width} × {camera.Value.Resolution.Height} · {camera.Value.Fps} FPS

## `Pages/PrivateNetworkPage.Diagnostics.cs`

- [ ] Medindo… (leva alguns segundos)
- [ ] Medido às {_probe.At.ToLocalTime():HH:mm:ss}. Os endereços públicos aparecem mascarados.
- [ ] Não foi possível medir agora. Confira se o PC está conectado à internet e tente de novo.
- [ ] Próximas ações
- [ ] Detalhes avançados
- [ ] Copiar
- [ ] Exportar diagnóstico

## `Pages/PrivateNetworkPage.xaml`

- [ ] Rede privada
- [ ] Uma rede só de vocês, dentro do ScreenFlow, por convite. Sem VPN de terceiros e sem mexer na sua internet: só o tráfego da rede virtual passa pelo túnel cifrado.
- [ ] Serviço da rede privada
- [ ] Verificando…
- [ ] Criar o adaptador de rede virtual exige um serviço do Windows. A instalação pede permissão de administrador uma vez (o Windows mostra a tela do UAC) e fica em Arquivos de Programas. Só a sua conta do Windows consegue comandá-lo.
- [ ] Ativar a rede privada
- [ ] Desativar e remover o serviço
- [ ] Criar uma rede
- [ ] Este PC vira o anfitrião. Os convidados entram por um link de convite e só enxergam a rede virtual, não a sua rede de casa.
- [ ] Minha rede
- [ ] Pedir ao roteador para abrir a porta sozinho (PCP, NAT-PMP ou UPnP)
- [ ] Opcional. O ScreenFlow pede só a porta UDP dele, confirma com o roteador, renova e remove ao encerrar a rede. Não resolve CGNAT: se o WAN do roteador for 100.64.x.x, o mapeamento é desfeito e a tela diz isso.
- [ ] Servidor de sinalização para P2P (opcional)
- [ ] Ex.: wss://sinal.exemplo.com.br/v1
- [ ] Endereço wss:// de um servidor ScreenFlow Rendezvous que você ou alguém de confiança mantém (veja docs/REDE-PRIVADA.md). Ele só apresenta os dois PCs para furar o NAT (ICE) e entrega as credenciais temporárias do relay; não vê nem repassa os dados, e não consegue se passar por ninguém: os sinais são assinados. Vazio mantém o que já estava salvo; escreva nenhum para desligar.
- [ ] Endereço público do seu roteador (opcional)
- [ ] Só IPv4 público, como 203.0.113.20
- [ ] Usar o endereço visto de fora
- [ ] Use só se você já encaminhou a porta UDP no roteador (veja o guia abaixo). O endereço entra no convite como mais um caminho a tentar; o ScreenFlow não confirma que a porta está aberta e nunca abre o painel do modem nem pede a senha dele. Não vale endereço de rede interna nem de CGNAT.
- [ ] Criar a rede
- [ ] Entrar numa rede
- [ ] Cole o link de convite (screenflow://network/join/…) ou abra o link direto no navegador.
- [ ] Entrar
- [ ] Convites
- [ ] Cada convite é assinado, vence e pode ser revogado. O segredo do convite não fica guardado neste PC: só uma marca dele.
- [ ] Vale por 1 hora
- [ ] Vale por 24 horas
- [ ] Vale por 7 dias
- [ ] 1 uso
- [ ] 5 usos
- [ ] 20 usos
- [ ] Eu aprovo cada pessoa
- [ ] Criar convite
- [ ] Mande este link a quem vai entrar (aparece só agora):
- [ ] Copiar o link
- [ ] Quem está na rede
- [ ] Ninguém ainda.
- [ ] Diagnóstico da conexão
- [ ] Mede se o seu PC consegue receber conexões de fora (IPv6, IPv4 público, UPnP, tipo de NAT). Não abre nenhuma porta, não mexe no modem e nunca pede a senha dele. Cada conclusão mostra o grau de certeza.
- [ ] Testar a conexão
- [ ] Exportar diagnóstico
- [ ] Passo a passo para o seu modem
- [ ] Testar novamente

## `Pages/PrivateNetworkPage.xaml.cs`

- [ ] Chegou um convite. Ative a rede privada (se ainda não estiver ativa), confira quem enviou e clique em Entrar para aceitar.
- [ ] Exemplo montado para a captura de tela: não é uma medição desta conexão.
- [ ] Revogar
- [ ] Pode falar com os outros convidados (por padrão, só com o anfitrião)

## `Pages/SettingsPage.xaml`

- [ ] Salvar alterações
- [ ] Configurações
- [ ] Tudo já vem configurado para este PC: mude só o que quiser. Cada aba cuida de um assunto.
- [ ] Geral
- [ ] Transmissão
- [ ] Assistir
- [ ] Voz e sala
- [ ] Servidor
- [ ] Rede e diagnóstico
- [ ] Seu perfil
- [ ] Como você aparece na sala, na voz e para quem assiste.
- [ ] Seu nome
- [ ] Como quer ser chamado
- [ ] Aparece para todo mundo da rede no lugar do nome do PC. Vale quando você salvar.
- [ ] Escolher foto
- [ ] Tirar a foto
- [ ] Aparência e janela
- [ ] O tema, a cor e o que acontece ao fechar a janela.
- [ ] Tema
- [ ] Cor
- [ ] O tema e a cor valem na hora e só neste PC: cada pessoa escolhe os seus.
- [ ] Abrir o ScreenFlow junto com o Windows quando ligar o PC (ele começa escondido na bandeja, perto do relógio)
- [ ] Fechar (X) leva o ScreenFlow para a bandeja, perto do relógio (a transmissão, a voz e o chat continuam). Minimizar deixa na barra de tarefas
- [ ] Abrir o ScreenFlow de novo quando a transmissão acabar ou o player fechar (se ele estiver na bandeja)
- [ ] Abrir as transmissões numa janela separada. Desligado, elas aparecem dentro da chamada, no quadro de quem transmite (o botão do player também abre numa janela)
- [ ] Mostrar "AO VIVO" e as fotos de quem assiste, quase transparentes, por cima da tela que eu transmito (não aparece na transmissão)
- [ ] Detectar e configurar de novo
- [ ] Configuração automática
- [ ] Transmissão de tela
- [ ] Valores iniciais; dá para mudar na hora de transmitir.
- [ ] Resolução
- [ ] FPS
- [ ] Encoder
- [ ] Bitrate por pessoa (Mbps)
- [ ] Automático
- [ ] Correção de perdas (FEC)
- [ ] Qualidade adaptativa: baixa a bitrate, depois o FPS e por último a resolução quando a rede não aguenta
- [ ] Câmera, som e festa de música
- [ ] Qualidade da webcam e do áudio.
- [ ] Qualidade da câmera
- [ ] Som na tela e na câmera
- [ ] Som na festa de música
- [ ] O volume do seu PC não muda o som da transmissão: cada pessoa controla o próprio volume
- [ ] Abaixar ou tirar o som do Windows aqui só muda o que você ouve. Desligue se quiser que quem assiste ouça no mesmo volume que você.
- [ ] Separar o som por app: a voz da rede e os apps escolhidos ficam fora da transmissão
- [ ] Os apps são escolhidos no cartão Som do PC, na tela Transmissão. O som é Opus estéreo 48 kHz e, na festa de música, cada pacote vai duas vezes (cópia de segurança).
- [ ] Quem pode entrar
- [ ] Já vem liberado para quem está na sua rede do Radmin entrar direto.
- [ ] PIN padrão (opcional)
- [ ] Sem PIN
- [ ] Aprovar cada pessoa antes de mostrar a tela
- [ ] Desligado, quem está na sua rede entra sem precisar de permissão. Ligue se quiser aceitar uma pessoa de cada vez.
- [ ] Player
- [ ] Como as transmissões aparecem para você.
- [ ] Desenhar o vídeo direto na GPU (mais leve e com menos atraso)
- [ ] Mostrar as estatísticas no player (F3)
- [ ] Aparecer como player de mídia do Windows: no painel do volume, na tela de bloqueio e nas teclas de mídia
- [ ] Mostra a música da festa (ou a transmissão), com a capa, e responde aos botões de tocar, pausar e pular do teclado e do fone. Apps que mostram o que está tocando também veem o ScreenFlow. Vale na próxima vez que o player abrir.
- [ ] Atalhos do player
- [ ] Funcionam com a janela do player na frente.
- [ ] F11
- [ ] Tela cheia (Esc sai)
- [ ] Tirar e voltar o som
- [ ] Volume (só para você)
- [ ] Mostrar ou esconder a câmera
- [ ] F3
- [ ] Estatísticas da conexão
- [ ] Teclas de mídia: tocar, pausar e pular a música (quando quem transmite deixa)
- [ ] Voz da rede
- [ ] Microfone e som dos canais de voz da sala.
- [ ] Microfone
- [ ] Procurar microfones de novo
- [ ] Volume do microfone
- [ ] Sensibilidade do microfone
- [ ] A voz só vai pela rede quando passa desta marca.
- [ ] Testar microfone
- [ ] Fale normalmente: a barra precisa passar da marca para a sua voz ir. Se não passar, puxe a sensibilidade para a direita.
- [ ] Ouvir meu microfone
- [ ] Toca o seu microfone no fone, para você ouvir como a sua voz está saindo.
- [ ] Ajustar o volume do microfone sozinho (a sua voz chega no nível de uma chamada, sem estourar)
- [ ] Cancelar ruído do microfone (teclado, ventilador, barulho de fundo; usa um pouco de CPU)
- [ ] Igualar o volume de quem fala (quem chega baixo, ou numa versão antiga, sobe um pouco)
- [ ] O volume da voz de todo mundo fica no Mixer, ao lado. Para mudar o volume de uma pessoa só, clique com o botão direito nela na Sala da rede.
- [ ] Saída do som da voz
- [ ] Procurar saídas de som de novo
- [ ] Saída dos avisos (campainha, notificações, fim de chamada)
- [ ] Saída do som das transmissões
- [ ] São três saídas independentes: a voz da chamada num fone, os avisos na caixa e as transmissões onde você quiser. Se uma saída escolhida estiver desligada (fone desconectado), o som cai na padrão do Windows. A das transmissões vale na hora, mesmo para quem já está assistindo.
- [ ] Apertar para falar (a voz só vai enquanto a tecla está apertada, em qualquer app)
- [ ] Clique no botão e aperte a tecla (ou um botão lateral do mouse) que quer usar. Esc cancela.
- [ ] Sons ao entrar, sair e desligar o microfone (como no Discord)
- [ ] Som quando chega mensagem no chat ou numa conversa privada
- [ ] Figurinhas
- [ ] Como as figurinhas aparecem no chat e o limite das que você cria.
- [ ] Animar as figurinhas no chat (desligado: anima só com o mouse em cima ou com o som tocando)
- [ ] Tocar sozinho o som das figurinhas que chegam (desligado: só quando você aperta o play)
- [ ] Tamanho máximo de cada figurinha
- [ ] Duração máxima da animação
- [ ] Duração máxima do som
- [ ] Os limites valem para as figurinhas que você cria: para caber, o criador diminui o tamanho, os quadros por segundo ou a qualidade. As que chegam abrem como vieram (até 512 px). As figurinhas e os pacotes ficam na pasta de dados do ScreenFlow, em figurinhas.
- [ ] Mixer
- [ ] Três volumes separados, só do ScreenFlow: um não muda os outros e o volume do Windows fica como está. Vale na hora.
- [ ] Guardar o chat no Google Drive
- [ ] As conversas ficam numa pasta que o Google Drive manda para a nuvem.
- [ ] Guardar as conversas da sala (todos os canais, com as imagens)
- [ ] Desligado.
- [ ] Escolher outra pasta
- [ ] Voltar para o Google Drive
- [ ] Abrir a pasta
- [ ] Fica uma pasta ScreenFlow Chat com um arquivo de texto por canal e por dia, mais as imagens. Precisa do Google Drive para computador instalado e conectado; sem ele, escolha qualquer pasta. Quando o ScreenFlow abre, as últimas conversas voltam da pasta. Liga e desliga na hora.
- [ ] Sala privada
- [ ] Só quem tem o convite vê e ouve a sala. Presença, chat, voz e imagens vão cifrados de ponta a ponta.
- [ ] Sala aberta: todo mundo da rede do Radmin vê a sala.
- [ ] Só participa quem eu aprovar (mesmo com o convite)
- [ ] Criar sala privada
- [ ] Recebeu um convite?
- [ ] Entrar
- [ ] Cole aqui o código SF1-… que você recebeu
- [ ] Convite
- [ ] Copiar
- [ ] Pedindo para entrar
- [ ] Na sala agora
- [ ] Trocar a chave
- [ ] Todo mundo que está na sala agora recebe a chave nova; o convite antigo deixa de valer.
- [ ] Sair da sala privada
- [ ] Pessoas bloqueadas
- [ ] A sala privada não muda quem assiste às transmissões (isso continua pelo PIN e pela aprovação em Transmissão). Quem tem o convite consegue ler a sala até ser removido: Remover troca a chave para todo mundo que está na sala, e quem estiver offline nessa hora precisa de um convite novo. Quem está na 1.3 ou mais antiga não entra em sala privada.
- [ ] Servidor ScreenFlow
- [ ] Em vez de cada PC falar com cada um, todo mundo entra num PC servidor: o chat, a voz e as transmissões passam por ele.
- [ ] Sem servidor
- [ ] Como sempre: a sala e as transmissões vão direto de um PC para o outro, pelo Radmin VPN ou pelo Tailscale.
- [ ] Entrar num servidor
- [ ] O chat, a voz e as transmissões passam pelo PC servidor. Quem transmite manda uma cópia só, e quem assiste recebe do servidor.
- [ ] Este PC é o servidor
- [ ] O servidor roda dentro do ScreenFlow, neste PC (ele precisa ficar ligado). Os outros entram com o endereço deste PC no Tailscale ou no Radmin VPN.
- [ ] Endereço do servidor
- [ ] 100.64.1.2, 26.1.2.3 ou o nome do PC no Tailscale
- [ ] O IP do PC servidor no Tailscale (100.x) ou no Radmin VPN (26.x), ou o nome dele no Tailscale. Se o servidor usa outra porta, coloque depois de dois pontos (100.64.1.2:47810).
- [ ] Senha do servidor
- [ ] Deixe vazio se o servidor não tem senha.
- [ ] Nome do servidor
- [ ] Senha do servidor (opcional)
- [ ] Sem senha
- [ ] Com senha, só entra quem souber. Pelo servidor, a senha dele vale no lugar do PIN e da aprovação de quem transmite.
- [ ] Quando eu transmitir, mandar também pelo servidor (uma cópia só, e quem está nele assiste por lá)
- [ ] Vale quando você salvar.
- [ ] Procurar o servidor de novo
- [ ] Como está
- [ ] O servidor em uso e as redes deste PC.
- [ ] Sem servidor.
- [ ] Redes deste PC
- [ ] Copiar o endereço
- [ ] Tailscale
- [ ] Junta os PCs numa rede só, até pela internet, sem abrir portas no roteador. Cada pessoa entra na própria conta.
- [ ] Instalar o Tailscale
- [ ] Abrir o Tailscale
- [ ] Guia do servidor
- [ ] Como montar um PC servidor (Linux ou Windows) com o programa do servidor
- [ ] Radmin VPN
- [ ] A reserva: o chat e as transmissões vão pelo Tailscale e só usam o Radmin VPN quando o Tailscale não está ligado.
- [ ] Instalar o Radmin VPN
- [ ] Cancelar
- [ ] Rede e firewall
- [ ] Portas usadas pelo ScreenFlow na rede (Radmin VPN ou Tailscale).
- [ ] Rede da call e da transmissão
- [ ] Mídia (UDP)
- [ ] Controle (TCP)
- [ ] Descoberta (UDP)
- [ ] Os arquivos do chat vão direto de um PC para o outro por esta porta.
- [ ] Arquivos (TCP)
- [ ] Seu upload (Mbps)
- [ ] Desconhecido
- [ ] Medido pelo botão 'Testar banda' na Transmissão. Usado para dividir a qualidade entre quem assiste.
- [ ] Máximo de pessoas
- [ ] Liberar portas
- [ ] Conferindo o firewall…
- [ ] Detectar o hardware de novo
- [ ] Copiar o diagnóstico
- [ ] Abrir a pasta de logs
- [ ] Diagnóstico
- [ ] Mande isto se algo não funcionar.

## `Pages/SettingsPage.xaml.cs`

- [ ] Nenhuma rede ligada foi encontrada agora. Ligue o Radmin VPN ou o Tailscale (ou conecte na rede local).
- [ ] Salvo às {DateTime.Now:HH:mm}
- [ ] Este PC é o servidor \
- [ ] Servidor \
- [ ] Escolha a sua foto
- [ ] Detectando GPU, codecs, monitor e rede…
- [ ] Pronto: {result.Resolution.Label} a {result.Fps} FPS em {Quality.CodecLabel(result.Codec)} ({result.Encoder}), cerca de {result.BitrateKbps / 1000.0:0} Mbps por pessoa.
- [ ] Não foi possível configurar automaticamente: {exception.Message}
- [ ] Parar o teste
- [ ] Ouvindo o microfone… fale normalmente.
- [ ] Testar microfone
- [ ] Fale normalmente: a barra precisa passar da marca para a sua voz ir. Se não passar, puxe a sensibilidade para a direita.
- [ ] Parar de ouvir
- [ ] Você está se ouvindo. Use fone de ouvido: na caixa de som o microfone capta o próprio som e começa a apitar.
- [ ] Ouvir meu microfone
- [ ] Toca o seu microfone no fone, para você ouvir como a sua voz está saindo.
- [ ] Passando da marca: é assim que a sua voz vai para os outros.
- [ ] Desligado. As conversas ficam só enquanto o ScreenFlow está aberto.
- [ ] Servidor do Kayky
- [ ] senha da casa
- [ ] Escolha a pasta em que o chat vai ficar guardado
- [ ] Carregando…
- [ ] Falha ao gerar o diagnóstico: {exception.Message}

## `Pages/TransmitPage.xaml`

- [ ] Parado
- [ ] Iniciar transmissão
- [ ] Trocar entre tela, câmera e festa de música sem derrubar quem assiste: cada um segue sozinho para a nova
- [ ] Trocar
- [ ] Encerrar
- [ ] Transmissão
- [ ] Escolha o que compartilhar e clique em Iniciar.
- [ ] Tela
- [ ] Monitor ou janela, até 4K a 165 FPS, com o som do PC.
- [ ] Câmera
- [ ] Webcam ou placa de captura. Só liga quando alguém entra.
- [ ] Festa de música
- [ ] Só o som do PC, em qualidade de música, sem vídeo.
- [ ] Monitor ou janela
- [ ] Atualizar a lista
- [ ] Resolução
- [ ] FPS
- [ ] O que aparece para quem assiste
- [ ] Tela inteira, com o cursor.
- [ ] Escolher uma parte
- [ ] Arraste por cima da tela para mandar só aquele pedaço. Dá para mudar durante a transmissão.
- [ ] Tapar uma área
- [ ] A área escolhida fica preta para quem assiste (senhas, mensagens, a barra de abas).
- [ ] Mostrar tudo de novo
- [ ] Mostrar o cursor do mouse
- [ ] Tapar as notificações do Windows
- [ ] O canto de baixo à direita, onde aparecem as notificações, fica preto para quem assiste.
- [ ] Mandar a câmera junto
- [ ] Quem assiste vê a sua webcam num quadrinho no canto da tela.
- [ ] Câmera que vai junto
- [ ] Procurar câmeras de novo
- [ ] Fundo da câmera
- [ ] Escolher a imagem do fundo
- [ ] O recorte da pessoa é feito neste PC, sem mandar nada para a internet. Usa um pouco de CPU.
- [ ] Qualidade
- [ ] O que toca na festa
- [ ] Procurar os apps de novo
- [ ] Escolha o app da música para ninguém ouvir notificações, jogos e o resto do PC. Dá para trocar com a festa no ar.
- [ ] Qualidade do som
- [ ] Toca tudo o que sai no som do PC (Spotify, YouTube, jogos). Opus estéreo 48 kHz, com cópia de cada pacote no seguinte: se um se perder na rede, ninguém percebe.
- [ ] Qualidade fixa (não baixa sozinha quando a rede aperta)
- [ ] Fica sempre na resolução e no FPS escolhidos. Dá para trocar a qualidade a qualquer momento, até durante a transmissão.
- [ ] Compartilhar o som do PC
- [ ] Quem pode entrar
- [ ] Seu IP do Radmin
- [ ] Copiar o IP
- [ ] Passe este IP para quem vai assistir.
- [ ] O Radmin VPN não está conectado. Instale, entre na mesma rede que os outros e tente de novo.
- [ ] Instalar o Radmin VPN
- [ ] Tentar de novo
- [ ] Rede usada
- [ ] Transmitir também pelo servidor
- [ ] Uma cópia só da tela vai para o servidor, e ele manda para cada pessoa que assiste por lá. Economiza o seu upload.
- [ ] Quem pode assistir
- [ ] Aprovar cada pessoa antes de entrar
- [ ] PIN (opcional)
- [ ] Sem PIN
- [ ] Deixe vazio para não pedir PIN. Mínimo de 4 caracteres.
- [ ] Qualquer pessoa na mesma rede (Radmin VPN ou Tailscale) alcança o seu IP. Use PIN ou aprovação para controlar quem entra.
- [ ] Quem assiste pode mexer nos controles
- [ ] Pelo player, quem assiste troca a qualidade, pausa e pula a música ou o vídeo e tira apps do som. Vale para todo mundo.
- [ ] Pelo player: trocar a qualidade, pausar e pular a música ou o vídeo e tirar apps do som. Vale para todo mundo e dá para desligar com a transmissão no ar.
- [ ] Assistindo
- [ ] Vídeo
- [ ] Upload total
- [ ] Os números aparecem quando alguém entra.
- [ ] Escolha qual app controlar (só ele vai para quem assiste)
- [ ] Tocando agora
- [ ] Arraste para ir a outro ponto (vale para todo mundo)
- [ ] Voltar
- [ ] Voltar 10 segundos
- [ ] Pausar
- [ ] Avançar 10 segundos
- [ ] Pular
- [ ] Sem som
- [ ] Som do PC
- [ ] O visualizador mexe quando a transmissão começa.
- [ ] Escolher apps
- [ ] Fica fora da transmissão
- [ ] Tirar o som de apps
- [ ] Marque os apps que quem assiste não deve ouvir. A voz da rede e os sons do ScreenFlow já ficam de fora.
- [ ] Procurando os apps abertos…
- [ ] Pronto
- [ ] Vale na hora, até no meio da transmissão.
- [ ] Pedindo para entrar
- [ ] Recusar
- [ ] Aceitar
- [ ] Controle remoto
- [ ] Deixe alguém controlar o seu PC (mouse, teclado e controle de jogo). Só você liga e corta.
- [ ] Quem está assistindo
- [ ] Ninguém ainda. Quem estiver na sua rede (Radmin VPN ou Tailscale) vê você na tela Assistir, ou entra digitando o seu IP.
- [ ] Remover da transmissão

## `Pages/TransmitPage.xaml.cs`

- [ ] Escolha a imagem do fundo da câmera
- [ ] Cerca de {music * 2} kbps por pessoa (o dobro do Opus por causa da cópia de segurança). Cabe muita gente: 20 pessoas usam uns {music * 2 * 20 / 1000.0:0.#} Mbps de upload.
- [ ] Cerca de {kbps / 1000.0:0.#} Mbps por pessoa em {Quality.CodecLabel(codec)}. A câmera usa o formato mais próximo que ela suportar.
- [ ] Seu IP
- [ ] Nenhuma rede ativa encontrada.
- [ ] Os números aparecem quando alguém entra.
- [ ] Sem som
- [ ] Procurando os apps abertos…
- [ ] Nenhum app com janela ou som aberto agora. Abra o app e clique em atualizar.
- [ ] Agora vai o som do PC {_session!.AudioSeparation}.
- [ ] Nada: separar o som por app está desligado nas Configurações, então vai todo o som do PC, até a voz da rede.
- [ ] Transmitindo tela, câmera e áudio em {DemoData.Radmin.Address}. Quem quiser assistir só precisa digitar esse IP.
- [ ] HEVC · hevc_nvenc · Windows.Graphics.Capture · alvo 1440p 165 FPS 40 Mbps · rede estável · vídeo e upload em Mbps
- [ ] Alto-falantes (Realtek) · Opus 160 kbps · sem Spotify, Discord e a voz da rede
- [ ] Tocando
- [ ] Agora vai o som do PC sem Spotify, Discord e a voz da rede.
- [ ] 3 pessoas
- [ ] Aparece em Assistir para quem está na mesma rede (Radmin VPN, Tailscale) ou nos seus servidores.

## `Pages/UpdatesPage.xaml`

- [x] Atualizações
- [x] O ScreenFlow se atualiza sozinho: baixa o instalador oficial do GitHub, confere o arquivo e reabre na versão nova.
- [x] Procurar agora
- [x] Atualizar agora
- [x] ScreenFlow
- [x] Você está na versão mais recente.
- [x] Baixando o instalador…
- [x] Cancelar
- [x] Para o download. Nada é instalado.
- [x] Nova
- [x] Novidades desta versão
- [x] Pular esta versão
- [x] Avisos
- [x] Procurar sozinho (ao abrir e a cada 6 horas) e avisar no sininho
- [x] Nunca
- [x] Última verificação
- [x] Versão instalada
- [x] Como funciona
- [x] Ao atualizar, uma transmissão ou player aberto é encerrado, o instalador roda sem perguntar nada e o ScreenFlow abre de novo na versão nova. As suas configurações ficam como estão.
- [x] Ver todas as versões no GitHub

## `Pages/UpdatesPage.xaml.cs`

- [x] ScreenFlow {current}
- [x] Novidades da versão {release.Version.ToString(3)}
- [x] Novidades da versão {current}

## `Pages/WatchPage.xaml`

- [ ] Assistir
- [ ] Entre na transmissão de alguém da sua rede (Radmin VPN ou Tailscale) ou do servidor ScreenFlow. Tela, câmera ou festa de música: o player se ajusta sozinho.
- [ ] Conectar pelo endereço
- [ ] Peça o IP para quem está transmitindo (começa com 26 no Radmin VPN e com 100 no Tailscale) ou use o nome do PC no Tailscale.
- [ ] IP ou nome de quem transmite
- [ ] Conectar
- [ ] 26.x.x.x ou 100.x.x.x
- [ ] Cancelar
- [ ] Recentes
- [ ] Ao vivo
- [ ] Assistindo
- [ ] FPS
- [ ] Mbps
- [ ] Ping
- [ ] Abrir o player
- [ ] Sair
- [ ] Organizar em grade
- [ ] Põe as transmissões abertas lado a lado na tela
- [ ] Sair de todas
- [ ] Várias transmissões abertas: só uma toca o som por vez, a que você clicou por último. Clique em Assistir em outra transmissão para colocá-la na grade.
- [ ] Como entrar
- [ ] Mesma rede do Radmin VPN
- [ ] Você e quem transmite precisam estar na mesma rede dentro do Radmin.
- [ ] Clique na transmissão ou digite o IP
- [ ] Quem está ao vivo aparece logo abaixo, em Na sua rede.
- [ ] Aproveite
- [ ] F ou duplo clique para tela cheia, M para mudo e Esc para sair da tela cheia.
- [ ] Procurando…
- [ ] Na sua rede
- [ ] Ninguém transmitindo agora
- [ ] Quando alguém da sua rede (ou do servidor) começar uma transmissão, ela aparece aqui sozinha. Se não aparecer, conecte pelo endereço acima.

## `Pages/WatchPage.xaml.cs`

- [ ] Conectar em {host}
- [ ] Buffer
- [ ] Áudio
- [ ] FPS
- [ ] Mbps

## `Services/DirectService.cs`

- [ ] Online em Amigos do CS
- [ ] Online na sala da rede
- [ ] Offline · a mensagem vai quando ela aparecer

## `Services/FileService.cs`

- [ ] Salvar \

## `Services/Notifications.cs`

- [ ] Chamada perdida de {name}

## `Services/RoomServer.cs`

- [ ] Bruno está baixando · 62%

## `Services/Screenshots.cs`

- [ ] Outra imagem deste canal
- [ ] Mais uma imagem deste canal
- [ ] Minecraft

## `Services/SelfTest.PrivateNetworkService.cs`

- [ ] Autoteste do serviço

## `Services/SelfTest.cs`

- [ ] Só no servidor da rede-autoteste
- [ ] Só na sala da rede

## `Windows/CallWindow.cs`

- [ ] 🔒 Sinais e áudio cifrados. Só quem foi convidado ouve.
- [ ] Remover
- [ ] Tirar {person.Name} da sala (o segredo da sala muda)
- [ ] Nenhum amigo online para convidar agora

## `Windows/ChatImageViewerWindow.xaml`

- [ ] Imagem do chat
- [ ] Fechar (Esc)
- [ ] Imagem indisponível
- [ ] Ela pode ter sido removida do histórico guardado.
- [ ] Imagem anterior (←)
- [ ] Próxima imagem (→)
- [ ] Diminuir zoom
- [ ] Aumentar zoom
- [ ] Ajustar
- [ ] Ajustar à janela
- [ ] Copiar
- [ ] Copiar imagem (Ctrl+C)
- [ ] Salvar
- [ ] Salvar imagem (Ctrl+S)

## `Windows/ChatImageViewerWindow.xaml.cs`

- [ ] Salvar a imagem

## `Windows/ChatVideoWindow.cs`

- [ ] Abrindo o vídeo…
- [ ] O Windows não tocou este vídeo (formato sem suporte neste PC). Use \
- [ ] Velocidade
- [ ] Volume do vídeo
- [ ] Só tem som neste arquivo.

## `Windows/Dialogs.cs`

- [ ] ScreenFlow
- [ ] Por {AdminPollRow.FormatDuration(span)}
- [ ] Quem pode votar vê a pergunta por 1 minuto. O voto do dono vale 2 pontos e o dos outros 1. Passa com mais da metade dos pontos de quem pode votar; num empate vale o lado do dono.
- [ ] O nome novo do servidor

## `Windows/DiscoverServersWindow.cs`

- [ ] Nenhum servidor público por aqui ainda. A lista se atualiza sozinha a cada poucos segundos.
- [ ] Pedido enviado. Aguarde a resposta do dono (alguns segundos).

## `Windows/EmbedPlayerWindow.cs`

- [ ] Abrir no navegador

## `Windows/GoLiveDialog.cs`

- [ ] Telas
- [ ] Janelas
- [ ] Nenhuma janela aberta para transmitir.
- [ ] Escolha só o app da música para notificações, jogos e o resto do PC ficarem de fora. Dá para trocar com a festa no ar.
- [ ] Escolha uma tela ou uma janela.

## `Windows/LiveOverlayWindow.cs`

- [ ] AO VIVO

## `Windows/PlayerView.xaml`

- [ ] Festa de música · ao vivo
- [ ] Festa de música
- [ ] O som que toca no PC de quem transmite chega aqui em qualidade de música. Ajuste o volume na barra de baixo.
- [ ] Tocando agora
- [ ] Voltar (vale para todo mundo)
- [ ] Pausar (vale para todo mundo)
- [ ] Pular (vale para todo mundo)
- [ ] Voltar 10 segundos (vale para todo mundo)
- [ ] Arraste para ir a outro ponto (vale para todo mundo)
- [ ] Avançar 10 segundos (vale para todo mundo)
- [ ] Qualidade
- [ ] Atraso do som
- [ ] Ping
- [ ] Pacotes salvos
- [ ] Câmera de quem está transmitindo. Arraste para onde quiser, puxe o canto de baixo (ou use a rodinha do mouse) para mudar o tamanho, clique duas vezes para trocar de canto; C esconde e mostra.
- [ ] Câmera
- [ ] Puxe para mudar o tamanho
- [ ] Conectando…
- [ ] Fechar o player
- [ ] AO VIVO
- [ ] ESTATÍSTICAS
- [ ] Voltar 10 segundos (←, vale para todo mundo)
- [ ] Avançar 10 segundos (→, vale para todo mundo)
- [ ] Ao vivo
- [ ] Volume do app que está tocando no PC de quem transmite (vale para todo mundo)
- [ ] Mudo (M)
- [ ] Trocar a qualidade da transmissão (vale para todo mundo)
- [ ] Tirar apps do som da transmissão
- [ ] Qualidade da transmissão
- [ ] Muda para todo mundo que está assistindo. Na qualidade automática, ela ainda baixa sozinha quando a rede aperta.
- [ ] Resolução
- [ ] FPS
- [ ] Qualidade fixa (não baixa sozinha)
- [ ] Aplicar
- [ ] Tirar apps do som
- [ ] Marque o que ninguém deve ouvir. Muda o som para todo mundo que está assistindo.
- [ ] Nenhum app com som no PC de quem transmite agora.
- [ ] Pedir para controlar o PC de quem transmite (só ele pode liberar)
- [ ] Mostrar ou esconder a câmera (C)
- [ ] Estatísticas (F3)
- [ ] Tela cheia (F ou duplo clique)
- [ ] Abrir numa janela separada
- [ ] Sair da transmissão

## `Windows/PlayerView.xaml.cs`

- [ ] Câmera · {Session.HostName}
- [ ] Modo          festa de música (só áudio)\n
- [ ] FPS           {s.Fps,6:0}\n
- [ ] Espere {Math.Ceiling((AskInterval - sinceAsk).TotalSeconds):0} s para pedir de novo
- [ ] Não deu para mandar o pedido. Tente de novo.
- [ ] Escolha a resolução e o FPS.
- [ ] Trocando…
- [ ] Não deu para pedir agora. A conexão caiu?
- [ ] Ana Lu
- [ ] Câmera · Ana Lu
- [ ] Festa da Mari
- [ ] Liberado: mouse, teclado. Clique no botão para controlar

## `Windows/PresenceWindows.cs`

- [ ] Limpar o status
- [ ] Mensagem
- [ ] Assistir
- [ ] Fechar
- [ ] Clique e aperte a combinação. Backspace apaga.
- [ ] Use Ctrl, Alt, Shift ou Win com uma tecla

## `Windows/RemoteControlDialog.cs`

- [ ] Por quanto tempo vale a liberação
- [ ] Libera exatamente o que está marcado.
- [ ] Recusar
- [ ] Recusa o pedido. A pessoa fica sabendo e só pode pedir de novo daqui a {RemoteControlRequests.DenyCooldown.TotalSeconds:0} segundos.
- [ ] Pedido de {viewer.Name} recusado.
- [ ] Cortar
- [ ] Corta mouse, teclado e o controle de jogo desta pessoa.
- [ ] Registro
- [ ] Marque o que esta pessoa pode usar (mouse, teclado e controle de jogo, cada um à parte) e clique em Liberar: nada vem marcado e nada liga sozinho.
- [ ] Instalar o driver do controle virtual
- [ ] Cortar tudo agora
- [ ] Tecla de pânico: todo o controle foi cortado, até o controle de jogo. Nada volta sozinho: libere de novo quem você quiser.
- [ ] Nada marcado: o controle desta pessoa foi cortado.
- [ ] Baixando o driver…
- [ ] Instalando o driver (aceite o pedido de permissão do Windows)…
- [ ] Você recusou a permissão do Windows: o controle virtual não foi instalado.
- [ ] Não deu para instalar o driver: {exception.Message}

## `Windows/ServerDialogs.cs`

- [ ] Abrindo…
- [ ] Salvando…

## `Windows/ServerRolesWindow.cs`

- [ ] Virar o dono deste servidor
- [ ] Aceitar o outro dono
- [ ] Manter o atual
- [ ] Escolher a foto…
- [ ] Tirar a foto
- [ ] Escolha a foto do servidor
- [ ] Salvar para todos
- [ ] Mostrar este servidor para quem está na mesma rede
- [ ] Novo cargo
- [ ] Salvar o cargo
- [ ] Apagar o cargo
- [ ] Aceitar a chave nova
- [ ] Apagar
- [ ] Escolher a imagem e mandar…
- [ ] Escolha a imagem do emoji

## `Windows/StickerEditorWindow.xaml`

- [ ] Criar figurinha
- [ ] De uma imagem, GIF, WebP ou vídeo. Recorte, escolha o tamanho, ponha um som se quiser e veja como fica antes de guardar.
- [ ] Escolha uma imagem, GIF, WebP ou vídeo
- [ ] PNG e WebP com fundo transparente continuam transparentes. Do vídeo e das animações você escolhe o trecho.
- [ ] Escolher arquivo…
- [ ] Abrindo…
- [ ] Arraste o quadro para mover, pelos cantos para mudar o tamanho, ou fora dele para desenhar outro.
- [ ] Como vai ficar
- [ ] Escolha um arquivo para começar.
- [ ] ARQUIVO
- [ ] Trocar…
- [ ] Nenhum arquivo
- [ ] RECORTE E TAMANHO
- [ ] Recorte quadrado (o mais comum nas figurinhas)
- [ ] Imagem inteira
- [ ] Usa a imagem toda, sem recortar.
- [ ] Centralizar
- [ ] O maior quadrado no meio da imagem.
- [ ] Tamanho (o maior lado)
- [ ] Tirar o fundo de cor lisa
- [ ] Funciona com fundo de uma cor só (branco, tela verde): tudo o que tem a cor da borda e encosta nela fica transparente. Fundo de foto não sai.
- [ ] Quanto tirar
- [ ] ANIMAÇÃO
- [ ] Começa em
- [ ] Duração
- [ ] Quadros por segundo
- [ ] Repetir
- [ ] Sempre
- [ ] 1 vez
- [ ] 2 vezes
- [ ] 3 vezes
- [ ] SOM (OPCIONAL)
- [ ] Escolher som…
- [ ] MP3, M4A, WAV, OGG ou o som de um vídeo
- [ ] Usar o som do vídeo
- [ ] Tirar o som
- [ ] Sem som. Com som, a figurinha mostra um botão para tocar (e só toca sozinha para quem ligar isso nas Configurações).
- [ ] O som começa em
- [ ] Duração do som
- [ ] Esperar antes de tocar (para ficar junto da animação)
- [ ] NOME E PACOTE
- [ ] Nome da figurinha (para procurar depois)
- [ ] Etiquetas, separadas por vírgula (opcional)
- [ ] Cancelar
- [ ] Guardar
- [ ] Guardar e mandar

## `Windows/StickerEditorWindow.xaml.cs`

- [ ] Até {limits.MaxKb} KB · animação de até {limits.MaxSeconds} s · som de até {limits.MaxAudioSeconds} s (Configurações › Voz e sala)
- [ ] Escolha a imagem, o GIF, o WebP ou o vídeo
- [ ] Abrindo {Path.GetFileName(path)}…
- [ ] Escolha o som da figurinha
- [ ] Sem som. Com som, a figurinha mostra um botão para tocar (e só toca sozinha para quem ligar isso nas Configurações).
- [ ] Montando a figurinha…
- [ ] bola quicando
- [ ] jogo, bola

## `Windows/VoiceMemberMenu.cs`

- [ ] Volume só para você: os outros continuam ouvindo normal.
- [ ] 0% (silenciado) até 200%
