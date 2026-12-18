"""Servidor MCP de prueba para LLMCC (stdio, sin dependencias).

Uso: python mcp-prueba.py <carpeta>

Tools:
- sumar(a, b): solo lectura, sin rutas.
- listar_notas(): solo lectura; lista los .txt de la carpeta.
- crear_nota(nombre, texto): escribe <carpeta>/<nombre>.txt (no sale de la carpeta).
"""
import json
import os
import sys

sys.stdin.reconfigure(encoding="utf-8")
sys.stdout.reconfigure(encoding="utf-8")
DIR = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else ".")

TOOLS = [
    {
        "name": "sumar",
        "description": "Suma dos números.",
        "inputSchema": {"type": "object", "properties": {"a": {"type": "number"}, "b": {"type": "number"}}, "required": ["a", "b"]},
        "annotations": {"readOnlyHint": True},
    },
    {
        "name": "listar_notas",
        "description": "Lista las notas (.txt) de la carpeta del servidor: " + DIR,
        "inputSchema": {"type": "object", "properties": {}},
        "annotations": {"readOnlyHint": True},
    },
    {
        "name": "crear_nota",
        "description": "Crea o reemplaza una nota de texto en la carpeta del servidor.",
        "inputSchema": {
            "type": "object",
            "properties": {"nombre": {"type": "string", "description": "sin extensión"}, "texto": {"type": "string"}},
            "required": ["nombre", "texto"],
        },
        "annotations": {"readOnlyHint": False, "destructiveHint": False},
    },
]


def text(t, error=False):
    return {"content": [{"type": "text", "text": t}], "isError": error}


def call(name, args):
    if name == "sumar":
        r = args["a"] + args["b"]
        return text(str(int(r) if float(r).is_integer() else r))
    if name == "listar_notas":
        return text("\n".join(sorted(f for f in os.listdir(DIR) if f.endswith(".txt"))) or "(ninguna)")
    if name == "crear_nota":
        n = str(args.get("nombre", ""))
        if not n or any(c in n for c in "\\/:*?\"<>|") or n.startswith("."):
            return text("nombre no válido", True)
        p = os.path.join(DIR, n + ".txt")
        with open(p, "w", encoding="utf-8") as f:
            f.write(str(args.get("texto", "")))
        return text("creada " + p)
    return text("tool desconocida: " + name, True)


def send(m):
    sys.stdout.write(json.dumps(m, ensure_ascii=False) + "\n")
    sys.stdout.flush()


for line in sys.stdin:
    try:
        msg = json.loads(line)
    except ValueError:
        continue
    mid, method = msg.get("id"), msg.get("method")
    if mid is None:
        continue  # notificaciones
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {
            "protocolVersion": msg["params"].get("protocolVersion", "2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "llmcc-prueba", "version": "1.0"},
        }})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid, "result": {"tools": TOOLS}})
    elif method == "tools/call":
        p = msg.get("params", {})
        try:
            res = call(p.get("name"), p.get("arguments") or {})
        except Exception as e:  # noqa: BLE001
            res = text("error: %s" % e, True)
        send({"jsonrpc": "2.0", "id": mid, "result": res})
    elif method == "ping":
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "método no soportado"}})
