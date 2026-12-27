"""Loopback-only provider for the offscreen Stop and ready-catalog scenes."""
import json
import sys
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

mode = sys.argv[2] if len(sys.argv) > 2 else "stop"
if mode not in ("stop", "catalog", "duplicate"):
    raise SystemExit("unknown capture provider mode")
response = sys.argv[3] if len(sys.argv) > 3 else "success"
if response not in ("success", "large") or (mode != "catalog" and response != "success"):
    raise SystemExit("unknown capture model response")
MODEL = "fixture-agent-stop" if mode == "stop" else "gpt-5.1"


class Provider(BaseHTTPRequestHandler):
    timeout = 2

    def do_GET(self):
        expected_auth = "Bearer capture-only-dummy" if mode == "catalog" else None
        path = self.path.split("?", 1)[0]
        if path != "/v1/models" or self.headers.get("Authorization") != expected_auth:
            self.send_error(404)
            return
        levels = lambda *efforts: [{"effort": effort} for effort in efforts]
        models = [
            {"id": MODEL, "supported_reasoning_levels": levels("low", "medium", "high", "xhigh")},
            {"id": "gpt-5-mini", "supported_reasoning_levels": levels("low", "medium")},
        ]
        if response == "large":
            models += [{"id": f"gpt-scratch-{i:03}"} for i in range(500)]
        payload = json.dumps(
            {"data": [{"id": MODEL}]} if mode == "stop" else {"data": models}
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_POST(self):
        if mode != "stop" or self.path != "/v1/chat/completions" or "Authorization" in self.headers:
            self.send_error(404)
            return
        (root / "agent-stop-request-received").touch()
        # Keeping this request open keeps the real run active. The runner
        # terminates the provider after capture; this deadline covers lost parents.
        time.sleep(max(0, deadline - time.monotonic()))
        self.send_error(503, "Capture gate expired")


root = Path(sys.argv[1])
deadline = time.monotonic() + 60
with HTTPServer(("127.0.0.1", 0), Provider) as server:
    server.timeout = 0.25
    route = {
        "id": "fixture",
        "provider_id": "fixture",
        "provider": "openai" if mode == "catalog" else "chat_completions",
        "endpoint": f"http://127.0.0.1:{server.server_port}/v1",
        "model": MODEL,
    }
    if mode == "catalog":
        route["effort"] = "medium"
        print(f"capture catalog endpoint: {route['endpoint']} (key: capture-only-dummy)", file=sys.stderr, flush=True)
    else:
        route["preset"] = "lmstudio"
    pending = root / "agent-stop-route.tmp"
    if mode == "duplicate":
        routes = [
            {**route, "id": f"fixture-{index}", "provider_id": f"fixture-{index}"}
            for index in (1, 2)
        ]
    else:
        routes = [route]
    pending.write_text(json.dumps({"default_route": routes[0]["id"], "routes": routes}))
    pending.replace(root / "provider-routes.json")
    while time.monotonic() < deadline:
        server.handle_request()
