<p align="center">
  <img src="docs/marca/banner-animado.svg" alt="LLMCC — Local LLM Control Center" width="100%">
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.es.md">Español</a> · <b>简体中文</b></p>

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

# Local LLM Control Center（LLMCC）

**了解你的电脑能运行哪些模型，用 llama.cpp 一键准备并启动**，无需和命令行较劲。LLMCC 读取你的硬件，
在不加载模型的情况下检查每个 `.gguf`，告诉你它是否装得下、能用多大的上下文、有多少层放到 GPU 上，以及原因。
然后它会启动模型、持续监控；如果出了问题，还会解释发生了什么。

- **Windows**：桌面应用（安装版或便携版）。
- **Linux 桌面版**：与 Windows 相同的应用，AppImage 或 `.deb`（x86_64 和 ARM64），无需浏览器。
- **Linux**：**LLMCC Server**，在浏览器中使用同样的界面，作为服务运行（Proxmox、TrueNAS、虚拟机、迷你主机……）。
  适合通过 Tailscale 或在局域网内使用。
- 以上所有功能都有 **命令行（CLI）**，服务器还提供 **HTTP API**。
- 界面支持 **简体中文、英文和西班牙文**（*设置 → 语言*）。

一切都在本地：没有云账户、没有遥测、没有第三方服务器（只有在搜索模型或下载 llama.cpp 时才会访问 Hugging Face 和 GitHub）。

![我的电脑](docs/capturas/escritorio-mi-pc.png)

## 目录

