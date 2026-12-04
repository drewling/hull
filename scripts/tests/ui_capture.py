"""Exercise capture script boundaries without launchd, credentials or a microphone."""
import fcntl
import json
import os
import re
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

repository = Path(__file__).resolve().parents[2]
scripts = repository / "scripts/ui-capture"
with tempfile.TemporaryDirectory() as temporary:
    root = Path(temporary)
    home = root / "home"
    owner = home / "Library/Application Support/Hull"
    owner.mkdir(parents=True)
    tools = root / "bin"
    tools.mkdir()
    target = root / "target"
    (target / "signed").mkdir(parents=True)
    binary = target / "signed/hull-app"
    binary.write_text('''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
# Record only capture contract fields, never unrelated inherited credentials.
observed_names = (
    "HOME", "TMPDIR", "HULL_KEYCHAIN_SERVICE_SUFFIX", "HULL_CAPTURE_RUN_KEYCHAIN_SUFFIX",
    "HULL_APPEARANCE", "HULL_OFFSCREEN_SCENARIO", "HULL_OFFSCREEN_OUT", "HULL_OFFSCREEN_SIZE",
    "HULL_CAPTURE_CODE_BLOCK", "HULL_CAPTURE_TOOL_ROWS", "HULL_CAPTURE_PROJECT_HOME_STATE", "HULL_CAPTURE_PROJECT_OPEN_BUSY_NOTICE", "HULL_CAPTURE_RENAME_FAILURE", "HULL_CAPTURE_FAILED_IMAGE", "HULL_CAPTURE_SIWC_SETTINGS",
    "HULL_CAPTURE_BACKUP_NOTICE", "HULL_CAPTURE_INBOX_READ_ERROR", "HULL_AWAY_CAPTURE", "HULL_USER_MODEL_CAPTURE_ERROR", "HULL_USER_MODEL_CAPTURE_UPDATE_ERROR",
    "HULL_INBOX_CAPTURE_STALE", "HULL_VOICE_CAPTURE", "HULL_VOICE_CAPTURE_ELAPSED_SECONDS",
    "HULL_INCREASE_CONTRAST", "HULL_DATA_DIR",
)
observed_environment = {name: os.environ[name] for name in observed_names if name in os.environ}
Path(os.environ["CAPTURE_OBSERVATION"]).write_text(json.dumps(observed_environment))
Path(os.environ["HULL_OFFSCREEN_OUT"], "state.png").touch()
if "--data-dir" in sys.argv:
    data = Path(sys.argv[sys.argv.index("--data-dir") + 1]).resolve(strict=True)
    tmpdir = Path(os.environ["TMPDIR"]).resolve(strict=True)
    assert tmpdir.is_dir() and tmpdir in data.parents
    assert (data / "seeded").is_file()
    if os.environ.get("CAPTURE_VERIFY_INBOX_READ_ERROR") == "1":
        import sqlite3
        with sqlite3.connect(data / "hull.sqlite") as db:
            assert db.execute("SELECT decision_id, route_json FROM decisions ORDER BY decision_id").fetchall() == [("first", "{}"), ("second", "[]")]
        original = json.loads((data / ".inbox-original-route.json").read_text())
        assert original == {"decision_id": "first", "route_json": "[]"}
    if os.environ.get("CAPTURE_VERIFY_LONG_PLAN") == "1":
        import sqlite3
        with sqlite3.connect(data / "hull.sqlite") as db:
            items = json.loads(db.execute("SELECT todo_items_json FROM seats WHERE name = 'Builder'").fetchone()[0])
            assert len(items) == 16 and len({item["id"] for item in items}) == 16
            assert items[-1]["title"] == "Verify plan step 12"
    if os.environ.get("CAPTURE_VERIFY_BACKUP_NOTICE") == "1":
        import sqlite3
        with sqlite3.connect(data / "hull.sqlite") as db:
            assert db.execute("PRAGMA user_version").fetchone() == (99,)
    if os.environ.get("CAPTURE_VERIFY_RENAME_TRIGGER") == "1":
        import sqlite3
        with sqlite3.connect(data / "hull.sqlite") as db:
            try:
                db.execute("UPDATE projects SET name = 'Changed' WHERE id = 'capture'")
            except sqlite3.IntegrityError:
                pass
            else:
                raise AssertionError("capture project rename was not rejected")
            db.execute("UPDATE projects SET name = 'Changed' WHERE id = 'other'")
    if os.environ.get("CAPTURE_REQUIRE_SCRATCH_HOME") == "1":
        assert Path(os.environ["HOME"]).parent == data.parent and Path(os.environ["HOME"]) != data
sys.exit(int(os.environ.get("CAPTURE_APP_EXIT", "0")))
''')
    binary.chmod(0o700)
    seed = target / "signed/capture_seed"
    seed.write_text('''#!/usr/bin/env python3
import json, os, sys, time
from pathlib import Path
if os.environ.get("CAPTURE_HOLD_SHARED_SEED"):
    ready = Path(os.environ["CAPTURE_HOLD_SHARED_SEED"])
    ready.touch()
    while not ready.with_suffix(".release").exists():
        time.sleep(0.01)
    sys.exit(0)
assert Path(sys.argv[0] + ".signed").is_file()
assert Path(os.environ["HOME"]).parent == Path(sys.argv[-1]).parent
assert os.environ["HOME"] != sys.argv[-1]
assert not any(Path(sys.argv[-1]).iterdir()), "fixture data must start empty"
Path(sys.argv[-1], "seeded").touch()
if os.environ.get("CAPTURE_SEED_BINARY_OBSERVATION"):
    Path(os.environ["CAPTURE_SEED_BINARY_OBSERVATION"]).write_text(sys.argv[0])
if os.environ.get("CAPTURE_HOLD_SEED_AFTER_SEED"):
    ready = Path(os.environ["CAPTURE_HOLD_SEED_AFTER_SEED"])
    ready.touch()
    while not ready.with_suffix(".release").exists():
        time.sleep(0.01)
if os.environ.get("CAPTURE_VERIFY_BACKUP_NOTICE") == "1" or "--project-home-fixture" in sys.argv:
    import sqlite3
    with sqlite3.connect(Path(sys.argv[-1], "hull.sqlite")) as db:
        db.execute("CREATE TABLE projects (id TEXT PRIMARY KEY, name TEXT NOT NULL)")
        db.executemany("INSERT INTO projects VALUES (?, ?)", [("capture", "Capture project"), ("other", "Other project")])
if os.environ.get("CAPTURE_VERIFY_INBOX_READ_ERROR") == "1":
    import sqlite3
    with sqlite3.connect(Path(sys.argv[-1], "hull.sqlite")) as db:
        db.execute("CREATE TABLE decisions (decision_id TEXT, route_json TEXT, state TEXT, current_holder_json TEXT, urgency TEXT, created_at TEXT)")
        db.executemany("INSERT INTO decisions VALUES (?, ?, 'open', ?, 'normal', ?)", [("first", "[]", '{"kind":"user"}', "1"), ("second", "[]", '{"kind":"user"}', "2")])
if os.environ.get("CAPTURE_VERIFY_LONG_PLAN") == "1":
    import sqlite3
    with sqlite3.connect(Path(sys.argv[-1], "hull.sqlite")) as db:
        db.execute("CREATE TABLE seats (name TEXT, todo_items_json TEXT)")
        db.execute("INSERT INTO seats VALUES (?, ?)", ("Builder", json.dumps([
            {"id": str(i), "title": "Original", "status": "pending"} for i in range(4)
        ])))
Path(os.environ["CAPTURE_SEED_OBSERVATION"]).write_text(json.dumps(sys.argv[1:]))
Path(os.environ["CAPTURE_SEED_ENV_OBSERVATION"]).write_text(json.dumps({
    "TMPDIR": os.environ.get("TMPDIR"),
    "HULL_KEYCHAIN_SERVICE_SUFFIX": os.environ.get("HULL_KEYCHAIN_SERVICE_SUFFIX"),
}))
''')
    seed.chmod(0o700)
    Path(str(seed) + ".signed").touch()
    codesign = tools / "codesign"
    codesign.write_text('''#!/bin/sh
if [ "$1" = --force ]; then
  [ "${CAPTURE_SIGN_FAIL:-0}" != 1 ] || exit 1
  for last do :; done
  [ "$last" != "$CAPTURE_SHARED_SEED" ] || exit 1
  touch "$last.signed"
  printf '%s\\n' "$last" >> "$CAPTURE_SIGN_OBSERVATION"
elif [ "$1" = --verify ]; then
  [ "${CAPTURE_VERIFY_FAIL:-0}" != 1 ] || exit 1
  if [ "${3:-}" = -R ]; then
    [ "$4" = '=certificate leaf = H"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"' ] || exit 1
  fi
  for last do :; done
  [ "$last" != "$CAPTURE_SHARED_SEED" ] || [ "${CAPTURE_VERIFY_SEED_FAIL:-0}" != 1 ] || exit 1
  printf '%s\\n' "$last" >> "$CAPTURE_VERIFY_OBSERVATION"
elif [ "$1" = -dv ]; then
  echo 'Identifier=com.hull.desktop.app'
  # Long output after the identifier: a pipe closed early by grep -q would SIGPIPE under pipefail.
  yes 'Authority=fixture' | head -n 200000
fi
''')
    codesign.chmod(0o700)
    security = tools / "security"
    security.write_text('''#!/bin/sh
printf '%s\\n' '  1) AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA "Apple Development: Fixture"'
''')
    security.chmod(0o700)
    launchctl = tools / "launchctl"
    launchctl.write_text('''#!/usr/bin/env python3
import os, subprocess, sys
from pathlib import Path
state = Path(os.environ["CAPTURE_JOB"])
if sys.argv[1] == "submit":
    state.write_text(sys.argv[sys.argv.index("-l") + 1])
    subprocess.run(sys.argv[sys.argv.index("--") + 1:], check=True)
elif sys.argv[1] in ("kill", "remove"):
    with open(os.environ["CAPTURE_LAUNCHCTL_LOG"], "a") as log:
        log.write(" ".join(sys.argv[1:]) + "\\n")
''')
    launchctl.chmod(0o700)
    # The real job idles after the app exits; the fixture must not wait for it.
    (tools / "sleep").write_text("#!/bin/sh\nexit 0\n")
    (tools / "sleep").chmod(0o700)
    environment = {
        **os.environ, "HOME": str(home), "PATH": f"{tools}:{os.environ['PATH']}",
        "HULL_DEV_TARGET": str(target), "HULL_APP_BIN": str(binary),
        "HULL_DEV_SIGN_IDENTITY": "",
        "CAPTURE_SEED_OBSERVATION": str(root / "seed-observed"),
        "CAPTURE_SEED_ENV_OBSERVATION": str(root / "seed-env-observed"),
        "CAPTURE_SIGN_OBSERVATION": str(root / "sign-observed"),
        "CAPTURE_VERIFY_OBSERVATION": str(root / "verify-observed"),
        "CAPTURE_SHARED_SEED": str(seed),
        "CAPTURE_JOB": str(root / "job"), "CAPTURE_OBSERVATION": str(root / "observed"),
        "CAPTURE_LAUNCHCTL_LOG": str(root / "launchctl-observed"),
    }
    scenario = root / "scenario.scn"
    scenario.write_text("shot test\n")

    def run(script, arguments, overrides):
        return subprocess.run(
            ["bash", str(scripts / script), *map(str, arguments)],
            env={**environment, "CAPTURE_REQUIRE_SCRATCH_HOME": "1" if script == "dev.sh" else "0", **overrides}, capture_output=True, text=True,
        )

    result = run("dev.sh", ["recording", root / "out", scenario], {"TMPDIR": str(owner)})
    assert result.returncode != 0 and "must not overlap" in result.stderr, result.stderr
    assert list(owner.iterdir()) == [], "scratch was created before owner-overlap rejection"
    for arguments in [["--data-dir", owner], ["--data-dir", root, "--data-dir", owner],
                      ["--capture-fixture", "populated"]]:
        result = run("dev.sh", ["recording", root / "out", scenario, "light", "1280x800",
                                "--", *arguments], {})
        assert result.returncode == 2 and "arguments are unsupported" in result.stderr
    for options in [[], ["dark"], ["1280x800"], ["dark", "1280x800"]]:
        result = run("dev.sh", ["recording", root / "out", scenario, *options,
                                "--", "unexpected"], {})
        assert result.returncode == 2 and "arguments are unsupported" in result.stderr
    result = run("dev.sh", ["recording", root / "out", scenario, "unexpected"], {})
    assert result.returncode == 2 and "expected optional" in result.stderr
    scratch = root / "scratch"
    scratch.mkdir()
    for arguments in [["--data-dir", owner], [f"--data-dir={owner}"]]:
        result = run("dev.sh", ["shot", root / "unsafe-out", scenario, "--", *arguments],
                     {"TMPDIR": str(scratch)})
        assert result.returncode == 2 and "private scratch" in result.stderr, result.stderr
    result = run("dev.sh", ["shot", root / "unused-identity-out", scenario],
                 {"TMPDIR": str(scratch), "HULL_DEV_SIGN_IDENTITY": "-"})
    assert result.returncode == 0, result.stdout + result.stderr
    assert not (root / "sign-observed").exists(), "shots must not use a signing identity"
    (root / "seed-observed").unlink()
    result = run("dev.sh", ["shot", root / "verify-failed-out", scenario],
                 {"TMPDIR": str(scratch), "CAPTURE_VERIFY_FAIL": "1"})
    assert result.returncode != 0 and not (root / "seed-observed").exists()
    result = run("dev.sh", ["shot", root / "seed-verify-failed-out", scenario],
                 {"TMPDIR": str(scratch), "CAPTURE_VERIFY_SEED_FAIL": "1"})
    assert result.returncode != 0 and not (root / "seed-observed").exists()
    result = run("dev.sh", ["shot", root / "sign-failed-out", scenario],
                 {"TMPDIR": str(scratch), "CAPTURE_SIGN_FAIL": "1"})
    assert result.returncode == 0, result.stdout + result.stderr
    assert not (root / "sign-observed").exists(), "shots must reuse the signed seed"
    concurrent = []
    for index in range(2):
        env = {**environment, "TMPDIR": str(scratch), "CAPTURE_REQUIRE_SCRATCH_HOME": "1",
               "CAPTURE_JOB": str(root / f"parallel-job-{index}"),
               "CAPTURE_OBSERVATION": str(root / f"parallel-observed-{index}"),
               "CAPTURE_SEED_OBSERVATION": str(root / f"parallel-seed-{index}"),
               "CAPTURE_SEED_ENV_OBSERVATION": str(root / f"parallel-seed-env-{index}")}
        concurrent.append(subprocess.Popen(["bash", str(scripts / "dev.sh"), "shot",
                                            str(root / f"parallel-out-{index}"), str(scenario)],
                                           env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True))
    for process in concurrent:
        stdout, stderr = process.communicate(timeout=30)
        assert process.returncode == 0, stdout + stderr
    parallel_tmpdirs = []
    parallel_suffixes = []
    for index in range(2):
        app_environment = json.loads((root / f"parallel-observed-{index}").read_text())
        seed_environment = json.loads((root / f"parallel-seed-env-{index}").read_text())
        assert app_environment["TMPDIR"] == seed_environment["TMPDIR"]
        assert (
            app_environment["HULL_KEYCHAIN_SERVICE_SUFFIX"]
            == seed_environment["HULL_KEYCHAIN_SERVICE_SUFFIX"]
        )
        assert "HULL_CAPTURE_RUN_KEYCHAIN_SUFFIX" not in app_environment
        assert Path(app_environment["TMPDIR"]).parent == scratch.resolve()
        assert re.fullmatch(r"capture-[0-9a-f]{32}", app_environment["HULL_KEYCHAIN_SERVICE_SUFFIX"])
        parallel_tmpdirs.append(app_environment["TMPDIR"])
        parallel_suffixes.append(app_environment["HULL_KEYCHAIN_SERVICE_SUFFIX"])
    assert len(set(parallel_tmpdirs)) == 2 and len(set(parallel_suffixes)) == 2
    assert not (root / "sign-observed").exists(), "concurrent shots must not re-sign the seed"
    verified = (root / "verify-observed").read_text().splitlines()
    assert verified.count(str(binary)) >= 2 and verified.count(str(seed)) >= 2
    held = root / "shared-seed-held"
    holder = subprocess.Popen([str(seed)], env={**environment, "CAPTURE_HOLD_SHARED_SEED": str(held)})
    try:
        deadline = time.monotonic() + 10
        while not held.exists() and time.monotonic() < deadline:
            time.sleep(0.01)
        assert held.exists() and holder.poll() is None
        result = run("dev.sh", ["shot", root / "in-use-out", scenario], {"TMPDIR": str(scratch)})
        assert result.returncode == 0 and holder.poll() is None, result.stdout + result.stderr
        assert not (root / "sign-observed").exists(), "an in-use seed must not be re-signed"
    finally:
        held.with_suffix(".release").touch()
        holder.wait(timeout=10)
    for away, flag in [("", None), ("rows", "--away-fixture"), ("long", "--away-long-fixture")]:
        result = run("dev.sh", ["shot", root / "seeded-out", scenario],
                     {"TMPDIR": str(scratch), "HULL_AWAY_CAPTURE": away,
                      "HULL_DATA_DIR": str(owner)})
        assert result.returncode == 0, result.stdout + result.stderr
        seeded = json.loads((root / "seed-observed").read_text())
        assert (seeded[0] if flag else None) == flag
        assert (Path(seeded[-1]) / "seeded").is_file()
    result = run("dev.sh", ["shot", root / "mcp-rows-out", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_MCP_ROWS": "1"})
    assert result.returncode == 0, result.stdout + result.stderr
    seeded = json.loads((root / "seed-observed").read_text())
    registry = json.loads((Path(seeded[-1]) / "mcp.json").read_text())
    assert registry == {"mcpServers": {"Context7": {"type": "http", "url": "https://example.invalid/mcp", "enabled": False}}}
    result = run("dev.sh", ["shot", root / "mcp-on-out", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_MCP_ROWS": "on"})
    assert result.returncode == 0, result.stdout + result.stderr
    seeded = json.loads((root / "seed-observed").read_text())
    server = json.loads((Path(seeded[-1]) / "mcp.json").read_text())["mcpServers"]["Context7"]
    assert server["enabled"] is True and server["type"] == "http"
    assert server["url"].startswith("http://127.0.0.1:") and server["url"].endswith("/mcp")
    for name in ("agent-stop.scn", "host-agent-stop.scn"):
        stop_scenario = root / name
        stop_scenario.write_text(scenario.read_text())
        result = run("dev.sh", ["shot", root / f"mcp-on-{name}", stop_scenario],
                     {"TMPDIR": str(scratch), "HULL_CAPTURE_MCP_ROWS": "on"})
        assert result.returncode == 2 and "cannot share a provider fixture" in result.stderr
    result = run("dev.sh", ["shot", root / "failed-image-out", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_FAILED_IMAGE": "1"})
    assert result.returncode == 0, result.stdout + result.stderr
    assert json.loads((root / "observed").read_text())["HULL_CAPTURE_FAILED_IMAGE"] == "1"
    result = run("dev.sh", ["shot", root / "failed-image-conflict", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_FAILED_IMAGE": "1", "HULL_CAPTURE_CONFIGURED_MODEL": "ready"})
    assert result.returncode == 2 and "isolated scripted fixture" in result.stderr, result.stderr
    result = run("dev.sh", ["shot", root / "siwc-settings-out", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_SIWC_SETTINGS": "1", "HULL_CAPTURE_CONFIGURED_MODEL": "siwc-catalog"})
    assert result.returncode == 0, result.stdout + result.stderr
    assert json.loads((root / "observed").read_text())["HULL_CAPTURE_SIWC_SETTINGS"] == "1"
    seeded = json.loads((root / "seed-observed").read_text())
    routes = json.loads((Path(seeded[-1]) / "provider-routes.json").read_text())
    assert [route["model"] for route in routes["routes"]] == ["gpt-5-2", "gpt-5-1", "gpt-5-2-mini"]
    assert all(route["credential_route"] == "capture-siwc" for route in routes["routes"][1:])
    result = run("dev.sh", ["shot", root / "siwc-settings-conflict", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_SIWC_SETTINGS": "1"})
    assert result.returncode == 2 and "requires the synthetic SIWC" in result.stderr
    result = run("dev.sh", ["shot", root / "empty-hull-out", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_EMPTY_HULL": "1"})
    assert result.returncode == 0, result.stdout + result.stderr
    seeded = json.loads((root / "seed-observed").read_text())
    assert seeded[0] == "--empty-hull-fixture"
    assert (Path(seeded[-1]) / "seeded").is_file()
    result = run("dev.sh", ["shot", root / "empty-hull-no-away-out", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_EMPTY_HULL": "1", "HULL_AWAY_CAPTURE": "none"})
    assert result.returncode == 0, result.stdout + result.stderr
    assert json.loads((root / "seed-observed").read_text())[0] == "--empty-hull-fixture"
    result = run("dev.sh", ["shot", root / "conflicting-out", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_EMPTY_HULL": "1", "HULL_AWAY_CAPTURE": "rows"})
    assert result.returncode == 2 and "mutually exclusive" in result.stderr, result.stderr
    result = run("dev.sh", ["shot", root / "code-block-out", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_CODE_BLOCK": "1"})
    assert result.returncode == 0, result.stdout + result.stderr
    seeded = json.loads((root / "seed-observed").read_text())
    assert seeded[0] == "--code-block-fixture"
    assert (Path(seeded[-1]) / "seeded").is_file()
    observed = json.loads((root / "observed").read_text())
    assert "HULL_CAPTURE_CODE_BLOCK" not in observed, "driver-only fixture selector reached the App"
    result = run("dev.sh", ["shot", root / "tool-rows-out", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_TOOL_ROWS": "1"})
    assert result.returncode == 0, result.stdout + result.stderr
    seeded = json.loads((root / "seed-observed").read_text())
    assert seeded[0] == "--tool-row-fixture"
    assert (Path(seeded[-1]) / "seeded").is_file()
    observed = json.loads((root / "observed").read_text())
    assert "HULL_CAPTURE_TOOL_ROWS" not in observed, "driver-only fixture selector reached the App"
    for name, overrides in [
        ("code-block", {"HULL_CAPTURE_CODE_BLOCK": "1"}),
        ("empty-hull", {"HULL_CAPTURE_EMPTY_HULL": "1"}),
        ("away", {"HULL_AWAY_CAPTURE": "rows"}),
    ]:
        result = run("dev.sh", ["shot", root / f"tool-rows-conflict-{name}", scenario],
                     {"TMPDIR": str(scratch), "HULL_CAPTURE_TOOL_ROWS": "1", **overrides})
        assert result.returncode == 2 and "mutually exclusive" in result.stderr, result.stderr
    for name, overrides in [
        ("empty-hull", {"HULL_CAPTURE_EMPTY_HULL": "1"}),
        ("away", {"HULL_AWAY_CAPTURE": "rows"}),
    ]:
        result = run("dev.sh", ["shot", root / f"code-block-conflict-{name}", scenario],
                     {"TMPDIR": str(scratch), "HULL_CAPTURE_CODE_BLOCK": "1", **overrides})
        assert result.returncode == 2 and "mutually exclusive" in result.stderr, result.stderr
    for name, overrides in [
        ("project-home-inbox", {"HULL_CAPTURE_PROJECT_HOME_FIXTURE": "1", "HULL_CAPTURE_INBOX_HANDLING_FIXTURE": "1"}),
        ("project-home-away", {"HULL_CAPTURE_PROJECT_HOME_FIXTURE": "1", "HULL_AWAY_CAPTURE": "rows"}),
        ("inbox-empty-hull", {"HULL_CAPTURE_INBOX_HANDLING_FIXTURE": "1", "HULL_CAPTURE_EMPTY_HULL": "1"}),
    ]:
        result = run("dev.sh", ["shot", root / f"fixture-conflict-{name}", scenario],
                     {"TMPDIR": str(scratch), **overrides})
        assert result.returncode == 2 and "mutually exclusive" in result.stderr, result.stderr
    for switch, fixture in [("HULL_CAPTURE_PROJECT_HOME_FIXTURE", "--project-home-fixture"),
                            ("HULL_CAPTURE_INBOX_HANDLING_FIXTURE", "--inbox-handling-fixture")]:
        result = run("dev.sh", ["shot", root / f"fixture-{switch.lower()}", scenario],
                     {"TMPDIR": str(scratch), switch: "1"})
        assert result.returncode == 0, result.stdout + result.stderr
        assert json.loads((root / "seed-observed").read_text())[0] == fixture
    result = run("dev.sh", ["shot", root / "rename-error-missing-fixture", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_RENAME_FAILURE": "1"})
    assert result.returncode == 2 and "requires the Project Home scratch fixture" in result.stderr
    result = run("dev.sh", ["shot", root / "rename-error", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_PROJECT_HOME_FIXTURE": "1",
                  "HULL_CAPTURE_RENAME_FAILURE": "1", "CAPTURE_VERIFY_RENAME_TRIGGER": "1"})
    assert result.returncode == 0, result.stdout + result.stderr
    assert "HULL_CAPTURE_RENAME_FAILURE" not in json.loads((root / "observed").read_text())
    result = run("dev.sh", ["shot", root / "backup-notice", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_BACKUP_NOTICE": "1",
                  "CAPTURE_VERIFY_BACKUP_NOTICE": "1"})
    assert result.returncode == 0, result.stdout + result.stderr
    assert "HULL_CAPTURE_BACKUP_NOTICE" not in json.loads((root / "observed").read_text())
    result = run("dev.sh", ["shot", root / "long-plan", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_WORK_PLAN": "long",
                  "CAPTURE_VERIFY_LONG_PLAN": "1"})
    assert result.returncode == 0, result.stdout + result.stderr
    result = run("dev.sh", ["shot", root / "inbox-error", scenario],
                 {"TMPDIR": str(scratch), "HULL_CAPTURE_INBOX_READ_ERROR": "1",
                  "CAPTURE_VERIFY_INBOX_READ_ERROR": "1"})
    assert result.returncode == 0, result.stdout + result.stderr
    assert "HULL_CAPTURE_INBOX_READ_ERROR" not in json.loads((root / "observed").read_text())
    inherited = {"HULL_VOICE_CAPTURE": "recording", "HULL_AWAY_CAPTURE": "error",
                 "HULL_USER_MODEL_CAPTURE_UPDATE_ERROR": "1", "HULL_DATA_DIR": str(owner),
                 "HULL_CAPTURE_CODE_BLOCK": "1"}
    capture_data = scratch / "hull-shot.direct-capture"
    capture_data.mkdir()
    (capture_data / "seeded").touch()
    (capture_data / ".hull-capture-scratch").touch()
    result = run("capture.sh", [root / "unsafe-direct", "light", "1280x800", scenario,
                                 "--", "--data-dir", owner],
                 {**inherited, "HULL_CAPTURE_OFFSCREEN": "1"})
    assert result.returncode != 0 and "capture.sh:" in result.stderr, result.stderr
    (root / "launchctl-observed").write_text("")
    result = run("capture.sh", [root / "out", "light", "1280x800", scenario,
                                 "--", "--data-dir", capture_data],
                 {**inherited, "HULL_CAPTURE_OFFSCREEN": "1"})
    assert result.returncode == 0, result.stdout + result.stderr
    cleanup_calls = (root / "launchctl-observed").read_text().splitlines()
    assert len(cleanup_calls) == 2
    assert cleanup_calls[0].startswith("kill SIGTERM hull.capture.")
    assert cleanup_calls[1] == "remove " + cleanup_calls[0].removeprefix("kill SIGTERM ")
    observed = json.loads((root / "observed").read_text())
    assert not inherited.keys() & observed.keys(), "inherited scenarios leaked into capture"
    (root / "launchctl-observed").write_text("")
    failed = run("capture.sh", [root / "failed-out", "light", "1280x800", scenario,
                                  "--", "--data-dir", capture_data],
                 {**inherited, "HULL_CAPTURE_OFFSCREEN": "1", "CAPTURE_APP_EXIT": "1"})
    assert failed.returncode == 1, failed.stdout + failed.stderr
    failed_cleanup = (root / "launchctl-observed").read_text().splitlines()
    assert len(failed_cleanup) == 2 and failed_cleanup[0].startswith("kill SIGTERM hull.capture.")
    result = run("capture.sh", [root / "out2", "dark", "1280x800", scenario,
                                "HULL_VOICE_CAPTURE=ready", "--", "--data-dir", capture_data],
                 {**inherited, "HULL_CAPTURE_OFFSCREEN": "1"})
    assert result.returncode == 0, result.stdout + result.stderr
    observed = json.loads((root / "observed").read_text())
    assert observed["HULL_VOICE_CAPTURE"] == "ready"
    assert "HULL_AWAY_CAPTURE" not in observed
    (tools / "codesign").write_text("#!/bin/sh\nif [ \"$1\" = -dv ]; then echo 'Identifier=com.example.other'; fi\n")
    result = run("capture.sh", [root / "wrong-id", "light", "1280x800", scenario,
                                "--", "--data-dir", capture_data],
                 {**inherited, "HULL_CAPTURE_OFFSCREEN": "1"})
    assert result.returncode == 7, "a binary with another identity must be refused"
    result = run("capture.sh", [root / "own-suffix", "light", "1280x800", scenario,
                                "HULL_KEYCHAIN_SERVICE_SUFFIX=mine", "--", "--data-dir", capture_data],
                 {**inherited, "HULL_CAPTURE_OFFSCREEN": "1"})
    assert result.returncode == 2 and "SUFFIX is fixed" in result.stderr
    result = run("capture.sh", [root / "own-tmpdir", "light", "1280x800", scenario,
                                f"TMPDIR={scratch}", "--", "--data-dir", capture_data],
                 {**inherited, "HULL_CAPTURE_OFFSCREEN": "1"})
    assert result.returncode == 2 and "TMPDIR is fixed" in result.stderr
print("PASS capture scripts: scratch boundaries, explicit arguments, isolated scenarios")

with tempfile.TemporaryDirectory() as temporary:
    root = Path(temporary)
    source = root / "source"
    (source / "scripts/ui-capture").mkdir(parents=True)
    (source / "scripts/sign-dev").write_text("#!/bin/sh\nset -eu\n")
    (source / "scripts/sign-dev").chmod(0o700)
    build_script = source / "scripts/ui-capture/dev.sh"
    build_script.write_bytes((scripts / "dev.sh").read_bytes())
    build_script.chmod(0o700)
    capture_script = source / "scripts/ui-capture/capture.sh"
    capture_script.write_bytes((scripts / "capture.sh").read_bytes())
    capture_script.chmod(0o700)
    scenario = source / "scripts/ui-capture/reader.scn"
    scenario.write_text("shot test\n")
    (source / "revision").write_text("older\n")
    subprocess.run(["git", "init", "--quiet", str(source)], check=True)
    for key, value in [("user.name", "Hull capture fixture"),
                       ("user.email", "hull-capture@example.invalid")]:
        subprocess.run(["git", "-C", str(source), "config", key, value], check=True)
    subprocess.run(["git", "-C", str(source), "add", "."], check=True)
    subprocess.run(["git", "-C", str(source), "commit", "--quiet", "-m", "older"], check=True)
    older = subprocess.run(
        ["git", "-C", str(source), "rev-parse", "--short", "HEAD"],
        check=True, capture_output=True, text=True,
    ).stdout.strip()
    (source / "revision").write_text("newer\n")
    subprocess.run(["git", "-C", str(source), "add", "revision"], check=True)
    subprocess.run(["git", "-C", str(source), "commit", "--quiet", "-m", "newer"], check=True)
    newer = subprocess.run(
        ["git", "-C", str(source), "rev-parse", "--short", "HEAD"],
        check=True, capture_output=True, text=True,
    ).stdout.strip()
    older_checkout = root / "older-checkout"
    subprocess.run(
        ["git", "-C", str(source), "worktree", "add", "--quiet", "--detach",
         str(older_checkout), older],
        check=True,
    )
    fake_tools = root / "tools"
    fake_tools.mkdir()
    cargo = fake_tools / "cargo"
    cargo.write_text("""#!/bin/sh
set -eu
mkdir -p "$CARGO_TARGET_DIR/release" "$CARGO_TARGET_DIR/debug/examples"
printf fixture > "$CARGO_TARGET_DIR/release/hull-app"
printf fixture > "$CARGO_TARGET_DIR/release/hull"
printf fixture > "$CARGO_TARGET_DIR/debug/examples/capture_seed"
""")
    cargo.chmod(0o700)
    codesign = fake_tools / "codesign"
    codesign.write_text("#!/bin/sh\nif [ \"$1\" = -dv ]; then echo 'Identifier=com.hull.desktop.app'; fi\n")
    codesign.chmod(0o700)
    launchctl = fake_tools / "launchctl"
    launchctl.write_text('''#!/usr/bin/env python3
import subprocess, sys
if sys.argv[1] == "submit":
    subprocess.run(sys.argv[sys.argv.index("--") + 1:], check=True)
''')
    launchctl.chmod(0o700)
    sleep = fake_tools / "sleep"
    sleep.write_text("#!/bin/sh\\nexit 0\\n")
    sleep.chmod(0o700)
    real_git = shutil.which("git")
    assert real_git is not None
    fake_git = fake_tools / "git"
    fake_git.write_text(f'''#!/usr/bin/env python3
import os
import sys
import time
from pathlib import Path
arguments = sys.argv[1:]
tag = os.environ.get("PROMOTION_BUILD_TAG")
if arguments[:2] == ["merge-base", "--is-ancestor"]:
    if tag == "older":
        marker = Path(os.environ["OLDER_MERGE"])
        release = Path(os.environ["OLDER_RELEASE"])
    elif tag == "newer":
        marker = Path(os.environ["NEWER_MERGE"])
        release = Path(os.environ["NEWER_RELEASE"])
    else:
        marker = None
        release = None
    if marker is not None:
        marker.touch()
        while not release.exists():
            time.sleep(0.01)
os.execv({real_git!r}, [{real_git!r}, *arguments])
''')
    fake_git.chmod(0o700)

    def build(checkout, target, overrides=None, *, wait=True):
        command = ["bash", str(checkout / "scripts/ui-capture/dev.sh"), "build"]
        environment = {**os.environ, "PATH": f"{fake_tools}:{os.environ['PATH']}",
                       "HULL_DEV_TARGET": str(target), **(overrides or {})}
        if wait:
            result = subprocess.run(command, cwd=checkout, env=environment,
                                    capture_output=True, text=True)
            assert result.returncode == 0, result.stdout + result.stderr
            return result
        return subprocess.Popen(command, cwd=checkout, env=environment,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    target = root / "newer-then-older"
    build(source, target)
    current = (target / "signed").resolve()
    assert (current / "hull-app.sha").read_text().strip() == newer
    build(older_checkout, target)
    assert (target / "signed").resolve() == current
    assert not list(target.glob(f"signed-{older}.*"))
    assert not list(target.glob(f".signed-candidate-{older}.*"))

    target = root / "older-then-newer"
    build(older_checkout, target)
    previous = (target / "signed").resolve()
    build(source, target)
    current = (target / "signed").resolve()
    assert current != previous
    assert (current / "hull-app.sha").read_text().strip() == newer
    assert previous.is_dir(), f"previous={previous}; target={sorted(path.name for path in target.iterdir())}; current={current}"

    target = root / "unknown-current-sha"
    build(source, target)
    current = (target / "signed").resolve()
    (current / "hull-app.sha").write_text("deadbeef\n")
    build(older_checkout, target)
    assert (target / "signed").resolve() == current
    assert (current / "hull-app.sha").read_text().strip() == "deadbeef"

    target = root / "concurrent-promotion"
    build(older_checkout, target)
    older_at_merge = root / "older-at-merge"
    older_release = root / "older-release"
    newer_at_merge = root / "newer-at-merge"
    newer_release = root / "newer-release"
    older_process = build(
        older_checkout,
        target,
        {"PROMOTION_BUILD_TAG": "older", "OLDER_MERGE": str(older_at_merge),
         "OLDER_RELEASE": str(older_release)},
        wait=False,
    )
    newer_process = None
    older_holds_lock = False
    newer_reached_before_older_release = False
    try:
        deadline = time.monotonic() + 30
        while not older_at_merge.exists() and older_process.poll() is None and time.monotonic() < deadline:
            time.sleep(0.01)
        assert older_at_merge.exists(), "older build did not reach its ancestry check"
        with (target / "signed.publish.lock").open("a") as lock:
            try:
                fcntl.flock(lock.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                older_holds_lock = True
            else:
                fcntl.flock(lock.fileno(), fcntl.LOCK_UN)

        newer_process = build(
            source,
            target,
            {"PROMOTION_BUILD_TAG": "newer", "NEWER_MERGE": str(newer_at_merge),
             "NEWER_RELEASE": str(newer_release)},
            wait=False,
        )
        deadline = time.monotonic() + 3
        while (not newer_at_merge.exists() and newer_process.poll() is None
               and time.monotonic() < deadline):
            time.sleep(0.01)
        newer_reached_before_older_release = newer_at_merge.exists()
        if newer_reached_before_older_release:
            newer_release.touch()
            stdout, stderr = newer_process.communicate(timeout=30)
            assert newer_process.returncode == 0, stdout + stderr

        older_release.touch()
        stdout, stderr = older_process.communicate(timeout=30)
        assert older_process.returncode == 0, stdout + stderr
        if not newer_reached_before_older_release:
            deadline = time.monotonic() + 30
            while (not newer_at_merge.exists() and newer_process.poll() is None
                   and time.monotonic() < deadline):
                time.sleep(0.01)
            if not newer_at_merge.exists():
                stdout, stderr = newer_process.communicate(timeout=30)
                raise AssertionError(
                    f"newer build did not reach its ancestry check; rc={newer_process.returncode}; "
                    f"stdout={stdout}; stderr={stderr}; "
                    f"target={sorted(path.name for path in target.iterdir())}"
                )
            newer_release.touch()
            stdout, stderr = newer_process.communicate(timeout=30)
            assert newer_process.returncode == 0, stdout + stderr
    finally:
        older_release.touch()
        newer_release.touch()
        if older_process.poll() is None:
            older_process.communicate(timeout=30)
        if newer_process is not None and newer_process.poll() is None:
            newer_process.communicate(timeout=30)

    assert older_holds_lock, "older build must hold the publication lock during ancestry check"
    assert not newer_reached_before_older_release, "newer build entered publication before older finished"
    current = (target / "signed").resolve()
    assert (current / "hull-app.sha").read_text().strip() == newer
    assert not list(target.glob(".signed-candidate-*"))

    reader_target = root / "reader-across-two-promotions"
    build(source, reader_target)
    reader_generation = (reader_target / "signed").resolve()
    app = reader_generation / "hull-app"
    app.write_text('''#!/usr/bin/env python3
import os, sys, time
from pathlib import Path
data = Path(sys.argv[sys.argv.index("--data-dir") + 1])
assert (data / "seeded").is_file()
Path(os.environ["HULL_OFFSCREEN_OUT"], "state.png").touch()
ready = Path(os.environ["CAPTURE_HOLD_APP"])
ready.touch()
while not ready.with_suffix(".release").exists():
    time.sleep(0.01)
''')
    app.chmod(0o700)
    capture_seed = reader_generation / "capture_seed"
    capture_seed.write_text('''#!/usr/bin/env python3
import os, sys, time
from pathlib import Path
data = Path(sys.argv[-1])
assert not any(data.iterdir())
(data / "seeded").touch()
Path(os.environ["CAPTURE_SEED_BINARY_OBSERVATION"]).write_text(sys.argv[0])
ready = Path(os.environ["CAPTURE_HOLD_SEED_AFTER_SEED"])
ready.touch()
while not ready.with_suffix(".release").exists():
    time.sleep(0.01)
''')
    capture_seed.chmod(0o700)
    Path(str(capture_seed) + ".signed").touch()
    seed_ready = root / "reader-seed"
    app_ready = root / "reader-app"
    seed_binary = root / "reader-seed-binary"
    capture_env = {
        **os.environ,
        "PATH": f"{fake_tools}:{os.environ['PATH']}",
        "HULL_DEV_TARGET": str(reader_target),
        "CAPTURE_HOLD_SEED_AFTER_SEED": str(seed_ready),
        "CAPTURE_SEED_BINARY_OBSERVATION": str(seed_binary),
        "CAPTURE_HOLD_APP": str(app_ready),
    }
    reader = subprocess.Popen(
        ["bash", str(build_script), "shot", str(root / "reader-output"), str(scenario)],
        cwd=source, env=capture_env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
    )
    first_reader_build = second_reader_build = None
    try:
        deadline = time.monotonic() + 30
        while not seed_ready.exists() and reader.poll() is None and time.monotonic() < deadline:
            time.sleep(0.01)
        assert seed_ready.exists(), "capture did not reach its pinned seed"
        assert Path(seed_binary.read_text()).resolve() == reader_generation / "capture_seed"
        first_reader_build = build(source, reader_target, wait=False)
        second_reader_build = build(source, reader_target, wait=False)
        deadline = time.monotonic() + 30
        while (len(list(reader_target.glob(".signed-candidate-*"))) < 2
               and first_reader_build.poll() is None and second_reader_build.poll() is None
               and time.monotonic() < deadline):
            time.sleep(0.01)
        assert len(list(reader_target.glob(".signed-candidate-*"))) == 2
        assert first_reader_build.poll() is None and second_reader_build.poll() is None
        assert (reader_target / "signed").resolve() == reader_generation
        assert reader_generation.is_dir(), "G0 was deleted while its capture seed was running"

        seed_ready.with_suffix(".release").touch()
        deadline = time.monotonic() + 30
        while not app_ready.exists() and reader.poll() is None and time.monotonic() < deadline:
            time.sleep(0.01)
        assert app_ready.exists(), "capture did not reach the pinned app"
        assert first_reader_build.poll() is None and second_reader_build.poll() is None
        assert (reader_target / "signed").resolve() == reader_generation
        assert reader_generation.is_dir(), "G0 was deleted while its capture app was running"

        app_ready.with_suffix(".release").touch()
        stdout, stderr = reader.communicate(timeout=30)
        assert reader.returncode == 0, stdout + stderr
        for process in (first_reader_build, second_reader_build):
            stdout, stderr = process.communicate(timeout=30)
            assert process.returncode == 0, stdout + stderr
    finally:
        seed_ready.with_suffix(".release").touch()
        app_ready.with_suffix(".release").touch()
        if reader.poll() is None:
            reader.communicate(timeout=30)
        for process in (first_reader_build, second_reader_build):
            if process is not None and process.poll() is None:
                process.communicate(timeout=30)

    assert (reader_target / "signed").resolve() != reader_generation
    assert not reader_generation.exists(), "G0 should be reclaimed after the reader exits and two promotions finish"
    assert not list(reader_target.glob(".signed-candidate-*"))

print("PASS dev build ordering and reader lease: concurrent promotions preserve G0 through capture exit")
