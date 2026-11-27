"""One keyless, held chat-completions turn for the offscreen agent Stop scene."""
import json
import sys
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

MODEL = "fixture-agent-stop"


class Provider(BaseHTTPRequestHandler):
    timeout = 2

    def do_GET(self):
        if self.path != "/v1/models" or "Authorization" in self.headers:
            self.send_error(404)
            return
        payload = json.dumps({"data": [{"id": MODEL}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_POST(self):
        if self.path != "/v1/chat/completions" or "Authorization" in self.headers:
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
        "provider": "chat_completions",
        "preset": "lmstudio",
        "endpoint": f"http://127.0.0.1:{server.server_port}/v1",
        "model": MODEL,
    }
    pending = root / "agent-stop-route.tmp"
    pending.write_text(json.dumps({"default_route": "fixture", "routes": [route]}))
    pending.replace(root / "provider-routes.json")
    while time.monotonic() < deadline:
        server.handle_request()
