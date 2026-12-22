#!/usr/bin/env bash
set -Eeuo pipefail

# Instala o Coordinator como serviço persistente de TESTE.
# Não integra o aplicativo ScreenFlow e não configura o firewall externo da Hostinger.

REPO_DIR="${SCREENFLOW_REPO_DIR:-/opt/ScreenFlow}"
BUILD_DIR="${SCREENFLOW_BUILD_DIR:-/opt/screenflow-coordinator-build}"
BRANCH="${SCREENFLOW_COORDINATOR_BRANCH:-feat/screenflow-coordinator-p2p}"
PUBLIC_IPV4="${SCREENFLOW_COORDINATOR_PUBLIC_IPV4:-189.12.83.71}"
TCP_PORT="${SCREENFLOW_COORDINATOR_TCP_PORT:-47820}"
UDP_PORT="${SCREENFLOW_COORDINATOR_UDP_PORT:-47821}"
SERVICE_USER="screenflow"
SERVICE_NAME="screenflow-coordinator"
ENV_DIR="/etc/screenflow"
ENV_FILE="$ENV_DIR/coordinator.env"
UNIT_FILE="/etc/systemd/system/${SERVICE_NAME}.service"

log() { printf '\n[ScreenFlow Coordinator] %s\n' "$*"; }
die() { printf '\nERRO: %s\n' "$*" >&2; exit 1; }

[[ "${EUID}" -eq 0 ]] || die "Execute como root: sudo bash deploy/coordinator/install-coordinator.sh"

export PATH="/root/.cargo/bin:/usr/local/cargo/bin:$PATH"
for cmd in git cargo rustc openssl systemctl ufw ss install; do
  command -v "$cmd" >/dev/null 2>&1 || die "Comando obrigatório não encontrado: $cmd"
done

[[ -d "$REPO_DIR/.git" ]] || die "Repositório não encontrado em $REPO_DIR. Ajuste SCREENFLOW_REPO_DIR."
[[ "$PUBLIC_IPV4" =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ ]] || die "SCREENFLOW_COORDINATOR_PUBLIC_IPV4 precisa ser um IPv4 literal."
[[ "$TCP_PORT" =~ ^[0-9]+$ && "$UDP_PORT" =~ ^[0-9]+$ ]] || die "Portas inválidas."
(( TCP_PORT >= 1024 && TCP_PORT <= 65535 && UDP_PORT >= 1024 && UDP_PORT <= 65535 )) || die "Use portas entre 1024 e 65535."

log "Buscando a branch $BRANCH sem alterar o checkout atual do repositório."
git -C "$REPO_DIR" fetch --depth=1 origin "$BRANCH"

if [[ -e "$BUILD_DIR" ]]; then
  if git -C "$REPO_DIR" worktree list --porcelain | grep -Fq "worktree $BUILD_DIR"; then
    git -C "$REPO_DIR" worktree remove --force "$BUILD_DIR"
  else
    die "$BUILD_DIR já existe e não é um worktree reconhecido. Não vou apagar esse diretório."
  fi
fi

git -C "$REPO_DIR" worktree add --detach "$BUILD_DIR" FETCH_HEAD

log "Compilando o Coordinator em modo release."
(
  cd "$BUILD_DIR/rust"
  cargo build -p screenflow-coordinator --release
)

[[ -x "$BUILD_DIR/rust/target/release/screenflow-coordinator" ]] || die "Binário compilado não foi encontrado."

log "Criando usuário de serviço sem login interativo."
if ! id "$SERVICE_USER" >/dev/null 2>&1; then
  useradd --system --home-dir /var/lib/screenflow-coordinator --shell /usr/sbin/nologin "$SERVICE_USER"
fi
install -d -o "$SERVICE_USER" -g "$SERVICE_USER" -m 0750 /var/lib/screenflow-coordinator
install -d -o root -g "$SERVICE_USER" -m 0750 "$ENV_DIR"

