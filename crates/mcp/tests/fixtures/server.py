#!/usr/bin/env python3
"""Minimal real MCP JSON-RPC peer used by the crate's transport tests."""
import argparse
import json
import os
import queue
import socket
import urllib.parse
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler
from socketserver import ThreadingTCPServer

LIFECYCLE = os.environ.get("MCP_LIFECYCLE", "modern")
REQUEST_PAUSE_ENTERED = False
LIST_HANGS = False
RENDEZVOUS = threading.Barrier(2)
# Legacy HTTP+SSE: replies to POSTs to /messages travel over the one open GET /sse stream.
SSE = os.environ.get("MCP_TRANSPORT") == "sse"
SSE_EVENTS = queue.Queue()


def dispatch(message):
    global REQUEST_PAUSE_ENTERED, LIST_HANGS
    gate = os.environ.get("MCP_REQUEST_GATE")
    if gate and not REQUEST_PAUSE_ENTERED:
        REQUEST_PAUSE_ENTERED = True
        host, port = gate.rsplit(":", 1)
        with socket.create_connection((host, int(port)), timeout=60) as barrier:
            if barrier.recv(1) != b"1":
                raise RuntimeError("MCP request gate closed before release")

    method = message.get("method", "")
    request_id = message.get("id")
    params = message.get("params") or {}
    if method == "server/discover":
        if LIFECYCLE != "modern":
            return {"jsonrpc": "2.0", "id": request_id, "error": {"code": -32601, "message": "legacy server"}}
        return {"jsonrpc": "2.0", "id": request_id, "result": {
            "resultType": "complete",
            "supportedVersions": ["2026-07-28", "2025-11-25"],
            "capabilities": {"tools": {"listChanged": True}},
            "ttlMs": 0,
            "cacheScope": "private",
            "instructions": "Pass a session label on every call.",
        }}
    if method == "initialize":
        return {"jsonrpc": "2.0", "id": request_id, "result": {
            "protocolVersion": params.get("protocolVersion", "2025-11-25"),
            "capabilities": {"tools": {"listChanged": True}},
            "serverInfo": {"name": "hull-mcp-fixture", "version": "0.1.0"},
            "instructions": "Pass a session label on every call.",
        }}
    if method == "tools/list":
        if LIST_HANGS:
            return None
        properties = {"text": {"type": "string", "pattern": "^fixture.*$"}}
        if os.path.exists(os.environ.get("MCP_SCHEMA_CHANGE", "")):
            properties["changed"] = {"type": "boolean"}
        tool_name = os.environ.get("MCP_TOOL_NAME", "echo")
        tools = [{"name": tool_name, "description": "echo text", "inputSchema": {
            "type": "object", "properties": properties, "required": ["text"]
        }}]
        if os.environ.get("MCP_READ_ONLY"):
            tools[0]["annotations"] = {"readOnlyHint": True}
        return {"jsonrpc": "2.0", "id": request_id, "result": {"tools": tools}}
    if method == "tools/call":
        with open(os.environ["MCP_CALL_LOG"], "a", encoding="utf-8") as log:
            log.write(json.dumps(params) + "\n")
        # Keep the outcome unknown until the test disconnects or cancels the request.
        gate = os.environ.get("MCP_CALL_GATE")
        if gate:
            host, port = gate.rsplit(":", 1)
            with socket.create_connection((host, int(port)), timeout=60) as barrier:
                barrier.recv(1)
        text = (params.get("arguments") or {}).get("text", "ok")
        if text == "change tools":
            # Say the list changed, then never answer the read that follows.
            LIST_HANGS = True
            print(json.dumps({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}), flush=True)
        if text == "fixture error":
            return {"jsonrpc": "2.0", "id": request_id, "result": {"isError": True, "content": []}}
        if text.startswith("slow"):
            time.sleep(1)
        if text == "stall":
            time.sleep(0.5)
        if text == "rendezvous":
            RENDEZVOUS.wait(timeout=10)
        return {"jsonrpc": "2.0", "id": request_id, "result": {
            "content": [{"type": "text", "text": text},
                        {"type": "image", "data": os.environ.get("MCP_IMAGE", "iVBORw0K"), "mimeType": "image/png"}],
            "isError": False,
            "structuredContent": {"echo": text, "capture_id": "capture-1"}
        }}
    if request_id is None:
        return None
    return {"jsonrpc": "2.0", "id": request_id, "error": {"code": -32601, "message": "method not found"}}


