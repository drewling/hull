"""Exercise private worker lifetime and window binding with a real AppKit fixture."""

import itertools
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time


def read(process):
    assert select.select([process.stdout], [], [], 90)[0], "worker timed out"
    line = process.stdout.readline().strip()
    return line.decode() if isinstance(line, bytes) else line


def worker():
    return subprocess.Popen([sys.argv[1]], stdin=subprocess.PIPE,
                            stdout=subprocess.PIPE, text=True,
                            env={**os.environ, "HULL_SEAT_NAME": "Review\u202eer\n"})


def exercise(panel, first, second, directory):
    ids = itertools.count()
    window = dict(pid=panel.pid, window_id=int(read(panel)))

    def send(process, name, args):
        request = dict(jsonrpc="2.0", id=next(ids), method="tools/call",
                       params=dict(name=name, arguments={"session": "Oak", **args}))
        process.stdin.write(json.dumps(request) + "\n")
        process.stdin.flush()

    def call(tool, reject=False, **args):
        send(second, tool, args)
        reply = json.loads(read(second))["result"]
        assert reply["isError"] == reject, (tool, reply["content"][:1] if reject else str(reply)[:240])
        return reply.get("structuredContent", {})

    call("start_session", cursor_motion=dict(style="comet_swoop", arc_flow=-0.5,
         start_handle=0.1, end_handle=0.8))
    call("start_session", cursor_motion=dict(spring=0.6))
    cursor = call("get_agent_cursor_state")
    assert cursor["motion"]["arc_flow"] == -0.5
    # Hull names the seat; the session name is not the label, and it arrives as plain text.
    assert cursor["label"] == "Reviewer" and cursor["theme_id"] == "orange"
    call("start_session", cursor_motion=dict(spring=0), reject=True)
    assert call("get_agent_cursor_state")["motion"]["spring"] == 0.6
    assert "capture_id" not in call("get_window_state", **window)
    old_capture = call("get_window_state", **window, include_screenshot=True)["capture_id"]
    state = call("get_window_state", **window, include_screenshot=True)
    text = next(e for e in state["tree"] if e.get("title") == "Paced text")
    scale = state["scale_factor"]
    x, y = [(text["bounds"][key] - state["bounds"][key] + text["bounds"][size] / 2) * scale
            for key, size in (("x", "width"), ("y", "height"))]
    # Posted key events may still be in AppKit's queue when the tool returns.
    def expect_text(expected):
        deadline = time.monotonic() + 2
        while True:
            state = call("get_window_state", **window, include_screenshot=False)
            if next(e["value"] for e in state["tree"] if e.get("title") == "Paced text") == expected:
                return state
            assert time.monotonic() < deadline, f"Paced text did not become {expected}"
            time.sleep(0.05)

    call("type_text", **window, x=x, y=y, text="paced", delay_ms=1)
    expect_text("paced")
    for key, expected in [(["1", "2"], "paced12"), ("shift+e", "paced12E"), (["shift+f"], "paced12EF")]:
        call("press_key", **window, key=key)
        state = expect_text(expected)
    # Command-A selects a field's text in an app that is not in front, so typing replaces it.
    call("press_key", **window, key="cmd+a")
    # An emoji is two UTF-16 units, typed as one key.
    call("type_text", **window, text="tide59 \U0001F30A")
    state = expect_text("tide59 \U0001F30A")
    token = next(e["element_token"] for e in state["tree"] if e.get("title") == "Oak")
    call("click", pid=second.pid, window_id=window["window_id"], element_token=token, reject=True)
    batch = [{"tool": "click", "args": {"name": title, "role": "button"}} for title in ("Pear", "Elm")]
    send(first, "run_steps", {**window, "steps": batch, "delay_ms": 1500})
    assert read(panel) == "Pear"
    first.stdin.close()
    first.wait(timeout=1)
    state = call("get_window_state", **window, include_screenshot=False)
    token = next(e["element_token"] for e in state["tree"] if e.get("title") == "Oak")
    call("click", **window, element_token=token)
    assert read(panel) == "Oak"
    changed = call("get_window_state", **window, include_screenshot=False,
                   since=state["snapshot_id"], timeout_ms=100)
    assert changed["since_status"] == "changed" and changed["tree"]
    assert call("get_agent_cursor_state")["visible"]
    assert not call("get_window_state", **window, since="latest", include_screenshot=False)["tree"]
    result = call("run_steps", **window, steps=batch, delay_ms=300, observe=dict(include_screenshot=True))
    assert result["observation"]["tree"] and result["observation"]["capture_id"]
    assert read(panel) == "Pear" and read(panel) == "Elm"
    # A later read leaves an earlier token good while its control is unchanged.
    call("click", **window, element_token=token)
    assert read(panel) == "Oak"
    # A step with expect waits on its check, for a slow demo cursor too.
    call("start_session", cursor_motion=dict(glide_duration_ms=150))
    result = call("run_steps", **window, steps=[
        {"tool": "click", "args": {"name": title, "role": "button"},
         "expect": [{"role": "statictext", "text": title}]} for title in ("Pear", "Elm")]
        + [{"tool": "click", "args": {"element_token": token}}])
    assert read(panel) == "Pear" and read(panel) == "Elm" and read(panel) == "Oak"
    call("start_session", cursor_motion=dict(glide_duration_ms=100))
    running = call("list_apps")["apps"]
    assert running and all(app["running"] for app in running)
    found = call("list_apps", name="textedit")["apps"]
    assert [app["name"] for app in found] == ["TextEdit"]
    state = call("get_window_state", **window, include_screenshot=True, screenshot_format="jpeg",
                 screenshot_quality=80, max_image_dimension=400)
    assert state["screenshot_width"] == 400
    assert state["screenshot_format"] == "jpeg"
    button = next(e for e in state["tree"] if e.get("title") == "Clear")
    scale = state["scale_factor"]
    x, y = [(button["bounds"][k] - state["bounds"][k] + button["bounds"][size] / 2) * scale
            for k, size in (("x", "width"), ("y", "height"))]
    call("click", **window, capture_id=old_capture, x=x, y=y, reject=True)
    call("click", **window, capture_id=state["capture_id"], x=x, y=y)
    assert read(panel) == "Clear"
    # A screenshot of something else does not break a click by position.
    call("get_desktop_state", max_image_dimension=400)
    call("click", **window, x=x, y=y)
    assert read(panel) == "Clear"
    # With no screenshot of the window, x and y are its points.
    call("click", session="Ash", **window, x=x / scale, y=y / scale)
    assert read(panel) == "Clear"
    # A zoomed pixel maps back through both the crop and the scaled screenshot.
    half_width = button["bounds"]["width"] * scale / 2
    zoomed = call("zoom", **window, x1=x - half_width, y1=y - 5, x2=x + half_width, y2=y + 5)
    call("click", **window, from_zoom=True, x=zoomed["width"] / 2, y=zoomed["height"] / 2)
    assert read(panel) == "Clear"
    regions = call("parse_visual_regions", capture_id=state["capture_id"],
                   options={"kinds": ["icon", "rectangle"], "max_regions": 100})
    assert {region["kind"] for region in regions["regions"]} == {"icon_candidate", "rectangle"}
    icons = [region for region in regions["regions"] if region["kind"] == "icon_candidate"]
    rectangles = [region for region in regions["regions"] if region["kind"] == "rectangle"]
    assert min(icon["bounds"]["x"] for icon in icons) < max(rectangle["bounds"]["x"] for rectangle in rectangles)
    folder = str(directory / "recording")
    call("start_recording", output_dir=folder)
    call("click", **window, element_token=button["element_token"])
    assert read(panel) == "Clear"
    call("stop_recording")
    assert call("replay_trajectory", dir=folder)["steps"][0]["status"] == "ok"
    assert read(panel) == "Clear"
    call("start_recording", scope="run", output_dir=str(directory / "shared"), state_timeout_ms=500)
    call("run_steps", session="Maple", **window,
         steps=[{"tool": "click", "args": {"name": "Oak", "role": "button"}}])
    assert read(panel) == "Oak"
    call("end_session", session="Maple")
    assert call("get_recording_state")["next_turn"] == 2
    call("stop_recording")
    assert (directory / "shared/turn-00001/after.png").exists()
    call("start_session", cursor_theme=dict(theme_id="blue", reduced_motion="on"))
    call("run_steps", **window, steps=batch)
    assert read(panel) == "Pear" and read(panel) == "Elm"
    assert call("get_agent_cursor_state")["motion_reduced"]
    call("invoke_menu", **window, path=["File", " Save As... "])
    assert read(panel) == "Saved"
    call("end_session")
    call("get_agent_cursor_state", reject=True)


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
