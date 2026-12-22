# Controle remoto do PC (1.6.0)

Quem transmite pode deixar uma pessoa que assiste mexer no PC dele: mouse, teclado e um controle de jogo virtual
(ex.: os dois jogam o mesmo jogo, cada um com o seu controle).

## Revisão de segurança (depois da 1.7.8)
- **Nada liga sozinho, nem o controle de jogo.** O "controle de jogo sempre ligado" da 1.7.5 saiu: mouse, teclado e
  controle de jogo são aprovados um a um por quem transmite. A janela **Controle remoto** abre com nada marcado; **Liberar**
  dá exatamente o que foi marcado (`RemoteControlHost.Grant` não junta mais o controle de jogo). O botão "Religar o controle
  de jogo de quem assiste" saiu: depois do pânico, nada volta sozinho.
- **O pedido diz o que a pessoa quer** (`ControlRequestMessage.Scope`, campo opcional; apps antigos mandam só
  `wantsGamepad` e valem como mouse + teclado, mais o controle de jogo se pedido). A janela mostra o pedido, a hora, o IP e se
  a identidade foi conferida, mas não marca nada por causa dele.
- **Recusar**: a pessoa recebe a nota `denied` (apps antigos só veem que nada mudou) e não pode pedir de novo por 5 s (1.8.3; antes 60 s)
  (pelo id e pelo nome). Pedidos sem resposta somem em 2 min. Pedidos repetidos, ou de quem reconectou com o mesmo nome,
  não geram aviso novo dentro de 2 min (`RemoteControlRequests`).
- **Prazo opcional** na liberação (5 min a 1 h), conferido no relógio de 1 s; quando vence, tudo da pessoa é cortado e ela
  fica sabendo.
- **Registro** na memória (hora, quem, escopos, ação: pediu, liberado, cortado, recusado, expirou, cortar tudo), na janela
  e no Log.
- `RemoteControlService.RequestArrived` passa um `RemoteControlRequest` e dispara mesmo com a janela aberta (quem assina
  decide se mostra); `Pending` e `Approve(viewerId, escopos)` ficam disponíveis para a central de notificações.

## O que mudou na 1.7.5
> **Substituído na 1.8.0:** o controle de jogo deixou de ser liberado sozinho; agora ele é aprovado à parte, como mouse e
> teclado (veja acima). O texto abaixo descreve só a 1.7.5.

- **Controle de jogo sempre ligado** (até a 1.7.8): quem assiste (direto, com cargo que deixa pedir controle remoto) não precisa pedir. O
  player liga sozinho a captura só do controle (XInput) quando há um controle plugado e o player está na frente; o
  controle virtual só nasce no PC do host quando a pessoa mexe no dela. **Mouse e teclado continuam só com o "sim" de quem
  transmite.** O botão **Cortar** de uma pessoa tira tudo dela, até o controle de jogo (volta com **Liberar**). **Cortar tudo
  agora** e Ctrl+Alt+F12 cortam até o controle de jogo de todo mundo, e ele fica desligado até quem transmite apertar
  **Religar o controle de jogo de quem assiste** (quem entra depois também fica sem). Quem perde o cargo, sai ou vê a
  própria tela fica sem nada.
- **Limites do controle de jogo sem pedir** (revisão de segurança): o botão Xbox (Guide) não passa sem o "sim" de quem
  transmite (ele abre a Xbox Game Bar e o Steam Big Picture, que com o controle chegam a abrir programas e mexer no mouse);
  no máximo 4 controles virtuais juntos (o XInput só enxerga 4) e um novo por segundo (cada um é um dispositivo no Windows).
- **Botão preso**: quem segura um botão do mouse e fica 10 s sem mandar nada perde a vez quando outra pessoa clica (o botão
  dele é solto no host). Ao cortar alguém, todos os botões que ele segurava são soltos (antes só o primeiro).
