# Focus: niveles, servicios y restauración

| Nivel | Qué hace |
|---|---|
| **Soft** | Pide el cierre (WM_CLOSE) de las aplicaciones que elijas y espera. Opcional: plan de alto rendimiento y prioridad de llama-server por encima de lo normal. |
| **Deep** | Lo de Soft y además para los **servicios de usuario que hayas autorizado uno a uno**, sube la prioridad de llama-server por encima de lo normal, afinidad opcional («dejar el primer núcleo al sistema») y vuelve a medir RAM y VRAM libres. |
| **Maximum** | Lo de Deep con prioridad **alta**, el plan de **máximo rendimiento** si existe en el equipo (si no, el de alto rendimiento), **menos efectos visuales** (animaciones, transparencias, sombras) y un aviso de los procesos que siguen usando la GPU. |

Nada se termina sin una segunda confirmación y nunca se toca la lista protegida
(Windows, seguridad, controladores, LLMCC, Hermes y sus proxies, otros llama-server).

## Aplicaciones marcadas de antemano

Al abrir Focus, y cada vez que cambias de nivel, salen marcadas las aplicaciones que
no hacen falta para Windows ni para LLMCC. Cada una lleva la categoría y el motivo:

| Categoría | Desde | Ejemplos |
|---|---|---|
| Navegador | Soft | Chrome, Edge, Firefox, Opera, Brave |
| Chat y voz | Soft | Discord, Slack, Teams, WhatsApp, Telegram |
| Launcher de juegos | Soft | Steam, Epic, EA, Ubisoft, Battle.net, app de Xbox (el `launcher.exe` genérico solo si es el de Rockstar) |
| Música y vídeo | Soft | Spotify, VLC, reproductores |
| Sincronización en la nube | Soft | OneDrive, Dropbox, Google Drive |
| Overlay y fondos animados | Soft | Wallpaper Engine (`wallpaper64`), overlays |
| Descargas | Deep | qBittorrent y similares |

Nunca se marcan solas:

- las protegidas (Windows, seguridad, controladores, LLMCC, Hermes, otros llama-server);
- las de «mejor no cerrar»: ventiladores y temperatura (FanControl, NZXT CAM,
  Afterburner/RTSS, Ryzen Master…), Claude, editores y terminales, seguridad y VPN, audio;
- las que tienen **algo sin guardar**: una ventana con `*` o `●` en el título.

La regla que guardes manda siempre: «Mantener» no se marca nunca y «Cerrar» se marca
siempre (salvo que esté protegida). «Marcar recomendadas» vuelve a la propuesta.

En el PC de pruebas (solo lectura) se marca `wallpaper64` en los tres niveles
(0,6 GiB de VRAM). Claude, FanControl, RTSS y SoundDeck salen como «mejor no cerrar».

## Efectos visuales (Maximum)

| Ajuste | Cómo |
|---|---|
| Animaciones de ventanas y controles, minimizar/maximizar, menús, cuadros combinados, desplazamiento suave, información sobre herramientas, fundido de la selección, sombras bajo las ventanas | `SystemParametersInfo` (con `SPIF_UPDATEINIFILE`) |
| Transparencia, animaciones de la barra de tareas, Peek, grabación en segundo plano de Game Bar, «Opción de efectos visuales» | valores DWORD de `HKCU` |

No se tocan el indizador de búsqueda (servicio del sistema) ni el suavizado de fuentes
(se lee peor). Todo es del usuario actual: no hace falta ser administrador. En el
equipo de pruebas la VRAM de `dwm.exe` casi no cambia (6434 → 6430 MiB): lo que se gana es
menos trabajo de composición, no memoria. La casilla se puede quitar.

## Punto de restauración de LLMCC

No es un punto de restauración de Windows. Antes de cambiar nada, Focus guarda el
estado exacto en la base de datos y en
`%APPDATA%\LLMCC\focus\punto-<sesión>-<hora>.json`:
plan de energía, efectos visuales (valor a valor; los que no existían se borran al
restaurar), prioridad, afinidad, servicios y las aplicaciones abiertas con ruta y
argumentos. «Restaurar» lo deja todo como estaba, también si LLMCC se cerró a medias
(se ofrece al arrancar). En Focus → «Puntos de restauración» está el historial.

## Administrador

Focus avisa si LLMCC no se ejecuta como administrador y de lo que no podrá hacer:
parar la mayoría de servicios, cerrar aplicaciones abiertas como administrador y subir
la prioridad de procesos de otras cuentas. «Reiniciar como administrador» abre LLMCC
con UAC (`runas`) y cierra esta ventana; no se puede con un modelo en marcha.

### Prueba con administrador (PC de pruebas)

- «Reiniciar como administrador» desde Focus: UAC aceptado, la ventana se
  cerró y LLMCC volvió a abrirse elevado (`focus preview` → `elevated: true`).
  Ojo: con LLMCC elevado, las herramientas de automatización sin elevar no pueden
  pulsar en su ventana (aislamiento de Windows), así que la parada del servicio se
  probó con la CLI elevada, que usa el mismo código.
