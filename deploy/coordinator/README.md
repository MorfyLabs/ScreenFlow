# Instalação do ScreenFlow Coordinator na VPS

Este instalador prepara um serviço persistente de **teste** no Ubuntu. Ele não instala nem atualiza o aplicativo ScreenFlow.

## Pré-requisitos

- Repositório `MorfyLabs/ScreenFlow` já clonado em `/opt/ScreenFlow`.
- Ubuntu com Git, Rust/Cargo, OpenSSL, systemd, UFW e `ss`.
- Acesso root/sudo.
- O IPv4 público configurado no script precisa corresponder ao IPv4 real da VPS.

## Executar uma vez na VPS

No terminal da VPS:

```bash
cd /opt/ScreenFlow
git fetch origin feat/screenflow-coordinator-p2p
git show FETCH_HEAD:deploy/coordinator/install-coordinator.sh > /tmp/install-screenflow-coordinator.sh
sudo bash /tmp/install-screenflow-coordinator.sh
```

Por padrão, o instalador anuncia `189.12.83.71`, TCP `47820` e UDP `47821`. Para outra VPS/IP ou portas diferentes, defina as variáveis antes de executar o script, por exemplo:

```bash
sudo env SCREENFLOW_COORDINATOR_PUBLIC_IPV4=SEU_IPV4 SCREENFLOW_COORDINATOR_TCP_PORT=47820 SCREENFLOW_COORDINATOR_UDP_PORT=47821 bash /tmp/install-screenflow-coordinator.sh
```

O script busca a branch em um Git worktree separado, compila em release, instala `/usr/local/bin/screenflow-coordinator`, cria o usuário de serviço `screenflow`, gera um segredo aleatório guardado em `/etc/screenflow/coordinator.env`, configura o systemd e libera TCP/UDP no UFW. Ele preserva o checkout principal em `/opt/ScreenFlow`.

## Firewall da Hostinger

Além do UFW, confira o firewall de rede da Hostinger e libere:
- Entrada TCP `47820`
- Entrada UDP `47821`

Não é possível alterar o firewall externo da Hostinger por este instalador.

## Verificação

```bash
systemctl status screenflow-coordinator --no-pager
ss -lntup | grep -E '47820|47821'
journalctl -u screenflow-coordinator -n 60 --no-pager
ufw status numbered
```

O segredo em `/etc/screenflow/coordinator.env` é exclusivo da VPS: não publique, não cole em issue/PR e não o embuta no APK/EXE.

## Atualizar o binário do Coordinator

Execute novamente os três comandos de instalação acima. O script recompila a versão da branch e reinicia o serviço. Ele mantém o segredo existente.

## Limites importantes

Esta etapa coloca o Coordinator online para testes de controle e descoberta. O protocolo atual exige um token compartilhado no cliente, então ele **ainda não deve ser distribuído em um aplicativo público**: embutir o token no APK/EXE permitiria extraí-lo. Antes do lançamento do app, a integração precisa trocar essa autenticação por credenciais de cliente apropriadas, integrar o ciclo de vida da sessão e testar hole punching em redes reais. O Coordinator não encaminha áudio/vídeo e não implementa TURN/relay de fallback.
