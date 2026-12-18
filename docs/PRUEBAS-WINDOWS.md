# Pruebas en tu PC con Windows

Lo que no se puede probar desde Linux: DXGI, contadores PDH, Job Objects, WebView2 y un llama-server real con GPU.

## 0. Requisitos

- Rust (ya lo tienes) con el toolchain MSVC: `rustup default stable-x86_64-pc-windows-msvc`.
- Visual Studio Build Tools con "Desarrollo para el escritorio con C++".
- Node.js 20+ (para la app).
- Un `llama-server.exe` reciente (release de github.com/ggml-org/llama.cpp, build CUDA si tienes NVIDIA, Vulkan si AMD/Intel).

## 1. Tests y CLI

```powershell
cd llmcc
cargo test
cargo run -p llmcc -- hardware
```

Comprueba con el Administrador de tareas (Rendimiento → GPU):

- [ ] Nombre de la GPU correcto.
- [ ] "VRAM dedicada" = "Memoria de GPU dedicada" del Administrador de tareas.
- [ ] "libre" ≈ dedicada − "uso de memoria de GPU dedicada". Si sale `?`, los contadores PDH no responden: dímelo.
- [ ] "compartida" = "Memoria de GPU compartida".
- [ ] Si tienes iGPU + dGPU, ambas aparecen y la integrada se marca como tal.

## 2. Estimador contra la realidad

Con un GGUF que ya tengas (veo carpetas `llama-qwen*` en tu usuario):

```powershell
cargo run -p llmcc -- inspect C:\ruta\modelo.gguf
cargo run -p llmcc -- simulate C:\ruta\modelo.gguf --ctx 8192
cargo run --release -p llmcc -- run C:\ruta\modelo.gguf --server C:\ruta\llama-server.exe --ctx 8192
```

- [ ] `run` arranca, llega a "Listo" y la URL abre el chat de llama-server en el navegador.
- [ ] Pega la tabla "Estimado / Medido" que imprime. Es el dato que más necesito para calibrar.
- [ ] Mientras corre, anota la VRAM dedicada del Administrador de tareas (incluye la sobrecarga de CUDA, que el "Medido" no ve).
- [ ] Prueba `--ngl all` con un contexto que no quepa (p. ej. `--ctx 65536`): debe decir "NO CABE EN VRAM" y sugerir un `-ngl`.
- [ ] Ctrl+C detiene y libera la VRAM (compruébalo en el Administrador de tareas).
- [ ] Cierra la consola con la X mientras corre el modelo: llama-server debe morir también (Job Object). Comprueba que no queda `llama-server.exe` en el Administrador de tareas.

## 3. App de escritorio

```powershell
cd app
npm install
npm run tauri dev
```

- [ ] Mi PC muestra lo mismo que la CLI.
- [ ] Simulador: eliges un .gguf, mueves el contexto y las cifras cambian al instante.
- [ ] Iniciar modelo → pestaña Motor → Listo → "Abrir chat" abre una ventana con el chat.
- [ ] Al cerrar la app con el modelo cargado, la VRAM se libera.
- [ ] `npm run tauri build` genera un instalador NSIS en `target/release/bundle/nsis/`. Apunta su tamaño.
