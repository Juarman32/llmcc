<p align="center">
  <img src="docs/marca/banner-animado.svg" alt="LLMCC — Local LLM Control Center" width="100%">
</p>

<p align="center"><a href="README.md">English</a> · <b>Español</b> · <a href="README.zh-CN.md">简体中文</a></p>

<p align="center">
  <a href="https://github.com/Juarman32/llmcc/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/Juarman32/llmcc?style=flat-square&color=3b9dff"></a>
  <a href="https://github.com/Juarman32/llmcc/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/Juarman32/llmcc/ci.yml?branch=main&style=flat-square&label=CI"></a>
  <a href="https://github.com/Juarman32/llmcc/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/Juarman32/llmcc/total?style=flat-square&color=a24dff"></a>
  <a href="LICENSE-MIT"><img alt="License" src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-blue?style=flat-square"></a>
  <img alt="Languages" src="https://img.shields.io/badge/i18n-ES%20%C2%B7%20EN%20%C2%B7%20%E4%B8%AD%E6%96%87-ff4fd8?style=flat-square">
</p>

<p align="center">
  <img alt="Windows" src="https://img.shields.io/badge/Windows%2010%2F11-0078D6?style=flat-square&logo=windows&logoColor=white">
  <img alt="Linux" src="https://img.shields.io/badge/Linux-FCC624?style=flat-square&logo=linux&logoColor=black">
  <img alt="Proxmox" src="https://img.shields.io/badge/Proxmox-E57000?style=flat-square&logo=proxmox&logoColor=white">
  <img alt="Tailscale" src="https://img.shields.io/badge/Tailscale-242424?style=flat-square&logo=tailscale&logoColor=white">
  <img alt="x86_64 · ARM64" src="https://img.shields.io/badge/x86__64%20%C2%B7%20ARM64-555?style=flat-square">
</p>

<p align="center">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-000000?style=flat-square&logo=rust&logoColor=white">
  <img alt="Tauri 2" src="https://img.shields.io/badge/Tauri%202-24C8D8?style=flat-square&logo=tauri&logoColor=white">
  <img alt="Svelte 5" src="https://img.shields.io/badge/Svelte%205-FF3E00?style=flat-square&logo=svelte&logoColor=white">
  <img alt="TypeScript" src="https://img.shields.io/badge/TypeScript-3178C6?style=flat-square&logo=typescript&logoColor=white">
  <img alt="axum" src="https://img.shields.io/badge/axum-6e4a7e?style=flat-square">
  <img alt="SQLite" src="https://img.shields.io/badge/SQLite-003B57?style=flat-square&logo=sqlite&logoColor=white">
  <img alt="llama.cpp" src="https://img.shields.io/badge/llama.cpp-GGUF-8A2BE2?style=flat-square">
  <img alt="Vulkan · CUDA · HIP" src="https://img.shields.io/badge/GPU-Vulkan%20%C2%B7%20CUDA%20%C2%B7%20HIP-AC162C?style=flat-square&logo=vulkan&logoColor=white">
  <img alt="Hugging Face" src="https://img.shields.io/badge/Hugging%20Face-FFD21E?style=flat-square&logo=huggingface&logoColor=black">
</p>

# Local LLM Control Center (LLMCC)

**Saber qué modelo puede ejecutar tu equipo, prepararlo y lanzarlo con llama.cpp**, sin pelearte
con la línea de comandos. LLMCC lee tu hardware, mira cada `.gguf` sin cargarlo y te dice si
cabe, con qué contexto, cuántas capas van a la GPU y por qué. Después lo lanza, lo vigila y, si
algo falla, te explica qué ha pasado.

- **Windows**: aplicación de escritorio (instalador o portable).
- **Linux (escritorio)**: la misma app que en Windows, en AppImage o `.deb` (x86_64 y ARM64), sin navegador.
- **Linux**: **LLMCC Server**, la misma interfaz en el navegador, como servicio (Proxmox, TrueNAS,
  una VM, un mini PC…). Pensado para usarse por Tailscale o en tu red local.
- **CLI** para todo lo anterior y una **API HTTP** en el servidor.

Todo es local: no hay cuentas en la nube, telemetría ni servidores de terceros (solo Hugging Face y
GitHub cuando buscas modelos o descargas llama.cpp).

![Mi PC](docs/capturas/escritorio-mi-pc.png)

## Índice

