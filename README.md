
<div align="center">
  <img src="./.github/assets/screenflow-overview-v1.png" alt="ScreenFlow — compartilhamento remoto de tela, áudio, chat e voz. Webcam sobre a transmissão, Modo de áudio sem vídeo, Ajuste de qualidade ao vivo." width="100%" />

  <p><strong>Compartilhamento remoto de tela, câmera e áudio. Sala com chat e voz. Conexão por Radmin VPN, Tailscale ou LAN e, desde a 1.8.1, uma rede privada nativa P2P experimental integrada ao ScreenFlow.</strong></p>

  <p>
    <a href="https://github.com/Morfy3D/ScreenFlow/releases/latest"><img src="https://img.shields.io/github/v/release/Morfy3D/ScreenFlow?style=for-the-badge&logo=github&color=16a6a0" alt="Última versão" /></a>
    <a href="https://github.com/Morfy3D/ScreenFlow/actions/workflows/windows-build.yml"><img src="https://img.shields.io/github/actions/workflow/status/Morfy3D/ScreenFlow/windows-build.yml?branch=main&style=for-the-badge&label=Windows%20CI" alt="Windows CI" /></a>
    <img src="https://img.shields.io/badge/.NET-10.0-512BD4?style=for-the-badge&logo=dotnet&logoColor=white" alt=".NET 10" />
    <img src="https://img.shields.io/badge/Windows-10%20%2F%2011-0078D4?style=for-the-badge&logo=windows&logoColor=white" alt="Windows 10 e 11" />
    <img src="https://img.shields.io/badge/license-not%20declared-red?style=for-the-badge" alt="Licença do projeto não declarada" />
  </p>

  <p>
    <a href="https://github.com/Morfy3D/ScreenFlow/releases/latest/download/ScreenFlow-Setup-win-x64.exe"><strong>⬇ Baixar para Windows</strong></a>
    &nbsp; · &nbsp;
    <a href="https://github.com/Morfy3D/ScreenFlow/releases/latest">Todas as versões</a>
  </p>
</div>

---

## O que é o ScreenFlow?

O **ScreenFlow** é um aplicativo desktop para Windows que transmite a tela, a câmera e o áudio do PC diretamente para outras pessoas pela rede. Na versão atualmente disponível, a conexão entre computadores usa **Radmin VPN**, **Tailscale** ou uma rede local confiável. Desde a 1.8.1 há também uma **rede privada nativa P2P experimental**, administrada dentro do próprio ScreenFlow, sem exigir que os participantes instalem Hamachi, Radmin VPN ou Tailscale. Ela ainda **não foi validada entre dois PCs reais**. O código em desenvolvimento (ainda não publicado em versão) acrescenta P2P com ICE/STUN e relay TURN de último recurso, que dependem de um servidor de sinalização/TURN que **você mesmo hospeda** (não há servidor público); sem ele, quem está atrás de CGNAT ou de NAT simétrico dos dois lados continua sem conexão. Veja [docs/REDE-PRIVADA.md](./docs/REDE-PRIVADA.md) antes de depender dela. A distribuição do servidor independente para Windows/Linux foi pausada e está preservada separadamente.

Com GPU e rede compatíveis, a transmissão pode chegar a **4K (3840 × 2160) e 165 FPS**. O aplicativo também inclui uma sala de rede com chat, imagens, canais de voz e compartilhamento de áudio.

| Compartilhamento | Sala e comunicação | Infraestrutura |
|---|---|---|
| Tela, janela ou câmera | Chat com imagens, arquivos e figurinhas | Conexão direta ou via VPN |
| Áudio do PC ou de um app | Voz com canais e mensagens de voz | Radmin VPN / Tailscale |
| Festa de música sem vídeo | Servidores por rede do Radmin | Aplicativo desktop Windows x64 |
| Controles de mídia e qualidade | Conversas privadas cifradas | Atualização com SHA-256 |
| Troca entre tela, câmera e festa ao vivo | Mixer com 3 volumes | Senhas guardadas com DPAPI |

## Recursos

### Transmissão em tempo real

- **Tela ou janela:** captura de monitor ou janela, com opções de resolução e FPS.
- **Câmera:** webcam ou placa de captura. A câmera só é ativada quando alguém entra.
- **Câmera junto com a tela:** a webcam aparece em uma janela sobre o vídeo principal.
- **Festa de música:** transmite somente o áudio do PC ou de um aplicativo, sem vídeo, com Opus estéreo de até 320 kbps.
- **Qualidade ajustável ao vivo:** resolução, FPS e bitrate podem ser alterados sem encerrar a transmissão. Também existe a opção de qualidade fixa.
- **Controles para quem assiste:** quando o host permite, o viewer pode trocar a qualidade, controlar a reprodução de mídia e pedir para excluir aplicativos do áudio transmitido.
- **Várias transmissões em grade:** assista até 6 transmissões ao mesmo tempo, lado a lado, com o som de uma por vez.
- **Trocar sem derrubar ninguém:** quem transmite troca entre tela, câmera e festa de música, e quem assiste segue sozinho para a transmissão nova, diretamente pela rede.
- **Vários viewers:** o host codifica o vídeo uma vez e envia uma cópia para cada pessoa. O aplicativo mede a rede e pode reduzir bitrate, FPS e resolução para se adaptar ao upload disponível.

### Sala de rede

