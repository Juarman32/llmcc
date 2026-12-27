<p align="center">
  <img src="docs/marca/banner-animado.svg" alt="LLMCC — Local LLM Control Center" width="100%">
</p>

<p align="center"><b>English</b> · <a href="README.es.md">Español</a> · <a href="README.zh-CN.md">简体中文</a></p>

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

**Find out which models your computer can run, set them up and launch them with llama.cpp**,
without fighting the command line. LLMCC reads your hardware, inspects every `.gguf` without loading
it and tells you whether it fits, with how much context, how many layers go to the GPU and why.
Then it launches it, watches it and, if something goes wrong, explains what happened.

- **Windows**: desktop app (installer or portable).
- **Linux desktop**: the same app as on Windows, as an AppImage or `.deb` (x86_64 and ARM64), no browser needed.
- **Linux**: **LLMCC Server**, the same interface in the browser, as a service (Proxmox, TrueNAS,
  a VM, a mini PC…). Designed to be used over Tailscale or on your local network.
- A **CLI** for all of the above, and an **HTTP API** on the server.
- Interface in **English, Spanish and Simplified Chinese** (*Settings → Language*).

Everything is local: no cloud accounts, no telemetry, no third-party servers (only Hugging Face and
GitHub when you search for models or download llama.cpp).

![My PC](docs/capturas/escritorio-mi-pc.png)

## Contents

