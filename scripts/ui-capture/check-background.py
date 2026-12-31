"""After dev.sh build, check real macOS app registrations without touching the Dock."""
import json
import os
from pathlib import Path
import select
import subprocess
import tempfile
import time


def find(*filters):
    return subprocess.check_output(["lsappinfo", "find", *filters], text=True).strip()


here = Path(__file__).resolve().parent
os.chdir(here.parents[1])
target = Path(os.environ.get("HULL_DEV_TARGET") or Path.home() / ".hull-targets.noindex/dev-branch")
signed = (target / "signed").resolve(strict=True)
with tempfile.TemporaryDirectory() as out, subprocess.Popen(
    [signed / "hull-desktop", "--catalog"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
) as catalog:
    try:
        print('{"jsonrpc":"2.0","id":1,"method":"tools/list"}', file=catalog.stdin, flush=True)
        assert select.select([catalog.stdout], [], [], 10)[0], "catalog timed out"
        assert json.loads(catalog.stdout.readline())["result"]["tools"]
        # Once the first frame lands, check activation while the second frame is rendering.
        scenario = Path(out) / "frames.scn"
        scenario.write_text("shot first\nshot second\n")
        with subprocess.Popen([here / "dev.sh", "shot", out, scenario],
                              env={**os.environ, "HULL_CAPTURE_EMPTY_HULL": "1"}) as capture:
            while not (Path(out) / "first.png").exists() and capture.poll() is None:
                time.sleep(0.05)
            app = f"CFBundleExecutablePath={signed / 'hull-app'}"
            accessory = find(app, "ApplicationType=UIElement")
            assert capture.wait() == 0
        # Keep discovery alive across the shot so its asynchronous OCR warm-up has run.
        assert catalog.poll() is None, "catalog exited before EOF"
        assert not find(f"pid={catalog.pid}"), "catalog registered as an app"
        assert accessory, "capture isn't an accessory"
    finally:
        catalog.stdin.close()
        try:
            catalog.wait(timeout=5)
        except subprocess.TimeoutExpired:
            catalog.kill()
            raise
