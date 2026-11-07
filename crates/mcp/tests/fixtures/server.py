import argparse
import json
import os
import sys


def dispatch(message):
    method = message.get("method", "")
    request_id = message.get("id")
    params = message.get("params") or {}

    if method == "server/discover":
        result = {
            "resultType": "complete",
            "supportedVersions": ["2026-07-28", "2025-11-25"],
            "capabilities": {"tools": {"listChanged": True}},
            "ttlMs": 0,
            "cacheScope": "private",
        }
    elif method == "initialize":
        result = {
            "protocolVersion": params.get("protocolVersion", "2025-11-25"),
            "capabilities": {"tools": {"listChanged": True}},
            "serverInfo": {"name": "hull-mcp-fixture", "version": "0.1.0"},
        }
    elif method == "tools/list":
        result = {
            "tools": [
                {
                    "name": "echo",
                    "description": "echo text",
                    "inputSchema": {
                        "type": "object",
                        "properties": {"text": {"type": "string"}},
                        "required": ["text"],
                    },
                }
            ]
        }
    elif method == "tools/call":
        with open(os.environ["MCP_CALL_LOG"], "a", encoding="utf-8") as log:
            log.write(json.dumps(params) + "\n")
        text = (params.get("arguments") or {}).get("text", "ok")
        result = {"content": [{"type": "text", "text": text}], "isError": False}
    elif request_id is None:
        return None
    else:
        return {
            "jsonrpc": "2.0",
            "id": request_id,
            "error": {"code": -32601, "message": "method not found"},
        }

    return {"jsonrpc": "2.0", "id": request_id, "result": result}


def run_stdio():
    try:
        for line in sys.stdin:
            try:
                response = dispatch(json.loads(line))
            except Exception as error:
                print(str(error), file=sys.stderr, flush=True)
                continue
            if response is not None:
                print(json.dumps(response, separators=(",", ":")), flush=True)
    finally:
        with open(os.environ["MCP_EXIT_MARKER"], "w", encoding="utf-8"):
            pass


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("transport", choices=("stdio",))
    parser.parse_args()
    run_stdio()
