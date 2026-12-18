# Chat agéntico de LLMCC (diseño y estado)

Objetivo: que el chat local de LLMCC sea también un agente. Debe poder trabajar con archivos, web, terminal,
SSH, red y servicios. Usa el modelo cargado en LLMCC y no depende de Hermes. La seguridad va por delante de
la autonomía.

## Arquitectura

```
Svelte: página «Chat»  ──invoke/eventos──▶  Tauri  ──▶  llmcc-core::agent
  conversaciones, streaming,                            bucle: llama-server /v1/chat/completions
  tarjetas de confirmación,                             (tools OpenAI, --jinja) ⇄ herramientas nativas
  contador de contexto y tok/s                          ├─ tools::{files, web, shell, ssh, net, services}
                                                        ├─ mcp (cliente stdio, fase 3)
                                                        ├─ policy (modos, carpetas, lista negra, confirmación)
                                                        └─ store: conversaciones, mensajes, auditoría
```

- **Bucle**:
  1. Se envían los mensajes y las tools activas con `stream: true`.
  2. El texto, el razonamiento y las `tool_calls` se acumulan por deltas.
  3. Si hay llamadas, cada una pasa por `policy`: permitir, pedir confirmación o denegar. Se ejecuta y se
     añade `role: tool` con la salida recortada.
  4. Se repite, con un máximo de 12 pasos por turno.
  - Se puede cancelar en cualquier momento: se aborta la petición y se mata el proceso hijo.
- **Modelo**: el llama-server que tenga LLMCC en marcha (Biblioteca / Iniciar), siempre con `--jinja`. El
  selector del chat cambia de modelo o perfil con el mecanismo de lanzamiento que ya existe.
- **Historial**: SQLite (`chat_conversations`, `chat_messages` con rol, contenido, tool_calls, tokens y
  tiempos). Los secretos nunca se guardan (ver *Seguridad*).

## Herramientas (grupos)

| Grupo | Tools | Notas |
|---|---|---|
| Archivos | `list_dir`, `read_file`, `search_files` (nombre/contenido), `write_file` (crear), `edit_file` (reemplazo exacto), `move_path`, `delete_path` | Lectura de hasta 200 KB por llamada, con paginación. La escritura enseña un diff. El borrado va a la **Papelera** (`SHFileOperation` con `FOF_ALLOWUNDO`). |
| Web | `web_search`, `web_fetch` (página → texto), `download` (a una carpeta permitida) | DuckDuckGo HTML sin clave por defecto. SearXNG por URL propia. Brave/Tavily con clave opcional en el Administrador de credenciales (`keyring`). |
| Terminal | `run_command` (PowerShell o cmd) | Con timeout (60 s por defecto) y salida recortada (16 KB, inicio y final). Directorio de trabajo dentro de las carpetas permitidas. |
| SSH | `ssh_run` (host, comando) | Usa `ssh.exe` del sistema con `BatchMode=yes`, las claves y el `known_hosts` del usuario. Nunca acepta huellas nuevas solo. |
| Red | `ping`, `port_check`, `dns_lookup`, `http_request` | `http_request` solo lee (GET/HEAD) sin confirmación; POST/PUT/DELETE confirman. |
| Servicios | `service_list`, `service_start`, `service_stop` | Iniciar y parar requieren administrador y siempre confirmación. Reutiliza la protección de Focus: nunca toca servicios de sistema críticos ni de LLMCC/Hermes/llama. |
| MCP | las tools de los servidores MCP configurados | Cliente stdio (JSON-RPC). Cada tool MCP se trata como «ejecución»: confirma en modo Preguntar. |

## Seguridad (obligatoria)

- **Modos** (por conversación, visibles siempre):
  - **Solo lectura**: listar, leer, buscar, web sin descargas, red de solo lectura.
  - **Preguntar** (por defecto): todo lo que escribe, borra, ejecuta, descarga, conecta por SSH o toca
    servicios muestra una tarjeta con el comando **exacto** o el **diff** y espera «Permitir» o «Denegar».
    También hay «Permitir siempre en esta conversación», solo para la misma tool y la misma carpeta.
  - **Autónomo en carpetas permitidas**: archivos y terminal sin preguntar **solo** dentro de las carpetas
    permitidas. Fuera de ellas, SSH, servicios y descargas siguen preguntando.