- Canais de texto e voz, incluindo canais criados pelos participantes.
- **Servidores por rede do Radmin:** quem digita o nome e a senha da mesma rede do Radmin cai no mesmo servidor, com canais, voz e conversa próprios. Também dá para entrar por convite.
- **Conversas privadas** entre duas pessoas, cifradas com uma chave só das duas.
- Chat com imagens anexadas, coladas com Ctrl+V ou arrastadas para a conversa.
- **Arquivos** de até 4 GB, direto do PC de quem mandou, com pausar, continuar e conferência por SHA-256.
- **Mensagens de voz** gravadas no chat, com player em 1×, 1,5× e 2×.
- **Figurinhas** paradas, animadas e com som, com criador, favoritas e pacotes para exportar e importar.
- Perfis com nome e foto.
- Volume individual de cada participante, de 0% a 200%, e opção de silenciar somente para você.
- Voz com ganho automático, compressor e limitador, e um **mixer** com volumes separados para a voz, as transmissões e os sons do app, sem mexer no volume do Windows.
- Histórico de conversas em arquivos locais, inclusive em uma pasta sincronizada pelo Google Drive para computador.

### Rede privada (ScreenFlow Network, experimental desde a 1.8.1)

Uma rede virtual criada dentro do ScreenFlow, por link de convite (`screenflow://network/join/…`), como terceira opção ao lado do Radmin e do Tailscale. **Ainda não foi testada entre dois PCs de verdade**; o que existe, o que foi provado no CI do Windows e o que falta está em [docs/REDE-PRIVADA.md](./docs/REDE-PRIVADA.md).

- Túnel cifrado e autenticado dos dois lados (protocolo próprio, que ainda precisa de revisão criptográfica externa), só para o prefixo virtual: **não troca a rota padrão e não expõe a rede da sua casa**.
- Um serviço do Windows pequeno cria o adaptador virtual (Wintun); ativar pede a permissão do Windows uma vez e o desinstalador remove tudo.
- A tela mostra o **caminho real** (IPv6 direto, IPv4 direto ou desconectado) e um diagnóstico que diz, com grau de certeza, se há CGNAT, NAT duplo, IPv6 ou firewall no caminho. Nas versões publicadas, quem está atrás de CGNAT ou de NAT simétrico **não conecta**. No código em desenvolvimento há P2P (ICE, STUN no socket do túnel, PCP/NAT-PMP/UPnP) e relay TURN cifrado de ponta a ponta, com um servidor próprio ([docs/REDE-PRIVADA-SERVIDOR.md](./docs/REDE-PRIVADA-SERVIDOR.md)); a tela mostra relay como relay, nunca como direto. Testado só com simulador de NAT e numa única máquina, **não entre dois PCs reais**.
- Tutorial ilustrado para abrir a porta no roteador, com um roteiro para o modem Claro Fibra + ZTE ZXHN F6600P (descrito pelo que se sabe do modelo, não conferido num aparelho real). O ScreenFlow nunca pede a senha do modem nem manda usar DMZ ou desligar o firewall.

## Como funciona hoje

No modo ponto a ponto atualmente disponível, host e viewers precisam estar na mesma rede lógica do **Radmin VPN** ou do **Tailscale**, ou em uma LAN confiável. O vídeo e o áudio seguem diretamente do PC que transmite para cada PC que assiste. O ScreenFlow ainda não cria sozinho uma rede virtual entre casas diferentes e não faz NAT traversal nativo.

```mermaid
flowchart LR
    A["PC que transmite<br/>ScreenFlow Windows"] -->|"UDP / mídia"| B["PCs que assistem"]
    A <-->|"TCP / controle"| B
    A <-->|"Sala, chat e voz pela VPN/LAN"| B
```

O modo direto atual não exige um servidor externo de mídia: os computadores precisam, porém, de um caminho IP alcançável por Radmin VPN, Tailscale ou LAN. O servidor independente para Windows/Linux está fora da linha ativa e não é produzido pelos workflows de build ou release.

## Rede privada nativa do ScreenFlow (planejada)

<sub><strong>Status: planejamento técnico para implementação futura. Os recursos desta seção ainda não fazem parte da versão estável disponível e não devem ser tratados como funcionalidades prontas.</strong></sub>

> A 1.8.1 traz uma primeira implementação (adaptador Wintun, serviço, tela, diagnóstico e tutorial; **sem teste entre dois PCs reais**). O P2P com ICE/STUN/TURN e servidor de sinalização próprio está no código em desenvolvimento, validado só com simulador de NAT e numa máquina: veja [docs/REDE-PRIVADA.md](./docs/REDE-PRIVADA.md) para o que existe de verdade e o que falta. O que for descrito abaixo e não constar lá continua sendo planejamento.

A evolução planejada é permitir que cada usuário crie ou entre em uma rede privada diretamente no ScreenFlow. O objetivo é aproximar a experiência de uma LAN virtual entre computadores em casas diferentes, sem obrigar os participantes a instalar Radmin VPN, Hamachi, Tailscale ou outro cliente de VPN de terceiros.

### Experiência esperada

1. O administrador abre **Rede privada** e seleciona **Criar rede**.
2. O ScreenFlow cria a identidade criptográfica do dispositivo e da rede, configura o nó local e apresenta um convite compartilhável por link ou código/QR.
3. O administrador envia o convite aos participantes.
4. Um participante com uma versão compatível do ScreenFlow abre o link. Se o aplicativo estiver instalado, ele abre diretamente a tela de entrada; caso contrário, direciona para a página oficial de download.
5. O participante confere o nome da rede e do administrador e solicita entrada. A entrada pode ser aprovada automaticamente conforme a política definida ou exigir aprovação manual do administrador.
6. Depois da aprovação, o ScreenFlow negocia a conectividade, estabelece o túnel e mostra o estado real da conexão, o endereço virtual e os peers alcançáveis.

