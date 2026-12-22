# Segurança do ScreenFlow

O que o ScreenFlow abre na rede, o que cada lado prova no handshake e o que ainda está pendente. Vale a partir da
versão seguinte à 1.7.8.

## Firewall do Windows

Cada regra libera **uma porta, um protocolo e só para o `ScreenFlow.exe`** (entrada). Os nomes são os mesmos no
instalador (`installer/ScreenFlow.iss`) e no app (`FirewallRules` em Core e `FirewallManager` em Infrastructure).

| Regra | Protocolo | Porta padrão | Para quê | Quando existe |
|---|---|---|---|---|
| `ScreenFlow controle (TCP 47801)` | TCP | 47801 | Canal de controle de quem transmite (handshake, PIN, pedidos) | Sempre |
| `ScreenFlow mídia (UDP 47800)` | UDP | 47800 | Vídeo, áudio e FEC de quem transmite | Sempre |
| `ScreenFlow descoberta (UDP 47802)` | UDP | 47802 | Sala da rede: descoberta, presença, chat, voz e conversas privadas | Sempre |
| `ScreenFlow arquivos (TCP 47803)` | TCP | 47803 | Arquivos do chat, direto de um PC para o outro | Sempre |
| `ScreenFlow servidor (TCP 47810)` | TCP | 47810 | Servidor embutido: quem transmite e quem assiste (StreamRelay) | Só no PC que é o servidor |
| `ScreenFlow servidor mídia (UDP 47811)` | UDP | 47811 | Servidor embutido: mídia de entrada e saída | Só no PC que é o servidor |
| `ScreenFlow servidor sala (UDP 47812)` | UDP | 47812 | Servidor embutido: sala (RoomRelay) | Só no PC que é o servidor |

- **Não existe mais a regra geral `ScreenFlow (aplicativo)`**, que liberava a entrada em qualquer porta para o exe. A
  instalação, a atualização e o app (sempre que recria as regras, pelo aviso "Corrigir regras" ou "Liberar portas")
  apagam a regra antiga. Enquanto ela existir, o app mostra o aviso "Regra antiga no firewall".
- **Portas mudadas nas Configurações:** as regras usam as portas atuais (o número está no nome). Ao recriar, as regras
  com os mesmos nomes são apagadas antes de criadas (sem duplicar) e as regras das portas padrão também saem.
- **Servidor embutido:** o instalador cria as três regras só com a opção "Este PC é o servidor". No app, elas são
  criadas quando o servidor embutido liga (`ServerService.HostAsync`, um pedido de UAC por abertura do app se faltarem)
  e apagadas quando as regras são recriadas sem o servidor ligado.
- **Desinstalação:** apaga todas as regras acima, a geral antiga e, pelo caminho do programa (`program=`), as que o app
  criou com portas mudadas. Nenhuma regra de outro programa é tocada.
- **Quem assiste não precisa de regra de entrada:** a mídia chega na porta UDP efêmera do viewer porque o primeiro
  pacote (probe) sai do viewer para o host logo depois do `Welcome`, o que abre o estado do firewall/NAT para a
  resposta. Antes ele só saía ~1 s depois.

## Controle remoto do PC

- Mouse, teclado e controle de jogo são aprovados um a um por quem transmite; nada liga sozinho (o controle de jogo
  "sempre ligado" da 1.7.5 saiu). A janela abre sem nada marcado e **Liberar** dá exatamente o que foi marcado.
- Pedidos expiram em 2 min; **Recusar** avisa quem pediu (nota `denied`) e bloqueia novo pedido dessa pessoa (id e nome)
  por 5 s (1.8.3; antes 60 s); pedidos repetidos ou de reconexão não geram aviso novo dentro de 5 s (antes 2 min), e quem pede de novo depois disso avisa de novo.
- Liberação com prazo opcional, conferida a cada segundo; registro na memória de pedidos, liberações, cortes e recusas.
- Tecla de pânico Ctrl+Alt+F12 e "Cortar tudo agora" continuam cortando tudo, inclusive o controle de jogo.
- Detalhes em `docs/CONTROLE-REMOTO.md`.

## Antes da autenticação

Vale para o canal de controle de quem transmite (TCP 47801, `HostSession`) e para o servidor embutido (TCP 47810,
`StreamRelay`).

- **Limite de handshakes** (`ConnectionGate`): no máximo 32 conexões ainda não autenticadas ao mesmo tempo e 4 do mesmo
  IP. A conexão que passa do limite é fechada na hora, sem tarefa nem leitura. A vaga é devolvida quando a prova
  (PIN/senha) confere ou a conexão acaba.
- **Teto das mensagens**: 16 KB antes de autenticar (Hello, Challenge, Auth, Publish, Welcome) e 256 KB depois, como
  antes. O corpo é lido aos pedaços, conforme chega: o tamanho anunciado no cabeçalho não reserva memória sozinho.