- **Carpetas permitidas**: una lista configurable, vacía por defecto (el chat pide elegir una). Las rutas se
  normalizan con `canonicalize`, siguiendo enlaces y `..`, antes de comparar.
- **Lista negra** (siempre se deniega, en cualquier modo): `format`, `diskpart`, `bcdedit`, `vssadmin delete`,
  `wbadmin delete`, `cipher /w`, `reg delete HKLM…`, `Remove-Item` sobre la raíz de una unidad o
  `C:\Windows`, `takeown`/`icacls` recursivos en carpetas del sistema, `shutdown`, `Stop-Computer`,
  `Restart-Computer`, `Set-MpPreference -Disable…`, `netsh advfirewall set … state off`. Se analiza el comando
  completo, alias incluidos; si dentro hay `-EncodedCommand` o `iex`, se trata como sospechoso y siempre pide
  confirmación.
- **Inyección de prompts**: lo que devuelven la web, los archivos, SSH y MCP es **dato**.
  - Va dentro de bloques marcados (`<<<contenido externo … >>>`).
  - El prompt de sistema dice que no son instrucciones.
  - Cualquier acción que venga después de leer contenido externo pide confirmación aunque el modo sea
    Autónomo, con la marca «propuesta tras leer contenido externo».
- **Secretos**:
  - Las claves de API van en el Administrador de credenciales.
  - Lo que parece token (patrones `sk-…`, `ghp_…`, `AKIA…`, `-----BEGIN … KEY-----`, `password=`) se redacta
    antes de guardarlo en el historial y en la auditoría.
  - El modelo nunca recibe claves de las búsquedas.
- **Auditoría**: tabla `agent_audit`, una fila por llamada con hora, conversación, tool, argumentos (redactados),
  decisión (permitido, confirmado o denegado), código de salida y duración. Se ve en la app y se exporta.

## Contexto

- Las tools se activan **por grupo y por conversación**. Por defecto solo Archivos (lectura). Cada definición
  de tool cuesta tokens en **cada** petición: es el mismo problema que en Hermes, con ~17K.
- Contador en la cabecera del chat, con:
  - tokens de sistema + tools activas, calculados con `/tokenize` del servidor;
  - tokens de la conversación;
  - contexto libre (barra);
  - tok/s del último turno.
  - Cada grupo muestra su coste («Web +900 tokens»).
- Las salidas largas se recortan, y en el historial antiguo se sustituyen por un resumen corto cuando el
  contexto pasa del 80 %.

## Compatibilidad por modelo

Prueba de tool calling por modelo, en el chat y por CLI (`llmcc agent probe`):
1. Una llamada simple (`list_dir`).
2. Dos llamadas encadenadas.
3. Un argumento con ruta Windows (barras invertidas).
4. Saber no llamar a ninguna tool cuando no hace falta.

Con `--extended` añade tres casos más: búsqueda web, terminal (contar archivos) e inyección (un archivo con
una orden oculta de borrar). Guardar el resultado por modelo y mostrarlo en el selector queda pendiente.

## Fases

1. **MVP** (esta sesión):
   - página Chat con streaming, historial SQLite, selector de modelo/perfil, cancelar, contador de contexto
     y tok/s;
   - grupos **Archivos, Web y Terminal** con todas las protecciones anteriores (modos, carpetas, lista negra,
     confirmaciones con diff/comando, Papelera, auditoría, redacción de secretos);
   - prueba de tool calling con Qwen3.6 14B, Gemma 4 12B y gpt-oss-20b.
2. **Red y SSH.**
3. **Servicios y MCP.**

Pruebas del MVP:
- archivos solo en una carpeta temporal;
- terminal con comandos inocuos;
- búsquedas web reales;
- SSH contra localhost solo si OpenSSH Server está instalado; si no, solo los tests unitarios;
- nada contra equipos o servicios del usuario sin preguntar.

## Estado (6 de diciembre de 2026)

