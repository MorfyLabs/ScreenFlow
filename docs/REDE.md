# Rede do ScreenFlow

Como os PCs se encontram, que portas o ScreenFlow usa e o que fazer quando não conecta. As regras do firewall estão em
[SEGURANCA.md](SEGURANCA.md); o guia do servidor, em [SERVIDOR.md](SERVIDOR.md); os problemas comuns, em
[TROUBLESHOOTING.md](TROUBLESHOOTING.md).

## Como os PCs se alcançam

O ScreenFlow é ponto a ponto: o vídeo e o áudio vão direto do PC que transmite para cada PC que assiste. Os PCs precisam
ter um caminho de rede entre eles. Hoje são três:

| Caminho | Endereço típico | Observações |
|---|---|---|
| **Radmin VPN** | `26.x.x.x` | Rede virtual; a descoberta por broadcast funciona nos adaptadores do Radmin. Uma conexão indireta (relay do Radmin) tem banda bem menor que a direta |
| **Tailscale** | `100.64.0.0/10` (100.x) | Não repassa broadcast: o app lê `tailscale status --json` a cada 30 s e manda a presença direto aos PCs com Windows da rede (no máximo 64). Dá para adicionar um PC pelo IP 100.x |
| **LAN confiável** | `192.168.x.x`, `10.x.x.x` | A descoberta usa broadcast; as portas precisam estar acessíveis no firewall |

O ScreenFlow não depende de servidor para o uso direto. O **servidor ScreenFlow** é um PC seu, alcançado por um desses três
caminhos (guia em [SERVIDOR.md](SERVIDOR.md)).

## Portas

Os números são os padrões (`AppInfo.cs`) e podem ser mudados nas Configurações; os dois lados precisam usar os mesmos
valores. A tabela completa das regras do firewall, com os nomes, está em [SEGURANCA.md](SEGURANCA.md).

| Porta | Protocolo | Para quê | Quando |
|---:|---|---|---|
| 47800 | UDP | Vídeo, áudio, FEC e teste de banda de quem transmite | Sempre |
| 47801 | TCP | Canal de controle de quem transmite: handshake, PIN, pedidos, estatísticas, NACK | Sempre |
| 47802 | UDP | Sala da rede: descoberta, presença, chat, voz e conversas privadas (e as chamadas, que vão por aqui) | Sempre |
| 47803 | TCP | Arquivos do chat, direto de um PC para o outro | Sempre |
| 47810 | TCP | Servidor embutido: quem transmite e quem assiste | Só no PC servidor |
| 47811 | UDP | Servidor embutido: mídia de entrada e saída | Só no PC servidor |
| 47812 | UDP | Servidor embutido: sala | Só no PC servidor |

- **Quem assiste não precisa abrir porta**: a mídia chega na porta UDP efêmera do próprio viewer.
- Não existe uma porta de chamadas: a sinalização vai como mensagem privada pela sala (47802) e o áudio, pela voz da sala
  ou do servidor ([CHAMADAS.md](CHAMADAS.md)).

## IPv4 e IPv6

- **Mídia UDP (porta 47800 do host e a porta efêmera do viewer): dual-mode.** Quando o Windows suporta IPv6, os sockets
  são IPv6 com `DualMode` e atendem IPv4 e IPv6 juntos; um viewer IPv4 aparece como endereço IPv4 mapeado
  (`MediaEndpoints`). `SCREENFLOW_UDP_IPV4=1` (ou `true`) volta a mídia para IPv4.
- **O resto é só IPv4**: a sala UDP 47802 (`NetworkRoom` abre um socket `InterNetwork`), a descoberta por broadcast, o
  canal de controle TCP 47801, os arquivos (47803) e o servidor embutido. Endereços IPv6 digitados não servem para essas
  partes.
- Na prática, hoje o caminho completo (conectar, assistir, conversar) é IPv4; o IPv6 só entra no transporte da mídia.
- O dual-mode foi medido apenas por testes no Linux sem IPv6; falta validar em Windows real, em Radmin/Tailscale e com
 viewer IPv4 contra host IPv6.
- Pendente: listeners TCP dual-mode e anúncio de endereço IPv6 na sala e na descoberta.

## NAT e firewall

- Os caminhos acima já resolvem o NAT: Radmin e Tailscale entregam um endereço virtual alcançável, e na LAN não há NAT.
- **Quem transmite** precisa das regras de entrada (instalador ou "Liberar portas"); cada uma vale para uma porta e só para
  o `ScreenFlow.exe`.
- **Quem assiste** não precisa de regra de entrada: logo depois de receber o `Welcome`, o viewer manda um pacote `Probe`
  para a porta de mídia do host. Esse primeiro pacote abre o estado do firewall (e do NAT, se houver) para a resposta chegar
  na porta efêmera. Antes ele só saía cerca de 1 s depois. O viewer repete a sonda a cada 1 s enquanto a sessão dura, para manter o caminho aberto.
  Pelo servidor ScreenFlow (2.0.1), o viewer manda junto um sinal assinado, e o servidor envia a mídia para o endereço de
  onde esse sinal chega (um NAT pode trocar a porta que o app informou).
- Isso só foi validado por testes e pelo CI; o comportamento com o firewall de um PC real ainda precisa ser conferido.

## O que não existe

- **NAT traversal pela internet**: o app não usa STUN nem UPnP. Sem Radmin, Tailscale, LAN ou um servidor ScreenFlow ao
  alcance de todos, dois PCs atrás de NATs diferentes não se conectam.
- **Chamadas e salas fora de uma sala ou servidor em comum**: dependem de componentes externos que o projeto não tem
  ([CHAMADAS.md](CHAMADAS.md)).
- **Contas no servidor**: ele é protegido por uma senha só ([SERVIDOR.md](SERVIDOR.md)).

## Diagnóstico

```
ScreenFlow.exe --diagnostico
```

Grava `%LOCALAPPDATA%\ScreenFlow\logs\diagnostico-AAAAMMDD-HHMMSS.txt` e sai. O relatório lista:

- **REDE**: o Radmin VPN (endereço, máscara, velocidade), cada adaptador (ativo ou não, endereço), as portas de mídia,
  controle, descoberta e arquivos em uso, se as regras do firewall dessas quatro portas existem e o upload medido (use
  **Testar banda** com alguém conectado).
- Hardware, codecs do FFmpeg, encoders que abriram (e o motivo dos que não abriram) e o perfil recomendado.

O relatório de hoje não lista as portas do servidor embutido nem diz se a mídia está em IPv6 ou IPv4. O mesmo texto aparece em
**Configurações › Rede e diagnóstico**; os logs completos ficam na mesma pasta (`screenflow-*.log`).

Para testar o caminho entre dois PCs: `ping 26.x.x.x` (Radmin) ou `ping 100.x.x.x` (Tailscale); `tailscale ping <nome>`
mostra se a conexão é direta ou passa pelo relay (DERP), que tem menos banda. No viewer, F3 mostra FPS, latência e perda, e
no host **Testar banda** mede o upload até aquele viewer.
