# Router de Hermes de LLMCC

LLMCC exporta modelos al **selector de modelos de Hermes** a través de un router:
un servidor local que publica los nombres en `/v1/models`. Cuando Hermes pide uno,
el router arranca llama-server con la configuración afinada en LLMCC. Solo carga
un modelo a la vez.

## Crear o vincular

Si no hay router en el PC, «Enviar a Hermes» y la tarjeta de Hermes ofrecen
**«Crear/vincular router para exportar a Hermes»**:

- **Crear uno nuevo**: LLMCC crea una carpeta (por defecto
  `%LOCALAPPDATA%\LLMCC\router-hermes`) con `perfiles-ia.json` y `logs\`.
  Después arranca el router con `LLMCC.exe --router <carpeta>`, sin ventana.
  No necesita Python.
  - Puertos: 8080/8081 si están libres; si no, la primera pareja libre.
  - Opcional: arranque con Windows (`HKCU\...\Run`, valor «LLMCC router de Hermes»).
- **Ya tengo uno**: elegir la carpeta, o «Buscar en todo el PC». Sirve un router
  con `perfiles-ia.json`, como el `ia-router.py` original.

La primera vez que se envía un modelo, si el `config.yaml` de Hermes no tiene un
proveedor que apunte al router, se crea `ia-llmcc`. El cambio se muestra antes en
el diff y se aplica con copia y «Deshacer».

## Compatibilidad con `ia-router.py`

Los dos routers usan el mismo `perfiles-ia.json` (`modelos`, `perfiles`, `comun`,
`puerto_router`, `puerto_llama`, `activo`, `precargar`) y los mismos registros:
`router.log`, `llama-<perfil>.log`, `router-estado.json`, `router.pid` y `llama.pid`.

Lo que el script tenía escrito en el código va en el JSON:

- `llama_server`: la ruta del ejecutable.
- `entorno`: variables de entorno, por ejemplo `{"GGML_VK_VISIBLE_DEVICES": "0"}`.

## Pruebas

`cargo test -p fake-llama-server --test router` levanta el router contra el falso
llama-server y comprueba:

- `/v1/models`;
- que carga el perfil que se pide;
- el cambio de perfil;
- el reenvío de las peticiones;
- `router-estado.json`.

`LLMCC_HERMES_ROUTER=none` desactiva la detección automática; también se le puede
dar una carpeta concreta.