- **Prazo do handshake inteiro**, leituras e escritas: 20 s desde a conexão. No servidor embutido, depois do Challenge a
  pessoa ganha 60 s para mandar a senha (dá tempo de digitar). Quem demora mais para digitar o PIN direto num host
  reconecta sozinho com o PIN já digitado.
- **Aprovação de cada pessoa**: no máximo 2 pessoas do mesmo IP esperando a aprovação ao mesmo tempo (cada uma ocupa uma
  vaga de "máximo de pessoas" por até 2 min).
- **Quem erra o PIN/senha** (`FailureThrottle`): 5 erros em 1 min bloqueiam o IP até o fim do minuto; a lista guarda no
  máximo 1024 IPs (os vencidos saem primeiro).

## Quem transmite prova quem é (host-auth-v1)

Antes, só quem assiste provava alguma coisa (o PIN). Um impostor na rede podia responder no lugar do host, receber o
Hello, mandar o próprio Challenge e ficar com a prova do PIN para tentar adivinhá-lo offline. Agora:

- Quem assiste anuncia a capacidade `host-auth-v1` no Hello. O host que a entende assina no Challenge
  (`HostKey`/`HostSignature`, campos opcionais) a frase `"SF host transmite1|"` + transcrição da troca de chaves
  (as duas chaves ECDH e o nonce) + PIN exigido + só membros + nome do host, com a chave de assinatura do espaço
  (`SpaceSigner`, ECDSA P-256 — a mesma que já assina a presença). A assinatura amarra a chave ECDH desta conexão, então
  não dá para reaproveitar um Challenge de outra.
- Quem assiste confere a assinatura **antes** de mandar o PIN. Assinatura inválida derruba a conexão.
- A chave esperada vem, nesta ordem, da presença do espaço (a chave de assinatura que a pessoa publica) ou da chave guardada da última vez
  (`AppSettings.TrustedHostKeys`, "host:porta" → chave, no máximo 256, sai a mais antiga). `HostTrust.Evaluate` decide:

| Situação | Decisão | O que acontece |
|---|---|---|
| Chave igual à esperada | `Match` | Segue; atualiza a data da chave guardada. |
| Nada esperado, host assinou | `New` | Segue e guarda a chave (TOFU); mostra a impressão digital num aviso. |
| Chave diferente da esperada | `Changed` | Pergunta (vermelho, com as duas impressões digitais). Se aceitar, troca a guardada. |
| Esperava chave, host não assinou | `Downgrade` | Recusa, sem opção. Um host que já assinou não "desaprende". |
| Nada esperado, host não assinou (1.7.x) | `Legacy` | Pergunta uma vez por sessão, avisando que o PIN pode vazar. |

- Compatibilidade: o host 1.7.x ignora a capacidade e manda o Challenge sem os campos novos (`Legacy`); quem assiste em
  1.7.x ignora os campos novos. `ProtocolVersion` continua 1.
- Sem quem responda à pergunta (sessões sem interface), `Changed` e `Legacy` são recusados.

### Pendente: servidor embutido

O servidor ScreenFlow (`StreamRelay`) ainda não assina o Challenge nem o `PublishAccepted`. Quem assiste pelo servidor
continua dependendo só da senha do servidor, e o trecho servidor → host não é autenticado. A verificação é pulada nas
conexões via servidor (e na própria tela). Para fechar: dar ao servidor um `SpaceSigner` próprio, publicá-lo junto do
endereço do servidor no espaço e reaproveitar `HostAuth` com um rótulo diferente ("SF servidor1|").

## Pendente: cifra do canal de controle

Depois do handshake, o canal de controle (TCP, JSON com tamanho na frente) **não é cifrado**. O que já é protegido:
a mídia (AES-GCM com a chave da sessão), a entrada remota (`InputSealer`, AES-GCM só na direção viewer→host, com
número de sequência) e as provas do PIN/membro (HMAC). O que ainda passa em claro: chat, nomes, lista de pessoas,
pedidos e concessões de controle, avisos.

Não ficou pronto nesta revisão porque mexe em todas as leituras e escritas do canal nos dois lados e no servidor
embutido, e precisa de teste de ponta a ponta com 1.7.x. Desenho previsto:

- capacidade `control-seal-v1` no Hello/Welcome; só liga quando os dois lados anunciam;
- duas chaves derivadas da chave da sessão por HKDF ("screenflow-control-v1 h2v" e "v2h"), uma por direção, para nunca
  repetir nonce;
- cada quadro vira `contador (8 bytes) + AES-GCM(JSON)`, o contador entra no nonce e no AAD; quadro repetido, fora de
  ordem ou adulterado derruba a conexão;
- o teto de 256 KB continua valendo sobre o quadro cifrado.
