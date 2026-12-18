# LLMCC Server (Linux)

Es LLMCC sin ventana, para un servidor: un CT o una VM de Proxmox, TrueNAS SCALE o
cualquier Linux. Se usa desde el navegador con **la misma interfaz** que la app de
Windows y lleva el router de modelos para Hermes, accesible por la red (Tailscale).

La app de Windows (instalador y portable) no cambia: esto es una versión más.

## Qué tiene y qué no

| Sí | No (son de Windows) |
|---|---|
| Servidor (hardware), Biblioteca, Descubrir, Simulador, Motor, Chat, Diagnóstico y registros | Focus (cerrar programas, planes de energía, servicios de Windows) |
| Descargar e instalar llama.cpp para Linux (CPU, Vulkan, CUDA, ROCm) | Strata |
| Descargar modelos de Hugging Face (con token) | Abrir carpetas en el explorador o ventanas propias |
| Router de Hermes (`/v1`, compatible con OpenAI) en la red | Arranque con Windows: el router arranca con el servicio |
| **Hermes web** en otra máquina: escribir su `config.yaml` por SSH (diff, copia, deshacer) o copiar el YAML | |

- **Rutas.** Los archivos que se eligen son del servidor: «Elegir» abre un explorador
  de carpetas del servidor. Lo que se exporta (registros, perfiles) se guarda en
  `<datos>/exportados/` y el navegador lo descarga solo.
- **Acceso.** No se crea ninguna cuenta sola. La primera vez que abres la web te pide
  **crear la cuenta** con un *código de instalación* de un solo uso (lo muestra el
  instalador; también `sudo llmcc-server setup-code --data /var/lib/llmcc` o
  `journalctl -u llmcc`). Después se entra con usuario y contraseña (sesión con cookie;
  «Cerrar sesión» y «Cambiar contraseña» están en *Configuración*). Los scripts pueden
  usar HTTP Basic (`curl -u usuario:contraseña`). Tras 8 intentos fallidos desde una IP
  se bloquea 10 minutos. Está pensado para una red privada como Tailscale: no lo
  publiques en Internet tal cual.

## Instalar

### Opción A: crear un CT nuevo en Proxmox (desde el host)

```bash
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/proxmox-ct.sh \
  | TAILSCALE=1 MEMORY=32768 CORES=8 bash
```

El script crea un CT Debian 13 (o 12, si no hay plantilla de 13) sin privilegios y le pasa la GPU (`/dev/dri` y, si
existe, `/dev/kfd`). Con `TAILSCALE=1` también le da `/dev/net/tun` e instala
Tailscale. Dentro instala LLMCC Server. Después:

```bash
pct exec <CTID> -- tailscale up
```

Otras variables:

- `CTID`, `CT_NAME`, `DISK` (GiB), `STORAGE`, `BRIDGE`;
- `GPU=none` para no pasar la GPU;
- `MODELS_HOST=/ruta/del/host`: carpeta del host con modelos, montada en `/srv/modelos`.

Necesita Proxmox VE 8.1 o posterior, porque usa `devN:` para pasar dispositivos.

### Opción B: en un CT, VM o Linux que ya tengas (Debian o Ubuntu)

```bash
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/install.sh | sudo bash
```

El script hace esto:

- Instala dependencias: `libgomp1`, Vulkan (`libvulkan1`, `mesa-vulkan-drivers`), `openssh-client` y `pciutils`.
- Crea el usuario de sistema `llmcc` y lo añade a los grupos `video` y `render`.
- Deja el binario en `/usr/local/bin/llmcc-server`, los datos en `/var/lib/llmcc` y la configuración en `/etc/llmcc/llmcc.env`.
- Crea el servicio `llmcc` (systemd).
- Al final muestra el **código de instalación** para crear la cuenta en la web.

**Sin GitHub:** copia `llmcc-server` e `install.sh` al servidor y ejecuta:

```bash
sudo LLMCC_BINARY=./llmcc-server bash install.sh
```

**Variables:**

- `LLMCC_PORT` (8484 por defecto), `LLMCC_VERSION`;
- `LLMCC_USER` + `LLMCC_PASSWORD` para crear la cuenta sin pasar por la web (instalación desatendida);
- `LLMCC_NO_GPU_PKGS=1` para no instalar los paquetes de Vulkan.

**Desinstalar** (los datos se quedan):

```bash
sudo bash install.sh --uninstall
```

### TrueNAS SCALE

Instálalo en una VM o en un sandbox/«jail» de Debian (Opción B). Para usar la GPU,
la VM o el sandbox tienen que tenerla asignada.

## Usar

**Solo por Tailscale (recomendado):** LLMCC escucha en todas las interfaces. Para que la web
y el router no respondan desde la LAN, añade en el CT una regla de nftables, por ejemplo
`/etc/nftables.d/llmcc.nft`, incluida desde `/etc/nftables.conf`:

