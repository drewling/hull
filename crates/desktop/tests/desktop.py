"""Exercise private worker lifetime and window binding with a real AppKit fixture."""

import itertools
import json
from pathlib import Path
import select
import subprocess
import sys
import tempfile


def read(process):
    assert select.select([process.stdout], [], [], 90)[0], "worker timed out"
    line = process.stdout.readline().strip()
    return line.decode() if isinstance(line, bytes) else line


def worker():
    return subprocess.Popen([sys.argv[1], "computer-use"], stdin=subprocess.PIPE,
                            stdout=subprocess.PIPE, text=True)


def exercise(panel, first, second, directory):
    ids = itertools.count()
    window = dict(pid=panel.pid, window_id=int(read(panel)))

    def send(process, name, args):
        request = dict(jsonrpc="2.0", id=next(ids), method="tools/call",
                       params=dict(name=name, arguments={"session": "Oak", **args}))
        process.stdin.write(json.dumps(request) + "\n")
        process.stdin.flush()

    def call(name, reject=False, **args):
        send(second, name, args)
        reply = json.loads(read(second))["result"]
        assert reply["isError"] == reject, (name, reply["content"][:1] if reject else str(reply)[:240])
        return reply.get("structuredContent", {})

    call("start_session")
    state = call("get_window_state", **window, include_screenshot=False)
    token = next(e["element_token"] for e in state["tree"] if e.get("title") == "Oak")
    changed = call("get_window_state", **window, include_screenshot=False,
                   since="latest", timeout_ms=100)
    assert changed["since_status"] == "changed"
    call("click", pid=second.pid, window_id=window["window_id"], element_token=token, reject=True)
    batch = [{"tool": "click", "args": {"name": title, "role": "button"}} for title in ("Pear", "Elm")]
    send(first, "run_steps", {**window, "steps": batch, "delay_ms": 1500})
    assert read(panel) == "Pear"
    first.stdin.close()
    first.wait(timeout=1)
    call("click", **window, element_token=token)
    assert read(panel) == "Oak"
    assert call("get_agent_cursor_state")["visible"]
    result = call("run_steps", **window, steps=batch, delay_ms=300, observe={})
    assert result["observation"]["tree"]
    assert read(panel) == "Pear" and read(panel) == "Elm"
    call("click", **window, element_token=token, reject=True)
    state = call("get_window_state", **window, screenshot_format="jpeg", screenshot_quality=80)
    assert state["screenshot_format"] == "jpeg"
    button = next(e for e in state["tree"] if e.get("title") == "Clear")
    scale = state["scale_factor"]
    x, y = [(button["bounds"][k] - state["bounds"][k] + button["bounds"][size] / 2) * scale
            for k, size in (("x", "width"), ("y", "height"))]
    call("click", **window, capture_id=state["capture_id"], x=x, y=y)
    assert read(panel) == "Clear"
    regions = call("parse_visual_regions", capture_id=state["capture_id"],
                   options={"kinds": ["icon", "rectangle"], "max_regions": 4})
    assert all(region["kind"] in ("icon_candidate", "rectangle") for region in regions["regions"])
    folder = str(directory / "recording")
    call("start_recording", output_dir=folder)
    call("click", **window, element_token=button["element_token"])
    assert read(panel) == "Clear"
    call("stop_recording")
    assert call("replay_trajectory", dir=folder)["steps"][0]["status"] == "ok"
    assert read(panel) == "Clear"
    assert call("run_script", script="return desktop.call('get_agent_cursor_state').enabled")["result"]
    call("invoke_menu", **window, path=["File", " Save As... "])
    assert read(panel) == "Saved"
    call("end_session")
    assert not call("list_sessions")["sessions"]


with tempfile.TemporaryDirectory() as folder:
    directory = Path(folder)
    binary = directory / "Panel"
    subprocess.run(["xcrun", "swiftc", Path(__file__).with_name("Panel.swift"), "-o", binary], check=True)
    panel = subprocess.Popen([binary], stdout=subprocess.PIPE, bufsize=0)
    first, second = worker(), worker()
    try:
        exercise(panel, first, second, directory)
    finally:
        for process in (first, second, panel):
            if process.poll() is None:
                process.terminate()
            process.wait()
