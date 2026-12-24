#!/usr/bin/env bash
# Atualiza o screenflow-servidor desta VPS para a tag v2.1.2, com backup e volta automática.
# Uso (como root): bash atualizar-servidor.sh
# Não mexe em senha, portas, firewall, unit do systemd nem nos dados.
set -Eeuo pipefail

REPO_URL="${REPO_URL:-https://github.com/MorfyLabs/ScreenFlow.git}"
TAG="v2.1.2"
VERSION="2.1.2"
COMMIT="26e43dd8e90c6654254522e92d90ba7e3f495180"
SERVICE="${SERVICE:-screenflow-servidor}"
BACKUP_ROOT="${BACKUP_ROOT:-/var/backups/screenflow}"
WAIT="${WAIT:-12}" # segundos observando o serviço novo (Restart=on-failure esconde queda repetida)

STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
BACKUP="$BACKUP_ROOT/$STAMP"
BUILD=""
BIN=""
SWAPPED=0
STOPPED=0

install -d -m 0700 "$BACKUP_ROOT" "$BACKUP"
REPORT="$BACKUP/relatorio.txt"
# O registro continua mesmo se a conexão SSH cair no meio (senão a volta automática pararia junto).
trap '' PIPE
exec > >(trap '' HUP INT TERM; tee -a "$REPORT") 2>&1

log() { printf '\n== %s\n' "$*"; }
die() { printf '\nERRO: %s\n' "$*" >&2; exit 1; }
show() { systemctl show "$SERVICE" -p "$1" --value; }
redact() { sed -E -e 's/(--senha[= ])[^ ;"]+/\1***/g' -e 's/^([[:space:]]*Environment=).*/\1***/' -e 's/((SENHA|PASSWORD|TOKEN|SECRET)[A-Z_]*=)[^ ]+/\1***/g'; }
version_of() { timeout 10 "$1" --versao 2>&1 | head -n 1 || true; }
# Portas em que o processo está escutando: "tcp 47810", "udp 47811"...
ports_of() { ss -H -lntup | grep -E "pid=$1," | awk '{ n = split($5, a, ":"); print $1, a[n] }' | sort -u; }

rollback() {
  log "VOLTANDO para o servidor anterior"
  systemctl stop "$SERVICE" || true
  if [[ -f "$BACKUP/servidor.anterior" ]]; then
    cp -p "$BACKUP/servidor.anterior" "$BIN.volta" && mv -f "$BIN.volta" "$BIN"
  fi
  systemctl reset-failed "$SERVICE" 2>/dev/null || true
  systemctl start "$SERVICE" || true
  sleep 3
  if systemctl is-active --quiet "$SERVICE"; then
    echo "Servidor anterior de volta e ativo: $(version_of "$BIN")"
  else
    echo "ATENÇÃO: o servidor anterior NÃO subiu. Veja: journalctl -u $SERVICE -n 80"
  fi
}

finish() {
  local code=$?
  trap - EXIT HUP INT TERM
  set +e
  if (( code != 0 )); then
    if (( SWAPPED || STOPPED )); then rollback; fi
    printf '\nRESULTADO: NÃO ATUALIZADO (saída %s). Relatório: %s\n' "$code" "$REPORT"
  fi
  [[ -n "$BUILD" ]] && rm -rf -- "$BUILD"
  [[ -n "$BIN" ]] && rm -f -- "$BIN.novo" "$BIN.volta"
  exit "$code"
}
trap finish EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

[[ "$(id -u)" -eq 0 || -n "${ALLOW_NON_ROOT:-}" ]] || die "Rode como root."
for tool in systemctl ss git sha256sum tar timeout; do
  command -v "$tool" >/dev/null || die "Falta o comando '$tool'."
done

# ---------- 1. Auditoria ----------
log "Sistema"
ARCH="$(uname -m)"
echo "Arquitetura: $ARCH   Kernel: $(uname -r)"
grep -E '^PRETTY_NAME=' /etc/os-release || true

