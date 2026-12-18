# Enviar a Hermes

LLMCC puede dejar un modelo de su Biblioteca listo en el **router de Hermes** y en el
**selector de modelos** de Hermes, con la configuración que ya ha verificado la malla de reglas.
No mete Hermes dentro de LLMCC: solo escribe dos archivos de configuración, siempre con copia,
diff previo, validación y Deshacer.

## Lo que ocupa Hermes en el contexto

Hermes envía su prompt de sistema y las definiciones de todas sus tools en **cada sesión**. LLMCC lo mide
en los registros del router (`<router>\logs\llama-<perfil>.log`). Toma el primer `prompt eval` de más de
4000 tokens tras cada arranque, que es el primer turno de una sesión, y usa la mediana.

- Medido en un equipo de pruebas: **17 234 tokens** (5 sesiones, Qwen3.6 14B y 35B). Con gpt-oss sale menos (~10K)
  por su tokenizador. Si no hay registros, LLMCC usa 17 500.
- **Contexto útil = contexto configurado − 17,2K.**

| Contexto configurado | Contexto útil |
|---|---|
| 32K | 15,5K |
| 64K | 48,3K |
| 128K | 113,8K |

- Hermes pide al menos 64K. Por debajo, LLMCC avisa.

## Qué escribe

Para el modelo `LFM3 1.7B` con el perfil «Agente 64K», el diff exacto que se enseña antes de escribir es:

```diff
--- perfiles-ia.json
-    "local-gptoss-64k": "gptoss-64k"
+    "local-gptoss-64k": "gptoss-64k",
+    "llmcc-lfm3-1.7b-64k": "llmcc-lfm3-1.7b-64k"
 ...
+    "llmcc-lfm3-1.7b-64k": {
+      "descripcion": "LFM3 1.7B desde LLMCC (64K de contexto)",
+      "modelo": "C:\\AI\\models\\LFM3-1.7B-Q4_K_M.gguf",
+      "args": ["--ctx-size", "65536", "--load-mode", "none", "--fit", "off"],
+      "llmcc": { "añadido": …, "perfil": "Agente 64K", "nota": "Añadido por LLMCC…" }
+    }
--- config.yaml
+  llmcc-lfm3-1.7b-64k:
+    model: llmcc-lfm3-1.7b-64k
+    provider: custom
+    base_url: http://127.0.0.1:8080/v1
 ...
+      llmcc-lfm3-1.7b-64k:
+        context_length: 65536
```

- Nombre: `llmcc-<modelo>-<ctx>k`.
- Solo las entradas con ese prefijo **y** la marca `"llmcc"` se consideran de LLMCC. Las del usuario no se
  pueden quitar desde LLMCC.
- Args: los del perfil de LLMCC con KV, `--n-cpu-moe`, `--no-host`, sampling y opciones avanzadas. Lleva el
  `--mmproj` emparejado si el modelo tiene visión. Quita `--model/--host/--port` (los pone el router) y lo que
  ya está en `comun`.
- Los archivos se editan **como texto**, insertando o quitando bloques: no se reordena ni se reformatea nada.
  Se respetan los fines de línea, CRLF incluido.

## Seguridad

1. **Plan:** se calcula el texto de antes y de después y su diff. No se escribe nada.
2. **Validación:** el JSON y el YAML resultantes se vuelven a leer. Quitando la entrada nueva, tienen que ser
   *semánticamente idénticos* al original; si no, se rechaza. Se repite al aplicar, aunque el plan venga de la
   interfaz.
3. **Aplicar:**
   - Si los archivos cambiaron desde el plan, se rechaza.
   - Si no, se guarda una copia `*.bak-llmcc-<hora>` junto a cada original.
   - Se escribe con un archivo temporal y un renombrado, así que nunca queda medio archivo.
   - Si falla el YAML, se devuelve el JSON a como estaba.
   - Se anota en la base de datos (tabla `hermes_changes`) con el SHA-256 de cómo quedó cada archivo.
4. **Deshacer** devuelve las copias byte a byte. Solo se hace si los archivos siguen exactamente como los dejó
   LLMCC (mismo hash); si alguien los tocó después, se rechaza para no perder esos cambios.

## Uso

- **App:**
  - Biblioteca → botón de chat de un modelo (usa el perfil elegido), o Simulador → «Enviar a Hermes» (usa la
    configuración en pantalla).
  - El diálogo muestra:
    - el nombre en Hermes;
    - el contexto útil (barra);
    - la VRAM con lo que lanza el router;
    - los avisos;
    - las propuestas si no cabe (KV q8_0, `--n-cpu-moe N` mínimo que cabe, 64K, cuantización menor);
    - los dos diffs.
  - Tras añadir, ofrece Deshacer. Biblioteca → «Hermes» abre el panel con los modelos del router, «Quitar»
    para los de LLMCC y el historial de cambios con Deshacer.
