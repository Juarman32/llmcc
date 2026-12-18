#!/usr/bin/env bash
# LLMCC Server en un CT nuevo de Proxmox VE (8.1 o posterior). Se ejecuta EN EL HOST:
#
#   curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/proxmox-ct.sh | bash
#
# Crea un CT Debian 13 (o 12) sin privilegios, le pasa la GPU (/dev/dri y, si hay ROCm,
# /dev/kfd) y /dev/net/tun (para Tailscale), y dentro instala LLMCC Server.
#
# Variables (todas opcionales):
#   CTID=120  CT_NAME=llmcc  CORES=8  MEMORY=32768 (MiB)  DISK=64 (GiB)
#   STORAGE=local-lvm  BRIDGE=vmbr0  TEMPLATE_STORAGE=local
#   GPU=auto|none          pasar la GPU (auto: si hay /dev/dri)
#   TAILSCALE=1            instalar Tailscale dentro (luego: pct exec CTID -- tailscale up)
#   MODELS_HOST=/ruta      carpeta del host con modelos, montada en /srv/modelos
#   LLMCC_REPO, LLMCC_VERSION, LLMCC_PORT  (para install.sh)
#   LLMCC_USER + LLMCC_PASSWORD  crear ya la cuenta (si no, se crea en la web)
#   LLMCC_BINARY + INSTALL_SH  instalar sin GitHub (binario e install.sh copiados al host)
set -euo pipefail

say() { printf '\033[1;36m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m!!\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31mxx\033[0m %s\n' "$*" >&2; exit 1; }

command -v pct >/dev/null || die "Esto se ejecuta en el host de Proxmox (no encuentro «pct»)."
[ "$(id -u)" -eq 0 ] || die "Ejecútalo como root."
REPO="${LLMCC_REPO:-Juarman32/llmcc}"
# Sin GitHub: LLMCC_BINARY=/ruta/llmcc-server e INSTALL_SH=/ruta/install.sh (copiados al host).

CTID="${CTID:-$(pvesh get /cluster/nextid)}"
CT_NAME="${CT_NAME:-llmcc}"
CORES="${CORES:-8}"
MEMORY="${MEMORY:-32768}"
DISK="${DISK:-64}"
STORAGE="${STORAGE:-local-lvm}"
BRIDGE="${BRIDGE:-vmbr0}"
TSTORE="${TEMPLATE_STORAGE:-local}"
GPU="${GPU:-auto}"

say "Plantilla Debian 12"
pveam update >/dev/null
# Debian 13 si está (Mesa 25: Vulkan para Intel Arc B y AMD RDNA4); si no, Debian 12.
# De la arquitectura del host (si no, «arm64» sale después de «amd64» al ordenar).
case "$(dpkg --print-architecture 2>/dev/null || uname -m)" in
  arm64|aarch64) TARCH=arm64 ;;
  *) TARCH=amd64 ;;
esac
pick() { pveam available --section system | awk -v t="$1" -v a="_$TARCH." 'index($2, t) && index($2, a) {print $2}' | sort -V | tail -1; }
TEMPLATE="$(pick debian-13-standard)"
[ -n "$TEMPLATE" ] || TEMPLATE="$(pick debian-12-standard)"
[ -n "$TEMPLATE" ] || die "No encuentro la plantilla debian-13-standard ni debian-12-standard."
case "$TEMPLATE" in debian-12*) warn "Plantilla Debian 12: su Mesa es antigua para Intel Arc B (B580) y AMD RX 9000; mejor Proxmox con debian-13 (pveam update)." ;; esac
pveam list "$TSTORE" | grep -q "$TEMPLATE" || pveam download "$TSTORE" "$TEMPLATE"

say "Creando el CT $CTID ($CT_NAME): $CORES núcleos, $MEMORY MiB, $DISK GiB"
pct create "$CTID" "$TSTORE:vztmpl/$TEMPLATE" \
  --hostname "$CT_NAME" --cores "$CORES" --memory "$MEMORY" --swap 0 \
  --rootfs "$STORAGE:$DISK" --net0 "name=eth0,bridge=$BRIDGE,ip=dhcp" \
  --unprivileged 1 --features nesting=1 --onboot 1 --ostype debian

