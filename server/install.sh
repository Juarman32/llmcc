#!/usr/bin/env bash
# LLMCC Server: instalación en Linux (Debian/Ubuntu: CT de Proxmox, VM, TrueNAS…).
#
#   curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/install.sh | sudo bash
#
# Opciones (variables de entorno):
#   LLMCC_REPO=Juarman32/llmcc      repositorio de GitHub de donde bajar el binario
#   LLMCC_VERSION=v0.1.0        versión (por defecto, la última)
#   LLMCC_BINARY=/ruta/llmcc-server   instalar un binario ya copiado (sin descargar)
#   LLMCC_PORT=8484             puerto de la web
#   LLMCC_USER + LLMCC_PASSWORD crear la cuenta sin pasar por la web (instalación
#                               desatendida). Sin ellas, la cuenta se crea en la web
#                               en el primer inicio con el código que se muestra al final.
#   LLMCC_NO_GPU_PKGS=1         no instalar los paquetes de Vulkan
#
#   sudo bash install.sh --uninstall   quita el servicio y el binario (deja los datos)
set -euo pipefail

REPO="${LLMCC_REPO:-Juarman32/llmcc}"
VERSION="${LLMCC_VERSION:-latest}"
PORT="${LLMCC_PORT:-8484}"
WEB_USER="${LLMCC_USER:-admin}"
BIN=/usr/local/bin/llmcc-server
HOME_DIR=/var/lib/llmcc
ETC=/etc/llmcc
UNIT=/etc/systemd/system/llmcc.service

say() { printf '\033[1;36m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m!!\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31mxx\033[0m %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" -eq 0 ] || die "Ejecútalo como root (sudo)."

if [ "${1:-}" = "--uninstall" ]; then
  systemctl disable --now llmcc 2>/dev/null || true
  rm -f "$UNIT" "$BIN"
  systemctl daemon-reload || true
  say "Desinstalado. Los datos siguen en $HOME_DIR y la configuración en $ETC (bórralos a mano si quieres)."
  exit 0
fi

case "$(uname -m)" in
  x86_64|amd64) ARCH=x86_64 ;;
  aarch64|arm64) ARCH=aarch64 ;;
  *) die "Arquitectura no soportada: $(uname -m)" ;;
esac

# --- Paquetes -----------------------------------------------------------------
if command -v apt-get >/dev/null; then
  say "Instalando dependencias (apt)…"
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq
  # libgomp1: llama.cpp usa OpenMP. ca-certificates: descargas por HTTPS.
  # openssh-client: escribir en Hermes por SSH. pciutils: nombres de las GPU.
  PKGS="ca-certificates curl tar libgomp1 openssh-client pciutils"
  if [ -z "${LLMCC_NO_GPU_PKGS:-}" ]; then
    # Vulkan (AMD/Intel, y NVIDIA con su driver): llama.cpp «vulkan».
    PKGS="$PKGS libvulkan1 mesa-vulkan-drivers"
  fi
  # shellcheck disable=SC2086
  apt-get install -y -qq $PKGS >/dev/null || warn "No se pudieron instalar todos los paquetes ($PKGS)."
elif command -v dnf >/dev/null; then
  dnf install -y -q ca-certificates curl tar libgomp openssh-clients pciutils vulkan-loader mesa-vulkan-drivers || true
else
  warn "No conozco el gestor de paquetes: asegúrate de tener ca-certificates, curl, tar y libgomp."
fi

# --- GPU: avisos útiles -------------------------------------------------------
for d in /sys/class/drm/card*/device; do
  [ -r "$d/vendor" ] || continue
  v="$(cat "$d/vendor")"; dev="$(cat "$d/device")"; drv="$(basename "$(readlink -f "$d/driver" 2>/dev/null)" 2>/dev/null || true)"
  case "$v" in
    0x8086)
      case "$dev" in 0xe2*)  # Intel Arc B (Battlemage: B580, B570…)
        mesa="$(dpkg-query -W -f='${Version}' mesa-vulkan-drivers 2>/dev/null | sed 's/^[0-9]*://' || true)"
        if [ -n "$mesa" ] && [ "$(printf '%s\n24.3\n' "$mesa" | sort -V | head -1)" != "24.3" ]; then
          warn "Intel Arc B con Mesa $mesa: Vulkan necesita Mesa 24.3 o posterior (Debian 13 / Ubuntu 25.04)."
        fi ;;
      esac
      [ -n "$drv" ] && [ "$drv" != "xe" ] && [ "$drv" != "i915" ] && warn "GPU Intel sin driver xe/i915 ($drv): en el host hace falta un kernel 6.12 o posterior." ;;
    0x1002)
      [ "$drv" = "radeon" ] && warn "GPU AMD con el driver antiguo «radeon»: para Vulkan hace falta «amdgpu» (en el host: amdgpu.si_support=1 radeon.si_support=0, o cik_*)." ;;
  esac
done
[ -e /dev/dri ] || warn "No hay /dev/dri: sin GPU, llama.cpp irá por CPU (en un CT, pásale la GPU desde el host)."

# --- Binario ------------------------------------------------------------------
if [ -n "${LLMCC_BINARY:-}" ]; then
  say "Instalando $LLMCC_BINARY"
  install -m 0755 "$LLMCC_BINARY" "$BIN"
