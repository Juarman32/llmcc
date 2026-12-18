#!/usr/bin/env bash
# LLMCC Server -> Hermes web: deja que LLMCC Server edite el config.yaml de Hermes
# por SSH con una llave LIMITADA. Ejecútalo como root en el CT/VM donde está Hermes.
#
# Qué hace:
#   - Crea el usuario «llmcc-sync», sin contraseña, que solo entra con la llave de
#     LLMCC y solo desde Tailscale (from="100.64.0.0/10,fd7a:115c:a1e0::/48").
#   - La llave solo puede ejecutar /usr/local/lib/llmcc/hermes-sync-ssh
#     (restrict + command=): sin consola, sin reenvíos, sin otras órdenes.
#   - Ese script solo sabe: leer config.yaml, escribirlo (tras comprobar que no ha
#     cambiado y guardar una copia .bak-llmcc-<fecha>), restaurar una copia y,
#     si lo permites, reiniciar el servicio de Hermes.
#   - Se ejecuta como el dueño de config.yaml mediante una regla de sudo que solo
#     permite ese script.
#
# Variables:
#   HERMES_CONFIG=/ruta/config.yaml   si no, se busca (~/.hermes/config.yaml…)
#   HERMES_SERVICE=hermes.service     servicio que se puede reiniciar («none» = no)
#   LLMCC_FROM=any                    aceptar la llave desde cualquier IP (no solo Tailscale)
#   --uninstall                       lo quita todo (no toca config.yaml ni sus copias)
set -euo pipefail

PUBKEY='__LLMCC_PUBKEY__'
SYNC_USER=llmcc-sync
SYNC_HOME=/var/lib/llmcc-sync
LIB=/usr/local/lib/llmcc
CONF=/etc/llmcc-sync.conf
SUDOERS=/etc/sudoers.d/llmcc-sync

say() { printf '\033[1m==>\033[0m %s\n' "$*"; }
die() { printf '\033[31mError:\033[0m %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" -eq 0 ] || die "ejecútalo como root"

if [ "${1:-}" = "--uninstall" ]; then
  say "Quitando el acceso de LLMCC"
  rm -f "$SUDOERS" "$CONF" "$LIB/hermes-sync-ssh" "$LIB/hermes-sync-run" /etc/systemd/system/llmcc-hermes-restart.service
  command -v systemctl >/dev/null 2>&1 && systemctl daemon-reload || true
  rmdir "$LIB" 2>/dev/null || true
  if id "$SYNC_USER" >/dev/null 2>&1; then userdel "$SYNC_USER" || true; fi
  rm -rf "$SYNC_HOME"
  say "Hecho. config.yaml y sus copias .bak-llmcc-* siguen en su sitio."
  exit 0
fi

case "$PUBKEY" in
  ssh-ed25519\ *) ;;
  *) die "este script no lleva la llave de LLMCC: cópialo desde LLMCC (Simulador > Hermes > Conectar Hermes web)" ;;
esac

# --- config.yaml de Hermes ---------------------------------------------------
CFG="${HERMES_CONFIG:-}"
# Hermes en Docker (imagen hermes-agent): su HERMES_HOME es un volumen del CT.
DOCKER_HERMES=""
if [ -z "$CFG" ] && command -v docker >/dev/null 2>&1; then
  for c in $(docker ps -a --format '{{.Names}}' 2>/dev/null); do
    img="$(docker inspect -f '{{.Config.Image}}' "$c" 2>/dev/null || true)"
    case "$img" in *hermes-agent*) ;; *) continue ;; esac
    home="$(docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$c" | sed -n 's/^HERMES_HOME=//p' | head -1)"
    home="${home:-/opt/data}"
    src="$(docker inspect -f '{{range .Mounts}}{{if eq .Destination "'"$home"'"}}{{.Source}}{{end}}{{end}}' "$c" 2>/dev/null || true)"
    if [ -n "$src" ] && [ -f "$src/config.yaml" ]; then
      CFG="$src/config.yaml"; DOCKER_HERMES="$c"
      say "Hermes corre en Docker (contenedor $c)"
      break
    fi
  done