O fluxo normal de convite e reconexão não deve solicitar UAC repetidamente. A primeira instalação ou atualização de um componente de driver/serviço de rede pode exigir confirmação administrativa do Windows.

### Arquitetura pretendida

```mermaid
flowchart TB
    subgraph A[Casa do administrador]
      A1[ScreenFlow Desktop]
      A2[Network Engine + serviço Windows]
      A3[Adaptador virtual]
      A1 --> A2 --> A3
    end
    subgraph B[Casa do participante 1]
      B1[ScreenFlow Desktop]
      B2[Network Engine + serviço Windows]
      B3[Adaptador virtual]
      B1 --> B2 --> B3
    end
    subgraph C[Casa do participante 2]
      C1[ScreenFlow Desktop]
      C2[Network Engine + serviço Windows]
      C3[Adaptador virtual]
      C1 --> C2 --> C3
    end
    A2 <-->|Conexão P2P criptografada| B2
    A2 <-->|Conexão P2P criptografada| C2
    B2 <-->|Conexão direta quando necessária| C2
```

A arquitetura deve separar:

- **Interface e administração:** criar redes, gerar/revogar convites, aprovar participantes, definir permissões, visualizar dispositivos e diagnosticar conectividade.
- **Network Engine:** descoberta de peers, negociação de caminhos, endereços virtuais, rotas específicas da rede ScreenFlow, reconexão e métricas.
- **Serviço Windows:** operações privilegiadas estritamente necessárias, configuração do adaptador e aplicação/remoção segura das regras de rede.
- **Adaptador virtual:** um adaptador TUN de camada 3, com Wintun como candidato técnico a validar, para transportar somente o tráfego destinado à rede privada do ScreenFlow.
- **Plano de controle:** troca autenticada de convites, identidades, presença e candidatos de conexão. Pode usar bootstrap/descoberta distribuída; não deve ser confundido com retransmissão de mídia.
- **Plano de dados:** vídeo, áudio, chat, voz e arquivos devem preferir conexões diretas entre os dispositivos autorizados. O computador do administrador não deve virar automaticamente um gargalo de retransmissão de todo o tráfego.

Tecnologias candidatas para avaliação incluem IPv6, UDP, QUIC, ICE/STUN, NAT hole punching, UPnP IGD e mecanismos de descoberta P2P como libp2p/DHT. A escolha final deve considerar compatibilidade real com Windows, segurança, manutenção, licença, desempenho e capacidade de diagnóstico. Não adicionar dependências sem validar maturidade e compatibilidade.

### Conexão direta, descoberta e contingência

A ordem de tentativa pretendida é:

1. IPv6 direto quando ambos os lados tiverem conectividade IPv6 global e regras de firewall compatíveis.
2. IPv4 direto quando existir endereço público e caminho de entrada permitido.
3. NAT traversal/hole punching por UDP quando os tipos de NAT/firewall permitirem.
4. Mapeamento automático por UPnP IGD, NAT-PMP ou PCP somente com consentimento explícito, escopo mínimo e remoção da regra ao sair da rede ou desinstalar.
5. Assistente de configuração manual do roteador quando os métodos automáticos falharem.
6. Relay de contingência somente se for implementado e habilitado. O aplicativo deve indicar claramente **Direto** ou **Relay**; nunca mostrar uma conexão retransmitida como P2P direto.

Nem toda combinação de CGNAT, NAT simétrico e firewall permite conexão direta. A interface deve explicar a causa provável e oferecer os próximos passos, sem prometer 100% de conexão direta. Quando não houver relay configurado e o NAT impedir a entrada, o aplicativo deve informar que a conexão direta não foi possível em vez de simular sucesso.

O administrador pode ser o primeiro ponto de contato/bootstrapping da rede, mas a arquitetura não deve obrigar todo o tráfego entre participantes a passar por ele. A descoberta distribuída e a reconexão precisam prever IP dinâmico, mudança de rede, suspensão/retorno do Windows e indisponibilidade temporária do criador.

### Convites, identidade e administração

- Cada instalação deve criar e proteger uma identidade criptográfica própria; não usar apenas nome do computador ou endereço IP como identidade.
- Convites devem ser assinados/autenticados, ter escopo para uma rede específica, suportar expiração, revogação e uso único ou limite de usos configurável.
- O link deve conter somente os dados necessários para localizar e autenticar o convite; nunca expor senha administrativa, chave privada ou credencial permanente.
- O participante deve conferir a identidade/nome do administrador e o nome da rede antes de aceitar.
- O administrador deve poder aprovar/rejeitar solicitações, expulsar/remover membros, revogar convites, bloquear dispositivos e limitar permissões.
- A rede deve mostrar quem está online, última atividade, versão do protocolo, tipo de caminho (IPv4/IPv6), latência, perda e estado **Direto/Relay/Offline**.
- O primeiro objetivo de capacidade é suportar grupos pequenos e até 20 participantes, condicionado a testes de carga e limites reais de CPU, upload, NAT e número de conexões. Não criar automaticamente uma malha completa de todos contra todos se isso causar crescimento quadrático desnecessário; abrir conexões diretas sob demanda.
- Participantes com versões ou protocolos incompatíveis devem receber aviso claro e orientação para atualizar antes de entrar.