else
  if [ "$VERSION" = "latest" ]; then
    URL="https://github.com/$REPO/releases/latest/download/llmcc-server-linux-$ARCH.tar.gz"
  else
    URL="https://github.com/$REPO/releases/download/$VERSION/llmcc-server-linux-$ARCH.tar.gz"
  fi
  say "Descargando $URL"
  TMP="$(mktemp -d)"
  trap 'rm -rf "$TMP"' EXIT
  curl -fsSL "$URL" -o "$TMP/llmcc.tar.gz"
  if curl -fsSL "$URL.sha256" -o "$TMP/llmcc.tar.gz.sha256" 2>/dev/null; then
    (cd "$TMP" && echo "$(cut -d' ' -f1 llmcc.tar.gz.sha256)  llmcc.tar.gz" | sha256sum -c --quiet -) || die "El SHA-256 no coincide."
  fi
  tar -xzf "$TMP/llmcc.tar.gz" -C "$TMP"
  install -m 0755 "$TMP/llmcc-server" "$BIN"
fi
"$BIN" version

# --- Usuario y carpetas --------------------------------------------------------
if ! id llmcc >/dev/null 2>&1; then
  say "Creando el usuario de sistema «llmcc»"
  useradd --system --home-dir "$HOME_DIR" --create-home --shell /usr/sbin/nologin llmcc
fi
# Acceso a la GPU (/dev/dri, /dev/kfd).
GPU_GROUPS=""
for g in video render; do
  if getent group "$g" >/dev/null; then usermod -aG "$g" llmcc; GPU_GROUPS="$GPU_GROUPS $g"; fi
done
install -d -o llmcc -g llmcc -m 0750 "$HOME_DIR"
install -d -m 0755 "$ETC"

if [ ! -f "$ETC/llmcc.env" ]; then
  cat > "$ETC/llmcc.env" <<ENV
# LLMCC Server. Tras cambiar algo: systemctl restart llmcc
LLMCC_LISTEN=0.0.0.0:$PORT
LLMCC_HOME=$HOME_DIR
# Router de Hermes: en qué dirección escucha (0.0.0.0 = toda la red, también Tailscale).
LLMCC_ROUTER_LISTEN=0.0.0.0
# Token de Hugging Face para repos con acceso restringido (también se puede poner desde la web).
#HF_TOKEN=hf_...
ENV
  chmod 0640 "$ETC/llmcc.env"
  chgrp llmcc "$ETC/llmcc.env"
fi

# --- Cuenta de la web -------------------------------------------------------------
# Por defecto NO se crea ninguna cuenta: al abrir la web por primera vez se pide
# crearla con un código de un solo uso (se muestra al final). Para instalaciones
# desatendidas: LLMCC_PASSWORD (y LLMCC_USER) la crean ya.
if [ -n "${LLMCC_PASSWORD:-}" ]; then
  printf '%s\n' "$LLMCC_PASSWORD" | runuser -u llmcc -- "$BIN" set-password --user "$WEB_USER" --data "$HOME_DIR" >/dev/null
  say "Cuenta «$WEB_USER» creada con la contraseña de LLMCC_PASSWORD."
fi

# --- Servicio -----------------------------------------------------------------
cat > "$UNIT" <<UNITEOF
[Unit]
Description=LLMCC Server (Local LLM Control Center)
Documentation=https://github.com/$REPO
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=llmcc
Group=llmcc
SupplementaryGroups=${GPU_GROUPS# }
EnvironmentFile=$ETC/llmcc.env
ExecStart=$BIN serve
Restart=on-failure
RestartSec=3
# llama-server y el router son procesos hijos: se paran con el servicio.
KillMode=control-group
TimeoutStopSec=30
LimitMEMLOCK=infinity
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
UNITEOF
systemctl daemon-reload
systemctl enable --now llmcc
sleep 1
systemctl is-active --quiet llmcc || { journalctl -u llmcc -n 30 --no-pager; die "El servicio no arrancó."; }

# --- Listo --------------------------------------------------------------------
say "LLMCC Server en marcha."
for ip in $(hostname -I 2>/dev/null); do echo "    http://$ip:$PORT"; done
if command -v tailscale >/dev/null; then
  TS="$(tailscale ip -4 2>/dev/null | head -1 || true)"
  [ -n "$TS" ] && echo "    http://$TS:$PORT   (Tailscale)"
fi
echo
CODE=""
for _ in $(seq 1 10); do
  [ -f "$HOME_DIR/setup-code" ] && CODE="$(cat "$HOME_DIR/setup-code")" && break
  sleep 1
done
if [ -n "$CODE" ]; then
  printf '  \033[1mPrimer inicio:\033[0m abre la web y crea tu cuenta con el código  \033[1;32m%s\033[0m\n' "$CODE"
  echo "  (si lo pierdes: sudo $BIN setup-code --data $HOME_DIR)"
else
  echo "  La cuenta ya está creada: entra con tu usuario y contraseña."
  echo "  ¿Olvidada? echo NUEVA | sudo -u llmcc $BIN set-password --user USUARIO --data $HOME_DIR"
fi
echo "  Datos:   $HOME_DIR      Config: $ETC/llmcc.env"
echo "  Registro: journalctl -u llmcc -f"