```
table inet llmcc {
  chain input {
    type filter hook input priority 0; policy accept;
    iifname "lo" accept
    iifname "tailscale0" tcp dport { 8484, 8080-8099 } accept
    tcp dport { 8484, 8080-8099 } drop
  }
}
```

**Memoria del CT:** un modelo por CPU necesita en RAM más o menos lo que pesa el GGUF, más el
contexto. Con 4 GB solo caben modelos de 1-3B. Para 7-8B en Q4 con 64K de contexto, dale
12-16 GB.

- Web: `http://<servidor>:8484`. Con Tailscale vale el nombre del equipo, por ejemplo
  `http://llmcc:8484`. Si quieres HTTPS dentro de la tailnet: `tailscale serve --bg 8484`.
- Servicio: `systemctl status|restart llmcc` · registro: `journalctl -u llmcc -f` · registros de LLMCC: *Diagnóstico → Registros*.
- Cambiar la contraseña: en la web, *Configuración → Cuenta*. Si la has olvidado:
  ```bash
  echo NUEVA | sudo -u llmcc llmcc-server set-password --user USUARIO --data /var/lib/llmcc
  sudo systemctl restart llmcc
  ```
- Token de Hugging Face: en *Descubrir → Token* (se guarda en `/var/lib/llmcc/hf-token`, con permisos 600) o como `HF_TOKEN=` en `/etc/llmcc/llmcc.env`.

Primeros pasos:

1. *Motor → Descargar*: elige Vulkan (AMD/Intel), CUDA (NVIDIA) o CPU.
2. *Biblioteca → Carpetas*: añade la carpeta con tus GGUF, o descárgalos desde *Descubrir*.
3. *Simulador*: calcula, carga y mide como en Windows.

## Hermes web en otro CT

1. En el Simulador (bloque Hermes) pulsa **«Crear el router»**. Se crea en
   `/var/lib/llmcc/router-hermes`, escucha en `0.0.0.0:<puerto>` y arranca solo con el servicio.
2. Envía modelos con **«Enviar a Hermes»**, desde el Simulador o la Biblioteca. El router los
   publica al momento en `http://<servidor>:<puerto>/v1/models`.
3. En **«Conectar Hermes web»** escribe cómo ve Hermes a este servidor (nombre o IP de
   Tailscale). Después, elige cómo llevar los modelos al `config.yaml` de Hermes.

### Escribir por SSH (recomendado)

LLMCC edita el `config.yaml` de Hermes como en Windows: ves el diff antes de escribir,
deja una copia `config.yaml.bak-llmcc-<fecha>` al lado y tienes **«Deshacer»**. El
acceso está limitado así:

- **Llave propia de LLMCC** (ed25519, sin contraseña). La privada no sale de
  `/var/lib/llmcc/hermes-remoto/ssh/`.
- **Usuario `llmcc-sync`** en el CT de Hermes. No tiene contraseña y su `authorized_keys`
  es de root, así que el usuario no puede cambiarlo.
- **La llave solo ejecuta una orden** (`restrict,command=…`): sin consola ni reenvíos.
  Esa orden solo acepta:
  - `info`, `read` y `backups`;
  - `write <sha256>`: escribe solo si `config.yaml` no ha cambiado desde que se leyó,
    valida el YAML con el Python de Hermes si lo encuentra y guarda antes la copia;
  - `restore <copia> <sha256>`;
  - `restart`: solo si al preparar el CT se encontró el servicio de Hermes o se indicó
    con `HERMES_SERVICE=…`.
- **sudo limitado.** La orden se ejecuta como el dueño de `config.yaml` con una regla de
  `sudo` que solo permite ese script y, si se activa, `systemctl restart <servicio>`.
- **Solo desde Tailscale.** La llave se acepta desde `100.64.0.0/10` y `fd7a:115c:a1e0::/48`;
  `LLMCC_FROM=any` lo quita. Usa el nombre o la IP de Tailscale del CT de Hermes.
- **Huella confirmada.** La huella del equipo se confirma una vez; después la conexión se
  corta si la llave del equipo cambia.
- **Solo entradas de LLMCC.** LLMCC comprueba antes de enviar que el cambio solo toca el
  proveedor `ia-llmcc`, los modelos `llmcc-*` y sus alias.

Pasos (en la web: Simulador → Hermes → Conectar Hermes web → «Escribir por SSH»):

1. **Crear la llave.**
2. **Copiar la orden** y ejecutarla como root en el CT de Hermes (por ejemplo, en la consola de
   Proxmox). Al terminar muestra la **huella** del equipo.
3. Escribe el equipo de Hermes y pulsa **«Comprobar huella»**. Si coincide, pulsa **«Sí, es mi equipo»**.
4. **«Comparar con Hermes»** muestra el diff. **«Escribir en Hermes»** lo aplica. Opcionalmente,
   marca «Reiniciar Hermes después».