### Segurança e isolamento

- Criptografia autenticada ponta a ponta e autenticação mútua dos peers; rotação/revogação de chaves quando um membro sair ou for removido.
- Não confiar em endereços recebidos de convites sem validar assinatura, identidade e autorização.
- Não instalar certificado raiz, não desativar firewall do Windows, não abrir DMZ e não habilitar acesso remoto do roteador.
- Não alterar DNS padrão, gateway padrão ou rota de internet do participante. A rede deve usar **split tunnel**: somente o prefixo virtual privado do ScreenFlow passa pelo adaptador.
- Por padrão, não expor toda a LAN doméstica de cada membro. O acesso deve ficar limitado aos peers e serviços autorizados da rede ScreenFlow.
- Regras de firewall devem ser específicas por executável, protocolo, porta e perfil de rede, com menor privilégio. Registrar e remover regras criadas pelo aplicativo.
- Driver/serviço devem ser assinados, atualizados por canal confiável e removidos corretamente no desinstalador. A instalação inicial pode pedir UAC; o serviço não pode executar comandos arbitrários enviados por peers.
- O usuário deve poder desconectar, sair da rede, apagar credenciais locais e desinstalar o adaptador sem deixar rotas, regras ou interfaces órfãs.

### Diagnóstico automático e roteadores

A tela **Rede privada › Diagnóstico** deverá separar problemas do computador, do roteador e da operadora. Deve verificar adaptadores ativos, endereço IPv4 local, endereço IPv4 público observado, possível CGNAT, IPv6 global, prefixo delegado quando disponível, firewall do Windows, portas em uso, UPnP disponível, teste de conectividade UDP e resultado real de cada tentativa P2P. Endereços IP públicos não devem ser exibidos em logs compartilháveis sem mascaramento.

A automação deve tentar primeiro métodos seguros e reversíveis. O ScreenFlow pode solicitar autorização para criar um mapeamento UDP específico por UPnP, mas deve mostrar a porta, o endereço LAN de destino e a duração antes de aplicar. Deve confirmar externamente se a porta ficou acessível e remover o mapeamento ao encerrar quando apropriado. Não presumir que UPnP está habilitado nem que o roteador aceita os pedidos.

Se a conexão direta ainda não funcionar, o próprio aplicativo deverá abrir um **Assistente de configuração do roteador**, com tutorial em português, imagens/diagramas anotados, passos numerados e botão para copiar os valores exatos que precisam ser configurados. O tutorial deve se adaptar ao diagnóstico e ao modelo/fabricante informado pelo usuário.

Para o cenário de referência do projeto, incluir orientação para **Claro Fibra com ZTE ZXHN F6600P**. O guia deverá explicar, sem inventar nomes de menus que variam por firmware:

1. Como acessar a página local de administração do roteador e localizar o estado WAN/Internet.
2. Como comparar o IPv4 WAN do roteador com o endereço IPv4 público observado externamente e identificar faixas privadas/CGNAT, sem pedir que o usuário publique o endereço completo.
3. Como verificar se existe IPv6 global e prefixo delegado.
4. Como reservar um endereço IPv4 local para o PC host por DHCP reservation, quando for necessário encaminhar uma porta.
5. Como criar uma regra **UDP específica** para a porta indicada pelo ScreenFlow, apontando somente para o IP local reservado do PC host.
6. Como aplicar uma regra de firewall IPv6 no roteador, quando o caminho escolhido for IPv6, sem fazer port forwarding IPv4 nesse cenário.
7. Como testar novamente dentro do assistente e desfazer a regra se o teste falhar.
8. O que fazer quando a WAN está em CGNAT: explicar que abrir portas no ZTE não atravessa o CGNAT da operadora; orientar a consultar a Claro sobre IPv4 público ou usar IPv6 funcional/NAT traversal/relay suportado.

As imagens devem ser diagramas próprios ou capturas verificadas da interface correspondente ao firmware. Não fabricar screenshots do painel da Claro/ZTE nem afirmar que um menu existe em todas as versões. Quando o firmware não puder ser identificado, mostrar um tutorial genérico com aviso de variação de menus e caminho para o suporte oficial. Nunca recomendar DMZ, desativação geral do firewall ou exposição de RDP/SMB.

### Instalação e experiência sem programas de terceiros

O instalador do ScreenFlow deverá verificar os pré-requisitos, instalar o componente de rede assinado, registrar o serviço do Windows e solicitar UAC somente para as operações privilegiadas necessárias. O serviço deve iniciar com o Windows apenas quando configurado pelo usuário. O aplicativo precisa detectar instalação incompleta, driver ausente ou versão incompatível e oferecer reparo.

Após a instalação e autorização inicial, criar rede, abrir convite, entrar, aprovar participantes, reconectar e desconectar devem ocorrer dentro do ScreenFlow, sem exigir que o usuário abra Radmin VPN, Hamachi ou Tailscale. A remoção do recurso também deve ser limpa e não afetar outras interfaces VPN instaladas.

### Interface e critérios de qualidade

A implementação deve preservar integralmente a identidade visual e a organização atual do ScreenFlow. A nova área deve reutilizar componentes, cores, tipografia, espaçamentos, estados, ícones e padrões existentes. Não redesenhar o aplicativo, não mover telas existentes e não alterar fluxos de transmissão, chat, voz, notificações ou atualização fora do necessário para a integração.