fi
if [ -z "$CFG" ]; then
  mapfile -t found < <(
    { ls -1 /root/.hermes/config.yaml /home/*/.hermes/config.yaml /opt/*/.hermes/config.yaml /opt/hermes/config.yaml 2>/dev/null || true
      find / -xdev -maxdepth 6 -path '*/.hermes/config.yaml' -not -path '*/.bak*' 2>/dev/null || true
    } | xargs -r -n1 readlink -f | sort -u)
  case "${#found[@]}" in
    0) die "no encuentro el config.yaml de Hermes; dímelo con HERMES_CONFIG=/ruta/config.yaml" ;;
    1) CFG="${found[0]}" ;;
    *) printf '  %s\n' "${found[@]}"; die "hay varios config.yaml; elige uno con HERMES_CONFIG=/ruta/config.yaml" ;;
  esac
fi
[ -f "$CFG" ] || die "no existe $CFG"
CFG="$(readlink -f "$CFG")"
OWNER="$(stat -c %U "$CFG")"
# Dueño sin nombre (p. ej. el uid 10000 de un contenedor): sudo acepta «#uid».
[ "$OWNER" = "UNKNOWN" ] && OWNER="#$(stat -c %u "$CFG")"
say "config.yaml de Hermes: $CFG (dueño: $OWNER)"

# Python con PyYAML para validar antes de escribir (el de Hermes, si se encuentra).
PY=""
for c in $(find "$(dirname "$CFG")" -maxdepth 4 -path '*/bin/python3' 2>/dev/null | head -5) /usr/bin/python3; do
  if [ -x "$c" ] && "$c" -c 'import yaml' >/dev/null 2>&1; then PY="$c"; break; fi
done
[ -n "$PY" ] && say "Validará el YAML con $PY" || say "Sin PyYAML aquí: LLMCC valida el YAML antes de enviarlo"

# Servicio de Hermes que se podrá reiniciar desde LLMCC (opcional).
SVC="${HERMES_SERVICE:-}"
if [ -z "$SVC" ] && command -v systemctl >/dev/null 2>&1; then
  mapfile -t svcs < <(systemctl list-unit-files --type=service --no-legend 2>/dev/null | awk '{print $1}' | grep -i hermes || true)
  if [ "${#svcs[@]}" -eq 1 ]; then SVC="${svcs[0]}"; fi
fi
# Hermes en Docker sin servicio propio: uno que reinicia el contenedor.
if [ -z "$SVC" ] && [ -n "$DOCKER_HERMES" ] && command -v systemctl >/dev/null 2>&1; then
  SVC=llmcc-hermes-restart.service
  cat > "/etc/systemd/system/$SVC" <<UNIT
[Unit]
Description=Reinicia el contenedor de Hermes (para LLMCC)
[Service]
Type=oneshot
ExecStart=$(command -v docker) restart $DOCKER_HERMES
UNIT
  systemctl daemon-reload
fi
[ "$SVC" = "none" ] && SVC=""
case "$SVC" in ''|*[!A-Za-z0-9@._-]*) [ -n "$SVC" ] && die "nombre de servicio no válido: $SVC" ;; esac
[ -n "$SVC" ] && say "LLMCC podrá reiniciar: $SVC" || say "LLMCC no podrá reiniciar Hermes (HERMES_SERVICE=... para permitirlo)"

# --- paquetes -------------------------------------------------------------------
need=()
command -v sudo >/dev/null 2>&1 || need+=(sudo)
command -v sshd >/dev/null 2>&1 || [ -x /usr/sbin/sshd ] || need+=(openssh-server)
if [ "${#need[@]}" -gt 0 ]; then
  say "Instalando ${need[*]}"
  if command -v apt-get >/dev/null 2>&1; then
    DEBIAN_FRONTEND=noninteractive apt-get update -qq
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "${need[@]}"
  elif command -v dnf >/dev/null 2>&1; then dnf install -y "${need[@]}"
  else die "instala ${need[*]} y vuelve a ejecutarlo"; fi
fi
if command -v systemctl >/dev/null 2>&1; then
  systemctl enable --now ssh >/dev/null 2>&1 || systemctl enable --now sshd >/dev/null 2>&1 || true
fi

