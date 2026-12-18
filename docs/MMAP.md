# mmap frente a `--load-mode none` en Windows

Por defecto, llama-server carga el GGUF con mmap. En Windows eso deja el archivo mapeado en el *working set* del proceso, aunque todos los pesos se hayan copiado ya a la GPU. La RAM libre baja en la misma medida, como si el modelo estuviera en las dos memorias.

## Medidas

Medido el 5-12-2026 con llama.cpp b13007 (Vulkan), una RX 9070 XT de 16 GB y 32 GB de RAM. Condiciones: `--ctx-size 4096`, `--parallel 1` y el puerto 18504. Los valores se tomaron 3 s después de que `/health` respondiera; se hicieron dos pasadas y salieron iguales. Script: `scratchpad/m2/loadmode.ps1`, fuera del repositorio.

| Modelo | Capas en GPU | Modo | Carga | Working set | Privada | RAM libre del sistema |
|---|---|---|---|---|---|---|
| Gemma 4 12B Q4 (6,3 GiB) | todas | mmap (por defecto) | 4,1–4,7 s | **6,50 GiB** | 7,33 GiB | 12,8 GiB |
| | todas | `--load-mode none` | 3,1 s | **0,82 GiB** | 7,88 GiB | 18,5 GiB |
| | todas | `--load-mode dio` | 3,1 s | 0,95 GiB | 8,00 GiB | 18,5 GiB |
| | 20 de 48 | mmap | 3,1 s | 6,83 GiB | 3,90 GiB | 12,7 GiB |
| | 20 de 48 | `--load-mode none` | 3,1 s | 4,58 GiB | 7,88 GiB | 14,9 GiB |
| Qwen3.6 14B A3B Q4_K_M (7,9 GiB) | todas | mmap | 5,6 s | **7,82 GiB** | 8,57 GiB | 11,6 GiB |
| | todas | `--load-mode none` | 3,6 s | **0,51 GiB** | 8,86 GiB | 18,9 GiB |

La memoria «privada» incluye lo que el driver de Vulkan reserva para el proceso. No cambia mucho entre modos y no es RAM física ocupada.

## Decisión

- LLMCC lanza con `--load-mode none` por defecto. Las versiones antiguas, que no tienen esa opción, reciben `--no-mmap`. Sin mmap se liberan entre 5 y 7 GiB de RAM con el modelo en la GPU, y la carga es igual o más rápida.
- El Simulador tiene un interruptor «Cargar con mmap». Si se activa, la estimación de RAM suma los pesos que están en la GPU y añade una nota.
- Cuándo conviene mmap: con un modelo que va casi todo en CPU y no cabe en la RAM libre. Con mmap, Windows puede ir paginando el archivo en lugar de fallar, aunque irá lento.