- [Qué hace](#qué-hace)
  - [Simulador avanzado](#simulador-avanzado)
- [Novedades](#novedades)
- [Descargas](#descargas)
- [Windows: instalar y primer uso](#windows-instalar-y-primer-uso)
- [App de escritorio para Linux: instalar y primer uso](#app-de-escritorio-para-linux-instalar-y-primer-uso)
- [LLMCC Server (Linux)](#llmcc-server-linux)
- [CLI](#cli)
- [API HTTP del servidor](#api-http-del-servidor)
- [Hermes](#hermes)
- [Dónde guarda las cosas](#dónde-guarda-las-cosas)
- [Compilar desde el código](#compilar-desde-el-código)
- [Licencia](#licencia)

## Qué hace

| Página | Para qué sirve |
|---|---|
| **Mi PC / Servidor** | RAM, VRAM dedicada y compartida, CPU, GPU y el motor recomendado (Vulkan, CUDA, HIP o CPU). |
| **Biblioteca** | Encuentra tus `.gguf` (carpetas propias, LM Studio, caché de llama.cpp) y da a cada uno el veredicto **cabe / justo / no cabe** en este equipo. Perfiles por modelo e historial de ejecuciones. |
| **Descubrir** | Busca modelos GGUF en Hugging Face y recomienda la mejor cuantización para tu equipo leyendo solo la cabecera de cada archivo (sin descargar el modelo). Descarga con verificación. |
| **Simulador** | Calcula la RAM y la VRAM según contexto, capas en GPU, caché KV cuantizada, Flash Attention y expertos MoE en CPU. Propone escenarios, explica de dónde sale cada cifra y lanza el modelo con un clic. Modo avanzado con todos los parámetros del llama-server instalado. |
| **Motor** | El llama-server en marcha: memoria estimada frente a la real, gráfica en vivo, velocidad, registro, benchmark y versiones de llama.cpp (descarga la última oficial verificada con SHA-256). |
| **Chat** | Chat con el modelo cargado, con herramientas opcionales (archivos, web, terminal, SSH, MCP) y tres modos de permiso. |
| **Diagnóstico** | Explica en lenguaje claro por qué falló una carga (memoria, puerto ocupado, plantilla, modelo dañado, arquitectura…) y cómo arreglarlo. Registros exportables. |
| **Focus** *(Windows)* | Libera RAM/VRAM cerrando, con tu permiso, lo que elijas, y lo restaura todo después. |
| **Strata** *(Windows)* | Integración con Strata (descargas, chat y monitor). |
| **Configuración** | Idioma (español, inglés o chino), qué hace la X de la ventana, tema y, en el servidor, tu cuenta. |

<table>
<tr>
<td><img src="docs/capturas/escritorio-simulador.png" alt="Simulador"></td>
<td><img src="docs/capturas/escritorio-biblioteca.png" alt="Biblioteca"></td>
</tr>
<tr>
<td align="center">Simulador</td>
<td align="center">Biblioteca</td>
</tr>
<tr>
<td><img src="docs/capturas/escritorio-descubrir.png" alt="Descubrir"></td>
<td><img src="docs/capturas/escritorio-diagnostico.png" alt="Diagnóstico"></td>
</tr>
<tr>
<td align="center">Descubrir (Hugging Face)</td>
<td align="center">Diagnóstico</td>
</tr>
<tr>
<td><img src="docs/capturas/escritorio-motor.png" alt="Motor"></td>
<td><img src="docs/capturas/servidor-inicio.png" alt="LLMCC Server"></td>
</tr>
<tr>
<td align="center">Motor y versiones de llama.cpp</td>
<td align="center">LLMCC Server en el navegador</td>
</tr>
</table>

### Simulador avanzado

![Simulador avanzado](docs/capturas/escritorio-simulador-avanzado-es.png)

El interruptor **Sencillo / Avanzado** de arriba a la derecha del Simulador abre todas las opciones de tu llama-server, no solo las pocas que cambian la memoria:

- **Leído de tu propio binario.** LLMCC ejecuta `llama-server --help` del motor que hayas elegido y monta la lista a partir de ahí, así que ves los flags de *esa* versión exacta, con la ayuda original de llama.cpp (en inglés) y sus valores por defecto. Si no puede leer la ayuda (ruta mal puesta, archivo que falta), lo dice en vez de inventar.
- **Agrupado y con buscador.** Contexto y KV cache, GPU y reparto, carga del modelo, CPU e hilos, muestreo, plantilla y razonamiento, herramientas, slots y caché de prompts, servidor y red, multimodal… Cada grupo muestra cuántos flags tiene (o cuántos has cambiado). El buscador encuentra por flag y por descripción.
- **Estimación en vivo.** Los flags marcados con **estimación** (`--ctx-size`, `--batch-size`, `--ubatch-size`, `--gpu-layers`, tipo de KV cache, Flash Attention, `--n-cpu-moe`…) son los mismos controles del modo sencillo: al cambiar uno se actualizan al momento el veredicto de arriba (*Cabe cómodamente*, *Cabe justo*, *Necesita liberar RAM*…) y los GiB de RAM y VRAM que quedan libres. Otras etiquetas: **por petición** (cada petición puede cambiarlo) y **secreto** (nunca se exporta con el perfil).
- **Comando y comprobaciones en vivo.** Con la ventana ancha aparece una columna con la línea de comando exacta (con botón de copiar) y las comprobaciones de tipos, rangos y flags incompatibles contra tu versión de llama-server. Si hay errores, **Iniciar modelo** queda desactivado hasta corregirlos. La etiqueta *Configuración verificada* indica que la malla de reglas no ha encontrado nada mal.
- **Perfiles.** Guarda la configuración con un nombre (separada por ámbito: servidor, carga, generación y agente), aplica **Plantillas** por tarea, **Importa/Exporta** perfiles para compartirlos o usa **Enviar a Hermes** para añadir el modelo con esta configuración al router de Hermes.

## Novedades

### 0.2.0 — 27-12-2026

**Nuevo**
- **App de escritorio para Linux** (AppImage y `.deb`, x86_64 y ARM64): la misma interfaz que en Windows, en su propia ventana, sin navegador.
  - Mide la VRAM de cada motor (fdinfo en AMD e Intel, `nvidia-smi` en NVIDIA).
  - El router de Hermes puede arrancar al iniciar sesión y sigue funcionando al cerrar LLMCC.
  - El asistente del chat usa bash, con reglas propias de Linux: sin `sudo`, carpetas del sistema y claves protegidas, y pregunta antes de cualquier cosa que salga de la carpeta permitida o envíe archivos a otro equipo.
  - Borrar manda los archivos a la papelera, nunca para siempre.
  - Si tu escritorio no tiene bandeja (GNOME sin la extensión AppIndicator), la X cierra LLMCC en vez de esconderlo.
- Focus y Strata son solo de Windows, así que no aparecen en Linux.

**Correcciones**
- En Linux, un llama-server lanzado por LLMCC ya no se queda en marcha si LLMCC se cierra a la fuerza.
- Sin GPU, los búferes de CPU (AMX, KleidiAI, BLAS) ya no cuentan como VRAM.
- Las horas de los registros en Linux son la hora local, no UTC.
- «Sin generación todavía», en Motor, ya está traducido.

### 0.1.1 — 22-12-2026

**Nuevo**
- Interfaz en **español, inglés y chino simplificado** (*Configuración → Idioma*). El menú de la bandeja, las fechas y los números siguen el idioma.
- El instalador está en esos mismos tres idiomas.
- El asistente del chat responde en el idioma en que le escribes.
- README en tres idiomas, con badges y banners.

**Correcciones**
- **LLMCC Server:** «Abrir chat» no funcionaba desde otro equipo, porque llama-server solo escucha en el servidor. Ahora abre la página Chat.
- **LLMCC Server detrás de `tailscale serve`:** todos los clientes parecían venir de 127.0.0.1, así que 8 intentos fallidos de cualquiera bloqueaban a todos durante 10 minutos. Ahora el bloqueo usa la IP real de cada cliente. La cookie de sesión también va marcada como `Secure` en HTTPS.
- **`llmcc-server --help`** arrancaba un servidor con la configuración por defecto, y creaba su carpeta de datos, en vez de mostrar la ayuda. Ahora las opciones desconocidas se rechazan.
- **Hermes en otra máquina:** al YAML que LLMCC ofrece para copiar le faltaba `api_key` cuando el router tiene clave.

### 0.1.0 — 18-12-2026

- Primera versión pública: app de escritorio para Windows (instalador y portable), LLMCC Server para Linux (Proxmox, TrueNAS, VM), CLI y API HTTP.

### Problemas conocidos

- En Linux no están Focus ni Strata.
- El ejecutable no está firmado, así que SmartScreen puede avisar la primera vez.
- La CLI y las guías de `docs/` solo están en español.
- En LLMCC Server, el router de Hermes no crea una clave de acceso por sí solo. Si escucha en la red, mantenlo dentro de tu red local o tailnet.

## Descargas

En [**Releases**](https://github.com/Juarman32/llmcc/releases/latest):

| Archivo | Qué es |
|---|---|
| `LLMCC_0.2.0_x64-setup.exe` | Instalador para Windows 10/11 (x64). |
| `LLMCC-0.2.0-windows-portable.zip` | `LLMCC.exe` sin instalar + `llmcc-cli.exe` (CLI). |
| `LLMCC-0.2.0-linux-x86_64.AppImage` | App de escritorio para Linux x86_64: descárgala, hazla ejecutable y ábrela. |
| `LLMCC-0.2.0-linux-aarch64.AppImage` | App de escritorio para Linux ARM64. |
| `llmcc_0.2.0_linux_x86_64.deb` / `…_aarch64.deb` | La misma app como paquete para Debian, Ubuntu, Mint… |
| `llmcc-server-linux-x86_64.tar.gz` | LLMCC Server para Linux x86_64 (Intel/AMD). |
| `llmcc-server-linux-aarch64.tar.gz` | LLMCC Server para Linux ARM64 (Raspberry Pi 5, Ampere…). |
| `SHA256SUMS.txt` | Sumas SHA-256 de todo lo anterior. |

llama.cpp no va incluido: LLMCC detecta el que tengas o descarga la build oficial adecuada a tu GPU
desde *Motor → Versiones de llama.cpp*.

## Windows: instalar y primer uso

### Instalador

1. Descarga y ejecuta `LLMCC_0.2.0_x64-setup.exe`. Se instala para tu usuario (no pide administrador).
2. El instalador pregunta:
   - la **carpeta del menú Inicio** (o marca «No crear accesos directos» si no lo quieres en Inicio);
   - al final, **«Crear acceso directo en el escritorio»** (casilla).
3. Se desinstala desde *Configuración de Windows → Aplicaciones*.

> El ejecutable no está firmado: Windows SmartScreen puede avisar la primera vez
> (*Más información → Ejecutar de todas formas*). Algunos antivirus marcan herramientas que lanzan
> procesos y miran la memoria de otros programas; el código está aquí para revisarlo.

Necesita **WebView2**, que Windows 10 y 11 ya traen (el instalador lo descarga si falta).

### Portable

Descomprime `LLMCC-0.2.0-windows-portable.zip` donde quieras (también un USB) y abre `LLMCC.exe`.
Comparte datos con la versión instalada si están en el mismo PC.

### Primer uso

1. **Mi PC** analiza tu equipo.
2. En **Motor → Versiones de llama.cpp**, «Buscar la última versión oficial» descarga el llama.cpp
   adecuado (Vulkan para AMD/Intel, CUDA para NVIDIA). Si ya tienes uno, «Buscar en todo el PC».
3. **Descubrir** para buscar un modelo en Hugging Face, o **Biblioteca → Carpetas** si ya tienes `.gguf`.
4. Abre el modelo en el **Simulador**, ajusta el contexto y pulsa **Iniciar modelo**.
5. «Abrir chat» en **Motor** abre la interfaz web de llama-server, o usa la página **Chat**
   (en LLMCC Server, «Abrir chat» lleva a la página Chat).

## App de escritorio para Linux: instalar y primer uso

La misma app que en Windows, en su propia ventana. Funciona en Ubuntu 22.04+, Debian 12+, Fedora 38+
y otras distribuciones de 2022 en adelante, con X11 o Wayland.

### AppImage

```bash
chmod +x LLMCC-0.2.0-linux-x86_64.AppImage
./LLMCC-0.2.0-linux-x86_64.AppImage
```

Necesita FUSE 2: `sudo apt install libfuse2t64` en Ubuntu 24.04, `libfuse2` en la 22.04. Sin FUSE,
añade `--appimage-extract-and-run`.

### Paquete .deb

```bash
sudo apt install ./llmcc_0.2.0_linux_x86_64.deb
```

LLMCC aparece en el menú de aplicaciones. Se desinstala con `sudo apt remove llmcc`.

### Primer uso y diferencias con Windows

Los pasos son los mismos que en Windows ([Primer uso](#primer-uso)). *Motor → Versiones de llama.cpp*
descarga la compilación oficial para Linux (Vulkan, CPU o CUDA).

- **Bandeja:** KDE, Cinnamon, XFCE y MATE muestran el icono de LLMCC junto al reloj. En GNOME, instala
  la extensión *AppIndicator and KStatusNotifierItem Support*. Sin bandeja, la X cierra LLMCC
  (*Configuración* lo explica).
- **Router al iniciar sesión:** una entrada en `~/.config/autostart`, con la ruta del AppImage.
- **No disponible en Linux:** Focus y Strata (usan funciones de Windows).

## LLMCC Server (Linux)

LLMCC sin ventana para un servidor: la misma interfaz en el navegador, el motor llama.cpp para Linux,
y el router de modelos para Hermes en la red. Funciona en Debian 12/13 y Ubuntu 22.04+ (CT o VM de
Proxmox, TrueNAS SCALE en una VM, bare metal), x86_64 o ARM64, con GPU por Vulkan (AMD, Intel,
NVIDIA) o solo CPU. Guía completa: [docs/SERVIDOR.md](docs/SERVIDOR.md).

### Instalar en un Linux que ya tengas

```bash
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/install.sh | sudo bash
```

Instala dependencias (Vulkan, `libgomp1`, `openssh-client`, `pciutils`), crea el usuario de
sistema `llmcc` (grupos `video` y `render`), el servicio systemd `llmcc` y muestra las direcciones
de acceso y el **código de instalación**.

### Crear un CT nuevo en Proxmox (desde el host)

```bash
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/proxmox-ct.sh \
  | TAILSCALE=1 MEMORY=16384 CORES=8 bash
```

Crea un CT Debian sin privilegios, le pasa la GPU (`/dev/dri`, y `/dev/kfd` si hay ROCm), instala
Tailscale dentro (con `TAILSCALE=1`) y LLMCC Server. Variables: `CTID`, `CT_NAME`, `MEMORY` (MiB),
`CORES`, `DISK` (GiB), `STORAGE`, `BRIDGE`, `GPU=none`, `MODELS_HOST=/ruta/del/host` (se monta en
`/srv/modelos`). Necesita Proxmox VE 8.1 o posterior.

Después, para entrar por Tailscale: `pct exec <CTID> -- tailscale up`.

### Sin GitHub (copiando los archivos)

```bash
tar xzf llmcc-server-linux-x86_64.tar.gz
sudo LLMCC_BINARY=./llmcc-server bash install.sh
```

### Primer acceso: crear la cuenta

Abre `http://<ip-del-servidor>:8484` (o `http://<nombre-tailscale>:8484`). **No hay ninguna cuenta
creada**: la primera vez la web te pide crearla con el **código de instalación**, un código de un
solo uso que solo ve quien tiene acceso al servidor:

![Crear cuenta en LLMCC Server](docs/capturas/servidor-crear-cuenta.png)

```bash
sudo llmcc-server setup-code --data /var/lib/llmcc     # muestra el código
journalctl -u llmcc | grep -i código                   # también sale en el registro
```

Después se entra con usuario y contraseña (sesión con cookie). En **Configuración → Cuenta** puedes
cambiar la contraseña y cerrar sesión. Tras 8 intentos fallidos desde una IP se bloquea 10 minutos (detrás de
`tailscale serve` cuenta la IP real de cada cliente, y la cookie va marcada como `Secure`).

> LLMCC Server da acceso a lanzar procesos en el servidor: úsalo en tu red local o en tu tailnet,
> **no lo publiques en Internet**. Para HTTPS dentro de Tailscale: `tailscale serve --bg 8484`.

### Comandos útiles

```bash
systemctl status llmcc            # estado
sudo systemctl restart llmcc      # reiniciar
journalctl -u llmcc -f            # registro en vivo
llmcc-server version

# ¿Contraseña olvidada?
echo 'NUEVA-CONTRASEÑA' | sudo -u llmcc llmcc-server set-password --user USUARIO --data /var/lib/llmcc
sudo systemctl restart llmcc

# Actualizar: vuelve a ejecutar el instalador (conserva datos y cuenta)
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/install.sh | sudo bash

# Desinstalar (los datos de /var/lib/llmcc se quedan)
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/install.sh | sudo bash -s -- --uninstall
```

Configuración en `/etc/llmcc/llmcc.env` (puerto, dirección del router de Hermes, `HF_TOKEN`…).
Variables del instalador: `LLMCC_PORT` (8484), `LLMCC_VERSION` (`v0.2.0`; por defecto la última),
`LLMCC_NO_GPU_PKGS=1`, y `LLMCC_USER` + `LLMCC_PASSWORD` para crear la cuenta sin pasar por la web
(instalaciones desatendidas).

```
llmcc-server [serve] [--listen 0.0.0.0:8484] [--data /var/lib/llmcc] [--no-auth]
llmcc-server setup-code      código para crear la cuenta en la web
llmcc-server set-password    [--user USUARIO]  (lee la contraseña de la entrada estándar)
llmcc-server --router DIR    router de modelos para Hermes (lo arranca el servicio)
llmcc-server version | help
```

## CLI

En Windows, `llmcc-cli.exe` va en el zip portable (cópialo a una carpeta del `PATH` si quieres
usarlo desde cualquier sitio). Desde el código: `cargo run -p llmcc -- <orden>`.

```
llmcc-cli hardware                                  CPU, RAM, GPU y discos
llmcc-cli inspect modelo.gguf                       metadatos de un GGUF sin cargarlo
llmcc-cli simulate modelo.gguf --ctx 16384 [--ngl auto|all|N] [--ctk q8_0 --ctv q8_0] [--ncmoe N] [--explain]
llmcc-cli scenarios modelo.gguf                     escenarios y contexto máximo por tipo de KV
llmcc-cli run modelo.gguf [--server ruta\llama-server.exe] [--port 8080]
llmcc-cli check --port 8080                         procesos en la GPU, otros llama-server, puerto

llmcc-cli library scan [carpetas…] | list | dirs
llmcc-cli engines list | available [--backend vulkan] | install [--backend vulkan]
llmcc-cli hf search "qwen 0.5b" | files <repo> [--check --ctx 8192] | download <repo> <cuant>
llmcc-cli hf compare <repo> [--ctx 8192]            comparador de cuantizaciones

llmcc-cli bench --port 8080                         velocidad de un llama-server en marcha
llmcc-cli benchmarks | calibration [--on|--off]
llmcc-cli params [texto] [--all]                    parámetros del llama-server instalado
llmcc-cli profile list | tasks | export | import [--apply]

llmcc-cli diagnose                                  motor, drivers, disco, VRAM ocupada, puerto
llmcc-cli diagnose --log server.log [--ctx N]       explica por qué falló llama-server
llmcc-cli diagnose --report                         informe para compartir, sin rutas privadas

llmcc-cli focus preview | activate --app chrome.exe [--level soft|deep|maximum] | restore
llmcc-cli hermes …                                  enviar modelos al router de Hermes (copia, diff y deshacer)
```

`--json` da la salida estructurada en `hardware`, `inspect`, `simulate`, `check`, `library` y `bench`.
`llmcc-cli <orden> --help` explica cada una.

## API HTTP del servidor

Todo lo que hace la web está disponible por HTTP. Para scripts se puede usar autenticación básica:

```bash
S=http://llmcc:8484; A='-u admin:tu-contraseña'

curl $A $S/api/info                                          # versión, sistema, nº de órdenes
curl $A -X POST $S/api/invoke/hardware                       # hardware del servidor
curl $A -X POST $S/api/invoke/engine_status                  # motor en marcha (o null)
curl $A -X POST $S/api/invoke/hf_search -H 'content-type: application/json' -d '{"query":"qwen 0.5b"}'
curl $A -N $S/api/events                                     # eventos en vivo (SSE)
```

- `POST /api/invoke/<orden>` con los argumentos en JSON (camelCase). Responde JSON; un error de la
  orden es un `422` con el mensaje.
- `GET /api/events`: eventos (descargas, motor, chat…) como Server-Sent Events.
- `GET /api/fs?path=/srv/modelos`: lista carpetas del servidor.
- `GET /api/download?path=…`: descarga un archivo de la carpeta de datos (lo exportado).
- `GET /api/auth/state`, `POST /api/auth/{setup,login,logout,password}`: cuenta y sesión.

La API de los modelos no es esta: cada llama-server expone su propia API compatible con OpenAI
(`http://servidor:<puerto>/v1`), y el router de Hermes publica todos los modelos en
`http://servidor:8080/v1`.

## Hermes

LLMCC puede dejar un modelo listo en el **router de Hermes** y en su **selector de modelos**, con la
configuración verificada, siempre con copia, diff previo y Deshacer:

- **Windows**: botón **Hermes** en Biblioteca o en el Simulador ([docs/HERMES.md](docs/HERMES.md)).
- **Servidor**: LLMCC crea su propio router (`<datos>/router-hermes`, puerto 8080) y puede escribir
  el `config.yaml` de un Hermes que está en **otra máquina o CT por SSH**, con una llave propia
  limitada a esa única tarea, o darte el YAML para copiarlo ([docs/SERVIDOR.md](docs/SERVIDOR.md#hermes-web-en-otro-ct)).

## Dónde guarda las cosas

| Qué | Windows | Linux (servidor) |
|---|---|---|
| Base de datos (modelos, perfiles, ejecuciones, ajustes) | `%APPDATA%\LLMCC\llmcc.db` | `/var/lib/llmcc/llmcc.db` |
| Modelos descargados | `%LOCALAPPDATA%\LLMCC\models` | `/var/lib/llmcc/models` |
| Versiones de llama.cpp | `%LOCALAPPDATA%\LLMCC\engines` | `/var/lib/llmcc/engines` |
| Registros (14 días) | `%LOCALAPPDATA%\LLMCC\logs` | `/var/lib/llmcc/logs` |
| Token de Hugging Face | Administrador de credenciales (`LLMCC`) | `/etc/llmcc/llmcc.env` (`HF_TOKEN`) |
| Cuenta de la web | — | `/var/lib/llmcc/server.json` (hash con sal) |

En la **app de escritorio para Linux** todo va en `~/.local/share/LLMCC` (base de datos, modelos,
versiones de llama.cpp y registros). El token de Hugging Face se guarda en
`~/.local/share/LLMCC/hf-token`, que solo puede leer tu usuario, o se toma de `HF_TOKEN`.

`LLMCC_HOME` cambia la carpeta de datos. LLMCC no modifica las instalaciones de llama.cpp que ya
tengas: solo las detecta y las usa.

## Compilar desde el código

Requisitos: Rust estable, Node.js 20+ y, en Windows, las herramientas de C++ de Visual Studio.

```bash
# App de escritorio (Windows)
cd app && npm install
npm run tauri dev                 # desarrollo
npm run tauri build               # release + instalador en target/release/bundle/nsis/

# App de escritorio (Linux). Ubuntu/Debian: sudo apt install libwebkit2gtk-4.1-dev \
#   libayatana-appindicator3-dev librsvg2-dev libxdo-dev patchelf
npm run tauri build -- --bundles appimage,deb   # target/release/bundle/{appimage,deb}/

# CLI
cargo build --release -p llmcc    # target/release/llmcc(.exe)

# LLMCC Server (Linux): primero la interfaz web, después el binario
cd app && npm ci && npm run build:web && cd ..
cargo build --release -p llmcc-server
# Binario estático desde cualquier sistema (musl, x86_64 y aarch64):
cargo zigbuild --release -p llmcc-server --target x86_64-unknown-linux-musl

# Tests
cargo test                        # núcleo, CLI y supervisor (sin GPU, modelos ni red)
cargo clippy --workspace --all-targets -- -D warnings
cd app && npm run check
```

```
crates/llmcc-core         núcleo: GGUF, estimador, hardware, supervisor, biblioteca (SQLite),
                          llama.cpp, Hugging Face, descargas, diagnóstico, Hermes
crates/llmcc-cli          CLI `llmcc`
crates/llmcc-server       LLMCC Server (axum): la app de escritorio compilada sin ventana
crates/tauri-shim*        cuña de Tauri para compilar los comandos de la app en el servidor
crates/fake-llama-server  imitación de llama-server para los tests
crates/focus-dummy        ventana de prueba para Focus
app/                      escritorio: Tauri 2 + Svelte 5 (src/web: la variante del navegador)
server/                   install.sh, proxmox-ct.sh y el script de Hermes por SSH
docs/                     guías: servidor, Hermes, router, Focus, chat, Strata, mmap
```

Más: [pruebas en Windows](docs/PRUEBAS-WINDOWS.md) · [Focus](docs/FOCUS.md) ·
[chat con herramientas](docs/AGENTE.md) · [router de Hermes](docs/ROUTER.md) · [mmap](docs/MMAP.md) ·
[Strata](docs/STRATA.md) · [capturas](docs/capturas/README.md).

## Licencia

MIT o Apache-2.0, a tu elección ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)).
llama.cpp, los modelos y Hermes tienen sus propias licencias.