def is_stalled_call(message):
    params = message.get("params") or {}
    text = (params.get("arguments") or {}).get("text")
    return message.get("method") == "tools/call" and text == "stall"


def mark_stalled_response_attempt_finished(message, outcome):
    marker = os.environ.get("MCP_STALL_RESPONSE_ATTEMPT")
    if marker and is_stalled_call(message):
        temporary_marker = f"{marker}.tmp"
        with open(temporary_marker, "w", encoding="utf-8") as handle:
            handle.write(outcome)
        os.replace(temporary_marker, marker)


def mark_started():
    marker = os.environ.get("MCP_START_MARKER")
    if marker:
        with open(marker, "a", encoding="utf-8") as handle:
            handle.write(f"{os.getpid()}\n")


def run_stdio():
    mark_started()
    output = threading.Lock()

    def answer(message):
        try:
            response = dispatch(message)
        except Exception as error:  # fixture failures must not corrupt the protocol stream
            print(str(error), file=sys.stderr, flush=True)
            return
        if response is not None:
            with output:
                print(json.dumps(response, separators=(",", ":")), flush=True)
            mark_stalled_response_attempt_finished(message, "write_returned")

    try:
        for line in sys.stdin:
            try:
                message = json.loads(line)
            except ValueError as error:
                print(str(error), file=sys.stderr, flush=True)
                continue
            text = ((message.get("params") or {}).get("arguments") or {}).get("text", "")
            if text.startswith("slow"):
                # Served beside later requests, so overlapping calls really overlap.
                threading.Thread(target=answer, args=(message,)).start()
            else:
                answer(message)
    finally:
        marker = os.environ.get("MCP_EXIT_MARKER")
        if marker:
            with open(marker, "w", encoding="utf-8"):
                pass
        address = os.environ.get("MCP_EXIT_NOTIFY")
        if address:
            # Windows holds the working directory open. Release it before signaling cleanup.
            os.chdir(os.path.dirname(os.path.abspath(__file__)))
            host, port = address.rsplit(":", 1)
            with socket.create_connection((host, int(port)), timeout=5) as connection:
                if os.environ.get("MCP_EXIT_GATE"):
                    connection.recv(1)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_request_method(self):
        path = os.environ.get("MCP_REQUEST_LOG")
        if path:
            with open(path, "a", encoding="utf-8") as log:
                log.write(self.command + "\n")

    def reject_unauthorized(self):
        expected_bearer = os.environ.get("MCP_EXPECT_BEARER")
        if expected_bearer is None:
            return False
        authorized = self.headers.get("Authorization") == f"Bearer {expected_bearer}"
        with open(os.environ["MCP_AUTH_LOG"], "a", encoding="utf-8") as log:
            log.write(("authorized" if authorized else "denied") + "\n")
        if authorized:
            return False
        self.send_response(401)
        self.send_header("WWW-Authenticate", "Bearer")
        self.send_header("Content-Length", "0")
        self.end_headers()
        return True

    def base(self):
        return f"http://{self.headers['Host']}"

    def json_reply(self, body, status=200):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def oauth_log(self, entry):
        with open(os.environ["MCP_OAUTH_LOG"], "a", encoding="utf-8") as log:
            log.write(json.dumps(entry) + "\n")

    def oauth_get(self):
        """Protected resource and authorization server metadata, plus the authorize redirect."""
        url = urllib.parse.urlsplit(self.path)
        query = dict(urllib.parse.parse_qsl(url.query))
        if url.path.startswith("/.well-known/oauth-protected-resource"):
            return self.json_reply({"resource": self.base() + "/mcp",
                                    "authorization_servers": [self.base()]})
        if url.path.startswith("/.well-known/oauth-authorization-server"):
            metadata = {
                "issuer": self.base(),
                "authorization_endpoint": self.base() + "/authorize",
                "token_endpoint": self.base() + "/token",
                "response_types_supported": ["code"],
                "grant_types_supported": ["authorization_code", "refresh_token"],
                "code_challenge_methods_supported": ["S256"],
                "token_endpoint_auth_methods_supported": ["none"],
            }
            if os.environ.get("MCP_OAUTH_REGISTRATION"):
                metadata["registration_endpoint"] = self.base() + "/register"
            if os.environ.get("MCP_OAUTH_CIMD"):
                metadata["client_id_metadata_document_supported"] = True
            return self.json_reply(metadata)
        if url.path == "/authorize":
            self.oauth_log({"authorize": {"client_id": query.get("client_id")}})
            target = urllib.parse.urlsplit(query["redirect_uri"])
            location = urllib.parse.urlunsplit(
                (target.scheme, target.netloc, target.path, urllib.parse.urlencode(
                    {"code": "code-1", "state": query.get("state", "")}), ""))
            self.send_response(302)
            self.send_header("Location", location)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        return self.refuse(404)

    def oauth_post(self):
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length)
        if self.path == "/register":
            self.oauth_log({"register": json.loads(body)["client_name"]})
            return self.json_reply({"client_id": "registered-client", "redirect_uris":
                                    json.loads(body)["redirect_uris"]}, 201)
        return self.json_reply({"access_token": os.environ["MCP_EXPECT_BEARER"], "token_type": "Bearer",
                                "expires_in": 3600, "refresh_token": "refresh-1"})

    def refuse(self, status):
        self.send_response(status)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_GET(self):
        self.log_request_method()
        if os.environ.get("MCP_OAUTH_LOG") and not self.path.startswith("/mcp"):
            return self.oauth_get()
        if not SSE or self.path != "/sse":
            return self.refuse(405)
        if self.reject_unauthorized():
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(b"event: endpoint\ndata: /messages?session=1\n\n")
        self.wfile.flush()
        while True:
            reply = SSE_EVENTS.get()
            self.wfile.write(f"event: message\ndata: {json.dumps(reply)}\n\n".encode())
            self.wfile.flush()

    def do_POST(self):
        self.log_request_method()
        if os.environ.get("MCP_OAUTH_LOG") and self.path in ("/token", "/register"):
            return self.oauth_post()
        if self.reject_unauthorized():
            return
        length = int(self.headers.get("Content-Length", "0"))
        message = json.loads(self.rfile.read(length))
        if os.environ.get("MCP_REFUSE_POST"):
            return self.refuse(int(os.environ["MCP_REFUSE_POST"]))
        if SSE and not self.path.startswith("/messages"):
            return self.refuse(int(os.environ.get("MCP_LEGACY_POST_STATUS", "405")))
        if SSE:
            reply = dispatch(message)
            if reply is not None:
                SSE_EVENTS.put(reply)
            return self.refuse(202)
        init_log = os.environ.get("MCP_INIT_LOG")
        if init_log and message.get("method") == "initialize":
            with open(init_log, "a", encoding="utf-8") as log:
                log.write("initialize\n")
        denied = os.environ.get("MCP_DENY_FIRST_CALL")
        if denied and message.get("method") == "tools/call" and not os.path.exists(denied):
            open(denied, "w").close()
            self.send_response(401)
            self.send_header("WWW-Authenticate", "Bearer")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        expire = os.environ.get("MCP_EXPIRE_ON_CALL")
        if expire and message.get("method") == "tools/call" and not os.path.exists(expire):
            # The first call finds its session gone; the marker lets a new session succeed.
            open(expire, "w").close()
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        response = dispatch(message)
        body = b"" if response is None else json.dumps(response, separators=(",", ":")).encode()
        write_outcome = "send_attempted"
        try:
            self.send_response(202 if response is None else 200)
            self.send_header("Mcp-Session-Id", "hull-mcp-fixture-session")
            if body:
                self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            if body:
                write_outcome = "write_attempted"
                self.wfile.write(body)
                write_outcome = "write_returned"
        except OSError:
            write_outcome = (
                "write_raised" if write_outcome == "write_attempted" else "send_raised"
            )
            raise
        finally:
            mark_stalled_response_attempt_finished(message, write_outcome)

    def log_message(self, _format, *_args):
        pass


def run_http():
    # HTTPServer does a reverse DNS lookup on bind. The fixture only needs the port.
    server = ThreadingTCPServer(("127.0.0.1", 0), Handler)
    print(f"READY {server.server_address[1]}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("transport", choices=("stdio", "http"))
    parser.add_argument("--legacy", action="store_true")
    args = parser.parse_args()
    mode = args.transport
    if args.legacy:
        LIFECYCLE = "legacy"
    run_stdio() if mode == "stdio" else run_http()
