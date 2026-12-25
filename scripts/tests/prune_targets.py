#!/usr/bin/env python3
"""prune-targets wipes only inactive direct Hull targets, never unknown or busy targets."""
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

    unknown = make(targets / "my-agent-lane", OLD)
    legacy = make(home / ".hull-target-old", OLD)
    main_dev = make(home / ".hull-target-dev", OLD)
    (main_dev / "debug" / "blob").unlink()
    oversized = make(targets / "dev-branch", OLD)
    (oversized / "CACHEDIR.TAG").write_text("hull cache\n")
    (oversized / "debug" / ".cargo-lock").touch()
    (oversized / "debug" / ".cargo-build-lock").touch()
    stamp = os.stat(oversized).st_mtime - OLD
    os.utime(oversized / "debug", (stamp, stamp))
    (oversized / "signed-abc123").mkdir()
    (oversized / "signed-abc123" / "hull-app").write_bytes(b"app")
    (oversized / "signed").symlink_to("signed-abc123")
    stamp = os.stat(oversized).st_mtime - OLD
    os.utime(oversized, (stamp, stamp))
    os.utime(oversized / "signed-abc123", (stamp, stamp))
    busy = make(targets / "shared-check", OLD)
    (busy / "CACHEDIR.TAG").write_text("hull cache\n")
    lock = (busy / "debug" / ".cargo-lock").open("a")
    fcntl.flock(lock, fcntl.LOCK_EX)
    linked_target = make(targets / "linked-target", OLD)
    (targets / "signed-tests").symlink_to("linked-target")
    external = make(home / "external-profile", OLD)
    (external / "sentinel").write_text("keep")
    stamp = os.stat(external).st_mtime - OLD
    os.utime(external, (stamp, stamp))
    (oversized / "release-link").symlink_to(external)
    stamp = os.stat(oversized).st_mtime - OLD
    os.utime(oversized, (stamp, stamp))

    env = dict(os.environ, HOME=str(home), HULL_TARGET_CAP_GB="0")
    subprocess.run([str(SCRIPT), "--now"], env=env, check=True, capture_output=True)

    assert unknown.exists(), "unknown folders are never deleted"
    assert legacy.exists(), "legacy folders are never deleted"
    assert not (oversized / "debug" / "blob").exists(), "a kept target over the cap is wiped"
    assert (oversized / "debug" / ".cargo-build-lock").exists(), "a wipe keeps Cargo's locks"
    assert (oversized / "signed" / "hull-app").exists(), "a wipe keeps the published signed app"
    assert busy.exists(), "a target with a running build is never wiped"
    assert (busy / "debug" / "blob").exists(), "a busy target keeps its build output"
    assert linked_target.exists(), "a symlink target is never wiped"
    assert (external / "sentinel").exists(), "a profile symlink is never followed"
    assert main_dev.exists(), "main's dev app is never deleted as a stray"
    lock.close()

print("PASS prune targets: inactive direct targets wiped, unknown, linked and busy targets kept")