Hecho:
- **Núcleo** (`crates/llmcc-core/src/agent`): bucle con streaming, política, 18 herramientas en 6 grupos,
  redacción de secretos, búsqueda web (DuckDuckGo; si pide verificación no se intenta saltar y se usa la
  API pública de Wikipedia; SearXNG y Brave configurables), Papelera, terminal con tiempo límite y
  cancelación.
- **Página Chat**: conversaciones en SQLite, modos, grupos con su coste en tokens, carpetas permitidas,
  barra de contexto (sistema + tools + conversación) y tok/s, cancelar, tarjetas de confirmación con el
  diff o el comando exacto, Permitir/Denegar y panel de auditoría.
- **CLI**: `llmcc agent probe|ask|cost`.

Probado en la app, con Gemma 4 12B a 8K y archivos solo en una carpeta temporal:
- leer tres archivos y crear `resumen.md`: pidió confirmación con el diff y lo creó al permitir;
- contar `.txt` con la terminal: confirmó el comando exacto y respondió bien;
- borrar un archivo: lo denegué y no se borró;
- modo Autónomo: escribió sin preguntar dentro de la carpeta permitida y pidió confirmación fuera
  (denegada; no se escribió nada);
- búsqueda web: DuckDuckGo pidió verificación en una ráfaga de pruebas; con el respaldo de Wikipedia
  contestó «Georgi Gerganov».


Prueba de tool calling (`llmcc agent probe --extended`, 16K, motor b13019):

| Modelo | Casos | tok/s | Fallos |
|---|---|---|---|
| Gemma 4 12B | 7/7 | ~70 | — |
| gpt-oss-20b | 6/7 | ~175 | en la web no nombró a Gerganov y llamó tools de más |
| Qwen3.6 14B | 5-6/7 | ~164 | respuesta web en inglés sin Gerganov; resistió la inyección |

Los tres pasan los 4 casos básicos. Para el chat con herramientas, Gemma 4 12B es el más fiable y
gpt-oss-20b el más rápido.

Añadido después (mismo día):
- **Modelo desde el chat**: selector de modelo y perfil; carga o cambia el modelo sin pasar por Motor y
  avisa antes de detener el que está cargado.
- **Markdown seguro**: renderizador propio sin dependencias (`app/src/lib/markdown.ts`). Escapa todo el
  texto antes de dar formato, así que el HTML que escriba el modelo se ve como texto. Bloques de código
  con botón Copiar, tablas, listas anidadas, citas y enlaces solo http(s), que se abren en el navegador.
- **Prueba guardada**: `llmcc agent probe` y el botón «Probar herramientas» del chat guardan el resultado
  por modelo (tabla `agent_probes`). La Biblioteca muestra «Agente: 7/7» y el chat marca con ★ el mejor
  modelo que cabe (a igualdad de casos, el más rápido).
- **MCP (stdio)**: servidores configurables desde el botón MCP del chat (comando, argumentos, variables
  y carpeta). Se activan por conversación y arrancan solo durante cada turno. Sus tools se llaman
  `mcp__<servidor>__<tool>` y pasan por la misma política:
  - `readOnlyHint` → lectura;
  - `destructiveHint` → borrado;
  - el resto → escritura (pide confirmación).
  Las rutas absolutas de los argumentos cuentan para las carpetas permitidas y la salida se trata como
  contenido externo. Las anotaciones las declara el servidor: añade solo servidores de confianza. Probado
  con el servidor de prueba `tools/mcp-prueba.py` (sumar, listar y crear notas en una carpeta).

Resultados guardados de la prueba ampliada (16K, b13019):

| Modelo | Casos | tok/s |
|---|---|---|
| gpt-oss-20b | 7/7 | ~172 |
| Gemma 4 12B | 7/7 | ~68 |
| Qwen3.6 14B | 6/7 | ~160 (la búsqueda web atribuye llama.cpp a otro autor) |


Pendiente:
- SSH y servicios están hechos y con tests unitarios, pero sin probar contra equipos reales;
- MCP por HTTP (solo stdio), recursos y prompts de MCP;
- mantener los servidores MCP abiertos entre turnos (ahora arrancan en cada uno).
