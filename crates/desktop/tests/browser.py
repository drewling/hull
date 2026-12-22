"""Run with the signed hull-desktop path and an installed Chromium browser on macOS."""

import http.server
import itertools
import json
import pathlib
import select
import subprocess
import sys
import tempfile
import threading
import time


class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        if self.path == "/sample":
            self.send_header("Content-Disposition", 'attachment; filename="example.txt"')
            body = b"test download"
        else:
            self.send_header("Content-Type", "text/html")
            body = b"""<!doctype html><title>Browser fixture</title>
                <body onpointerdown="document.title='Pointer down'">
                <input aria-label="Message" value="Old">
                <select aria-label="Fruit"><option>Oak<option>Pear</select>
                <input aria-label="Attachment" type=file>
                <div style="height:180vh"></div>
                <button onclick="this.textContent='Done'">Submit</button>
                <button onclick="alert('Question')">Alert</button>
                <a href=/sample download>Download</a>"""
        self.end_headers()
        if self.path == "/slow":
            self.wfile.write(b"<!doctype html><html><head>")
            self.wfile.flush()
            time.sleep(0.25)
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def exercise(worker, origin, folder):
    ids = itertools.count(1)
    target = {}

    def call(name, *, reject=False, **args):
        request = {"jsonrpc": "2.0", "id": next(ids), "method": "tools/call",
                   "params": {"name": name, "arguments": {**target, **args}}}
        worker.stdin.write(json.dumps(request) + "\n")
        worker.stdin.flush()
        assert select.select([worker.stdout], [], [], 15)[0], f"{name} timed out"
        response = json.loads(worker.stdout.readline())["result"]
        assert reject == response.get("isError", False), (name, response["content"][0]["text"] if response["content"] else response)
        if args.get("include_screenshot"):
            assert response["content"][0]["data"].startswith("iVBOR")
        return response.get("structuredContent", {})

    opened = call("browser_prepare", allow_launch=True)
    target.update(target_id=opened["target_id"], tab_id=opened["tabs"][0]["tab_id"])
    call("get_browser_state", reject=True, session="other")
    landing = call("browser_navigate", url=origin + "/slow", observe=True)
    assert landing["observation"]["title"] == "Browser fixture"
    call("browser_motion_policy", mode="reduce")
    state = call("get_browser_state", include_screenshot=True)
    refs = {row["label"]: row["ref"] for row in state["elements"]}
    call("browser_pointer", action="drag", ref=refs["Message"], destination_ref=refs["Submit"], reject=True)
    state = call("get_browser_state")
    assert state["title"] == "Browser fixture"
    refs = {row["label"]: row["ref"] for row in state["elements"]}
    call("browser_type", ref=refs["Message"], text="New", replace=True)
    call("browser_select", ref=refs["Fruit"], label="Pear")
    source = folder / "source.txt"
    source.write_text("test upload")
    link = folder / "link"
    link.symlink_to(source)
    call("browser_set_input_files", reject=True, ref=refs["Attachment"], files=[str(link)])
    call("browser_set_input_files", ref=refs["Attachment"], files=[str(source)])
    call("browser_pointer", ref=refs["Submit"], action="hover")
    call("browser_download", ref=refs["Download"], destination_root=str(folder), timeout_ms=5000)
    downloaded = folder / "example.txt"
    assert downloaded.read_text() == "test download"
    downloaded.write_text("existing work")
    call("browser_download", ref=refs["Download"], destination_root=str(folder), timeout_ms=5000, reject=True)
    assert downloaded.read_text() == "existing work"
    dialog = call("browser_click", ref=refs["Alert"])["dialog"]
    call("browser_dialog", action="dismiss", dialog_id="stale", reject=True)
    call("browser_dialog", action="dismiss", dialog_id=dialog["dialog_id"])
    updated = call("browser_click", ref=refs["Submit"], observe=True)["observation"]
    rows = {row["label"]: row for row in updated["elements"]}
    assert rows["Message"]["value"] == "New" and "Done" in rows
    assert rows["Fruit"]["options"][1]["selected"]
    call("browser_click", reject=True, ref=refs["Submit"])
    call("browser_navigate", url="about:blank")
    call("browser_click", reject=True, ref=rows["Done"]["ref"])


if __name__ == "__main__":
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Page) as server, tempfile.TemporaryDirectory() as root:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        with subprocess.Popen([sys.argv[1], "browser-use"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as worker:
            try:
                exercise(worker, f"http://127.0.0.1:{server.server_port}", pathlib.Path(root).resolve())
            finally:
                worker.stdin.close()
                worker.wait(timeout=5)
                server.shutdown()
