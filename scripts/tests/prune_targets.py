#!/usr/bin/env python3
"""prune-targets deletes stale stray targets and wipes oversized idle ones, never busy ones."""
import fcntl
import os
from pathlib import Path
import subprocess
import tempfile

SCRIPT = Path(__file__).resolve().parent.parent / "prune-targets"
OLD = 3 * 24 * 60 * 60

with tempfile.TemporaryDirectory() as root:
    home = Path(root)
    targets = home / ".hull-targets.noindex"

    def make(path, age=0):
        (path / "debug").mkdir(parents=True)
        (path / "debug" / "blob").write_bytes(b"x" * 2048)
        stamp = os.stat(path).st_mtime - age
        for each in (path, path / "debug"):
            os.utime(each, (stamp, stamp))
        return path

    stale_stray = make(targets / "my-agent-lane", OLD)
    fresh_stray = make(targets / "running-lane")
    legacy = make(home / ".hull-target-old", OLD)
    main_dev = make(home / ".hull-target-dev", OLD)
    (main_dev / "debug" / "blob").unlink()
    oversized = make(targets / "dev-branch")
    (oversized / "signed-abc123").mkdir()
    (oversized / "signed-abc123" / "hull-app").write_bytes(b"app")
    (oversized / "signed").symlink_to("signed-abc123")
    busy = make(targets / "shared-check")
    lock = (busy / "debug" / ".cargo-lock").open("a")
    fcntl.flock(lock, fcntl.LOCK_EX)

    env = dict(os.environ, HOME=str(home), HULL_TARGET_CAP_GB="0")
    subprocess.run([str(SCRIPT), "--now"], env=env, check=True, capture_output=True)

    assert not stale_stray.exists(), "a stray target untouched for a day is deleted"
    assert not legacy.exists(), "a legacy ~/.hull-target-* folder is deleted"
    assert fresh_stray.exists(), "a stray target in use today stays"
    assert not (oversized / "debug").exists(), "a kept target over the cap is wiped"
    assert (oversized / "signed" / "hull-app").exists(), "a wipe keeps the published signed app"
    assert busy.exists(), "a target with a running build is never wiped"
    assert main_dev.exists(), "main's dev app is never deleted as a stray"
    lock.close()

print("PASS prune targets: stale strays deleted, oversized idle targets wiped, busy ones kept")