log "Serviço atual"
systemctl is-active --quiet "$SERVICE" || die "$SERVICE não está ativo. Nada foi alterado."
PID="$(show MainPID)"
[[ "$PID" =~ ^[1-9][0-9]*$ ]] || die "Não achei o processo do serviço."
BIN="$(readlink -f "/proc/$PID/exe")"
[[ -f "$BIN" ]] || die "Não achei o executável em uso ($BIN). Foi apagado? Reinicie o serviço e tente de novo."
EXEC_LINE="$(show ExecStart)"
UNIT_PATH="$(sed -n 's/.*path=\([^ ;]*\).*/\1/p' <<<"$EXEC_LINE" | head -n 1)"
[[ -z "$UNIT_PATH" || "$(readlink -f "$UNIT_PATH")" == "$BIN" ]] \
  || die "O systemd aponta para $UNIT_PATH, mas o processo usa $BIN. Confira antes de atualizar."
RUN_USER="$(show User)"
FRAGMENT="$(show FragmentPath)"
DROPINS="$(show DropInPaths)"
ENV_FILES="$(show EnvironmentFiles | sed 's/ (ignore_errors=[a-z]*)//g')"
OLD_VERSION="$(version_of "$BIN")"
PORTS_BEFORE="$(ports_of "$PID")"
# A pasta de dados: a variável do ambiente do processo manda; senão as do systemd.
DATA_DIR="$(tr '\0' '\n' < "/proc/$PID/environ" | sed -n 's/^SCREENFLOW_PASTA=//p' | head -n 1)"
[[ -n "$DATA_DIR" ]] || DATA_DIR="$(tr '\0' '\n' < "/proc/$PID/environ" | sed -n 's/^STATE_DIRECTORY=//p' | head -n 1 | cut -d: -f1)"
[[ -n "$DATA_DIR" ]] || DATA_DIR="/var/lib/screenflow-servidor"

systemctl cat "$SERVICE" | redact
echo "Executável: $BIN"
echo "Usuário: ${RUN_USER:-(definido pelo systemd)}"
echo "Arquivos de ambiente: ${ENV_FILES:-nenhum}"
echo "Pasta de dados: $DATA_DIR"
echo "Versão atual: $OLD_VERSION"
echo "Portas do processo:"; echo "$PORTS_BEFORE"
[[ -n "$PORTS_BEFORE" ]] || die "Não consegui ver as portas do processo."

# ---------- 2. Compilação (o servidor atual continua no ar) ----------
log "Baixando a tag $TAG"
export PATH="$HOME/.cargo/bin:/usr/local/cargo/bin:$PATH"
if ! command -v cargo >/dev/null || ! command -v cc >/dev/null; then
  die "Falta compilador. Instale com: apt-get install -y build-essential && curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal"
fi
BUILD="$(mktemp -d "${TMPDIR:-/var/tmp}/screenflow-build.XXXXXX")"
git clone -q --depth 1 --branch "$TAG" "$REPO_URL" "$BUILD/src"
GOT="$(git -C "$BUILD/src" rev-parse HEAD)"
[[ "$GOT" == "$COMMIT" ]] || die "A tag $TAG aponta para $GOT, esperado $COMMIT."
echo "Tag $TAG, commit $GOT"
cd "$BUILD/src/rust"
rustup toolchain install stable --profile minimal -c clippy >/dev/null 2>&1 || true
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-stable}"

log "Testes do servidor"
TESTS=(cargo test --release --locked -q -p screenflow-server -p screenflow-security -p screenflow-protocol -p screenflow-room -p screenflow-net)
# Um teste compara com o nome da máquina onde os dados dele foram gravados ("vm"). Os testes rodam com esse nome
# só dentro deles (namespace próprio): o nome da VPS não muda e nenhum teste é pulado.
if command -v unshare >/dev/null && unshare --uts true 2>/dev/null; then
  unshare --uts sh -c 'hostname vm && exec "$@"' testes "${TESTS[@]}"
else
  "${TESTS[@]}"
fi
log "Clippy"
if cargo clippy --version >/dev/null 2>&1; then
  cargo clippy --release --locked -q -p screenflow-server --all-targets -- -D warnings
  CLIPPY="aprovado"
else
  CLIPPY="NÃO executado (sem o componente clippy)"