A funcionalidade só poderá ser marcada como concluída depois de testes automatizados e testes reais entre pelo menos duas redes domésticas distintas, incluindo IPv4 público, IPv6, NAT moderado, CGNAT, mudança de IP, reinício do serviço, convite expirado/revogado, participante removido, falha de UPnP, firewall bloqueando UDP e retorno após suspensão do Windows. Testar também o caminho relay, se existir, e comprovar visualmente que a interface informa o tipo real de conexão.

**Até a implementação e validação, os requisitos desta seção são planejamento e não alteram o funcionamento da versão estável.** Consulte a seção de instalação abaixo para o método que funciona hoje.

## ScreenFlow no celular (Android, experimental)

**[Baixar ScreenFlow-Android.apk](https://github.com/Morfy3D/ScreenFlow/releases/latest/download/ScreenFlow-Android.apk)**

Primeira versão: **assistir à transmissão de um PC** no celular (vídeo e som), usando o mesmo protocolo e a mesma segurança do PC. Transmitir a tela do celular, chat, voz, aviso de ligação e o modo vinculado ao PC **ainda não existem**, e o app **não foi testado num celular de verdade**. Detalhes em [android/README.md](./android/README.md).

## Novidades da 1.8.5

<sub>Detalhes em [NOTAS-1.8.5](./docs/NOTAS-1.8.5.md).</sub>

- **Rede privada com P2P nativo (opcional, experimental):** ICE/STUN no socket do túnel, relay TURN cifrado de ponta a ponta só como último recurso, PCP/NAT-PMP antes do UPnP e servidor de sinalização que você mesmo hospeda ([guia](./docs/REDE-PRIVADA-SERVIDOR.md)). A tela mostra o caminho real e nunca chama relay de direto. **Não testado entre dois PCs reais.**

## Novidades da 1.8.4

<sub>Detalhes em [NOTAS-1.8.4](./docs/NOTAS-1.8.4.md).</sub>

- **Degradê mais suave** em todos os temas (fundo com muitos pontos de cor, brilho suave nos cantos e painéis do chat translúcidos).
- **Botão "+" do chat** com menu: enviar imagem, arquivo ou áudio, e **criar enquete** (uma janela só para todas as ações; explica por que uma enquete não pode abrir). Enquete nova de outra pessoa também avisa no sininho.
- **Nome do servidor:** só o dono (ou quem tem "Gerenciar o servidor") muda, e vale para todo mundo; quem entra não edita (servidor da rede do Radmin sem dono: reivindique em Cargos primeiro).
- **Sala da rede** sai da lista de servidores quando há um servidor de verdade (ela só aparece sozinha quando não há nenhum).
- **Áudio:** cada saída (voz, avisos, transmissões) agora também ganha ícone e grupo próprios no misturador do Windows.

## Novidades da 1.8.3

<sub>Detalhes em [NOTAS-1.8.3](./docs/NOTAS-1.8.3.md).</sub>

- **Enquetes de administração nos servidores:** membros abrem enquetes (dono vale 2 pontos, os outros 1; 1 minuto; empate vale o lado do dono) para silenciar, ensurdecer, modo lento, proibir o chat, expulsar, passar o dono, fixar mensagem para todos, limpar ou travar um canal, renomear o servidor e dar cargo.
- **Três saídas de áudio** (voz, avisos e transmissões) com entradas próprias no misturador do Windows; **todos os monitores** numa transmissão; controle de mídia e volume do app do monitor transmitido; pedidos de controle remoto com aviso e espera de 5 s; tela cheia sem a barra de tarefas; tema muda o ícone da barra de tarefas; chave de GIFs embutida; o chat `#geral` saiu dos servidores.

## Novidades da 1.8.2

<sub>Correção da rede privada. Detalhes em [NOTAS-1.8.2](./docs/NOTAS-1.8.2.md).</sub>

- **Rede privada: o app comum agora fala com o serviço.** Na 1.8.1 o ScreenFlow, rodando como usuário normal (sem administrador), era barrado pela própria conferência de segurança do serviço e a tela dizia "o serviço está rodando, mas o ScreenFlow não conseguiu falar com ele". A conferência foi trocada por uma que qualquer conta pode fazer, a tela passou a dizer o motivo quando não consegue falar com o serviço e o teste automático do Windows passou a rodar o app sem administrador.

## Novidades da 1.8.1

<sub>Detalhes, limites e o que não foi testado em [NOTAS-1.8.1](./docs/NOTAS-1.8.1.md) e [REDE-PRIVADA.md](./docs/REDE-PRIVADA.md).</sub>

- **Rede privada nativa (experimental):** Configurações › Rede privada. Um PC cria a rede, os outros entram por um link de convite; túnel cifrado só para o prefixo virtual, serviço do Windows pedido por você com um clique (UAC), diagnóstico de CGNAT/NAT/IPv6 com grau de certeza e tutorial do modem. **Nunca foi testada entre dois PCs reais, e sem hole punching nem relay.**

## Novidades da 1.8.0

<sub>Lançada em 09/12/2026 (v1.8.0). Detalhes e a lista do que falta testar em PCs reais em [NOTAS-1.8.0](./docs/NOTAS-1.8.0.md).</sub>

- **Central de notificações:** o sininho guarda o histórico, agrupa, conta não lidas, leva ao destino ao clicar e usa a notificação nativa do Windows com a janela em segundo plano. Veja [NOTIFICACOES.md](./docs/NOTIFICACOES.md).
- **Chamadas privadas e salas privadas de voz** entre amigos, com o áudio cifrado. Funcionam só entre quem tem uma sala ou servidor em comum. Veja [CHAMADAS.md](./docs/CHAMADAS.md).
- **Segurança:** quem transmite agora prova quem é antes do PIN (`host-auth-v1`), limites antes da autenticação, uma regra de firewall por porta (sem a regra geral do aplicativo) e controle remoto aprovado um a um. Veja [SEGURANCA.md](./docs/SEGURANCA.md) e [CONTROLE-REMOTO.md](./docs/CONTROLE-REMOTO.md).
- **Mídia e rede:** bitrate adaptativo mais estável, orçamento de retransmissão por viewer, recuperação de captura e de áudio perdidos e mídia UDP em IPv6 dual-mode. Veja [REDE.md](./docs/REDE.md).
- **Atualizador** lendo as releases de `Morfy3D/ScreenFlow`.

## Downloads

<sub>Versão estável atual: **v1.8.4**. Os links abaixo usam a release mais recente do GitHub.</sub>

| Pacote | Plataforma | Download |
|---|---|---|
| Aplicativo + instalador | Windows x64 | [ScreenFlow-Setup-win-x64.exe](https://github.com/Morfy3D/ScreenFlow/releases/latest/download/ScreenFlow-Setup-win-x64.exe) |

O instalador possui um arquivo **.sha256** na mesma release. Confira o hash antes de instalar.

**Windows PowerShell**
    
    Get-FileHash .\ScreenFlow-Setup-win-x64.exe -Algorithm SHA256

Compare o resultado com o conteúdo de `ScreenFlow-Setup-win-x64.exe.sha256`.

## Instalação e primeiro uso

### 1. Conectar os computadores (método disponível atualmente)

Instale o [Radmin VPN](https://www.radmin-vpn.com/) ou o [Tailscale](https://tailscale.com/) nos computadores e coloque todos na mesma rede. O ScreenFlow também funciona em uma LAN confiável, desde que as portas necessárias estejam acessíveis. A rede privada nativa (experimental, desde a 1.8.1) é uma terceira opção: veja a seção dela mais acima e [docs/REDE-PRIVADA.md](./docs/REDE-PRIVADA.md) para os limites.

### 2. Instalar o ScreenFlow

Baixe e execute o instalador:

**[Baixar ScreenFlow para Windows x64](https://github.com/Morfy3D/ScreenFlow/releases/latest/download/ScreenFlow-Setup-win-x64.exe)**

O instalador configura as regras padrão do Firewall do Windows e pode auxiliar na instalação do Radmin VPN ou do Tailscale. O Windows solicitará a autorização necessária para as alterações de rede.

### 3. Transmitir

1. Abra **Visão geral** ou **Transmissão**.
2. Escolha **Tela**, **Câmera** ou **Festa de música**.
3. Ajuste a qualidade e clique em **Iniciar transmissão**.
4. Envie seu IP do Radmin (26.x), do Tailscale (100.x) ou o endereço acessível na LAN para quem vai assistir.

### 4. Assistir

1. Abra **Assistir**.
2. Selecione uma transmissão encontrada na rede ou informe o IP do host.
3. Digite o PIN caso o host tenha ativado essa proteção.
4. Use os controles do player para tela cheia, volume local, estatísticas e, quando permitido pelo host, controles remotos de mídia e qualidade.

## Requisitos

### Aplicativo desktop

| Item | Requisito |
|---|---|
| Sistema operacional | Windows 10 versão 2004 (build 19041) ou posterior, ou Windows 11 |
| Arquitetura | x64 |
| Captura e vídeo | GPU com encoder/decoder por hardware recomendado |
| Codecs de vídeo | AV1, HEVC ou H.264, conforme o hardware |
| Rede | Radmin VPN, Tailscale ou LAN com conectividade entre os PCs |

O ScreenFlow detecta NVENC (NVIDIA), AMF (AMD) e Intel Quick Sync. A ordem de preferência é AV1 → HEVC → H.264. Quando não há encoder por hardware disponível, existe fallback por software, mas **4K a 165 FPS não é uma meta realista nesse cenário**.

### Largura de banda estimada

Os valores abaixo são referências de transmissão por viewer, não garantias. O resultado depende do conteúdo, codec, GPU e qualidade real da conexão.

| Qualidade | Upload aproximado por viewer | 10 viewers |
|---|---:|---:|
| 1080p · 60 FPS | 15–20 Mbps | 150–200 Mbps |
| 1440p · 144 FPS | ~50 Mbps | ~500 Mbps |
| 4K · 60 FPS | 45–50 Mbps | 450–500 Mbps |
| 4K · 165 FPS | ~120 Mbps | ~1,2 Gbps |

O aplicativo reserva uma parte do upload medido e ajusta bitrate, FPS e resolução quando a rede fica limitada. O limite padrão de viewers pode ser alterado nas configurações.

## Portas de rede

| Porta | Protocolo | Finalidade |
|---:|---|---|
| 47800 | UDP | Vídeo, áudio, FEC e teste de banda |
| 47801 | TCP | Handshake, controle, NACK e estatísticas |
| 47802 | UDP | Descoberta, presença, chat e voz da sala e dos servidores por rede |
| 47803 | TCP | Arquivos do chat, direto entre os PCs (desde a 1.5.0) |

O servidor embutido usa 47810 (TCP), 47811 (UDP) e 47812 (UDP) só no PC que é o servidor. Cada regra do firewall libera uma porta e só para o `ScreenFlow.exe`; veja [SEGURANCA.md](./docs/SEGURANCA.md) e [REDE.md](./docs/REDE.md).

As portas do modo direto atual são configuradas pelo instalador. Caso sejam alteradas, os dois lados da conexão precisam usar os mesmos valores. Em Radmin VPN e Tailscale, os PCs precisam estar na mesma rede lógica. **As portas do futuro módulo de rede privada nativa ainda não estão definidas como portas de produção** (a implementação da 1.8.1 tenta a UDP 47820 primeiro e usa uma porta aleatória se ela estiver ocupada; a tela mostra a porta efetiva); o Network Engine deverá apresentar as portas efetivamente usadas no diagnóstico e no assistente do roteador.

## Segurança e privacidade

- Cada conexão de mídia usa troca de chaves **ECDH P-256** e criptografia **AES-GCM** dos pacotes.
- Desde a 1.8.0 (em revisão), quem transmite **assina o handshake** (`host-auth-v1`) e quem assiste confere antes de mandar o PIN, com confiança no primeiro uso (TOFU). O canal de controle TCP (chat, pedidos) ainda **não é cifrado**; veja [SEGURANCA.md](./docs/SEGURANCA.md).
- O PIN é opcional. A prova do PIN deriva do segredo da conexão; o aplicativo também limita tentativas incorretas por endereço IP.
- O host pode exigir aprovação individual antes de permitir que alguém assista.
- Nos **servidores por rede**, tudo vai lacrado com AES-256-GCM, com a chave que sai do nome e da senha da rede do Radmin (ou do convite). Quem sabe esse nome e essa senha consegue entrar, então trate-os como a senha do servidor.
- As **conversas privadas** usam uma chave só das duas pessoas (ECDH P-256 e AES-GCM). A chave pública de cada pessoa é fixada na primeira conversa; se mudar, a conversa fica bloqueada até você aceitar, e um código de segurança permite conferir com a outra pessoa.
- Os **arquivos do chat** vão cifrados, direto de PC para PC. O arquivo recebido é conferido por SHA-256, ganha a marca de "veio da internet" e nunca abre sozinho.
- A voz e o chat da **sala da rede** (fora da sala privada e dos servidores por rede) **não são criptografados pelo próprio ScreenFlow**. Em redes Radmin VPN ou Tailscale, eles contam com a proteção do túnel. Em uma LAN comum, use somente uma rede confiável.
- Senhas, PIN e convites ficam cifrados nas configurações com a proteção da conta do Windows (DPAPI). O histórico dos servidores e das conversas privadas fica cifrado neste PC.
- O chat guardado em pasta (Google Drive ou outra) fica em texto simples. Escolha um local adequado para as conversas e imagens.
- Downloads de atualizações do aplicativo são realizados por HTTPS a partir do GitHub e verificados por SHA-256 antes da instalação.

Leia a documentação de [arquitetura](./docs/ARCHITECTURE.md) antes de alterar o protocolo ou expor portas em uma rede.

## Arquitetura e tecnologias

A tabela abaixo descreve a arquitetura implementada na versão atual. A rede privada nativa descrita anteriormente é uma evolução planejada e deverá ser integrada sem quebrar os protocolos existentes.

| Camada | Tecnologia | Responsabilidade |
|---|---|---|
| Aplicativo desktop | C# · .NET 10 · WPF | Interface Windows e ciclo de vida do app |
| Núcleo | C# · .NET 10 | Protocolo, configurações, modelos e regras |
| Captura de tela | Windows.Graphics.Capture · DXGI | Captura de monitor e janela |
| GPU | Direct3D 11 · Vortice | Conversão, processamento e renderização |
| Vídeo | FFmpeg 7.1 · FFmpeg.AutoGen | Encode/decode e integração com hardware |
| Áudio | WASAPI · NAudio · Opus | Captura, mixagem e reprodução |
| Rede | UDP · TCP · AES-GCM | Transporte de mídia, controle e proteção |
| Testes | xUnit · GitHub Actions | Testes automatizados e smoke tests |

### Estrutura do repositório

    ScreenFlow/
    ├── .github/
    │   ├── assets/                 Banner do README
    │   └── workflows/              CI, testes e release
    ├── docs/                       Arquitetura, servidor, desenvolvimento e suporte
    ├── installer/                  Script do instalador Inno Setup
    ├── scripts/                    Download das DLLs FFmpeg
    ├── src/
    │   ├── ScreenFlow.App/          Aplicativo desktop WPF
    │   ├── ScreenFlow.Core/         Núcleo e protocolo
    │   ├── ScreenFlow.Infrastructure/ Captura, GPU, mídia, rede e dispositivos
    ├── tests/
    │   ├── ScreenFlow.Tests/        Testes automatizados do Core (rodam em qualquer SO)
    │   └── ScreenFlow.WindowsTests/ Testes do que só existe no Windows
    ├── Directory.Build.props
    └── ScreenFlow.sln

## Desenvolvimento

### Pré-requisitos

- Windows 10/11 x64 para executar e compilar o aplicativo desktop.
- .NET 10 SDK.
- PowerShell para baixar as DLLs de FFmpeg.
- Git.

### Restaurar, testar e executar

Na raiz do repositório, em PowerShell:

    ./scripts/fetch-ffmpeg.ps1
    dotnet restore
    dotnet test ScreenFlow.sln
    dotnet run --project src/ScreenFlow.App

O script baixa a build compartilhada LGPL do FFmpeg 7.1 usada pelo pacote FFmpeg.AutoGen. Sem essas DLLs, o aplicativo pode abrir sem conseguir inicializar os encoders/decoders de mídia.

### Diagnóstico e autoteste

    ScreenFlow.exe --diagnostico
    ScreenFlow.exe --autoteste
    ScreenFlow.exe --capturas C:\ScreenFlow-Capturas

- **--diagnostico:** registra adaptadores, codecs, portas, firewall, câmeras e informações de rede.
- **--autoteste:** executa testes locais de mídia, sala, controles e servidor.
- **--capturas:** salva imagens das telas do aplicativo com dados de exemplo.

Consulte **[docs/DEVELOPMENT.md](./docs/DEVELOPMENT.md)** para o fluxo de compilação e release, **[docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md)** para os detalhes internos e **[docs/TROUBLESHOOTING.md](./docs/TROUBLESHOOTING.md)** para resolver problemas.

## Integração contínua

Os workflows do GitHub Actions executam validações independentes:

| Workflow | O que verifica |
|---|---|
| Windows build and tests | Build do desktop, testes, diagnóstico, autoteste e capturas de telas |
| Release | Build do instalador desktop Windows e geração do arquivo SHA-256 |

Para publicar uma versão, crie uma tag no formato **vX.Y.Z** na branch principal. O workflow de release gera apenas o instalador desktop Windows e seu checksum.

## Documentação

- [Guia de uso e instalação](#instalação-e-primeiro-uso)
- [Arquitetura técnica](./docs/ARCHITECTURE.md) (com o mapa dos fluxos de dados)
- [Rede, portas e diagnóstico](./docs/REDE.md)
- [Rede privada (ScreenFlow Network): estado real, protocolo, testes e o que falta](./docs/REDE-PRIVADA.md)
- [Rede privada: como hospedar o servidor de sinalização e STUN/TURN](./docs/REDE-PRIVADA-SERVIDOR.md)
- [Segurança](./docs/SEGURANCA.md)
- [Central de notificações](./docs/NOTIFICACOES.md)
- [Chamadas privadas](./docs/CHAMADAS.md)
- [Controle remoto do PC](./docs/CONTROLE-REMOTO.md)
- [Testes](./docs/TESTES.md)
- [Plano de melhorias](./docs/PLANO-DE-MELHORIAS.md)
- [Desenvolvimento e compilação](./docs/DEVELOPMENT.md)
- [Decisões técnicas](./docs/TECHNICAL_DECISIONS.md)
- [Solução de problemas](./docs/TROUBLESHOOTING.md)
- [Notas da versão 1.8.5](./docs/NOTAS-1.8.5.md) (rede privada com P2P)
- [Notas da versão 1.8.4](./docs/NOTAS-1.8.4.md)
- [Notas da versão 1.8.3](./docs/NOTAS-1.8.3.md)
- [Notas da versão 1.8.2](./docs/NOTAS-1.8.2.md) (correção da rede privada)
- [Notas da versão 1.8.1](./docs/NOTAS-1.8.1.md) (rede privada, experimental)
- [Notas da versão 1.8.0](./docs/NOTAS-1.8.0.md)
- [Notas da versão 1.7.8](./docs/NOTAS-1.7.8.md)
- [Notas da versão 1.6.0](./docs/NOTAS-1.6.0.md) (cargos, chat, janela única, controle remoto)
- [Notas da versão 1.5.1](./docs/NOTAS-1.5.1.md)
- [Notas da versão 1.5.0](./docs/NOTAS-1.5.0.md)

## Licença do projeto

<sub><strong>Licença do código principal: ainda não declarada.</strong></sub>

Este repositório não possui um arquivo LICENSE na raiz. Portanto, não presuma que o código do ScreenFlow está sob MIT, GPL ou outra licença de código aberto. A ausência de uma licença explícita não concede automaticamente permissão para redistribuir, modificar ou publicar versões derivadas do projeto. A licença do código principal precisa ser definida pelo mantenedor.

### Licenças de terceiros

| Componente | Uso no ScreenFlow | Licença / observação |
|---|---|---|
| FFmpeg 7.1 (build compartilhada BtbN) | Encode e decode de áudio/vídeo | LGPL; DLLs sem modificação. A publicação inclui ffmpeg/LICENSE.txt e ffmpeg/SOURCE.txt junto às bibliotecas |
| FFmpeg.AutoGen | Bindings .NET para FFmpeg | MIT |
| NAudio | APIs de áudio no Windows | MIT |
| Nefarius.ViGEm.Client | Controle de jogo virtual (controle remoto, 1.6.0) | MIT |
| Vortice.Direct3D11 / Vortice.DXGI | Integração Direct3D 11 e DXGI | MIT |
| Inter | Fonte incorporada à interface | SIL Open Font License 1.1; aviso distribuído em licenses/Inter-OFL.txt |

As licenças e avisos dos componentes de terceiros não substituem nem definem a licença do código original do ScreenFlow. Consulte também os arquivos de licença distribuídos junto ao aplicativo e os repositórios oficiais dos componentes.

## Créditos

Desenvolvido por **KaykyFerro**. O repositório oficial agora é o de **Morfy3D**.

- Repositório: [github.com/Morfy3D/ScreenFlow](https://github.com/Morfy3D/ScreenFlow)
- Releases: [versões e downloads](https://github.com/Morfy3D/ScreenFlow/releases)
- Problemas e sugestões: [GitHub Issues](https://github.com/Morfy3D/ScreenFlow/issues)

<p align="center">
  <sub>ScreenFlow · sua tela, seu áudio, sua sala.</sub>
</p>
