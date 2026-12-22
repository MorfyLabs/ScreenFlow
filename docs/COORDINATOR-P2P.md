# ScreenFlow Coordinator (P2P)

O Coordinator é um serviço separado do servidor legado screenflow-servidor. Seu trabalho é autenticar participantes, manter presença temporária e trocar os endereços de conexão entre os dispositivos de uma sala.

**O Coordinator não recebe nem encaminha áudio, vídeo ou arquivos.** O socket UDP do serviço aceita exclusivamente pacotes de registro autenticados por cookie. Pacotes de sondagem P2P e datagramas de mídia não são retransmitidos.

## Portas padrão

| Protocolo | Porta | Finalidade |
|---|---:|---|
| TCP | 47820 | Handshake autenticado, presença, salas e sinalização cifrada |
| UDP | 47821 | Registro do endpoint UDP observado pelo servidor |

As duas portas são configuráveis. O serviço pode ser iniciado com binds IPv4 ou IPv6. O padrão [::] usa o comportamento dual-stack do sistema operacional; confirme que o host aceita IPv4-mapped IPv6 antes de publicar a instalação. Quando o socket UDP usa um bind curinga, configure também o IP público da VPS com --udp-advertise-ip. Esse é o endereço que os clientes recebem em Welcome; não é o IP do cliente.

## Segurança do canal de controle

1. Cliente e servidor trocam chaves efêmeras ECDH P-256.
2. O servidor envia um nonce aleatório.
3. O cliente prova conhecimento do token compartilhado com HMAC derivado do segredo ECDH e da transcrição.
4. As mensagens TCP seguintes usam AES-256-GCM, chaves distintas por direção e sequência monotônica.
5. O cookie de registro UDP é aleatório por conexão e só é entregue dentro do canal TCP cifrado.
6. UUIDs identificam peer e sala. Salas têm limite de 64 participantes.

Use um token aleatório forte com pelo menos 20 bytes. Em produção, prefira 32 bytes ou mais. Não passe o token como argumento da linha de comando: o processo aceita a variável de ambiente SCREENFLOW_COORDINATOR_TOKEN.

## Descoberta e hole punching

O cliente registra o mesmo socket UDP que pretende usar para a mídia. O Coordinator observa o endereço de origem do datagrama e devolve esse candidato pelo canal TCP cifrado como ServerMessage::SelfCandidate. Os candidatos locais informados pelo cliente e o candidato observado são compartilhados com os pares da sala.

Depois de receber os candidatos do outro peer, o cliente pode enviar sondagens UDP diretamente para eles usando CoordinatorClient::punch_udp. Esses pacotes são peer-to-peer: o Coordinator não os encaminha.

O endpoint observado pelo Coordinator é um candidato server-reflexive relativo àquele destino. Alguns NATs, firewalls e cenários CGNAT usam mapeamentos dependentes do destino ou bloqueiam UDP; nesses casos o hole punching pode falhar. Esta primeira versão não implementa TURN nem um relay de mídia. A aplicação deve detectar a falha e mostrar o estado de conectividade em vez de alegar que conectou.

## Compilação e execução

Na pasta rust/:

~~~bash
cargo build -p screenflow-coordinator --release
~~~

Configure o token no ambiente do serviço:

~~~bash
export SCREENFLOW_COORDINATOR_TOKEN="$(openssl rand -hex 32)"
./target/release/screenflow-coordinator --udp-advertise-ip 189.12.83.71
~~~

Para verificar as opções:

~~~bash
./target/release/screenflow-coordinator --help
~~~

Exemplo de unidade systemd (ajuste o usuário e o caminho do binário):

~~~ini
[Unit]
Description=ScreenFlow P2P Coordinator
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=screenflow
Group=screenflow
EnvironmentFile=/etc/screenflow/coordinator.env
ExecStart=/opt/screenflow/screenflow-coordinator
Restart=on-failure
RestartSec=3
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/lib/screenflow-coordinator

[Install]
WantedBy=multi-user.target
~~~

Arquivo /etc/screenflow/coordinator.env (permissão 0600):

~~~bash
SCREENFLOW_COORDINATOR_TOKEN=COLOQUE_AQUI_UM_TOKEN_ALEATORIO_DE_64_HEXADECIMAIS
~~~

Firewall sugerido depois de confirmar o bind efetivo:

~~~bash
ufw allow 47820/tcp
ufw allow 47821/udp
~~~

Não abra essas portas antes de instalar e conferir ss -tulpn.

## Estado desta entrega

Esta entrega adiciona o serviço, o protocolo cifrado, o cliente reutilizável e um teste local de dois peers que confirma descoberta de endpoints e envio UDP direto. Ela **não substitui ainda** o fluxo de conexão do screenflow-session nem a interface do screenflow-app. A integração precisa reutilizar o socket UDP de mídia já existente, iniciar o registro/keepalive no ciclo de vida da sessão, processar sondagens recebidas e negociar chaves de mídia de ponta a ponta entre transmissor e espectador.

O servidor legado permanece intocado. Não faça merge desta mudança nem publique a VPS como backend do app até a integração do cliente e os testes entre redes reais passarem.