# --- usuario y llave ------------------------------------------------------------
if ! id "$SYNC_USER" >/dev/null 2>&1; then
  say "Creando el usuario $SYNC_USER"
  useradd --system --home-dir "$SYNC_HOME" --shell /bin/sh "$SYNC_USER"
fi
passwd -l "$SYNC_USER" >/dev/null 2>&1 || true
# La carpeta y authorized_keys son de root: el usuario no puede cambiar su llave.
install -d -o root -g root -m 755 "$SYNC_HOME" "$SYNC_HOME/.ssh"
FROM='from="100.64.0.0/10,fd7a:115c:a1e0::/48",'
[ "${LLMCC_FROM:-}" = "any" ] && FROM=""
printf '%s\n' "restrict,${FROM}command=\"$LIB/hermes-sync-ssh\" $PUBKEY" > "$SYNC_HOME/.ssh/authorized_keys"
chown root:root "$SYNC_HOME/.ssh/authorized_keys"
chmod 644 "$SYNC_HOME/.ssh/authorized_keys"

# --- scripts --------------------------------------------------------------------
install -d -o root -g root -m 755 "$LIB"
q() { printf "'%s'" "$(printf %s "$1" | sed "s/'/'\\\\''/g")"; }
{
  echo "# Generado por hermes-ct-setup.sh de LLMCC"
  echo "HERMES_CONFIG=$(q "$CFG")"
  echo "HERMES_OWNER=$(q "$OWNER")"
  echo "HERMES_SERVICE=$(q "$SVC")"
  echo "HERMES_PYTHON=$(q "$PY")"
} > "$CONF"
chown root:root "$CONF"; chmod 644 "$CONF"

cat > "$LIB/hermes-sync-ssh" <<'EOF'
#!/bin/sh
# Orden forzada de la llave de LLMCC (corre como llmcc-sync). Solo deja pasar
# órdenes conocidas con argumentos validados.
set -eu
set -f
. /etc/llmcc-sync.conf
# shellcheck disable=SC2086
set -- ${SSH_ORIGINAL_COMMAND:-}
bad() { echo "orden no permitida" >&2; exit 64; }
hex64() { printf %s "$1" | grep -Eqx '[0-9a-f]{64}'; }
case "${1:-}" in
  info|read|backups) [ $# -eq 1 ] || bad ;;
  write) [ $# -eq 2 ] && hex64 "$2" || bad ;;
  restore) [ $# -eq 3 ] && printf %s "$2" | grep -Eqx 'bak-llmcc-[0-9]{9,12}' && hex64 "$3" || bad ;;
  restart)
    [ $# -eq 1 ] || bad
    [ -n "${HERMES_SERVICE:-}" ] || { echo "reiniciar Hermes no está permitido en este CT" >&2; exit 65; }
    exec sudo -n systemctl restart "$HERMES_SERVICE" ;;
  *) bad ;;
esac
exec sudo -n -u "$HERMES_OWNER" /usr/local/lib/llmcc/hermes-sync-run "$@"
EOF

