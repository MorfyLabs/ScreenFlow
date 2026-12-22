#!/usr/bin/env bash
set -Eeuo pipefail

# Migração de teste da VPS para o relay Rust 2.0.1 do ScreenFlow.
# Faz backup, remove o Coordinator experimental ainda não integrado e instala
# screenflow-servidor 2.0.1. Preserva o histórico e os canais do servidor.
# Execute como root.

REPO_URL="https://github.com/MorfyLabs/ScreenFlow.git"
BRANCH="main"
SERVER_NAME="ScreenFlow VPS"
SERVER_PORT="47810"
MAX_STREAMS="4"
MAX_VIEWERS="20"
MAX_PEERS="64"
PUBLIC_IP="${PUBLIC_IP:-$(hostname -I | awk '{print $1}')}"  # só aparece na mensagem final; dá para informar na chamada
SERVICE="screenflow-servidor"
COORDINATOR_SERVICE="screenflow-coordinator"
SERVER_USER="screenflow-server"
SERVER_GROUP="screenflow-server"
ENV_DIR="/etc/screenflow"
SERVER_ENV="$ENV_DIR/server.env"
SERVER_UNIT="/etc/systemd/system/${SERVICE}.service"
COORDINATOR_UNIT="/etc/systemd/system/${COORDINATOR_SERVICE}.service"
SERVER_BIN="/usr/local/bin/screenflow-servidor"
BACKUP_ROOT="/var/backups/screenflow"
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
BACKUP_DIR="$BACKUP_ROOT/$STAMP"
BUILD_DIR=""

log() { printf '\n[ScreenFlow 2.0.1] %s\n' "$*"; }
die() { printf '\nERRO: %s\n' "$*" >&2; exit 1; }
cleanup() {
  if [[ -n "$BUILD_DIR" && -d "$BUILD_DIR" ]]; then
    rm -rf -- "$BUILD_DIR"
  fi
}
trap cleanup EXIT

[[ "$EUID" -eq 0 ]] || die "Execute como root: sudo bash screenflow-v2-vps-migrate.sh"

cat <<'BANNER'
============================================================
 ScreenFlow VPS: migração para o servidor Rust 2.0.1
============================================================

Este script vai:
  1. Compilar o servidor Rust 2.0.1 a partir da branch de migração.
  2. Fazer backup da instalação atual, incluindo dados e segredos.
  3. Remover o serviço Coordinator experimental, que ainda não
     está integrado ao aplicativo Rust.
  4. Substituir o servidor antigo pelo relay Rust 2.0.1.

O histórico do chat e os canais serão preservados em backup e
continuarão em /var/lib/screenflow-servidor.
O checkout /opt/ScreenFlow não será apagado.

ATENÇÃO: esta é uma instalação de teste baseada numa PR ainda
em rascunho, não uma release estável publicada.
BANNER

read -r -p 'Para continuar, digite MIGRAR-SCREENFLOW-2.0.0: ' APPROVAL
[[ "$APPROVAL" == "MIGRAR-SCREENFLOW-2.0.0" ]] || die "Operação cancelada. Nada foi removido."

printf '\nDefina uma senha nova para o servidor (12 a 128 caracteres; letras, números, ponto, _ ou -).\n'
while true; do
  read -r -s -p 'Nova senha do servidor: ' SERVER_PASSWORD
  printf '\n'
  read -r -s -p 'Repita a senha: ' SERVER_PASSWORD_CONFIRM
  printf '\n'
  [[ "$SERVER_PASSWORD" == "$SERVER_PASSWORD_CONFIRM" ]] || { echo 'As senhas não coincidem.'; continue; }
  [[ "$SERVER_PASSWORD" =~ ^[A-Za-z0-9._-]{12,128}$ ]] || { echo 'Use de 12 a 128 caracteres: letras, números, ponto, _ ou -.'; continue; }
  break
done
unset SERVER_PASSWORD_CONFIRM

log "Instalando dependências de compilação."
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends build-essential pkg-config curl git ca-certificates openssl ufw

if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then
  log "Instalando Rust estável via rustup."
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
fi
export PATH="/root/.cargo/bin:/usr/local/cargo/bin:$PATH"
command -v cargo >/dev/null 2>&1 || die "Cargo não ficou disponível."
command -v rustc >/dev/null 2>&1 || die "rustc não ficou disponível."
rustup toolchain install stable --profile minimal
rustup default stable

log "Baixando o código da main e compilando somente o servidor de mídia/sala."
BUILD_DIR="$(mktemp -d /opt/screenflow-v2-build.XXXXXX)"
git clone --depth 1 --single-branch --branch "$BRANCH" "$REPO_URL" "$BUILD_DIR/source"
(
  cd "$BUILD_DIR/source/rust"
  cargo build --locked --release -p screenflow-server
)
BUILT_BIN="$BUILD_DIR/source/rust/target/release/screenflow-servidor"
[[ -x "$BUILT_BIN" ]] || die "O binário screenflow-servidor não foi gerado."
VERSION_OUTPUT="$("$BUILT_BIN" --versao 2>&1)"
printf '%s\n' "$VERSION_OUTPUT"
grep -q '2\.0\.1' <<<"$VERSION_OUTPUT" || die "O binário compilado não informou versão 2.0.1. Nada foi substituído."