fi
echo "Clippy: $CLIPPY"
log "Compilando"
cargo build --release --locked -q -p screenflow-server
NEW="${CARGO_TARGET_DIR:-$BUILD/src/rust/target}/release/screenflow-servidor"
[[ -x "$NEW" ]] || die "O binário não foi gerado."
NEW_VERSION="$(version_of "$NEW")"
echo "Binário novo: $NEW_VERSION"
[[ "$NEW_VERSION" == *"$VERSION"* ]] || die "O binário novo não informou $VERSION."
ldd "$NEW"
! ldd "$NEW" | grep -q "not found" || die "Falta biblioteca para o binário novo."
NEW_SHA="$(sha256sum "$NEW" | cut -d' ' -f1)"
cd /

# ---------- 3. Backup ----------
log "Backup em $BACKUP"
cp -p "$BIN" "$BACKUP/servidor.anterior"
echo "$OLD_VERSION" > "$BACKUP/versao-anterior.txt"
echo "$BIN" > "$BACKUP/caminho-do-binario.txt"
for f in $FRAGMENT $DROPINS $ENV_FILES; do
  [[ -e "$f" ]] && cp -p --parents "$f" "$BACKUP/"
done
command -v ufw >/dev/null && ufw status verbose > "$BACKUP/ufw.txt" 2>&1 || true
command -v iptables-save >/dev/null && iptables-save > "$BACKUP/iptables.txt" 2>/dev/null || true

# ---------- 4. Troca ----------
log "Trocando o executável"
cp "$NEW" "$BIN.novo"
chmod --reference="$BIN" "$BIN.novo"
chown --reference="$BIN" "$BIN.novo"
STOPPED=1
systemctl stop "$SERVICE"
if [[ -d "$DATA_DIR" ]]; then
  # Com o servidor parado, para a cópia sair inteira. -h segue o link (DynamicUser usa /var/lib/private).
  tar -chzpf "$BACKUP/dados.tar.gz" -C "$DATA_DIR" .
  echo "Dados copiados."
fi
SWAPPED=1
mv -f "$BIN.novo" "$BIN"
systemctl reset-failed "$SERVICE" 2>/dev/null || true
systemctl start "$SERVICE"

# ---------- 5. Conferência ----------
log "Conferindo por $WAIT segundos"
sleep 2
systemctl is-active --quiet "$SERVICE" || die "O serviço novo não ficou ativo."
PID1="$(show MainPID)"
RESTARTS1="$(show NRestarts)"
sleep "$WAIT"
systemctl is-active --quiet "$SERVICE" || die "O serviço novo caiu."
PID2="$(show MainPID)"
RESTARTS2="$(show NRestarts)"
[[ "$PID1" == "$PID2" && "$RESTARTS1" == "$RESTARTS2" ]] || die "O serviço novo está caindo e reiniciando."
[[ "$(sha256sum "/proc/$PID2/exe" | cut -d' ' -f1)" == "$NEW_SHA" ]] || die "O processo não está usando o binário novo."
PORTS_AFTER="$(ports_of "$PID2")"
# Todas as portas de antes têm de continuar (as do ScreenFlow são fixas).
while read -r proto port; do
  grep -qx "$proto $port" <<<"$PORTS_AFTER" || die "A porta $proto $port deixou de escutar."
done <<<"$PORTS_BEFORE"
echo "$PORTS_AFTER"
SWAPPED=0
STOPPED=0

log "Registro da inicialização"
journalctl -u "$SERVICE" -n 25 --no-pager 2>/dev/null | redact || true

log "RELATÓRIO"
cat <<EOF
| Item | Resultado |
|---|---|
| Versão anterior | $OLD_VERSION |
| Nova versão (--versao) | $(version_of "$BIN") |
| Arquitetura | $ARCH |
| Tag e commit | $TAG $COMMIT |
| Compilação | aprovada |
| Testes do servidor | aprovados |
| Clippy | $CLIPPY |
| Backup | $BACKUP |
| Binário instalado | $BIN (sha256 $NEW_SHA) |
| Systemd | active |
| Portas | $(tr '\n' ';' <<<"$PORTS_AFTER") |
| Relay de mídia com dois PCs | PENDENTE (teste real) |

Voltar à versão anterior:
  systemctl stop $SERVICE && cp -p $BACKUP/servidor.anterior $BIN && systemctl start $SERVICE

Depois do teste com os dois PCs, veja o registro com:
  journalctl -u $SERVICE --since "15 min ago" --no-pager
EOF
