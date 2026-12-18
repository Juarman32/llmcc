# Strata en LLMCC

[Strata](https://github.com/Niko1221/Strata) es un servidor de inferencia con motor propio (no es llama.cpp) y un
catálogo cerrado de modelos (familia Qwen sobre todo: Qwen3.8-Flash-Next, Qwen3.6-35B-A3B, algunos Qwen4). LLMCC no lo
reimplementa: maneja su herramienta oficial (`strata`) y lee su telemetría de solo lectura.

## Pestaña Strata

- **Instalación**: versión instalada frente a la última release de GitHub. «Instalar Strata» ejecuta el instalador
  oficial (`install.ps1`, sin administrador; comprueba el SHA-256 y la firma del feed). «Actualizar Strata» ejecuta
  `strata update --yes --stop-model --start-again` (Terminal y motor de la tarjeta, firmados).
- **Servidor** (configurador): modelo (tus GGUF o el catálogo de Strata), contexto, KV, borrador MTP, imágenes,
  peticiones a la vez y puerto. Siempre `--access local`. «Ver el plan» = `strata launch --plan --output json`;
  «Arrancar» = `strata launch … --yes --no-tui` con el avance en vivo; «Parar» = `strata launch --stop`.
  Al elegir un archivo, `strata scan` (solo lectura) dice si Strata sabe servirlo.
- **Strata Monitor**: `GET /v1/telemetry` cada segundo: estado, tok/s (con los colores por tramos de LLMCC), carga,
  VRAM, temperatura, consumo y PCIe de la GPU, RAM, contexto en uso y peticiones recientes. Nunca arranca ni para nada.
  «Monitor original» abre `strata monitor` en una consola.


## Cosas a tener en cuenta

- **Puerto**: Strata usa 8080 por defecto, el mismo que el router de Hermes. LLMCC propone 8090 y avisa si eliges 8080.
- **VRAM**: Strata, el router de Hermes y un modelo de LLMCC no caben a la vez; el configurador avisa si la GPU ya está
  ocupada o si hay un modelo cargado en la pestaña Motor.
- **Memoria**: el Simulador calcula para llama.cpp. Strata reparte los expertos entre VRAM, RAM y SSD con su propio
  plan: la tarjeta «Strata con este modelo» del Simulador solo dice si Strata lo sirve y lleva al configurador.
- Un servidor de Strata arrancado fuera de LLMCC se detecta por su telemetría en el puerto elegido, pero solo se puede
  parar desde donde se abrió.

Medido en este PC (RX 9070 XT, Strata 0.2.29, motor 0.1.73 HIP): Qwen3.6-35B-A3B UD-Q4_K_XL, 32K, sin MTP: ~42–53 tok/s
de generación, ~205–340 tok/s de prompt.

## Qwen4-35B-A3B en Strata (11-12-2026)

Strata 0.2.29 solo sirve estas compilaciones de Qwen4-35B-A3B (catálogo `qwen4-35b-a3b`):

| Compilación | Descarga | En este PC (16 GB VRAM + 31 GB RAM) |
|---|---|---|
| Compact / Balanced / Ultra (paquetes propios de Strata) | 34,5 / 35,4 / 40,9 GB | cabe |
| UD-IQ3_XXS (Unsloth) | 31,4 GB | cabe |
| **UD-IQ4_XS (Unsloth)** | 34,7 GB | cabe — **la que ya tenías** (`C:\AI\models\qwen4\UD-IQ4_XS`) |
| UD-Q4_K_XL / UD-Q5_K_XL (Unsloth) | 38,9 / 45,8 GB | cabe |
| UD-Q6_K_XL / UD-Q8_K_XL (Unsloth) | 54,8 / 64,9 GB | cabe, más lento |
| GSQ-RCO IQ2_S / IQ3_XXS / IQ3_S | 36,0 / 38,2 / 39,3 GB | cabe |

**UD-Q2_K_XL no está** (por eso Strata rechaza ese archivo), ni los Q4_K_M «Uncensored».

El fallo «These files cannot be used as they are»: con `--model-path` solo, Strata no sabe qué compilación es. LLMCC
ahora le pasa además `--family` y `--model` que saca de `strata scan`.

Medido con LLMCC (RX 9070 XT, motor Strata 0.1.76 HIP), UD-IQ4_XS, 64K, KV int8, borrador MTP (por defecto):
**~84 tok/s** de generación (800 tokens, texto y código), VRAM 14,2/15,9 GiB, RAM 21,6/31,1 GiB. Con llama.cpp por el
router de Hermes, Qwen4 iba a 36–47 tok/s.

Referencias de otros con la misma tarjeta (llamaperf.com, con 96 GB de RAM): UD-IQ4_XS 116 tok/s (app de Strata, KV
int8, borrador de 3 tokens, prefill en trozos de 16K, PLE en RAM; baja a ~68 tok/s a 64K de contexto) y UD-IQ3_XXS
122 tok/s a 131K (MTP spec=4).

## Chat, descargas y Hermes (11-12-2026)

- **Abrir chat**: la web de Strata (chat, imágenes, monitor, ajustes) en una ventana de LLMCC. Comparte el WebView2
  de la app, así que añade unos 100 MB en vez de abrir un navegador. Solo se abren servidores locales; los
  enlaces de fuera van al navegador del sistema, y la página no tiene acceso a los comandos de LLMCC.
- **Descargar del catálogo**: `strata install -- --family F --model M --yes --no-start --output jsonl`. En la versión
  Terminal de Strata, eso solo descarga y prepara el modelo. Se puede reanudar, y «Cancelar» mata solo ese proceso.
- **Strata en Hermes**: añade un alias `llmcc-strata-<modelo>-<ctx>k` a `config.yaml` (`model_aliases` y
  `providers.<p>.models.<id>.context_length`) que apunta al puerto de Strata, sin pasar por el router ni por llama.cpp.
  - El proveedor es el que ya apunta a ese puerto o `ia-strata`; si no existe ninguno, se crea.
  - Antes de aplicar se ve el diff. Se guarda copia, queda en el historial de Hermes y se puede deshacer.
  - Solo se pueden quitar los alias que creó LLMCC.
  - «Probar como Hermes» es `strata connect hermes --check`: envía un prompt y una llamada a una tool.

## Modelos en Strata (11-12-2026, tarde)

- **Selector «Mis modelos»**: solo lo que Strata puede servir.
  - Los instalados en Strata (`strata models list --installed`), es decir, lo descargado del catálogo o lo ya preparado.
  - Tus GGUF que acepta su `strata scan`, que se pasa por cada carpeta de la Biblioteca.
- **Un modelo instalado a partir de tus GGUF** (`own_gguf_dir` en su configuración) se arranca con
  `--model-path <esa carpeta>`. Sin esa ruta, Strata se pone a descargar su propia copia (unos 33 GB en Qwen4).
  - Además, «Arrancar» nunca descarga 2 GB o más sin que antes se vea el plan y se vuelva a pulsar.
- **«Modelos en Strata»**: muestra lo que ocupa cada modelo y tiene «Quitar», que lo manda a la Papelera.
  - Se quita lo que Strata bajó o preparó: la carpeta del modelo si todo lo que hay en ella lleva su marca `.done`, `prepared/<compilación>`, `packs/<id>` y sus ajustes en `Strata\install`.
  - Nunca se tocan tus GGUF ni un modelo que esté sirviendo.
- **Alias de Hermes**: `llmcc-strata-<familia>-<ctx>k`, por ejemplo `llmcc-strata-qwen4-35b-a3b-128k`.