- **CLI:**

  ```powershell
  llmcc hermes list                                # router, motor, comun, overhead, modelos (L = de LLMCC)
  llmcc hermes diff "LFM3" --profile "Agente 64K"  # entrada, contexto útil, VRAM, avisos y diff; no escribe
  llmcc hermes add  "LFM3" --profile "Agente 64K"  # escribe (con copia); --force si hay errores
  llmcc hermes remove llmcc-lfm3-1.7b-64k [--dry-run]
  llmcc hermes undo [N]                            # el último cambio sin deshacer, o el N
  llmcc hermes changes
  # --dir <carpeta del router> y --hermes-config <config.yaml> para otra instalación
  ```

### Hermes en el Simulador

Una sección nueva muestra lo que carga una sesión de Hermes con el modelo elegido:
- el primer turno, unos 17,2K tokens (medido en los registros del router), y lo que deja para la
  conversación con el contexto elegido;
- el desglose del primer turno. Sale de la última petición que guarda Hermes en
  `sessions/request_dump_*.json` y se reparte por tamaño. Solo cuenta tamaños; no copia texto.
  En un equipo de pruebas: prompt de sistema 5,2K (SOUL.md 0,6K, instrucciones 1,9K, índice de skills
  1,5K, memorias 0,8K, entorno 0,4K) y 32 tools 12,1K, de las que las 14 `kanban_*` son 4,8K;
- si el motor del router carga el modelo, sus entradas en Hermes con su último error, y lo que tiene cargado
  el router (VRAM y si desborda).


## Otros equipos: qué es general y qué depende de este PC

Lo aprendido con Gemma y Qwen4 se aplica en cualquier PC; no depende de rutas ni de esta GPU:

| Problema | Cómo lo trata LLMCC en cualquier equipo |
|---|---|
| KV en f32 a contexto largo (Gemma, 7-13 tok/s) | Regla `kv.f32` (aviso desde 32K). «Enviar a Hermes» lo pasa a f16. |
| Parámetros del router que pisan a los del perfil (`comun`: `-ngl`, `-ub`, `-b`) | Se leen de `perfiles-ia.json`. La estimación usa lo que lanzará el router de verdad, y se avisa de cada conflicto. Para MoE se propone `--n-cpu-moe`, que el router respeta. |
| Proyector de visión (mmproj) | Se suma a la VRAM estimada. |
| Modelo que ya tiene cargado el router | Su VRAM cuenta como libre al calcular (se descarga al cambiar). Se avisa si desborda. |
| Desborde a memoria compartida | Avisa si hay más de 0,5 GiB compartidos **y** menos de 1,5 GiB de VRAM libre, medido con PDH en Windows. Vulkan siempre usa algo de memoria compartida. |
| Motor del router más antiguo que el modelo (Qwen4 con b12701) | Antes de enviar, se prueba el motor del router con el modelo, sin GPU y en menos de 1 s. También se lee el último error de arranque de cada entrada en los registros del router. |
| Lo que ocupa una sesión de Hermes | Se mide en los registros del router y se desglosa con la última petición que guardó Hermes. Sin esos datos se usa un valor por defecto. |
| GPU y motor | Se detectan NVIDIA (CUDA), AMD/Intel (Vulkan), Apple (Metal) y CPU, y se descarga el llama.cpp que toca. Nada depende de la RX 9070 XT. |

Lo que **sí** depende de cómo está montado Hermes:

- **El router.** «Enviar a Hermes» escribe en un router de Hermes: una carpeta con `perfiles-ia.json` (con
  `perfiles`, `modelos` y `comun`) e `ia-router.py` (con `ENG = r"…"`). Se busca en `D:\AI` y `C:\AI`. Si
  está en otro sitio, se elige en el bloque Hermes del Simulador («Cambiar carpeta», en «Router y modelos en Hermes»); la CLI usa la misma carpeta o
  `--dir`. Sin router, si Hermes está instalado, el bloque lo explica y deja elegir la carpeta; si no lo está, no aparece. Nada falla.
- **La configuración de Hermes.** Se busca en `%LOCALAPPDATA%\hermes\config.yaml` y `~/.hermes/config.yaml`.
- **Memoria por proceso (PDH)** solo existe en Windows. En Linux no se muestra el modelo cargado ni el desborde.

Pendiente para equipos **sin** ese router: un modo directo que añada el modelo como proveedor en
`config.yaml`, apuntando al llama-server que arranca LLMCC. Hoy, sin router, no se puede enviar.