- Ninguno de los servicios en marcha era claramente prescindible (GameInput,
  XboxService, Windhawk), así que se creó uno propio: `FocusPruebaSvc`, un
  ejecutable vacío, inicio manual, cuenta LocalService.
- Un primer intento con el nombre `LLMCCTestSvc` fue rechazado: Focus nunca para
  servicios con «LLMCC», «Hermes» o «llama» en el nombre. Correcto.
- Deep con solo ese servicio autorizado: «Running, Manual» → parado
  («Stopped, Manual») → Restaurar → «Running, Manual». Idéntico. Plan de energía
  sin cambios (Equilibrado). Después se retiró la autorización y se borró el
  servicio y su carpeta.

## Servicios

- Solo se listan servicios **que no son del sistema**. Se ocultan y nunca se paran:
  controladores; todo lo que esté en la carpeta de Windows o corra en `svchost.exe`;
  lo instalado bajo `\Microsoft\` o `WindowsApps`; seguridad (antivirus, firewall…);
  GPU, audio, Bluetooth, impresión y refrigeración/monitorización (FanControl,
  NZXT CAM, iCUE, Afterburner…); y LLMCC, Hermes o llama.cpp.
- Hay que autorizar cada servicio (Focus → Deep/Maximum → «Servicios», o
  `llmcc focus authorize NOMBRE`). Sin autorización no se para, aunque se pida.
- Antes de parar un servicio se **anota** en la base de datos (`stopping`); después
  pasa a `stopped` o, si no se pudo, a `failed` con el motivo. Restaurar arranca
  todos los `stopping`/`stopped` que sigan parados.
- Parar o arrancar un servicio suele exigir permisos de administrador. Si LLMCC no
  los tiene, el Administrador de servicios responde «acceso denegado»: se anota,
  se sigue con lo demás y no se insiste.

### Cómo se ha probado

Crear un servicio de prueba propio exige ser administrador, y la sesión de pruebas
no lo es. Por eso el control de servicios va detrás del trait
`services::ServiceControl`, con el SCM real (`services::Scm`) y uno falso en
memoria (`services::FakeScm`). Los tests (`cargo test -p llmcc-core focus`)
cubren con el falso:

- solo se paran los autorizados y en marcha; los del sistema, aunque estén
  autorizados, no;
- «acceso denegado» queda como `failed` y no se intenta arrancar al restaurar;
- el modo prueba (`LLMCC_FOCUS_TEST_SERVICES=a,b`) limita los servicios; con
  `LLMCC_FOCUS_TEST_PIDS` y sin esa variable no se para ninguno;
- Soft nunca toca servicios;
- **caída a mitad**: una sesión de un proceso que ya no existe con un servicio en
  `stopping` se detecta al arrancar y restaurar lo vuelve a arrancar.

Con el SCM real solo se ha **leído** (lista de servicios y clasificación,
`llmcc focus services`). La prioridad y la afinidad se prueban de verdad sobre un
proceso hijo del propio test, y Maximum con el plan de energía real sobre ventanas
de `focus-dummy` en modo prueba; el plan vuelve siempre al anterior.

### Prueba completa de Maximum (PC de pruebas)

Con `LLMCC_FOCUS_TEST_PIDS` limitado a una ventana de prueba propia (tkinter):

1. Antes: plan Equilibrado, todos los efectos activos salvo la sombra del cursor,
   «Opción de efectos visuales» sin definir.
2. `focus activate --level maximum`: ventana cerrada, plan → Alto rendimiento, 13
   efectos cambiados, punto guardado (`punto-4-….json`), ningún servicio parado.
3. `focus restore`: ventana reabierta con sus argumentos, plan → Equilibrado y
   «Efectos visuales restaurados (idénticos a antes)».
4. Comparación automática antes/después de los 14 valores: idénticos. El test
   `tweaks::roundtrip::apply_and_restore_live` (ignorado por defecto) hace lo mismo
   solo con los efectos.

## Restauración al arrancar

Cada sesión guarda el nivel, quién la abrió (`app` o `cli`) y su PID. Al arrancar,
si hay una sesión abierta por la app cuyo proceso ya no existe, LLMCC muestra
«LLMCC se cerró con … Focus activo» con lo pendiente (programas, servicios, plan
de energía, prioridad, afinidad) y ofrece **Restaurar ahora**, **Ver en Focus** o
**Más tarde**. Las sesiones de la CLI siguen abiertas hasta `llmcc focus restore`.

## CLI

```
llmcc focus services                      # servicios que se pueden autorizar
llmcc focus authorize "Steam Client Service"
llmcc focus deauthorize "Steam Client Service"
llmcc focus gpu                           # procesos que usan la GPU
llmcc focus activate --level deep --app chrome.exe
llmcc focus activate --level maximum --service "Steam Client Service"
llmcc focus activate --level soft --recommended   # cierra también las recomendadas
llmcc focus activate --level maximum --no-visual  # sin tocar los efectos visuales
llmcc focus restore
```