cat > "$LIB/hermes-sync-run" <<'EOF'
#!/bin/sh
# Lee y escribe config.yaml de Hermes (corre como su dueño, vía sudo).
set -eu
set -f
umask 077
. /etc/llmcc-sync.conf
CFG=$HERMES_CONFIG
DIR=$(dirname "$CFG")
BASE=$(basename "$CFG")
sha() { sha256sum "$1" | cut -d' ' -f1; }
fail() { echo "$2" >&2; exit "$1"; }
validate() {
  [ -n "${HERMES_PYTHON:-}" ] || return 0
  "$HERMES_PYTHON" -c 'import sys,yaml; yaml.safe_load(open(sys.argv[1], encoding="utf-8"))' "$1" >/dev/null 2>&1 \
    || fail 65 "el YAML nuevo no es válido: no se escribe"
}
backups() { ls -1 "$DIR" | grep -E "^$(printf %s "$BASE" | sed 's/\./\\./g')\.bak-llmcc-[0-9]+\$" || true; }
replace() { # $1 = archivo nuevo (en $DIR)
  chmod --reference="$CFG" "$1"
  mv -f "$1" "$CFG"
}
case "$1" in
  info)
    echo "version=1"
    echo "path=$CFG"
    echo "owner=$(id -un 2>/dev/null || id -u)"
    echo "sha=$(sha "$CFG")"
    echo "restart=${HERMES_SERVICE:-}"
    echo "validate=${HERMES_PYTHON:+yes}" ;;
  read) cat "$CFG" ;;
  backups) backups ;;
  write)
    [ "$(sha "$CFG")" = "$2" ] || fail 66 "config.yaml ha cambiado desde que se preparó el cambio: vuelve a prepararlo"
    TMP=$(mktemp "$DIR/.$BASE.llmcc.XXXXXX")
    trap 'rm -f "$TMP"' EXIT
    head -c 4194304 > "$TMP"
    validate "$TMP"
    TS=$(date +%s)
    while [ -e "$CFG.bak-llmcc-$TS" ]; do sleep 1; TS=$(date +%s); done
    cp -p "$CFG" "$CFG.bak-llmcc-$TS"
    replace "$TMP"
    trap - EXIT
    # Se guardan las 30 copias más recientes.
    backups | sort -t- -k3 -n | head -n -30 | while read -r f; do rm -f "$DIR/$f"; done
    echo "backup=bak-llmcc-$TS"
    echo "sha=$(sha "$CFG")" ;;
  restore)
    [ -f "$CFG.$2" ] || fail 67 "no está la copia $BASE.$2"
    [ "$(sha "$CFG")" = "$3" ] || fail 66 "config.yaml ha cambiado después: no se deshace para no perder esos cambios"
    TMP=$(mktemp "$DIR/.$BASE.llmcc.XXXXXX")
    trap 'rm -f "$TMP"' EXIT
    cat "$CFG.$2" > "$TMP"
    replace "$TMP"
    trap - EXIT
    echo "sha=$(sha "$CFG")" ;;
esac
EOF
chown root:root "$LIB/hermes-sync-ssh" "$LIB/hermes-sync-run"
chmod 755 "$LIB/hermes-sync-ssh" "$LIB/hermes-sync-run"

# --- sudo: solo esos dos usos ---------------------------------------------------
SYSTEMCTL="$(command -v systemctl || echo /usr/bin/systemctl)"
{
  echo "# LLMCC: la llave de llmcc-sync solo puede hacer esto"
  echo "Defaults:$SYNC_USER !requiretty"
  echo "$SYNC_USER ALL=($OWNER) NOPASSWD: $LIB/hermes-sync-run"
  [ -n "$SVC" ] && echo "$SYNC_USER ALL=(root) NOPASSWD: $SYSTEMCTL restart $SVC"
} > "$SUDOERS.tmp"
chmod 440 "$SUDOERS.tmp"
visudo -cf "$SUDOERS.tmp" >/dev/null || { rm -f "$SUDOERS.tmp"; die "la regla de sudo no es válida"; }
mv -f "$SUDOERS.tmp" "$SUDOERS"

# sshd con AllowUsers/AllowGroups dejaría fuera a llmcc-sync.
if grep -Eqi '^\s*(AllowUsers|AllowGroups)\s' /etc/ssh/sshd_config /etc/ssh/sshd_config.d/*.conf 2>/dev/null; then
  echo
  say "AVISO: tu sshd tiene AllowUsers/AllowGroups: añade $SYNC_USER o no podrá entrar."
fi

# Comprobación local de que todo encaja.
SSH_ORIGINAL_COMMAND=info su -s /bin/sh "$SYNC_USER" -c "$LIB/hermes-sync-ssh" >/dev/null \
  || die "la prueba local ha fallado (sudo/permisos)"

echo
say "Listo. Para confirmar en LLMCC que es este equipo, compara la huella:"
for k in /etc/ssh/ssh_host_ed25519_key.pub; do [ -f "$k" ] && ssh-keygen -lf "$k"; done
if command -v tailscale >/dev/null 2>&1; then
  echo "  IP de Tailscale de este equipo: $(tailscale ip -4 2>/dev/null | head -1)"
fi
echo "  Usuario: $SYNC_USER  ·  Puerto SSH: $(sshd -T 2>/dev/null | awk '/^port /{print $2; exit}' || echo 22)"