if [[ ! -f "$ENV_FILE" ]]; then
  log "Gerando token aleatório e armazenando-o somente na VPS."
  TOKEN="$(openssl rand -hex 32)"
  (umask 027; printf 'SCREENFLOW_COORDINATOR_TOKEN=%s\n' "$TOKEN" > "$ENV_FILE")
  unset TOKEN
  chown root:"$SERVICE_USER" "$ENV_FILE"
  chmod 0640 "$ENV_FILE"
else
  grep -q '^SCREENFLOW_COORDINATOR_TOKEN=.' "$ENV_FILE" || die "$ENV_FILE existe, mas não contém SCREENFLOW_COORDINATOR_TOKEN. Corrija-o manualmente sem compartilhar o segredo."
  chown root:"$SERVICE_USER" "$ENV_FILE"
  chmod 0640 "$ENV_FILE"
fi

log "Instalando o binário e a unidade systemd."
install -o root -g root -m 0755 "$BUILD_DIR/rust/target/release/screenflow-coordinator" /usr/local/bin/screenflow-coordinator
cat > "$UNIT_FILE" <<UNIT
[Unit]
Description=ScreenFlow P2P Coordinator (ambiente de teste)
Wants=network-online.target
After=network-online.target

[Service]
Type=simple
User=$SERVICE_USER
Group=$SERVICE_USER
EnvironmentFile=$ENV_FILE
ExecStart=/usr/local/bin/screenflow-coordinator --tcp 0.0.0.0:$TCP_PORT --udp 0.0.0.0:$UDP_PORT --udp-advertise-ip $PUBLIC_IPV4
Restart=on-failure
RestartSec=3
TimeoutStopSec=15
UMask=0077
NoNewPrivileges=true
PrivateTmp=true
PrivateDevices=true
ProtectSystem=strict
ProtectHome=true
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectControlGroups=true
LockPersonality=true
RestrictSUIDSGID=true
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
StateDirectory=screenflow-coordinator
StateDirectoryMode=0750

[Install]
WantedBy=multi-user.target
UNIT
chmod 0644 "$UNIT_FILE"
systemctl daemon-reload
systemctl enable "$SERVICE_NAME"
systemctl restart "$SERVICE_NAME" 2>/dev/null || systemctl start "$SERVICE_NAME"

log "Liberando SSH e as duas portas do Coordinator no UFW."
ufw allow 22/tcp >/dev/null
ufw allow "$TCP_PORT/tcp" >/dev/null
ufw allow "$UDP_PORT/udp" >/dev/null
if ufw status | grep -q '^Status: inactive'; then
  ufw --force enable >/dev/null
fi

log "Validando o serviço e os sockets locais."
systemctl is-active --quiet "$SERVICE_NAME" || {
  systemctl --no-pager --full status "$SERVICE_NAME" || true
  journalctl -u "$SERVICE_NAME" -n 60 --no-pager || true
  die "O serviço não iniciou. Veja os logs acima."
}
ss -lntup | grep -E ":($TCP_PORT|$UDP_PORT)([[:space:]]|$)" || true

log "Instalação concluída no modo de teste."
printf 'Endpoint TCP: %s:%s\nEndpoint UDP: %s:%s\n' "$PUBLIC_IPV4" "$TCP_PORT" "$PUBLIC_IPV4" "$UDP_PORT"
printf 'Serviço: systemctl status %s --no-pager\n' "$SERVICE_NAME"
printf 'Logs: journalctl -u %s -f\n' "$SERVICE_NAME"
printf 'Segredo armazenado em: %s (não copie nem compartilhe o conteúdo)\n' "$ENV_FILE"
printf '\nIMPORTANTE: libere TCP %s e UDP %s também no Firewall da Hostinger, caso ele esteja ativo.\n' "$TCP_PORT" "$UDP_PORT"
printf 'IMPORTANTE: esta instalação não integra o app; o Coordinator ainda não recebe mídia nem faz relay.\n'