log "Fazendo backup da instalação antiga antes de alterar serviços."
install -d -m 0700 "$BACKUP_DIR"
BACKUP_PATHS=()
for path in \
  etc/systemd/system/screenflow-servidor.service \
  etc/systemd/system/screenflow-coordinator.service \
  etc/screenflow \
  opt/screenflow-servidor \
  opt/screenflow-coordinator-build \
  usr/local/bin/screenflow-coordinator \
  var/lib/screenflow-servidor \
  var/lib/screenflow-coordinator; do
  [[ -e "/$path" ]] && BACKUP_PATHS+=("$path")
done
if (("${#BACKUP_PATHS[@]}")); then
  tar -C / -czpf "$BACKUP_DIR/instalacao-anterior.tar.gz" "${BACKUP_PATHS[@]}"
fi
chmod 0600 "$BACKUP_DIR"/* 2>/dev/null || true

log "Parando serviços antigos."
systemctl disable --now "$COORDINATOR_SERVICE" 2>/dev/null || true
systemctl disable --now "$SERVICE" 2>/dev/null || true

log "Removendo somente os componentes antigos identificados."
rm -f "$COORDINATOR_UNIT" /usr/local/bin/screenflow-coordinator
rm -rf /opt/screenflow-coordinator-build /opt/screenflow-servidor
rm -f "$SERVER_UNIT" "$ENV_DIR/coordinator.env"

if ! getent group "$SERVER_GROUP" >/dev/null 2>&1; then
  groupadd --system "$SERVER_GROUP"
fi
if ! id "$SERVER_USER" >/dev/null 2>&1; then
  useradd --system --gid "$SERVER_GROUP" --home-dir /var/lib/screenflow-servidor --shell /usr/sbin/nologin "$SERVER_USER"
fi
install -d -o "$SERVER_USER" -g "$SERVER_GROUP" -m 0750 /var/lib/screenflow-servidor
install -d -o root -g "$SERVER_GROUP" -m 0750 "$ENV_DIR"

log "Instalando o binário Rust 2.0.1."
install -o root -g root -m 0755 "$BUILT_BIN" "$SERVER_BIN"

# EnvironmentFile do systemd. A senha foi restringida a caracteres seguros para este formato.
(umask 027; printf 'SCREENFLOW_NOME=%s\nSCREENFLOW_SENHA=%s\nSCREENFLOW_ENDERECO=0.0.0.0\nSCREENFLOW_PORTA=%s\nSCREENFLOW_PASTA=/var/lib/screenflow-servidor\n' \
  "$SERVER_NAME" "$SERVER_PASSWORD" "$SERVER_PORT" > "$SERVER_ENV")
unset SERVER_PASSWORD
chown root:"$SERVER_GROUP" "$SERVER_ENV"
chmod 0640 "$SERVER_ENV"

cat > "$SERVER_UNIT" <<UNIT
[Unit]
Description=Servidor ScreenFlow Rust 2.0.1 (relay de mídia e sala)
Wants=network-online.target
After=network-online.target

[Service]
Type=simple
User=$SERVER_USER
Group=$SERVER_GROUP
EnvironmentFile=$SERVER_ENV
ExecStart=$SERVER_BIN --max-transmissoes $MAX_STREAMS --max-assistindo $MAX_VIEWERS --max-pessoas $MAX_PEERS
Restart=on-failure
RestartSec=3
TimeoutStopSec=20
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
StateDirectory=screenflow-servidor
StateDirectoryMode=0750
ReadWritePaths=/var/lib/screenflow-servidor
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
UNIT
chmod 0644 "$SERVER_UNIT"

# Preserva a pasta de dados antiga e dá acesso ao novo usuário do serviço.
chown -R "$SERVER_USER:$SERVER_GROUP" /var/lib/screenflow-servidor

systemctl daemon-reload
systemctl enable --now "$SERVICE"

log "Configurando UFW sem ativar o firewall automaticamente."
if ufw status 2>/dev/null | grep -q '^Status: active'; then
  ufw allow "$SERVER_PORT/tcp" >/dev/null
  ufw allow "$((SERVER_PORT + 1))/udp" >/dev/null
  ufw allow "$((SERVER_PORT + 2))/udp" >/dev/null
else
  echo "UFW está inativo; não vou ativá-lo automaticamente para evitar bloquear seu SSH."
fi

log "Validando versão, serviço e portas."
systemctl is-active --quiet "$SERVICE" || {
  systemctl --no-pager --full status "$SERVICE" || true
  journalctl -u "$SERVICE" -n 80 --no-pager || true
  die "O servidor não iniciou. O backup está em $BACKUP_DIR."
}
ss -lntup | grep -E ':(47810|47811|47812)([[:space:]]|$)' || true
systemctl --no-pager --full status "$SERVICE" | sed -n '1,18p'

log "Migração concluída."
printf 'Servidor: %s (Rust 2.0.1)\n' "$SERVER_BIN"
printf 'IP público: %s\n' "$PUBLIC_IP"
printf 'Porta do controle: TCP %s\n' "$SERVER_PORT"
printf 'Portas de mídia/sala: UDP %s e %s\n' "$((SERVER_PORT + 1))" "$((SERVER_PORT + 2))"
printf 'Backup da instalação anterior: %s\n' "$BACKUP_DIR"
printf 'Logs: journalctl -u %s -f\n' "$SERVICE"
printf '\nNo ScreenFlow, use o endereço %s:%s e a nova senha cadastrada.\n' "$PUBLIC_IP" "$SERVER_PORT"
printf '\nIMPORTANTE: libere TCP 47810 e UDP 47811-47812 também no firewall de rede da Hostinger.\n'
printf 'IMPORTANTE: o Coordinator experimental foi removido. Ele ainda não está integrado ao cliente do app; o relay Rust 2.0.1 é o caminho funcional por servidor.\n'