- [功能](#功能)
  - [高级模拟器](#高级模拟器)
- [更新内容](#更新内容)
- [下载](#下载)
- [Windows：安装与首次使用](#windows安装与首次使用)
- [Linux 桌面版：安装与首次使用](#linux-桌面版安装与首次使用)
- [LLMCC Server（Linux）](#llmcc-serverlinux)
- [命令行](#命令行)
- [服务器 HTTP API](#服务器-http-api)
- [Hermes](#hermes)
- [数据存放位置](#数据存放位置)
- [从源码编译](#从源码编译)
- [许可证](#许可证)

## 功能

| 页面 | 用途 |
|---|---|
| **我的电脑 / 服务器** | 内存、专用和共享显存、CPU、GPU，以及推荐的后端（Vulkan、CUDA、HIP 或 CPU）。 |
| **模型库** | 找到你的 `.gguf` 文件（自定义文件夹、LM Studio、llama.cpp 缓存），并为每个模型给出在本机上 **装得下 / 刚好 / 装不下** 的结论。每个模型的配置和运行记录。 |
| **发现** | 在 Hugging Face 上搜索 GGUF 模型，只读取文件头（不下载模型）就能为你的硬件推荐最合适的量化版本。下载带校验。 |
| **模拟器** | 根据上下文、GPU 层数、量化 KV 缓存、Flash Attention 和放在 CPU 上的 MoE 专家计算内存和显存。给出推荐方案，解释每个数字的来源，一键启动模型。高级模式可使用已安装 llama-server 的全部参数。 |
| **引擎** | 正在运行的 llama-server：预估与实际内存对比、实时图表、速度、日志、基准测试，以及 llama.cpp 版本管理（下载经 SHA-256 校验的最新官方版本）。 |
| **聊天** | 与已加载的模型聊天，可选工具（文件、网页、终端、SSH、MCP），三种权限模式。 |
| **诊断** | 用通俗的语言解释加载失败的原因（内存、端口被占用、模板、模型损坏、架构……）以及如何解决。日志可导出。 |
| **Focus** *（Windows）* | 经你同意后关闭你选择的程序以释放内存/显存，之后全部恢复。 |
| **Strata** *（Windows）* | 与 Strata 集成（下载、聊天和监控）。 |
| **设置** | 语言、窗口 X 按钮的行为、主题，以及服务器上的账户。 |

<table>
<tr>
<td><img src="docs/capturas/escritorio-simulador.png" alt="模拟器"></td>
<td><img src="docs/capturas/escritorio-biblioteca.png" alt="模型库"></td>
</tr>
<tr>
<td align="center">模拟器</td>
<td align="center">模型库</td>
</tr>
<tr>
<td><img src="docs/capturas/escritorio-descubrir.png" alt="发现"></td>
<td><img src="docs/capturas/escritorio-diagnostico.png" alt="诊断"></td>
</tr>
<tr>
<td align="center">发现（Hugging Face）</td>
<td align="center">诊断</td>
</tr>
<tr>
<td><img src="docs/capturas/escritorio-motor.png" alt="引擎"></td>
<td><img src="docs/capturas/servidor-inicio.png" alt="LLMCC Server"></td>
</tr>
<tr>
<td align="center">引擎与 llama.cpp 版本</td>
<td align="center">浏览器中的 LLMCC Server</td>
</tr>
</table>

*（截图为西班牙文界面；可在“设置”中切换语言。）*

### 高级模拟器

![高级模拟器](docs/capturas/escritorio-simulador-avanzado-zh.png)

模拟器右上角的 **简易 / 高级** 开关会打开 llama-server 的全部选项，而不只是影响内存的那几个：

- **直接读取你的程序。** LLMCC 对你选择的引擎运行 `llama-server --help` 并据此生成列表，所以你看到的是*该版本*的全部参数，附带 llama.cpp 原始帮助（英文）和默认值。如果读不到帮助（路径错误、文件缺失），会直接提示，而不是猜测。
- **分组并可搜索。** 上下文和 KV 缓存、GPU 与分配、模型加载、CPU 和线程、采样、模板和推理、工具、槽位和提示词缓存、服务器和网络、多模态…… 每组显示参数数量（或你改过的数量）。搜索框可按参数名和说明查找。
- **实时估算。** 标有 **估算** 的参数（`--ctx-size`、`--batch-size`、`--ubatch-size`、`--gpu-layers`、KV 缓存类型、Flash Attention、`--n-cpu-moe`……）与简易模式是同一组控件：改动后，顶部的结论（*轻松装下*、*刚好装下*、*需要释放内存*……）和剩余的内存/显存 GiB 会立即更新。其他标签：**按请求**（每个请求可覆盖）和 **机密**（导出配置时不包含）。
- **实时命令和检查。** 窗口足够宽时，侧栏会显示完整命令行（可复制），并按你的 llama-server 版本检查类型、范围和互相冲突的参数。有错误时 **启动模型** 按钮不可用，直到修正。*已验证配置* 标签表示规则检查没有发现问题。
- **配置。** 为当前设置命名保存（按服务器、加载、生成、智能体分开保存），套用按任务的 **模板**，**导入/导出** 配置以便分享，或用 **发送到 Hermes** 把这个模型连同配置加入 Hermes 路由。

## 更新内容

### 0.2.0 — 2026-12-27

**新增**
- **Linux 桌面应用**（AppImage 和 `.deb`，x86_64 和 ARM64）：与 Windows 相同的界面，独立窗口，无需浏览器。
  - 测量每个引擎的显存（AMD 和 Intel 用 fdinfo，NVIDIA 用 `nvidia-smi`）。
  - Hermes 路由可以在登录时启动，关闭 LLMCC 后继续运行。
  - 聊天助手使用 bash，并有针对 Linux 的规则：不用 `sudo`，保护系统文件夹和密钥；任何离开允许文件夹或把文件发送到其他电脑的操作都会先询问。
  - 删除会把文件移到回收站，从不永久删除。
  - 如果桌面没有托盘（GNOME 未装 AppIndicator 扩展），点 X 会关闭 LLMCC，而不是隐藏。
- Focus 和 Strata 仅适用于 Windows，因此在 Linux 上不显示。

**修复**
- 在 Linux 上，如果 LLMCC 被强制结束，它启动的 llama-server 不会再继续运行。
- 没有 GPU 时，CPU 缓冲区（AMX、KleidiAI、BLAS）不再计入显存。
- Linux 上日志时间改为本地时间，而不是 UTC。
- 引擎页面的“尚无生成”已翻译。

### 0.1.1 — 2026-12-22

**新增**
- 界面支持 **简体中文、英文和西班牙文**（*设置 → 语言*）。托盘菜单、日期和数字也会跟随所选语言。
- 安装程序同样提供这三种语言。
- 聊天助手会用你提问时使用的语言回复。
- README 提供三种语言，并加入了徽章和横幅。

**修复**
- **LLMCC Server：** 从另一台电脑无法使用“打开聊天”，因为 llama-server 只在服务器本机监听。现在它会打开聊天页面。
- **在 `tailscale serve` 之后运行的 LLMCC Server：** 所有客户端看起来都来自 127.0.0.1，因此任何人登录失败 8 次都会把所有人锁定 10 分钟。现在按每个客户端的真实 IP 计算。通过 HTTPS 访问时，会话 Cookie 也会带上 `Secure` 标记。
- **`llmcc-server --help`** 会用默认设置启动一个服务器（并创建数据文件夹），而不是显示帮助。现在会拒绝未知选项。
- **另一台机器上的 Hermes：** 当路由设有密钥时，LLMCC 提供复制的 YAML 中缺少 `api_key`。

### 0.1.0 — 2026-12-18

- 首个公开版本：Windows 桌面应用（安装版和便携版）、Linux 版 LLMCC Server（Proxmox、TrueNAS、虚拟机）、命令行和 HTTP API。

### 已知问题

- Linux 上没有 Focus 和 Strata。
- 可执行文件没有签名，Windows SmartScreen 第一次运行时可能会提示。
- 命令行和 `docs/` 中的指南只有西班牙文。
- 在 LLMCC Server 上，Hermes 路由不会自动创建访问密钥。如果它在网络上监听，请只在局域网或 tailnet 内使用。

## 下载

在 [**Releases**](https://github.com/Juarman32/llmcc/releases/latest) 页面：

| 文件 | 说明 |
|---|---|
| `LLMCC_0.2.0_x64-setup.exe` | Windows 10/11（x64）安装程序，支持中文、英文和西班牙文。 |
| `LLMCC-0.2.0-windows-portable.zip` | 免安装的 `LLMCC.exe` + `llmcc-cli.exe`（命令行）。 |
| `LLMCC-0.2.0-linux-x86_64.AppImage` | 适用于 Linux x86_64 的桌面应用：下载、设为可执行后运行。 |
| `LLMCC-0.2.0-linux-aarch64.AppImage` | 适用于 Linux ARM64 的桌面应用。 |
| `llmcc_0.2.0_linux_x86_64.deb` / `…_aarch64.deb` | 同一个应用的 Debian、Ubuntu、Mint…… 软件包。 |
| `llmcc-server-linux-x86_64.tar.gz` | 适用于 Linux x86_64（Intel/AMD）的 LLMCC Server。 |
| `llmcc-server-linux-aarch64.tar.gz` | 适用于 Linux ARM64（树莓派 5、Ampere……）的 LLMCC Server。 |
| `SHA256SUMS.txt` | 以上所有文件的 SHA-256 校验和。 |

不包含 llama.cpp：LLMCC 会检测你已有的版本，或在 *引擎 → llama.cpp 版本* 中下载适合你 GPU 的官方版本。

## Windows：安装与首次使用

### 安装程序

1. 下载并运行 `LLMCC_0.2.0_x64-setup.exe`。它为当前用户安装（不需要管理员权限），并会询问使用哪种语言。
2. 安装程序会询问：
   - **开始菜单文件夹**（如果不想放到开始菜单，可勾选“不创建快捷方式”）；
   - 最后，**“创建桌面快捷方式”**（复选框）。
3. 在 *Windows 设置 → 应用* 中卸载。

> 可执行文件没有签名：Windows SmartScreen 第一次可能会提示（*更多信息 → 仍要运行*）。
> 一些杀毒软件会标记启动进程并查看其他程序内存的工具；源代码都在这里，欢迎审查。

需要 **WebView2**，Windows 10 和 11 已自带（缺少时安装程序会自动下载）。

### 便携版

把 `LLMCC-0.2.0-windows-portable.zip` 解压到任意位置（U 盘也可以），打开 `LLMCC.exe`。
如果在同一台电脑上，它与安装版共享数据。

### 首次使用

1. **我的电脑** 会分析你的机器。
2. 在 **引擎 → llama.cpp 版本** 中，“查找最新官方版本”会下载合适的 llama.cpp（AMD/Intel 用 Vulkan，NVIDIA 用 CUDA）。
   如果你已经有了，点“搜索整台电脑”。
3. 用 **发现** 在 Hugging Face 上找模型；如果已有 `.gguf` 文件，用 **模型库 → 文件夹**。
4. 在 **模拟器** 中打开模型，调整上下文，然后点 **启动模型**。
5. **引擎** 中的“打开聊天”会打开 llama-server 的网页界面，也可以使用 **聊天** 页面
   （在 LLMCC Server 上，“打开聊天”会跳转到聊天页面）。

界面默认跟随系统语言（中文、西班牙文，其他情况为英文）；可在 **设置 → 语言** 中更改。

## Linux 桌面版：安装与首次使用

与 Windows 相同的应用，独立窗口。可在 Ubuntu 22.04+、Debian 12+、Fedora 38+ 以及 2022 年以后的其他发行版上运行，支持 X11 和 Wayland。

### AppImage

```bash
chmod +x LLMCC-0.2.0-linux-x86_64.AppImage
./LLMCC-0.2.0-linux-x86_64.AppImage
```

需要 FUSE 2：Ubuntu 24.04 上 `sudo apt install libfuse2t64`，22.04 上 `libfuse2`。没有 FUSE 时，加上 `--appimage-extract-and-run`。

### .deb 软件包

```bash
sudo apt install ./llmcc_0.2.0_linux_x86_64.deb
```

LLMCC 会出现在应用菜单中。用 `sudo apt remove llmcc` 卸载。

### 首次使用及与 Windows 的区别

步骤与 Windows 相同（[首次使用](#首次使用)）。*引擎 → llama.cpp 版本* 会下载官方的 Linux 版本（Vulkan、CPU 或 CUDA）。

- **托盘：** KDE、Cinnamon、XFCE 和 MATE 会在时钟旁显示 LLMCC 图标。GNOME 需要安装 *AppIndicator and KStatusNotifierItem Support* 扩展。没有托盘时，点 X 会关闭 LLMCC（*设置* 中有说明）。
- **登录时启动路由：** 在 `~/.config/autostart` 中添加一项，使用 AppImage 的路径。
- **Linux 上不可用：** Focus 和 Strata（它们使用 Windows 功能）。

## LLMCC Server（Linux）

没有窗口、面向服务器的 LLMCC：浏览器中同样的界面、Linux 版 llama.cpp 引擎，以及在网络中为 Hermes 提供的模型路由。
支持 Debian 12/13 和 Ubuntu 22.04+（Proxmox CT 或虚拟机、TrueNAS SCALE 虚拟机、物理机），x86_64 或 ARM64，
GPU 通过 Vulkan（AMD、Intel、NVIDIA）或仅用 CPU。完整指南（西班牙文）：[docs/SERVIDOR.md](docs/SERVIDOR.md)。

### 在已有的 Linux 上安装

```bash
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/install.sh | sudo bash
```

它会安装依赖（Vulkan、`libgomp1`、`openssh-client`、`pciutils`），创建系统用户 `llmcc`（属于 `video` 和 `render` 组）
和 systemd 服务 `llmcc`，并显示访问地址和 **安装代码**。

### 在 Proxmox 中新建 CT（在宿主机上运行）

```bash
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/proxmox-ct.sh \
  | TAILSCALE=1 MEMORY=16384 CORES=8 bash
```

创建一个非特权 Debian CT，直通 GPU（`/dev/dri`，有 ROCm 时还有 `/dev/kfd`），在其中安装 Tailscale（`TAILSCALE=1` 时）
和 LLMCC Server。变量：`CTID`、`CT_NAME`、`MEMORY`（MiB）、`CORES`、`DISK`（GiB）、`STORAGE`、`BRIDGE`、`GPU=none`、
`MODELS_HOST=/宿主机/路径`（挂载到 `/srv/modelos`）。需要 Proxmox VE 8.1 或更高版本。

之后，要通过 Tailscale 访问：`pct exec <CTID> -- tailscale up`。

### 不经过 GitHub（复制文件）

```bash
tar xzf llmcc-server-linux-x86_64.tar.gz
sudo LLMCC_BINARY=./llmcc-server bash install.sh
```

### 首次访问：创建账户

打开 `http://<服务器IP>:8484`（或 `http://<tailscale名称>:8484`）。**此时还没有任何账户**：第一次访问时，
网页会要求你用 **安装代码** 创建账户。这是一次性代码，只有能访问服务器的人才能看到：

![创建 LLMCC Server 账户](docs/capturas/servidor-crear-cuenta.png)

```bash
sudo llmcc-server setup-code --data /var/lib/llmcc     # 显示代码
journalctl -u llmcc | grep -i código                   # 日志中也会显示
```

之后使用用户名和密码登录（Cookie 会话）。在 **设置 → 账户** 中可以修改密码和退出登录。
同一 IP 连续失败 8 次后会被锁定 10 分钟（在 `tailscale serve` 之后按每个客户端的真实 IP 计算，Cookie 带 `Secure` 标记）。

> LLMCC Server 可以在服务器上启动进程：请在局域网或你的 tailnet 中使用，**不要暴露到公网**。
> 在 Tailscale 中使用 HTTPS：`tailscale serve --bg 8484`。

### 常用命令

```bash
systemctl status llmcc            # 状态
sudo systemctl restart llmcc      # 重启
journalctl -u llmcc -f            # 实时日志
llmcc-server version

# 忘记密码？
echo '新密码' | sudo -u llmcc llmcc-server set-password --user 用户名 --data /var/lib/llmcc
sudo systemctl restart llmcc

# 更新：重新运行安装程序（保留数据和账户）
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/install.sh | sudo bash

# 卸载（/var/lib/llmcc 中的数据会保留）
curl -fsSL https://raw.githubusercontent.com/Juarman32/llmcc/main/server/install.sh | sudo bash -s -- --uninstall
```

配置文件在 `/etc/llmcc/llmcc.env`（端口、Hermes 路由地址、`HF_TOKEN`……）。
安装程序变量：`LLMCC_PORT`（8484）、`LLMCC_VERSION`（`v0.2.0`；默认最新）、`LLMCC_NO_GPU_PKGS=1`，
以及 `LLMCC_USER` + `LLMCC_PASSWORD`（无需网页即可创建账户，用于无人值守安装）。

```
llmcc-server [serve] [--listen 0.0.0.0:8484] [--data /var/lib/llmcc] [--no-auth]
llmcc-server setup-code      在网页上创建账户所需的代码
llmcc-server set-password    [--user 用户名]（从标准输入读取密码）
llmcc-server --router DIR    Hermes 模型路由（由服务启动）
llmcc-server version | help
```

## 命令行

在 Windows 上，`llmcc-cli.exe` 包含在便携版 zip 中（复制到 `PATH` 中的文件夹即可随处使用）。
从源码运行：`cargo run -p llmcc -- <命令>`。命令行输出为西班牙文。

```
llmcc-cli hardware                                  CPU、内存、GPU 和磁盘
llmcc-cli inspect 模型.gguf                          不加载即可查看 GGUF 元数据
llmcc-cli simulate 模型.gguf --ctx 16384 [--ngl auto|all|N] [--ctk q8_0 --ctv q8_0] [--ncmoe N] [--explain]
llmcc-cli scenarios 模型.gguf                        各 KV 类型的方案和最大上下文
llmcc-cli run 模型.gguf [--server 路径\llama-server.exe] [--port 8080]
llmcc-cli check --port 8080                         GPU 上的进程、其他 llama-server、端口

llmcc-cli library scan [文件夹…] | list | dirs
llmcc-cli engines list | available [--backend vulkan] | install [--backend vulkan]
llmcc-cli hf search "qwen 0.5b" | files <仓库> [--check --ctx 8192] | download <仓库> <量化>
llmcc-cli hf compare <仓库> [--ctx 8192]             量化版本对比

llmcc-cli bench --port 8080                         正在运行的 llama-server 的速度
llmcc-cli benchmarks | calibration [--on|--off]
llmcc-cli params [文本] [--all]                      已安装 llama-server 的参数
llmcc-cli profile list | tasks | export | import [--apply]

llmcc-cli diagnose                                  引擎、驱动、磁盘、已用显存、端口
llmcc-cli diagnose --log server.log [--ctx N]       解释 llama-server 失败的原因
llmcc-cli diagnose --report                         可分享的报告，不含私人路径

llmcc-cli focus preview | activate --app chrome.exe [--level soft|deep|maximum] | restore
llmcc-cli hermes …                                  把模型发送到 Hermes 路由（备份、差异对比和撤销）
```

`hardware`、`inspect`、`simulate`、`check`、`library` 和 `bench` 支持 `--json` 结构化输出。
`llmcc-cli <命令> --help` 查看每个命令的说明。

## 服务器 HTTP API

网页能做的一切都可以通过 HTTP 完成。脚本中可以使用基本认证：

```bash
S=http://llmcc:8484; A='-u admin:你的密码'

curl $A $S/api/info                                          # 版本、系统、命令数量
curl $A -X POST $S/api/invoke/hardware                       # 服务器硬件
curl $A -X POST $S/api/invoke/engine_status                  # 正在运行的引擎（或 null）
curl $A -X POST $S/api/invoke/hf_search -H 'content-type: application/json' -d '{"query":"qwen 0.5b"}'
curl $A -N $S/api/events                                     # 实时事件（SSE）
```

- `POST /api/invoke/<命令>`，参数为 JSON（camelCase）。返回 JSON；命令出错时返回 `422` 和错误信息。
- `GET /api/events`：事件（下载、引擎、聊天……），格式为 Server-Sent Events。
- `GET /api/fs?path=/srv/modelos`：列出服务器上的文件夹。
- `GET /api/download?path=…`：下载数据文件夹中的文件（导出的内容）。
- `GET /api/auth/state`、`POST /api/auth/{setup,login,logout,password}`：账户和会话。

模型的 API 不是这个：每个 llama-server 都提供自己的 OpenAI 兼容 API（`http://服务器:<端口>/v1`），
Hermes 路由在 `http://服务器:8080/v1` 上发布所有模型。

## Hermes

LLMCC 可以把模型配置到 **Hermes 路由** 和它的 **模型选择器** 中，配置经过验证，并且总是有备份、事先的差异对比和撤销：

- **Windows**：模型库或模拟器中的 **Hermes** 按钮（[docs/HERMES.md](docs/HERMES.md)，西班牙文）。
- **服务器**：LLMCC 创建自己的路由（`<数据>/router-hermes`，端口 8080），并可以通过 SSH 写入 **另一台机器或 CT** 上
  Hermes 的 `config.yaml`，使用一把仅限于此任务的专用密钥；也可以直接给你 YAML 让你复制
  （[docs/SERVIDOR.md](docs/SERVIDOR.md#hermes-web-en-otro-ct)）。

## 数据存放位置

| 内容 | Windows | Linux（服务器） |
|---|---|---|
| 数据库（模型、配置、运行记录、设置） | `%APPDATA%\LLMCC\llmcc.db` | `/var/lib/llmcc/llmcc.db` |
| 下载的模型 | `%LOCALAPPDATA%\LLMCC\models` | `/var/lib/llmcc/models` |
| llama.cpp 版本 | `%LOCALAPPDATA%\LLMCC\engines` | `/var/lib/llmcc/engines` |
| 日志（保留 14 天） | `%LOCALAPPDATA%\LLMCC\logs` | `/var/lib/llmcc/logs` |
| Hugging Face 令牌 | 凭据管理器（`LLMCC`） | `/etc/llmcc/llmcc.env`（`HF_TOKEN`） |
| 网页账户 | — | `/var/lib/llmcc/server.json`（加盐哈希） |

在 **Linux 桌面版** 上，所有内容都在 `~/.local/share/LLMCC`（数据库、模型、llama.cpp 版本和日志）。Hugging Face 令牌保存在 `~/.local/share/LLMCC/hf-token`，只有你的用户能读取，也可以用 `HF_TOKEN`。

`LLMCC_HOME` 可以更改数据文件夹。LLMCC 不会修改你已有的 llama.cpp 安装：只会检测并使用它们。

## 从源码编译

要求：稳定版 Rust、Node.js 20+，Windows 上还需要 Visual Studio C++ 构建工具。

```bash
# 桌面应用（Windows）
cd app && npm install
npm run tauri dev                 # 开发
npm run tauri build               # 发布版 + 安装程序，位于 target/release/bundle/nsis/

# 桌面应用（Linux）。Ubuntu/Debian：sudo apt install libwebkit2gtk-4.1-dev \
#   libayatana-appindicator3-dev librsvg2-dev libxdo-dev patchelf
npm run tauri build -- --bundles appimage,deb   # target/release/bundle/{appimage,deb}/

# 命令行
cargo build --release -p llmcc    # target/release/llmcc(.exe)

# LLMCC Server（Linux）：先构建网页界面，再构建二进制
cd app && npm ci && npm run build:web && cd ..
cargo build --release -p llmcc-server
# 在任何系统上构建静态二进制（musl，x86_64 和 aarch64）：
cargo zigbuild --release -p llmcc-server --target x86_64-unknown-linux-musl

# 测试
cargo test                        # 核心、命令行和监控（无需 GPU、模型或网络）
cargo clippy --workspace --all-targets -- -D warnings
cd app && npm run check
```

```
crates/llmcc-core         核心：GGUF、估算器、硬件、进程监控、模型库（SQLite）、
                          llama.cpp、Hugging Face、下载、诊断、Hermes
crates/llmcc-cli          `llmcc` 命令行
crates/llmcc-server       LLMCC Server（axum）：不带窗口编译的桌面应用
crates/tauri-shim*        在服务器上编译应用命令所用的 Tauri 适配层
crates/fake-llama-server  测试用的 llama-server 模拟程序
crates/focus-dummy        Focus 的测试窗口
app/                      桌面：Tauri 2 + Svelte 5（src/web：浏览器版本）
app/src/i18n              翻译（en.json、zh.json；键为西班牙文原文）
server/                   install.sh、proxmox-ct.sh 和通过 SSH 配置 Hermes 的脚本
docs/                     指南（西班牙文）：服务器、Hermes、路由、Focus、聊天、Strata、mmap
```

### 翻译

原文为西班牙文；`app/src/i18n/en.json` 和 `zh.json` 把它们映射为英文和中文，可变部分用 `{0}` 占位。查找缺少的翻译：

```bash
cd app
node scripts/i18n-extract.mjs     # 从 Svelte、TypeScript 和 Rust 中收集文本
node scripts/i18n-missing.mjs     # 列出尚未翻译的文本
```

欢迎改进翻译或添加新语言。

更多（西班牙文）：[Windows 测试](docs/PRUEBAS-WINDOWS.md) · [Focus](docs/FOCUS.md) ·
[带工具的聊天](docs/AGENTE.md) · [Hermes 路由](docs/ROUTER.md) · [mmap](docs/MMAP.md) ·
[Strata](docs/STRATA.md) · [截图](docs/capturas/README.md)。

## 许可证

MIT 或 Apache-2.0，任选其一（[LICENSE-MIT](LICENSE-MIT)、[LICENSE-APACHE](LICENSE-APACHE)）。
llama.cpp、模型和 Hermes 各有自己的许可证。
