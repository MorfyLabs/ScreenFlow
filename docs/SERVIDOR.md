# Servidor ScreenFlow

Com um servidor, o chat, a voz, os arquivos e as transmissões passam por um PC (ou uma VPS) onde todos entram. Quem
transmite manda uma cópia só. Se o servidor não responder, a sala volta a falar direto, pelo Radmin VPN, Tailscale ou
rede local.

## Ligar o servidor

- **Neste PC:** no app, Configurações › Servidor ScreenFlow › **Este PC é o servidor**.
- **Numa máquina só para isso (Linux ou Windows):** compile e rode o programa dedicado.

```bash
cd rust
cargo build --locked --release -p screenflow-server
./target/release/screenflow-servidor --nome "Meu servidor" --senha "uma senha forte"
```

`--ajuda` mostra todas as opções. No Linux, `deploy/linux/screenflow-servidor.service` é um serviço do systemd pronto e
`deploy/vps/migrate-to-rust-2.0.0.sh` troca uma instalação antiga (1.8.x) pela atual.

Portas: **47810/TCP**, **47811/UDP** e **47812/UDP**.

## Instalador que já vem conectado

No GitHub, em Settings › Secrets and variables › Actions, crie `SCREENFLOW_SERVIDOR` (endereço) e `SCREENFLOW_SENHA`.
O instalador gerado no release liga uma instalação nova a esse servidor. **Quem baixar o instalador consegue extrair os
dois** (vão só embaralhados) e entrar no servidor. Para tirar o acesso, troque a senha no servidor.

## Entrar

Configurações › Servidor ScreenFlow › **Entrar num servidor**, com o endereço e a senha. A senha vale para todos; não
há contas. Use uma senha forte, principalmente se o servidor estiver aberto na internet.