CONF="/etc/pve/lxc/$CTID.conf"
n=0
if [ "$GPU" != "none" ] && [ -d /dev/dri ]; then
  say "Pasando la GPU al CT"
  for d in /dev/dri/renderD* /dev/dri/card*; do
    [ -e "$d" ] || continue
    pct set "$CTID" "--dev$n" "$d,mode=0666"; n=$((n + 1))
  done
  # ROCm (AMD) necesita también /dev/kfd.
  if [ -e /dev/kfd ]; then pct set "$CTID" "--dev$n" "/dev/kfd,mode=0666"; n=$((n + 1)); fi
fi
if [ -n "${TAILSCALE:-}" ]; then
  say "Habilitando /dev/net/tun (Tailscale)"
  cat >> "$CONF" <<'LXC'
lxc.cgroup2.devices.allow: c 10:200 rwm
lxc.mount.entry: /dev/net/tun dev/net/tun none bind,create=file
LXC
fi
if [ -n "${MODELS_HOST:-}" ]; then
  say "Montando $MODELS_HOST en /srv/modelos"
  pct set "$CTID" -mp0 "$MODELS_HOST,mp=/srv/modelos"
fi

pct start "$CTID"
say "Esperando la red del CT…"
for _ in $(seq 1 30); do pct exec "$CTID" -- getent hosts deb.debian.org >/dev/null 2>&1 && break; sleep 2; done

pct exec "$CTID" -- bash -c "apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq curl ca-certificates >/dev/null"
if [ -n "${TAILSCALE:-}" ]; then
  say "Instalando Tailscale en el CT"
  pct exec "$CTID" -- bash -c "curl -fsSL https://tailscale.com/install.sh | sh"
fi

say "Instalando LLMCC Server en el CT"
ENVS="LLMCC_REPO=$REPO LLMCC_VERSION=${LLMCC_VERSION:-latest} LLMCC_PORT=${LLMCC_PORT:-8484}"
if [ -n "${LLMCC_USER:-}" ]; then ENVS="$ENVS LLMCC_USER=$LLMCC_USER"; fi
if [ -n "${LLMCC_PASSWORD:-}" ]; then ENVS="$ENVS LLMCC_PASSWORD=$LLMCC_PASSWORD"; fi
if [ -n "${LLMCC_BINARY:-}" ]; then
  pct push "$CTID" "$LLMCC_BINARY" /root/llmcc-server --perms 0755
  ENVS="$ENVS LLMCC_BINARY=/root/llmcc-server"
fi
if [ -n "${INSTALL_SH:-}" ]; then
  pct push "$CTID" "$INSTALL_SH" /root/llmcc-install.sh --perms 0755
else
  pct exec "$CTID" -- curl -fsSL "https://raw.githubusercontent.com/$REPO/main/server/install.sh" -o /root/llmcc-install.sh
fi
pct exec "$CTID" -- bash -c "env $ENVS bash /root/llmcc-install.sh"

say "Listo: CT $CTID."
CODE="$(pct exec "$CTID" -- cat /var/lib/llmcc/setup-code 2>/dev/null || true)"
if [ -n "$CODE" ]; then
  echo "  Primer inicio: abre la web y crea tu cuenta con el código $CODE"
  echo "  (si lo pierdes: pct exec $CTID -- llmcc-server setup-code --data /var/lib/llmcc)"
fi
if [ -n "${TAILSCALE:-}" ]; then
  echo "  Conecta Tailscale:  pct exec $CTID -- tailscale up   (y abre http://$CT_NAME:${LLMCC_PORT:-8484})"
fi
if [ -n "${MODELS_HOST:-}" ]; then
  echo "  En la web: Biblioteca → Carpetas → añade /srv/modelos"
fi