- [What it does](#what-it-does)
  - [Advanced Simulator](#advanced-simulator)
- [What's new](#whats-new)
- [Downloads](#downloads)
- [Windows: install and first run](#windows-install-and-first-run)
- [Linux desktop app: install and first run](#linux-desktop-app-install-and-first-run)
- [LLMCC Server (Linux)](#llmcc-server-linux)
- [CLI](#cli)
- [Server HTTP API](#server-http-api)
- [Hermes](#hermes)
- [Where things are stored](#where-things-are-stored)
- [Building from source](#building-from-source)
- [License](#license)

## What it does

| Page | What it's for |
|---|---|
| **My PC / Server** | RAM, dedicated and shared VRAM, CPU, GPU and the recommended backend (Vulkan, CUDA, HIP or CPU). |
| **Library** | Finds your `.gguf` files (your own folders, LM Studio, the llama.cpp cache) and gives each one a **fits / tight / doesn't fit** verdict for this machine. Per-model profiles and run history. |
| **Discover** | Searches GGUF models on Hugging Face and recommends the best quantization for your hardware by reading only each file's header (without downloading the model). Verified downloads. |
| **Simulator** | Computes RAM and VRAM for a given context, GPU layers, quantized KV cache, Flash Attention and MoE experts on CPU. Suggests scenarios, explains where every number comes from and launches the model with one click. Advanced mode with every parameter of the installed llama-server. |
| **Engine** | The running llama-server: estimated vs. real memory, live chart, speed, log, benchmark and llama.cpp versions (downloads the latest verified official build, checked with SHA-256). |
| **Chat** | Chat with the loaded model, with optional tools (files, web, terminal, SSH, MCP) and three permission modes. |
| **Diagnostics** | Explains in plain language why a load failed (memory, port in use, template, damaged model, architecture…) and how to fix it. Exportable logs. |
| **Focus** *(Windows)* | Frees RAM/VRAM by closing, with your permission, whatever you choose, and restores everything afterwards. |
| **Strata** *(Windows)* | Integration with Strata (downloads, chat and monitor). |
| **Settings** | Language, what the window's X button does, theme and, on the server, your account. |

<table>
<tr>
<td><img src="docs/capturas/escritorio-simulador.png" alt="Simulator"></td>
<td><img src="docs/capturas/escritorio-biblioteca.png" alt="Library"></td>
</tr>
<tr>
<td align="center">Simulator</td>
<td align="center">Library</td>
</tr>
<tr>
<td><img src="docs/capturas/escritorio-descubrir.png" alt="Discover"></td>
<td><img src="docs/capturas/escritorio-diagnostico.png" alt="Diagnostics"></td>
</tr>
<tr>
<td align="center">Discover (Hugging Face)</td>
<td align="center">Diagnostics</td>
</tr>
<tr>
<td><img src="docs/capturas/escritorio-motor.png" alt="Engine"></td>
<td><img src="docs/capturas/servidor-inicio.png" alt="LLMCC Server"></td>
</tr>
<tr>
<td align="center">Engine and llama.cpp versions</td>
<td align="center">LLMCC Server in the browser</td>
</tr>
</table>

*(Screenshots are of the Spanish interface; switch language in Settings.)*

### Advanced Simulator

![Advanced Simulator](docs/capturas/escritorio-simulador-avanzado-en.png)

The **Simple / Advanced** switch at the top right of the Simulator opens every option of your llama-server, not just the handful that change memory use:

- **Read from your own binary.** LLMCC runs `llama-server --help` on the engine you picked and builds the list from it, so you see the flags of *that* exact version, with llama.cpp's own help text (in English) and its defaults. If it can't read the help (wrong path, missing file), it says so instead of guessing.
- **Grouped and searchable.** Context and KV cache, GPU and split, model loading, CPU and threads, sampling, template and reasoning, tools, slots and prompt cache, server and network, multimodal… Each group shows how many flags it has (or how many you changed). The search box matches flags and descriptions.
- **Live estimate.** Flags tagged **estimate** (`--ctx-size`, `--batch-size`, `--ubatch-size`, `--gpu-layers`, KV cache type, Flash Attention, `--n-cpu-moe`…) are the same controls as Simple mode: change one and the verdict at the top (*Fits comfortably*, *Just fits*, *Needs free RAM*…) and the GiB of RAM/VRAM left update right away. Other tags: **per request** (each request can override it) and **secret** (never exported with a profile).
- **Live command and checks.** On a wide window a side column shows the exact command line (with a copy button) and checks types, ranges and conflicting flags against your llama-server version. Errors keep **Start model** disabled until fixed. The *Verified configuration* badge means the rule set found nothing wrong.
- **Profiles.** Save the setup with a name (kept by scope: server, loading, generation, agent), apply task **Templates**, **Import/Export** profiles to share them, or **Send to Hermes** to add the model with this configuration to the Hermes router.

## What's new

### 0.2.0 — 2026-12-27

**New**
- **Linux desktop app** (AppImage and `.deb`, x86_64 and ARM64): the same interface as on Windows, in its own window, without a browser.
  - Measures the VRAM of each engine (fdinfo for AMD and Intel, `nvidia-smi` for NVIDIA).
  - The Hermes router can start at login and keeps running after you close LLMCC.
  - The chat assistant uses bash, with rules for Linux: no `sudo`, system folders and keys protected, and it asks before anything that leaves the allowed folder or sends files to another machine.
  - Deleting sends files to the trash, never permanently.
  - If your desktop has no tray (GNOME without the AppIndicator extension), the X closes LLMCC instead of hiding it.
- Focus and Strata are Windows-only, so they don't appear on Linux.

**Fixes**
- On Linux, a llama-server started by LLMCC no longer stays running if LLMCC is killed.
- Without a GPU, CPU buffers (AMX, KleidiAI, BLAS) are no longer counted as VRAM.
- Log times on Linux are now local time instead of UTC.
- "No generation yet" in Engine is now translated.

### 0.1.1 — 2026-12-22

**New**
- Interface in **English, Spanish and Simplified Chinese** (*Settings → Language*). The tray menu, dates and numbers follow the language.
- The installer is available in the same three languages.
- The chat assistant replies in the language you write in.
- README in three languages, with badges and banners.

**Fixes**
- **LLMCC Server:** "Open chat" didn't work from another machine, because llama-server only listens on the server. It now opens the Chat page.
- **LLMCC Server behind `tailscale serve`:** every client looked like 127.0.0.1, so 8 failed logins from anyone locked everybody out for 10 minutes. The lockout now uses each client's real IP. The session cookie is also marked `Secure` over HTTPS.
- **`llmcc-server --help`** started a server with the default settings, and created its data folder, instead of showing the help. Unknown options are now rejected.
- **Hermes on another machine:** the YAML that LLMCC offers to copy was missing `api_key` when the router has a key.

### 0.1.0 — 2026-12-18

- First public release: Windows desktop app (installer and portable), LLMCC Server for Linux (Proxmox, TrueNAS, VM), CLI and HTTP API.

### Known issues

- On Linux, Focus and Strata are not available.
- The executable is not signed, so SmartScreen may warn the first time.
- The CLI and the guides in `docs/` are in Spanish only.
- On LLMCC Server, the Hermes router does not create an access key on its own. If it listens on the network, keep it inside your LAN or tailnet.

## Downloads

From [**Releases**](https://github.com/Juarman32/llmcc/releases/latest):

| File | What it is |
|---|---|
| `LLMCC_0.2.0_x64-setup.exe` | Installer for Windows 10/11 (x64), in English, Spanish or Chinese. |
| `LLMCC-0.2.0-windows-portable.zip` | `LLMCC.exe` without installing + `llmcc-cli.exe` (CLI). |
| `LLMCC-0.2.0-linux-x86_64.AppImage` | Desktop app for Linux x86_64: download, make it executable and run it. |
| `LLMCC-0.2.0-linux-aarch64.AppImage` | Desktop app for Linux ARM64. |
| `llmcc_0.2.0_linux_x86_64.deb` / `…_aarch64.deb` | The same app as a package for Debian, Ubuntu, Mint… |
| `llmcc-server-linux-x86_64.tar.gz` | LLMCC Server for Linux x86_64 (Intel/AMD). |
| `llmcc-server-linux-aarch64.tar.gz` | LLMCC Server for Linux ARM64 (Raspberry Pi 5, Ampere…). |
| `SHA256SUMS.txt` | SHA-256 checksums of everything above. |

llama.cpp is not bundled: LLMCC detects the one you have, or downloads the official build that suits
your GPU from *Engine → llama.cpp versions*.

## Windows: install and first run

### Installer

1. Download and run `LLMCC_0.2.0_x64-setup.exe`. It installs for your user (no administrator needed)
   and asks which language to use.
2. The installer asks for:
   - the **Start menu folder** (or tick "Do not create shortcuts" if you don't want it in Start);
   - at the end, **"Create desktop shortcut"** (checkbox).
3. Uninstall from *Windows Settings → Apps*.

> The executable is not signed: Windows SmartScreen may warn the first time
> (*More info → Run anyway*). Some antivirus products flag tools that launch processes and look at
> other programs' memory; the source code is here for you to review.

It needs **WebView2**, which Windows 10 and 11 already include (the installer downloads it if missing).

### Portable

Unzip `LLMCC-0.2.0-windows-portable.zip` anywhere (a USB drive works too) and open `LLMCC.exe`.
It shares data with the installed version if both are on the same PC.

### First run

1. **My PC** analyzes your machine.
2. In **Engine → llama.cpp versions**, "Find the latest official version" downloads the right
   llama.cpp (Vulkan for AMD/Intel, CUDA for NVIDIA). If you already have one, "Search the whole PC".
3. Use **Discover** to find a model on Hugging Face, or **Library → Folders** if you already have `.gguf` files.
4. Open the model in the **Simulator**, adjust the context and press **Start model**.
5. "Open chat" in **Engine** opens llama-server's web UI, or use the **Chat** page
   (on LLMCC Server, "Open chat" takes you to the Chat page).

The interface follows your system language (Spanish, Chinese, otherwise English); change it in
**Settings → Language**.

## Linux desktop app: install and first run

The same app as on Windows, in its own window. It runs on Ubuntu 22.04+, Debian 12+, Fedora 38+ and
other distributions from 2022 on, with X11 or Wayland.

### AppImage

```bash
chmod +x LLMCC-0.2.0-linux-x86_64.AppImage
./LLMCC-0.2.0-linux-x86_64.AppImage
```

It needs FUSE 2: `sudo apt install libfuse2t64` on Ubuntu 24.04, `libfuse2` on 22.04. Without FUSE, add
`--appimage-extract-and-run`.

### .deb package

```bash
sudo apt install ./llmcc_0.2.0_linux_x86_64.deb
```

LLMCC appears in the applications menu. Uninstall it with `sudo apt remove llmcc`.

### First run and differences from Windows

The steps are the same as on Windows ([First run](#first-run)). *Engine → llama.cpp versions*
downloads the official Linux build (Vulkan, CPU or CUDA).

- **Tray:** KDE, Cinnamon, XFCE and MATE show the LLMCC icon by the clock. On GNOME, install the
  *AppIndicator and KStatusNotifierItem Support* extension. Without a tray, the X closes LLMCC
  (*Settings* explains it).
- **Router at login:** an entry in `~/.config/autostart`, with the path of the AppImage.
- **Not available on Linux:** Focus and Strata (they use Windows functions).

## LLMCC Server (Linux)

LLMCC without a window, for a server: the same interface in the browser, the llama.cpp engine for
Linux, and the model router for Hermes on the network. It runs on Debian 12/13 and Ubuntu 22.04+
(Proxmox CT or VM, TrueNAS SCALE in a VM, bare metal), x86_64 or ARM64, with a GPU through Vulkan
(AMD, Intel, NVIDIA) or CPU only. Full guide (in Spanish): [docs/SERVIDOR.md](docs/SERVIDOR.md).

### Install on an existing Linux machine

```bash
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/install.sh | sudo bash
```

It installs the dependencies (Vulkan, `libgomp1`, `openssh-client`, `pciutils`), creates the `llmcc`
system user (groups `video` and `render`) and the `llmcc` systemd service, then prints the access
addresses and the **setup code**.

### Create a new Proxmox CT (from the host)

```bash
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/proxmox-ct.sh \
  | TAILSCALE=1 MEMORY=16384 CORES=8 bash
```

Creates an unprivileged Debian CT, passes the GPU through (`/dev/dri`, and `/dev/kfd` if ROCm is
present), installs Tailscale inside it (with `TAILSCALE=1`) and LLMCC Server. Variables: `CTID`,
`CT_NAME`, `MEMORY` (MiB), `CORES`, `DISK` (GiB), `STORAGE`, `BRIDGE`, `GPU=none`,
`MODELS_HOST=/path/on/host` (mounted at `/srv/modelos`). Requires Proxmox VE 8.1 or later.

Then, to reach it over Tailscale: `pct exec <CTID> -- tailscale up`.

### Without GitHub (copying the files)

```bash
tar xzf llmcc-server-linux-x86_64.tar.gz
sudo LLMCC_BINARY=./llmcc-server bash install.sh
```

### First access: create the account

Open `http://<server-ip>:8484` (or `http://<tailscale-name>:8484`). **No account exists yet**: the
first time, the web asks you to create one with the **setup code**, a one-time code that only
someone with access to the server can see:

![Create an LLMCC Server account](docs/capturas/servidor-crear-cuenta.png)

```bash
sudo llmcc-server setup-code --data /var/lib/llmcc     # shows the code
journalctl -u llmcc | grep -i código                   # it is also printed in the log
```

After that you sign in with user and password (cookie session). In **Settings → Account** you can
change the password and sign out. After 8 failed attempts from one IP, it is locked for 10 minutes
(behind `tailscale serve` the real client IP is used, and the cookie is marked `Secure`).

> LLMCC Server can launch processes on the server: use it on your local network or your tailnet,
> **do not expose it to the Internet**. For HTTPS inside Tailscale: `tailscale serve --bg 8484`.

### Useful commands

```bash
systemctl status llmcc            # status
sudo systemctl restart llmcc      # restart
journalctl -u llmcc -f            # live log
llmcc-server version

# Forgot the password?
echo 'NEW-PASSWORD' | sudo -u llmcc llmcc-server set-password --user USER --data /var/lib/llmcc
sudo systemctl restart llmcc

# Update: run the installer again (keeps data and account)
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/install.sh | sudo bash

# Uninstall (data in /var/lib/llmcc is kept)
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/install.sh | sudo bash -s -- --uninstall
```

Configuration lives in `/etc/llmcc/llmcc.env` (port, Hermes router address, `HF_TOKEN`…).
Installer variables: `LLMCC_PORT` (8484), `LLMCC_VERSION` (`v0.2.0`; defaults to the latest),
`LLMCC_NO_GPU_PKGS=1`, and `LLMCC_USER` + `LLMCC_PASSWORD` to create the account without the web
(unattended installs).

```
llmcc-server [serve] [--listen 0.0.0.0:8484] [--data /var/lib/llmcc] [--no-auth]
llmcc-server setup-code      code to create the account on the web
llmcc-server set-password    [--user USER]  (reads the password from standard input)
llmcc-server --router DIR    model router for Hermes (started by the service)
llmcc-server version | help
```

## CLI

On Windows, `llmcc-cli.exe` ships in the portable zip (copy it to a folder on your `PATH` to use it
from anywhere). From source: `cargo run -p llmcc -- <command>`. The CLI speaks Spanish.

```
llmcc-cli hardware                                  CPU, RAM, GPU and disks
llmcc-cli inspect model.gguf                        GGUF metadata without loading it
llmcc-cli simulate model.gguf --ctx 16384 [--ngl auto|all|N] [--ctk q8_0 --ctv q8_0] [--ncmoe N] [--explain]
llmcc-cli scenarios model.gguf                      scenarios and max context per KV type
llmcc-cli run model.gguf [--server path\llama-server.exe] [--port 8080]
llmcc-cli check --port 8080                         GPU processes, other llama-servers, port

llmcc-cli library scan [folders…] | list | dirs
llmcc-cli engines list | available [--backend vulkan] | install [--backend vulkan]
llmcc-cli hf search "qwen 0.5b" | files <repo> [--check --ctx 8192] | download <repo> <quant>
llmcc-cli hf compare <repo> [--ctx 8192]            quantization comparison

llmcc-cli bench --port 8080                         speed of a running llama-server
llmcc-cli benchmarks | calibration [--on|--off]
llmcc-cli params [text] [--all]                     parameters of the installed llama-server
llmcc-cli profile list | tasks | export | import [--apply]

llmcc-cli diagnose                                  engine, drivers, disk, VRAM in use, port
llmcc-cli diagnose --log server.log [--ctx N]       explains why llama-server failed
llmcc-cli diagnose --report                         shareable report, without private paths

llmcc-cli focus preview | activate --app chrome.exe [--level soft|deep|maximum] | restore
llmcc-cli hermes …                                  send models to the Hermes router (backup, diff and undo)
```

`--json` gives structured output for `hardware`, `inspect`, `simulate`, `check`, `library` and `bench`.
`llmcc-cli <command> --help` explains each one.

## Server HTTP API

Everything the web does is available over HTTP. For scripts you can use basic authentication:

```bash
S=http://llmcc:8484; A='-u admin:your-password'

curl $A $S/api/info                                          # version, system, number of commands
curl $A -X POST $S/api/invoke/hardware                       # server hardware
curl $A -X POST $S/api/invoke/engine_status                  # running engine (or null)
curl $A -X POST $S/api/invoke/hf_search -H 'content-type: application/json' -d '{"query":"qwen 0.5b"}'
curl $A -N $S/api/events                                     # live events (SSE)
```

- `POST /api/invoke/<command>` with the arguments as JSON (camelCase). Replies with JSON; a command
  error is a `422` with the message.
- `GET /api/events`: events (downloads, engine, chat…) as Server-Sent Events.
- `GET /api/fs?path=/srv/modelos`: lists server folders.
- `GET /api/download?path=…`: downloads a file from the data folder (exports).
- `GET /api/auth/state`, `POST /api/auth/{setup,login,logout,password}`: account and session.

The model API is not this one: each llama-server exposes its own OpenAI-compatible API
(`http://server:<port>/v1`), and the Hermes router publishes all models at `http://server:8080/v1`.

## Hermes

LLMCC can get a model ready in the **Hermes router** and in its **model picker**, with a verified
configuration, always with a backup, a diff beforehand and Undo:

- **Windows**: **Hermes** button in the Library or the Simulator ([docs/HERMES.md](docs/HERMES.md), in Spanish).
- **Server**: LLMCC creates its own router (`<data>/router-hermes`, port 8080) and can write the
  `config.yaml` of a Hermes running on **another machine or CT over SSH**, with its own key limited to
  that single task, or give you the YAML to copy ([docs/SERVIDOR.md](docs/SERVIDOR.md#hermes-web-en-otro-ct)).

## Where things are stored

| What | Windows | Linux (server) |
|---|---|---|
| Database (models, profiles, runs, settings) | `%APPDATA%\LLMCC\llmcc.db` | `/var/lib/llmcc/llmcc.db` |
| Downloaded models | `%LOCALAPPDATA%\LLMCC\models` | `/var/lib/llmcc/models` |
| llama.cpp versions | `%LOCALAPPDATA%\LLMCC\engines` | `/var/lib/llmcc/engines` |
| Logs (14 days) | `%LOCALAPPDATA%\LLMCC\logs` | `/var/lib/llmcc/logs` |
| Hugging Face token | Credential Manager (`LLMCC`) | `/etc/llmcc/llmcc.env` (`HF_TOKEN`) |
| Web account | — | `/var/lib/llmcc/server.json` (salted hash) |

On the **Linux desktop app**, everything goes in `~/.local/share/LLMCC` (database, models, llama.cpp
versions and logs). The Hugging Face token is saved in `~/.local/share/LLMCC/hf-token`, which only
your user can read, or taken from `HF_TOKEN`.

`LLMCC_HOME` changes the data folder. LLMCC never modifies llama.cpp installations you already have:
it only detects and uses them.

## Building from source

Requirements: stable Rust, Node.js 20+ and, on Windows, the Visual Studio C++ build tools.

```bash
# Desktop app (Windows)
cd app && npm install
npm run tauri dev                 # development
npm run tauri build               # release + installer in target/release/bundle/nsis/

# Desktop app (Linux). Ubuntu/Debian: sudo apt install libwebkit2gtk-4.1-dev \
#   libayatana-appindicator3-dev librsvg2-dev libxdo-dev patchelf
npm run tauri build -- --bundles appimage,deb   # target/release/bundle/{appimage,deb}/

# CLI
cargo build --release -p llmcc    # target/release/llmcc(.exe)

# LLMCC Server (Linux): first the web UI, then the binary
cd app && npm ci && npm run build:web && cd ..
cargo build --release -p llmcc-server
# Static binary from any OS (musl, x86_64 and aarch64):
cargo zigbuild --release -p llmcc-server --target x86_64-unknown-linux-musl

# Tests
cargo test                        # core, CLI and supervisor (no GPU, models or network needed)
cargo clippy --workspace --all-targets -- -D warnings
cd app && npm run check
```

```
crates/llmcc-core         core: GGUF, estimator, hardware, supervisor, library (SQLite),
                          llama.cpp, Hugging Face, downloads, diagnostics, Hermes
crates/llmcc-cli          `llmcc` CLI
crates/llmcc-server       LLMCC Server (axum): the desktop app built without a window
crates/tauri-shim*        Tauri shim to build the app's commands on the server
crates/fake-llama-server  llama-server stand-in for the tests
crates/focus-dummy        test window for Focus
app/                      desktop: Tauri 2 + Svelte 5 (src/web: the browser variant)
app/src/i18n              translations (en.json, zh.json; keys are the Spanish source strings)
server/                   install.sh, proxmox-ct.sh and the Hermes-over-SSH script
docs/                     guides (in Spanish): server, Hermes, router, Focus, chat, Strata, mmap
```

### Translations

The source strings are Spanish; `app/src/i18n/en.json` and `zh.json` map them to English and
Chinese, with `{0}` placeholders for the variable parts. To find what's missing:

```bash
cd app
node scripts/i18n-extract.mjs     # collects the strings from Svelte, TypeScript and Rust
node scripts/i18n-missing.mjs     # lists the ones without a translation
```

Corrections and new languages are welcome.

More (in Spanish): [Windows tests](docs/PRUEBAS-WINDOWS.md) · [Focus](docs/FOCUS.md) ·
[chat with tools](docs/AGENTE.md) · [Hermes router](docs/ROUTER.md) · [mmap](docs/MMAP.md) ·
[Strata](docs/STRATA.md) · [screenshots](docs/capturas/README.md).

## License

MIT or Apache-2.0, at your option ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)).
llama.cpp, the models and Hermes have their own licenses.