- O nome de quem assiste é limpo ao entrar (sem caracteres de controle nem marcas invisíveis, até 40 letras): ele aparece
  por cima da tela de quem transmite, na seta.
- **Uma seta por pessoa**: o ponteiro real do host não é mais usado para mostrar o mouse de quem controla. Cada pessoa
  ganha uma seta própria (cor sorteada, sem repetir, e o nome do lado), desenhada por cima da tela (`RemotePointerOverlay`,
  janelinha que não pega clique nem foco). Ela fica na tela, então aparece também na transmissão **do monitor**
  (em transmissão de uma janela só, quem assiste não vê as setas dos outros).
- **Como o clique chega ao Windows**: o Windows só tem um ponteiro, então o clique de uma seta leva o ponteiro real até ela,
  clica e devolve o ponteiro onde o host o deixou (`RemoteControlHost`). Só uma pessoa segura um botão por vez (quem
  segura também arrasta o ponteiro real); enquanto isso, os cliques e a rolagem das outras esperam e são descartados.
  (1.7.6) O ponteiro de quem transmite não fica mais preso na seta: um relógio de 1 s solta o botão de quem some por 10 s
  ou segura por mais de 30 s (mesmo mexendo o mouse) e devolve o ponteiro; e no fim do clique o ponteiro só volta ao lugar
  de antes se o host não tiver mexido o próprio mouse no meio.