**Hermes en Docker** (imagen `hermes-agent`): el script encuentra el `config.yaml` en el
volumen de `HERMES_HOME`, por ejemplo `/opt/hermes/config.yaml`. Si el archivo es de un uid
sin nombre (el 10000 del contenedor), usa ese uid en sudo. Además crea
`llmcc-hermes-restart.service` (`docker restart <contenedor>`) para poder reiniciarlo. Ojo:
reiniciar el contenedor cierra la sesión de la webapp si no está definido
`HERMES_DASHBOARD_BASIC_AUTH_SECRET`.

**No uses `tailscale up --ssh` en el CT de Hermes**: Tailscale SSH atendería el puerto 22
por su cuenta y la llave limitada de LLMCC dejaría de aplicarse.

Para quitarlo, en el CT de Hermes: `bash llmcc-hermes-setup.sh --uninstall`. No toca
`config.yaml` ni sus copias.

### Copiar el YAML

Si prefieres no dar acceso, la pestaña **«Copiar el YAML»** genera el bloque `providers:` y
`model_aliases:` para pegarlo a mano. Prueba desde el CT de Hermes:
`curl http://<servidor>:<puerto>/v1/models`.

**Clave opcional del router:** añade `"clave": "loquesea"` en
`/var/lib/llmcc/router-hermes/perfiles-ia.json`. El router pedirá
`Authorization: Bearer loquesea`. Con «Escribir por SSH», el proveedor se crea con esa
`api_key`. Si copias el YAML, añádela a mano.

## GPU en un CT de Proxmox

| GPU | Motor en LLMCC | Notas |
|---|---|---|
| **Intel Arc** (B580, B570, A770…) | Vulkan | En el host: kernel 6.12 o posterior con el driver `xe` (Proxmox 9, o el kernel opcional 6.14 en Proxmox 8). En el CT: Mesa 24.3 o posterior (Debian 13). En la BIOS: Resizable BAR / «Above 4G decoding». |
| **AMD** (cualquiera con `amdgpu`: Polaris, Vega, RDNA 1-4, APU) | Vulkan; ROCm solo en las que soporta ROCm (RDNA2 o posterior) | Las GCN 1-2 (HD 7000, R9 200) necesitan `amdgpu.si_support=1` / `cik_support=1` en el host. Las RX 9000 necesitan Mesa 25 (Debian 13). |
| **NVIDIA** | CUDA | El driver va en el host y, dentro del CT, la misma versión sin módulo (`--no-kernel-module`). Hay que pasar `/dev/nvidia*`. |

- `proxmox-ct.sh` usa la plantilla de Debian 13 si existe y pasa `/dev/dri/*` y `/dev/kfd`
  con `mode=0666`. A mano, en `/etc/pve/lxc/<id>.conf`:
  ```
  dev0: /dev/dri/renderD128,mode=0666
  dev1: /dev/kfd,mode=0666
  ```
- `install.sh` avisa si la GPU no tiene el driver adecuado o si la versión de Mesa no basta.
- En la web, *Servidor* muestra la GPU y su VRAM:
  - AMD e Intel se leen de sysfs; las Arc que no publican su VRAM se identifican por su id de PCI;
  - NVIDIA se lee con `nvidia-smi`.

## Compilar

Desde Windows (binarios estáticos musl, x86_64 y aarch64):

```powershell
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
pip install ziglang; cargo install cargo-zigbuild
.\scripts\build-server.ps1      # deja los .tar.gz en target\server-dist
```

En GitHub, `.github/workflows/server-release.yml` hace lo mismo al publicar una
etiqueta `v*` y sube a la release:

- `llmcc-server-linux-x86_64.tar.gz` y `llmcc-server-linux-aarch64.tar.gz`;
- su `.sha256`, que `install.sh` comprueba.

## Cómo está hecho

- `crates/llmcc-server`: servidor HTTP (axum).
  - `POST /api/invoke/<comando>` ejecuta los comandos.
  - `GET /api/events` envía los eventos por SSE.
  - `GET /api/fs` es el explorador de carpetas.
  - `GET /api/download` descarga lo exportado.
  - Lleva la interfaz web incrustada.
- Los comandos son **los mismos** de la app (`app/src-tauri/src/lib.rs`), que se compila
  dentro del servidor con una cuña de Tauri (`crates/tauri-shim`). El `build.rs` genera
  la lista de comandos y deja fuera los de Windows (Focus, Strata…).
- Interfaz: `npm run build:web` compila la misma app Svelte y cambia las APIs de Tauri
  por las de `app/src/web` (HTTP, SSE y explorador de carpetas del servidor). La app de
  escritorio no incluye nada de esto.