- **Religar o controle de jogo de uma pessoa ao liberar o acesso** (1.7.7): cada cartão da janela do controle remoto tem a caixa
  "Controle de jogo" junto de Mouse e Teclado. Marcada e com **Liberar**, o controle de jogo daquela pessoa volta, mesmo depois
  do botão **Cortar** ou da tecla de pânico, sem religar o de todo mundo (isso continua sendo o botão "Religar o controle de jogo
  de quem assiste"). Desmarcada, só o controle de jogo dela fica desligado (mouse e teclado seguem). Vale o mesmo cargo
  ("Pedir controle remoto") e o mesmo limite de 4 controles virtuais; o botão Xbox continua bloqueado sem mouse e teclado liberados.
- **Ver a própria tela não controla** (1.7.6): quem transmite e abre "Ver a minha tela" não pede nem recebe controle (o
  clique cairia no próprio vídeo, que mostra a própria tela, num espelho dentro do espelho). O botão não aparece e o host
  ignora pedido e entrada vindos da própria tela.
  Sem seta (ainda não mexeu o mouse) ou sem área transmitida, o clique não vale. Soltar sempre vale.

## Regras de segurança
- Mouse, teclado e controle de jogo não vêm ligados. Só quem transmite libera, na janela **Controle remoto** (botão no cartão
  "Quem está assistindo"), escolhendo a pessoa e o que vale (mouse, teclado, controle de jogo). Quem assiste só pode *pedir*.
- Corta na hora: botão **Cortar**/**Cortar tudo agora** ou a tecla de pânico global **Ctrl+Alt+F12** (vale com jogo em
  tela cheia). Cortar solta tudo que estava pressionado. O controle também cai quando a pessoa sai ou a transmissão acaba.
- Os eventos vão **selados** (AES-GCM, chave HKDF derivada da chave da sessão, número crescente: sem repetição nem
  adulteração) no canal de controle. Só passam pela `RemoteInputGate`: respeita o que foi liberado, limite de ritmo,
  bloqueia teclas Windows/suspender, ignora soltar tecla que não foi pressionada.
- Só conexões diretas (Radmin/Tailscale/LAN). Por servidor ScreenFlow o controle não existe (a chave da sessão é outra).
- O código virtual da tecla vira código de varredura no host; o número que veio da rede nunca é usado como veio.
- Não alcança janelas de administrador, UAC nem a tela de bloqueio (limite do Windows para apps comuns).
- **O mouse fica preso no que está sendo transmitido**: a posição sobre o vídeo vira a posição no monitor, na janela ou
  no recorte transmitido (`RemoteInputArea`, `SendInput` com `MOUSEEVENTF_VIRTUALDESK`). Antes ela caía no monitor
  principal: transmitindo o segundo monitor ou uma janela, o clique ia parar num lugar que quem controla não via. Com a
  janela minimizada (ou na câmera/festa), mouse e cliques não valem; o teclado vai para a janela em foco, como sempre.
- O cargo é conferido a cada pacote: quem é expulso ou perde "Pedir controle remoto" perde o controle na hora (as teclas
  presas são soltas). Quem é expulso também sai da transmissão só para membros.
- A janela **Controle remoto** mostra o IP de cada pessoa e se a identidade foi conferida (transmissão só para membros).
  Fora disso, o nome é o que a pessoa digitou: confira quem é antes de liberar.
- Teclado liberado é controle do PC: bloquear a tecla Windows evita acidentes, não é uma barreira (Ctrl+Esc, Alt+Tab,
  atalhos de programas continuam). Libere só para quem você confia.

## Controle de jogo virtual
Usa o driver **ViGEmBus** (Nefarius). Ele foi aposentado pelo autor em 2023 e segue funcionando, sem atualizações; o
código fica atrás de `IVirtualPadFactory` para trocar de driver. Na primeira vez que o host libera um controle, o
ScreenFlow avisa, baixa do GitHub oficial do autor (HTTPS), confere se o arquivo é exatamente o oficial (tamanho e
SHA-256 fixos no código) e a assinatura digital (signatário exato "Nefarius Software Solutions e.U."), e instala pedindo
permissão de administrador. O arquivo fica travado (ninguém escreve nem apaga) da conferência até o instalador terminar,
para outro programa não trocá-lo e ganhar o administrador no lugar dele. O controle de quem assiste (XInput) vira um controle de Xbox 360 no PC do host.

## Quem assiste
Botão do controle (ícone de controle de jogo) na barra do player, só em transmissões de tela de um host que entende o
recurso: pede o controle (o pedido já diz ao host se há um controle de jogo ligado); quando o host libera, o texto ao
lado mostra o que foi liberado e o mesmo botão liga a captura. Sai com **Ctrl+Alt+Home**, pelo botão, ao tirar o
player da frente, ao trocar de tela no ScreenFlow ou quando o host corta. Só o que foi liberado é capturado: com só o
controle de jogo, o teclado e o mouse continuam do PC de quem assiste. Enquanto controla, o teclado e os cliques sobre
o vídeo não chegam ao PC de quem assiste. Na versão em Rust (2.0.0), a barra do player fica escondida enquanto controla e
só aparece com **Ctrl+Alt+M** (a tecla não vai para o host); some de novo com o mesmo comando ou depois de alguns
segundos sem o mouse perto dela, e o clique nela fica com quem assiste. Só um player controla por vez (na grade, começar em um para o outro).

Os ganchos do teclado e do mouse rodam numa thread própria e só leem a posição do player, que a interface atualiza a
cada 100 ms: assim o mouse do PC não trava enquanto o vídeo é desenhado, e o Windows não desliga o gancho por demora.

## Quem transmite
O botão **Controle remoto** no cartão "Quem está assistindo" aparece só com a transmissão de tela no ar e mostra os
pedidos esperando ("Controle remoto · 1 pedido") ou que alguém está controlando ("em uso"). Cada pedido novo também
aparece num aviso com **Ver pedido**, mesmo com a janela fechada. Quem pediu aparece primeiro na janela. Se o cargo da
pessoa não deixa pedir, o host responde e o player dela diz isso (antes o pedido sumia e ela esperava para sempre).

## Correções da revisão de dezembro de 2026
- O player deixou de ter o botão de pedir e controlar quando virou `PlayerView` (janela única, 1.6.0): ninguém
  conseguia pedir nem controlar. O botão voltou, com as melhorias acima.
- A janela **Controle remoto** tinha o ícone vazio e dois botões "Fechar"; agora tem o ícone e um botão só.
- O botão no cartão "Quem está assistindo" aparecia sem transmissão e só dizia para começar uma.
- Pause no teclado de quem assiste virava Ctrl no PC do host (o código de varredura com prefixo 0xE1 ia sem o prefixo).
  Agora vai pelo código virtual (`RemoteInputMapping.KeyPlan`).
- Desligar o controle de jogo de quem assiste com um botão apertado deixava o botão preso no host; agora vai o controle
  parado (`GamepadSampler`).
- Envios ao mesmo tempo (o "soltar tudo" ao parar e o laço de envio) podiam sair fora de ordem e o host descartava o
  mais velho, deixando uma tecla presa. Selar e enviar agora é um por vez.
- Com só o controle de jogo (ou só o mouse) liberado, o teclado de quem assiste era engolido e não ia para lugar nenhum.
- O SendInput recusado (janela de administrador, tela bloqueada) agora fica no log.

## Integração com cargos
Em transmissões só para membros de um servidor, só quem tem a permissão `RequestRemoteControl` ("Pedir controle remoto")
consegue pedir ou ser liberado (`SpaceRemoteControlAuthority`, ligado a `IRemoteControlAuthority`). Ter a permissão não liga
nada: quem transmite continua sendo quem libera. Fora de servidores, qualquer um pode pedir e o host decide.

## Testes
Automáticos: `RemoteInputTests` e `RemoteInputMappingTests` (protocolo, selo, porta de entrada, área do mouse, mouse
sobre o vídeo com faixas pretas, plano de cada tecla, controle de jogo). No CI, o `--autoteste` faz o caminho inteiro
pela rede no 127.0.0.1 (pedir, liberar, teclado, mouse, controle de jogo, envios simultâneos, soltar tudo, cortar, pedido
recusado pelo cargo) com um injetor que só anota, e move o ponteiro de verdade com o SendInput para conferir o pixel.

Só dá para conferir com dois PCs (Radmin VPN ou Tailscale):
1. PC A transmite a tela (monitor principal). PC B assiste. No B, o botão de controle aparece na barra do player.
2. B clica no botão: no A aparece o aviso "B pediu para controlar o seu PC" e o botão mostra "1 pedido". O B mostra
   "Pedido enviado".
3. A abre **Ver pedido**, marca mouse e teclado e libera. O B mostra "Liberado: mouse, teclado".
4. B clica no botão e controla: o ponteiro do A segue o mouse do B sobre o vídeo, inclusive nos cantos e com o player
   em janela pequena (faixas pretas não contam). Clique, clique direito, roda, arrastar, digitar com acento (ABNT2),
   Shift, Ctrl+C/Ctrl+V, setas, Delete, Enter do teclado numérico, F1 a F12, Pause.
5. Segurar uma tecla no B e apertar Ctrl+Alt+Home: a tecla solta no A, o B volta a usar o próprio teclado.
6. Repetir transmitindo o segundo monitor, uma janela e um recorte, com monitores de escalas diferentes (100% e 150%):
   o ponteiro não sai da área transmitida.
7. No A, liberar também "Controle de jogo": na primeira vez o ScreenFlow pede para instalar o ViGEmBus (aceitar o
   administrador). No B, com um controle de Xbox ligado, abrir um jogo no A ou o "joy.cpl" e conferir botões, gatilhos
   e analógicos. Desligar o controle do B com um botão apertado: no A o botão solta.
8. Com só o controle de jogo liberado, o teclado e o mouse do B continuam funcionando no próprio B.
9. No A, Ctrl+Alt+F12 com um jogo em tela cheia: o controle de todo mundo cai e o B mostra que acabou.
10. Numa transmissão só para membros de um servidor, tirar "Pedir controle remoto" do cargo do B: o pedido recebe "Seu
    cargo neste servidor não deixa pedir controle remoto"; quem estava controlando perde o controle no próximo movimento.
11. Abrir no A um programa como administrador: o B não consegue mexer nele (limite do Windows) e o log do A diz isso.
