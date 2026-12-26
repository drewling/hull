#!/usr/bin/env bash
# Main's dev build (CI) lives in ~/.hull-target-dev; local branch builds share one dev-branch target.
#
#   dev.sh build                       rebuild the selected target's release binaries from the checkout's HEAD (-j4, signed with
#                                      scripts/sign-dev, offscreen-capture on) and record its SHA.
#   dev.sh shot <out-dir> <scenario> [light|dark] [WxH] [-- APP_ARGS ...]
#                                      play a scenario against the dev binary and write PNGs to <out-dir>.
#                                      Prints the binary SHA and mtime first. Default store: a fresh scratch dir.
#
# Example: scripts/ui-capture/dev.sh shot ~/.jcode/scratch/frames/settings scripts/ui-capture/workbench.scn dark
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
# Branch builds share one target so worktrees don't each grow their own; check the printed SHA.
TARGET=${HULL_DEV_TARGET:-$HOME/.hull-targets.noindex/dev-branch}
# Build and shot may run from different working directories; relative overrides belong to this worktree.
case "$TARGET" in
  /*) ;;
  *) TARGET="$ROOT/$TARGET" ;;
esac
MODE=${1:-}
if [[ $MODE =~ ^(build|shot|recording)$ && ${HULL_DEV_LOCK_HELD:-} != 1 ]]; then
  exec python3 - "$TARGET" "$HERE/dev.sh" "$@" <<'PYTHON'
import fcntl
import os
from pathlib import Path
import sys

target = Path(sys.argv[1])
target.mkdir(parents=True, exist_ok=True)
building = sys.argv[3] == "build"
if building:
    (target / ".hull-dev-target").touch(exist_ok=True)
lock = (target / ("build.lock" if building else "signed.publish.lock")).open("a")
fcntl.flock(lock, fcntl.LOCK_EX if building else fcntl.LOCK_SH)
os.set_inheritable(lock.fileno(), True)
os.execvpe("bash", ["bash", *sys.argv[2:]], {**os.environ, "HULL_DEV_LOCK_HELD": "1"})
PYTHON
fi

printf 'CARGO_TARGET_DIR=%s\n' "$TARGET"
# A shared lease keeps the resolved generation alive until every capture process exits. Cargo
# builds and publication use the same target, but captures never read the mutable release output.
SIGNED="$TARGET/signed"
[ ! -L "$SIGNED" ] || SIGNED="$TARGET/$(readlink "$SIGNED")"
BIN="$SIGNED/hull-app"
CLI_BIN="$SIGNED/hull"
STAMP="$SIGNED/hull-app.sha"
SEED="$SIGNED/capture_seed"

make_scratch() {
  python3 - "$1" <<'PYTHON'
import os
import sys
import tempfile
from pathlib import Path
parent = Path(os.environ.get("TMPDIR", "/tmp")).resolve()
owner = (Path.home() / "Library/Application Support/Hull").resolve()
def validate(path):
    if path == owner or owner in path.parents or path in owner.parents:
        sys.exit("capture scratch must not overlap Application Support/Hull")
validate(parent)
scratch = Path(tempfile.mkdtemp(prefix=sys.argv[1], dir=parent)).resolve()
validate(scratch)
print(scratch)
PYTHON
}

begin_capture_scratch() {
  local run_id
  run_id=$(python3 -c 'import uuid; print(uuid.uuid4().hex)')
  CAPTURE_TMPDIR=$(make_scratch "hull-tmp-$run_id.")
  # Children receive these values explicitly; do not leak the driver variables.
  export -n CAPTURE_TMPDIR
  TMPDIR=$CAPTURE_TMPDIR
  export TMPDIR
}

run_capture_seed() {
  codesign --verify --strict "$BIN" || {
    echo "capture: signed app verification failed: $BIN" >&2
    return 1
  }
  codesign --verify --strict "$SEED" || {
    echo "capture: signed capture seed verification failed: $SEED" >&2
    return 1
  }
  shasum -a 256 "$SEED"
  HOME="$HOME_DIR" TMPDIR="$TMPDIR" \
    "$SEED" "$@" "$DATA"
}

case "${1:-}" in
build)
  cd "$ROOT"
  source_sha=$(git rev-parse --short HEAD)
  scripts/prune-targets || true
  # Build the seed with the app so their runtime dependencies share one feature set.
  # Keep shipping's single-unit size optimization and fat LTO out of Dev rebuilds.
  CARGO_TARGET_DIR="$TARGET" CARGO_PROFILE_RELEASE_LTO=off \
    cargo build -j4 --release -p hull-cli -p hull-app -p hull-runtime \
      --bin hull --bin hull-app --example capture_seed --features hull-app/offscreen-capture \
      --config profile.release.package.hull-app.opt-level=1 \
      --config profile.release.package.hull-app.codegen-units=16 \
      --config profile.release.package.hull-runtime.opt-level=1 \
      --config profile.release.package.hull-runtime.codegen-units=16
  if [[ $(git rev-parse --short HEAD) != "$source_sha" ]]; then
    echo "Checkout changed during the Dev build. Run dev.sh build again." >&2
    exit 1
  fi
  generation=$(mktemp -d "$TARGET/.signed-candidate-$source_sha.XXXXXX")
  candidate=$generation
  trap 'rm -rf -- "$candidate"' EXIT
  cp "$TARGET/release/hull-app" "$TARGET/release/hull" "$TARGET/release/examples/capture_seed" "$generation/"
  "$ROOT/scripts/macos/build-desktop" "$generation"
  "$ROOT/scripts/macos/build-icons" "$generation"
  "$ROOT/scripts/sign-dev" "$generation/hull-desktop" "$generation/hull-app" "$generation/hull" "$generation/capture_seed"
  codesign --verify --strict "$generation/capture_seed"
  echo "$source_sha" >"$generation/hull-app.sha"
  promotion=$(python3 - "$generation" "$TARGET/signed" "$ROOT" "${HULL_DEV_MONOTONIC:-}" <<'PYTHON'
import fcntl, os, shutil, subprocess, sys
from pathlib import Path
generation, link, root = map(Path, sys.argv[1:4])
monotonic = sys.argv[4] == "1"
with link.with_name("signed.publish.lock").open("a") as lock:
    fcntl.flock(lock.fileno(), fcntl.LOCK_EX)
    previous = link.parent / os.readlink(link) if link.is_symlink() else None
    if previous is not None and monotonic:
        current_sha = (previous / "hull-app.sha").read_text().strip()
        candidate_sha = (generation / "hull-app.sha").read_text().strip()
        result = subprocess.run(
            ["git", "merge-base", "--is-ancestor", current_sha, candidate_sha],
            cwd=root,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
        if result.returncode != 0:
            shutil.rmtree(generation)
            print(f"kept:{current_sha}")
            raise SystemExit(0)
    published = link.parent / f"signed-{generation.name.removeprefix('.signed-candidate-')}"
    generation.rename(published)
    generation = published
    staging = link.with_name(f"{link.name}.link-{os.getpid()}")
    staging.unlink(missing_ok=True)
    staging.symlink_to(generation.name)
    os.replace(staging, link)
    for old in link.parent.glob("signed-*"):
        if old not in (generation, previous) and old.is_dir():
            shutil.rmtree(old)
    print(f"promoted:{generation.name}")
PYTHON
  )
  if [[ $promotion != promoted:* ]]; then
    echo "kept shared signed generation ${promotion#kept:}"
    exit 0
  fi
  generation="$TARGET/${promotion#promoted:}"
  BIN="$generation/hull-app"
  CLI_BIN="$generation/hull"
  STAMP="$generation/hull-app.sha"
  echo "built $(cat "$STAMP") app $(stat -f %Sm "$BIN") CLI $(stat -f %Sm "$CLI_BIN")"
  ;;
shot|recording)
  MODE=$1
  CAPTURE_PROVIDER_PID=
  trap 'if [[ -n ${CAPTURE_PROVIDER_PID:-} ]]; then kill "$CAPTURE_PROVIDER_PID" 2>/dev/null || true; wait "$CAPTURE_PROVIDER_PID" 2>/dev/null || true; fi; [[ -z ${HOME_DIR:-} ]] || rm -rf -- "$HOME_DIR"' EXIT
  OUT=${2:?out dir} SCEN=${3:?scenario file}
  shift 3
  THEME=light SIZE=1280x900
  if [[ ${1:-} == light || ${1:-} == dark ]]; then
    THEME=$1
    shift
  fi
  if [[ ${1:-} =~ ^[0-9]+x[0-9]+$ ]]; then
    SIZE=$1
    shift
  fi
  if [[ ${1:-} == -- ]]; then
    shift
  elif (($#)); then
    echo "expected optional light|dark, WxH, then -- before app arguments" >&2
    exit 2
  fi
  if [[ -z ${HULL_DEV_TARGET:-} && $(cat "$STAMP" 2>/dev/null) != "$(git -C "$ROOT" rev-parse --short HEAD)" ]]; then
    echo "Build this checkout with scripts/ui-capture/dev.sh build before capturing it." >&2
    exit 1
  fi
  echo "binary $(cat "$STAMP" 2>/dev/null || echo unknown-sha) $(stat -f %Sm "$BIN")"
  if [[ $MODE == shot ]]; then
    APP_ARGS=("$@")
    for arg in "${APP_ARGS[@]}"; do
      case "$arg" in
        --data-dir|--data-dir=*)
          echo "shot always uses a private scratch data directory; --data-dir is unsupported" >&2
          exit 2
          ;;
      esac
    done
    begin_capture_scratch
    DATA=$(make_scratch hull-shot.)
    HOME_DIR=$(make_scratch hull-home.)
    # Each fixture switch selects one seed; two at once would silently override each other.
    FIXTURES=()
    case "${HULL_CAPTURE_TOOL_ROWS:-}" in
      1) FIXTURES+=(--tool-row-fixture) ;;
      skill) FIXTURES+=(--skill-activity-fixture) ;;
      queued) FIXTURES+=(--queued-message-fixture) ;;
    esac
    case "${HULL_CAPTURE_CODE_BLOCK:-}" in
      1) FIXTURES+=(--code-block-fixture) ;;
      large) FIXTURES+=(--large-code-block-fixture) ;;
    esac
    [[ ${HULL_CAPTURE_MARKDOWN_QUOTE:-} == 1 ]] && FIXTURES+=(--markdown-quote-fixture)
    [[ ${HULL_CAPTURE_OLDER_RUNS:-} == 1 ]] && FIXTURES+=(--older-runs-fixture)
    [[ ${HULL_CAPTURE_LONG_RUN:-} == 1 ]] && FIXTURES+=(--long-run-fixture)
    if [[ ${HULL_CAPTURE_FAILED_IMAGE_LONG_NAME:-} == 1 && ${HULL_CAPTURE_FAILED_IMAGE_EDIT_SEEDED:-} != 1 ]]; then
      echo 'long failed-image name requires the seeded Edit fixture' >&2
      exit 2
    fi
    if [[ ${HULL_CAPTURE_FAILED_IMAGE_EDIT_SEEDED:-} == 1 ]]; then
      [[ ${HULL_CAPTURE_FAILED_IMAGE:-} == 1 ]] || { echo 'seeded failed-image Edit requires the scripted image fixture' >&2; exit 2; }
      FIXTURES+=(--failed-image-edit-fixture)
    fi
    [[ ${HULL_CAPTURE_HOST_DELEGATION:-} == 1 ]] && FIXTURES+=(--host-delegation-fixture)
    [[ ${HULL_CAPTURE_DELEGATION:-} == 1 ]] && FIXTURES+=(--delegation-fixture)
    [[ ${HULL_CAPTURE_EMPTY_HULL:-} == 1 ]] && FIXTURES+=(--empty-hull-fixture)
    case "${HULL_CAPTURE_DEMO:-}" in
      1) FIXTURES+=(--demo-fixture) ;;
      away) FIXTURES+=(--demo-away-fixture) ;;
    esac
    [[ ${HULL_CAPTURE_PROJECT_HOME_FIXTURE:-} == 1 ]] && FIXTURES+=(--project-home-fixture)
    case "${HULL_CAPTURE_COMPLETED_RESULTS:-}" in
      1) FIXTURES+=(--completed-results-fixture) ;;
      markdown) FIXTURES+=(--completed-result-markdown-fixture) ;;
    esac
    [[ ${HULL_CAPTURE_SKILL_FOLDERS:-} == 1 ]] && FIXTURES+=(--skill-folders-fixture)
    unset HULL_CAPTURE_SKILL_FOLDERS
    [[ ${HULL_CAPTURE_ROUTINE_PAGE_FAILURE:-} == 1 ]] && FIXTURES+=(--routine-page-failure-fixture)
    [[ ${HULL_CAPTURE_ROUTINE_RESULT:-} == 1 ]] && FIXTURES+=(--routine-result-fixture)
    unset HULL_CAPTURE_ROUTINE_RESULT
    unset HULL_CAPTURE_ROUTINE_PAGE_FAILURE
    [[ ${HULL_CAPTURE_INBOX_HANDLING_FIXTURE:-} == 1 ]] && FIXTURES+=(--inbox-handling-fixture)
    [[ ${HULL_CAPTURE_INBOX_ANSWER_ERROR:-} == 1 ]] && FIXTURES+=(--inbox-answered-fixture)
    if [[ ${HULL_CAPTURE_UNAVAILABLE_MODEL:-} == 1 ]]; then
      [[ -z ${HULL_CAPTURE_CONFIGURED_MODEL:-} ]] || { echo 'Unavailable model requires no configured route' >&2; exit 2; }
      FIXTURES+=(--unavailable-model-fixture)
    fi
    unset HULL_CAPTURE_UNAVAILABLE_MODEL
    case "${HULL_AWAY_CAPTURE:-}" in
      long) FIXTURES+=(--away-long-fixture) ;;
      empty) FIXTURES+=(--away-empty-fixture) ;;
      rows|updates|partial|failed|loading) FIXTURES+=(--away-fixture) ;;
    esac
    if [[ ${HULL_CAPTURE_STARTUP_FAILURE:-} == 1 ]] && [[ -n ${HULL_CAPTURE_CONFIGURED_MODEL:-} || ${HULL_CAPTURE_PROVIDER_CHECK_FAILURE:-} == 1 ]]; then
      echo 'Startup failure requires an unconfigured scratch provider' >&2
      exit 2
    fi
    if [[ ${HULL_CAPTURE_SIWC_SETTINGS:-} == 1 ]] && [[ ${HULL_CAPTURE_CONFIGURED_MODEL:-} != siwc-catalog ]]; then
      echo 'SIWC Settings capture requires the synthetic SIWC catalog fixture' >&2
      exit 2
    fi
    if (( ${#FIXTURES[@]} > 1 )); then
      echo "capture fixtures are mutually exclusive; choose one of: ${FIXTURES[*]}" >&2
      exit 2
    fi
    if [[ ${HULL_CAPTURE_LEARNED_PAUSED:-} == 1 ]]; then
      [[ $MODE == shot ]] || { echo 'Learned paused fixture requires an offscreen scratch shot' >&2; exit 2; }
      (( ${#FIXTURES[@]} == 0 )) || { echo 'Learned paused fixture cannot combine with another seed fixture' >&2; exit 2; }
      [[ ${HULL_CAPTURE_LEARNED_REFRESH_FAILURE:-} != 1 ]] || { echo 'Learned paused fixture cannot combine with refresh failure' >&2; exit 2; }
    fi
    if [[ ${HULL_CAPTURE_FAILED_IMAGE:-} == 1 ]] && { { (( ${#FIXTURES[@]} )) && [[ ${FIXTURES[0]} != --failed-image-edit-fixture ]]; } || (( ${#APP_ARGS[@]} )) || [[ -n ${HULL_CAPTURE_CONFIGURED_MODEL:-} || -n ${HULL_CAPTURE_VIEWER:-} ]]; }; then
      echo 'failed-image capture requires its isolated scripted fixture' >&2
      exit 2
    fi
    SEED_ARGS=(${FIXTURES[@]+"${FIXTURES[@]}"})
    run_capture_seed "${SEED_ARGS[@]}"
    if [[ ${HULL_AWAY_CAPTURE:-} == updates ]]; then
      python3 - "$DATA/hull.sqlite" <<'PYTHON'
import sqlite3, sys, uuid
with sqlite3.connect(sys.argv[1]) as db:
    project, seat = db.execute("SELECT project_id, id FROM seats WHERE project_id IS NOT NULL LIMIT 1").fetchone()
    interval, ended_at = db.execute("SELECT id, ended_at FROM away_intervals WHERE ended_at IS NOT NULL ORDER BY end_revision DESC LIMIT 1").fetchone()
    for index in range(1, 31):
        task = str(uuid.uuid4())
        db.execute("INSERT INTO tasks(id, project_id, title, owner, state) VALUES(?, ?, ?, ?, 'completed')",
                   (task, project, f"Synthetic completed work {index:02}", seat))
        db.execute("INSERT INTO activity(at, project_id, seat_id, kind, ref_id) VALUES(?, ?, ?, 'work_completed', ?)",
                   (ended_at, project, seat, task))
    db.execute("UPDATE away_intervals SET end_activity_id=(SELECT MAX(id) FROM activity) WHERE id=?", (interval,))
PYTHON
    fi
    if [[ ${HULL_CAPTURE_COMPLETED_PAGE_ERROR:-} == 1 ]]; then
      [[ ${HULL_AWAY_CAPTURE:-} == updates ]] || { echo 'Completed page error requires the synthetic updates fixture' >&2; exit 2; }
      python3 - "$DATA/hull.sqlite" <<'PYTHON'
import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    db.execute('PRAGMA ignore_check_constraints = ON')
    changed = db.execute("""UPDATE tasks SET revision=0 WHERE id=(
        SELECT id FROM tasks WHERE state='completed'
        ORDER BY accepted_at IS NOT NULL, outcome_declared_at DESC, id DESC LIMIT 1 OFFSET 6
    )""").rowcount
    if changed != 1:
        raise SystemExit('expected one synthetic completed result on the second page')
PYTHON
    fi
    unset HULL_CAPTURE_COMPLETED_PAGE_ERROR
    if [[ ${HULL_CAPTURE_PROVIDER_CHECK_FAILURE:-} == 1 ]]; then
      if [[ -n ${HULL_CAPTURE_CONFIGURED_MODEL:-} ]]; then
        echo 'provider check failure requires an unconfigured scratch provider' >&2
        exit 2
      fi
      printf '{' > "$DATA/provider-routes.json"
    fi
    unset HULL_CAPTURE_PROVIDER_CHECK_FAILURE
    unset HULL_CAPTURE_MARKDOWN_QUOTE
    if [[ ${HULL_CAPTURE_DRAFT_SAVE_ERROR:-} == 1 ]]; then
      printf '%s' '{}trailing corruption' > "$DATA/preferences.json"
    fi
    unset HULL_CAPTURE_DRAFT_SAVE_ERROR
    if [[ ${HULL_CAPTURE_LEARNED_PAUSED:-} == 1 ]]; then
      python3 - "$DATA/hull.sqlite" <<'PYTHON'
import json, sqlite3, sys, uuid

profile = "Prefers concise updates with clear next steps. Surface blockers early and include enough context to make a decision."
evidence = [
    ("answer", "Prefers a short summary before implementation details."),
    ("override", "Wants blockers called out as soon as they are known."),
]
with sqlite3.connect(sys.argv[1]) as db:
    changed = db.execute(
        "UPDATE user_profile SET text=?, previous_text=NULL, learning_enabled=0, rewrite_required=0, new_evidence_count=0, forget_rebuild_required=0, revision=1 WHERE singleton=1",
        (profile,),
    ).rowcount
    if changed != 1:
        raise SystemExit("expected one synthetic user profile")
    db.execute("DELETE FROM user_profile_evidence")
    for kind, text in evidence:
        source = json.dumps(
            {"kind": kind, "decision": str(uuid.uuid4())}, separators=(",", ":")
        )
        db.execute(
            "INSERT INTO user_profile_evidence(id,source_json,text,at) VALUES(?,?,?,?)",
            (str(uuid.uuid4()), source, text, "2026-12-04T00:00:00Z"),
        )
PYTHON
    fi
    unset HULL_CAPTURE_LEARNED_PAUSED
    if [[ ${HULL_CAPTURE_LEARNED_REFRESH_FAILURE:-} == 1 ]]; then
      python3 - "$DATA/hull.sqlite" <<'PYTHON'
import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    db.execute("UPDATE user_profile SET text=?, revision=1 WHERE singleton=1", ("Prefers concise updates with clear next steps. Surface blockers early and include enough context to make a decision.",))
PYTHON
    fi
    if [[ ${HULL_CAPTURE_MCP_ROWS:-} == 1 ]]; then
      printf '%s\n' '{"mcpServers":{"Context7":{"type":"http","url":"https://example.invalid/mcp","enabled":false}}}' > "$DATA/mcp.json"
    elif [[ ${HULL_CAPTURE_MCP_ROWS:-} == on ]]; then
      if [[ -n ${HULL_CAPTURE_CONFIGURED_MODEL:-} || ${SCEN##*/} == ?(host-)agent-stop.scn ]]; then
        echo 'enabled MCP capture cannot share a provider fixture' >&2
        exit 2
      fi
      python3 - "$DATA/mcp-port" <<'PYTHON' &
import signal, socket, sys
from pathlib import Path
with socket.socket() as reserved:
    reserved.bind(("127.0.0.1", 0))
    Path(sys.argv[1]).write_text(str(reserved.getsockname()[1]))
    signal.pause()
PYTHON
      CAPTURE_PROVIDER_PID=$!
      for attempt in {1..40}; do
        [[ ! -s "$DATA/mcp-port" ]] || break
        sleep .05
      done
      port=$(< "$DATA/mcp-port")
      [[ $port =~ ^[0-9]+$ ]] || { echo 'capture: missing reserved MCP port' >&2; exit 1; }
      printf '{"mcpServers":{"Context7":{"type":"http","url":"http://127.0.0.1:%s/mcp","enabled":true}}}\n' "$port" > "$DATA/mcp.json"
    fi
    unset HULL_CAPTURE_MCP_ROWS
    if [[ ${HULL_CAPTURE_BACKUP_NOTICE:-} == 1 ]]; then
      python3 - "$DATA/hull.sqlite" <<'PYTHON'
import sqlite3, sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).resolve(strict=True)) as db:
    db.execute('PRAGMA user_version = 99')
PYTHON
    fi
    unset HULL_CAPTURE_BACKUP_NOTICE
    if [[ ${HULL_CAPTURE_INBOX_READ_ERROR:-} == 1 ]]; then
      python3 - "$DATA/hull.sqlite" <<'PYTHON'
import json, sqlite3, sys
from pathlib import Path
path = Path(sys.argv[1]).resolve(strict=True)
with sqlite3.connect(path) as db:
    row = db.execute("SELECT decision_id, route_json FROM decisions WHERE state='open' AND current_holder_json=? ORDER BY CASE urgency WHEN 'urgent' THEN 0 ELSE 1 END, created_at, decision_id LIMIT 1", ('{"kind":"user"}',)).fetchone()
    if row is None:
        raise SystemExit("Inbox read-error fixture requires a user-held decision")
    (path.parent / '.inbox-original-route.json').write_text(json.dumps({'decision_id': row[0], 'route_json': row[1]}))
    db.execute("UPDATE decisions SET route_json='{}' WHERE decision_id=?", (row[0],))
PYTHON
    fi
    unset HULL_CAPTURE_INBOX_READ_ERROR
    if [[ ${HULL_CAPTURE_INBOX_ANSWER_ERROR:-} == 1 ]]; then
      python3 - "$DATA/hull.sqlite" <<'PYTHON'
import sqlite3, sys
from pathlib import Path
path = Path(sys.argv[1]).resolve(strict=True)
with sqlite3.connect(path) as db:
    row = db.execute("SELECT decision_id FROM decisions WHERE state='answered' LIMIT 1").fetchone()
    if row is None:
        raise SystemExit("Inbox answer-error fixture requires a synthetic answered decision")
    db.execute("UPDATE decisions SET answer_command_json='{}' WHERE decision_id=?", (row[0],))
PYTHON
    fi
    unset HULL_CAPTURE_INBOX_ANSWER_ERROR
    if [[ ${HULL_CAPTURE_RENAME_FAILURE:-} == 1 ]]; then
      if [[ ${HULL_CAPTURE_PROJECT_HOME_FIXTURE:-} != 1 ]]; then
        echo 'rename failure requires the Project Home scratch fixture' >&2
        exit 2
      fi
      python3 - "$DATA/hull.sqlite" <<'PYTHON'
import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    rows = db.execute("SELECT id FROM projects WHERE name = 'Capture project'").fetchall()
    if len(rows) != 1:
        raise SystemExit('rename failure requires exactly one Capture project')
    project = db.execute('SELECT quote(?)', (rows[0][0],)).fetchone()[0]
    db.execute(f"""CREATE TRIGGER capture_rename_failure BEFORE UPDATE OF name ON projects
        WHEN OLD.id = {project} AND NEW.name <> OLD.name
        BEGIN SELECT RAISE(ABORT, 'scratch rename failure'); END""")
PYTHON
    fi
    unset HULL_CAPTURE_RENAME_FAILURE
    if [[ ${HULL_CAPTURE_MODEL_SAVE_FAILURE:-} == 1 ]]; then
      if [[ ${HULL_CAPTURE_CONFIGURED_MODEL:-} != duplicate ]]; then
        echo 'model save failure requires the duplicate scratch catalog' >&2
        exit 2
      fi
      python3 - "$DATA/hull.sqlite" <<'PYTHON'
import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    db.execute("UPDATE seats SET model_route_current_json = ? WHERE name = 'Builder'",
               ('{"route_id":"fixture-1"}',))
    db.execute("""CREATE TRIGGER capture_model_save_failure
        BEFORE UPDATE OF model_route_current_json ON seats
        WHEN OLD.name = 'Builder'
        BEGIN SELECT RAISE(ABORT, 'scratch model save failure'); END""")
PYTHON
    fi
    unset HULL_CAPTURE_MODEL_SAVE_FAILURE
    if [[ ${HULL_CAPTURE_SKILLS_DISCOVERY:-} == 1 ]]; then
      mkdir -p "$DATA/capture-skill-repository/available"
      printf '%s\n' '---' 'name: available' 'description: Synthetic local skill for capture' '---' 'Use only in scratch.' > "$DATA/capture-skill-repository/available/SKILL.md"
    fi
    if [[ ${HULL_CAPTURE_SLASH_SOURCES:-} == 1 ]]; then
      mkdir -p "$DATA/.agents/commands" "$HOME_DIR/.agents/commands" \
        "$DATA/.agents/skills/review-project" "$HOME_DIR/.agents/skills/review-notes"
      printf '%s\n' 'Check the project release checklist.' > "$DATA/.agents/commands/check-release.md"
      printf '%s\n' 'Summarize this week’s notes.' > "$HOME_DIR/.agents/commands/summarize-week.md"
      printf '%s\n' '---' 'name: review-project' 'description: Review the project workspace' '---' 'Review the workspace.' > "$DATA/.agents/skills/review-project/SKILL.md"
      printf '%s\n' '---' 'name: review-notes' 'description: Review notes for the next meeting' '---' 'Review the notes.' > "$HOME_DIR/.agents/skills/review-notes/SKILL.md"
    fi
    if [[ ${HULL_CAPTURE_WORK_PLAN:-} == continuation-error && $MODE != shot ]]; then
      echo 'Work Plan continuation error requires an offscreen scratch shot' >&2
      exit 2
    fi
    if [[ ${HULL_CAPTURE_WORK_PLAN:-} == working || ${HULL_CAPTURE_WORK_PLAN:-} == long || ${HULL_CAPTURE_WORK_PLAN:-} == error || ${HULL_CAPTURE_WORK_PLAN:-} == continuation-error ]]; then
      python3 - "$DATA/hull.sqlite" "$HULL_CAPTURE_WORK_PLAN" <<'PYTHON'
import json, sqlite3, sys, uuid
with sqlite3.connect(sys.argv[1]) as db:
    row = db.execute("SELECT todo_items_json FROM seats WHERE name = 'Builder'").fetchone()
    if not row:
        raise SystemExit("work plan fixture requires Builder")
    if sys.argv[2] == "error":
        plan = "{"
    else:
        items = json.loads(row[0])
        items[1]["title"] = "Implement the approved work plan and validate the result across light and dark appearances"
        items[1].pop("blocked_reason", None)
        if sys.argv[2] in ("long", "continuation-error"):
            for index in range(1, 13):
                items.append({**items[-1], "id": str(uuid.uuid4()), "title": f"Verify plan step {index}"})
        plan = json.dumps(items)
    db.execute("UPDATE seats SET todo_items_json = ? WHERE name = 'Builder'", (plan,))
PYTHON
    fi
    if [[ ${HULL_CAPTURE_VIEWER:-} == 1 || ${HULL_CAPTURE_VIEWER:-} == unsupported || ${HULL_CAPTURE_VIEWER:-} == read-error || ${HULL_CAPTURE_VIEWER:-} == loading || ${HULL_CAPTURE_VIEWER:-} == source || ${HULL_CAPTURE_VIEWER:-} == cited || ${HULL_CAPTURE_VIEWER:-} == image || ${HULL_CAPTURE_VIEWER:-} == pdf ]]; then
      python3 - "$DATA" "$HULL_CAPTURE_VIEWER" "$ROOT" <<'PYTHON'
import json, shutil, sqlite3, sys
from pathlib import Path
root = Path(sys.argv[1])
if sys.argv[2] == "unsupported":
    filename = "project-archive.zip"
    (root / filename).write_bytes(bytes.fromhex("504b0506") + bytes(18))
elif sys.argv[2] == "image":
    filename = "about.png"
    shutil.copyfile(Path(sys.argv[3]) / "assets/icon/about.png", root / filename)
elif sys.argv[2] == "pdf":
    filename = "onboarding-guide.pdf"
    def page(title, rows):
        lines = [f"BT /F1 20 Tf 50 720 Td ({title}) Tj ET", "BT /F1 9 Tf 50 696 Td (Plans are billed monthly. Prices exclude tax.) Tj ET"]
        for index, (name, price) in enumerate(rows):
            y = 664 - index * 34
            lines += [f"BT /F1 10 Tf 50 {y} Td ({name}) Tj ET", f"BT /F1 10 Tf 500 {y} Td ({price}) Tj ET", f"0.85 G 50 {y - 12} m 545 {y - 12} l S"]
        return "\n".join(lines).encode()
    streams = [page("Welcome", []), page("Pricing", [("Starter", "$12"), ("Team", "$24"), ("Business", "$48"), ("Enterprise", "Contact")]), page("Setup", []), page("Support", [])]
    objects = [b"<< /Type /Catalog /Pages 2 0 R >>", b"<< /Type /Pages /Kids [4 0 R 6 0 R 8 0 R 10 0 R] /Count 4 >>", b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]
    for index, stream in enumerate(streams):
        objects.append(f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R >> >> /Contents {index * 2 + 5} 0 R >>".encode())
        objects.append(f"<< /Length {len(stream)} >>\nstream\n".encode() + stream + b"\nendstream")
    pdf, offsets = bytearray(b"%PDF-1.4\n"), []
    for index, body in enumerate(objects, 1):
        offsets.append(len(pdf))
        pdf += f"{index} 0 obj\n".encode() + body + b"\nendobj\n"
    xref = len(pdf)
    pdf += f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode() + b"".join(f"{offset:010} 00000 n \n".encode() for offset in offsets)
    pdf += f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    (root / filename).write_bytes(pdf)
elif sys.argv[2] in ("source", "cited"):
    filename = "viewer-source.rs"
    (root / filename).write_text("".join(
        f'const ROW_{row:03}: &str = "' + " ".join(f"row-{row:03}-col-{col:02}" for col in range(1, 18)) + '";\n'
        for row in range(1, 51)
    ))
else:
    filename = "viewer-preview.md"
    if sys.argv[2] not in ("read-error", "loading"):
        (root / filename).write_text("# Project report\n\nThe viewer opens this local Markdown file beside the conversation.\n\n## Next steps\n\nReview the result with the team.\n")
with sqlite3.connect(root / "hull.sqlite") as db:
    rows = db.execute("SELECT t.id, t.message_json FROM transcripts t JOIN runs r ON r.id=t.run_id JOIN seats s ON s.id=r.seat_id WHERE s.name='Builder' ORDER BY t.id").fetchall()
    for row_id, encoded in rows:
        message = json.loads(encoded)
        if message.get("role") == "assistant" and message.get("content", [{}])[0].get("type") == "text":
            target = filename + ":12-14" if sys.argv[2] == "cited" else filename
            message["content"][0]["value"]["text"] = f"[Open project report]({target})"
            db.execute("UPDATE transcripts SET message_json=? WHERE id=?", (json.dumps(message), row_id))
            break
    else:
        raise SystemExit("viewer fixture requires a Builder assistant message")
PYTHON
    fi
    # A keyless route gives the Hull chat composer its model chip and a Message box. Seat composers still read
    # "Checking providers..." because they wait on a real provider check that the offscreen app cannot finish.
    if [[ ${SCEN##*/} == ?(host-)agent-stop.scn ]]; then
      if (( ${#APP_ARGS[@]} )) || [[ -n ${HULL_VOICE_CAPTURE:-} || -n ${HULL_CAPTURE_CONFIGURED_MODEL:-} ]]; then
        echo "${SCEN##*/} requires its scratch route and does not accept app arguments or voice fixtures" >&2
        exit 2
      fi
      python3 "$HERE/agent-stop-provider.py" "$DATA" &
      CAPTURE_PROVIDER_PID=$!
      for attempt in {1..40}; do
        [[ ! -s "$DATA/provider-routes.json" ]] || break
        sleep .05
      done
      [[ -s "$DATA/provider-routes.json" ]] || { echo 'capture: agent Stop provider did not start' >&2; exit 1; }
    elif [[ ${HULL_CAPTURE_CONFIGURED_MODEL:-} == ready || ${HULL_CAPTURE_CONFIGURED_MODEL:-} == duplicate || ${HULL_CAPTURE_CONFIGURED_MODEL:-} == mixed ]]; then
      capture_mode=catalog
      if [[ $HULL_CAPTURE_CONFIGURED_MODEL == duplicate || $HULL_CAPTURE_CONFIGURED_MODEL == mixed ]]; then
        capture_mode=$HULL_CAPTURE_CONFIGURED_MODEL
      fi
      python3 "$HERE/agent-stop-provider.py" "$DATA" "$capture_mode" "${HULL_CAPTURE_MODEL_RESPONSE:-success}" &
      CAPTURE_PROVIDER_PID=$!
      for attempt in {1..40}; do
        [[ ! -s "$DATA/provider-routes.json" ]] || break
        sleep .05
      done
      [[ -s "$DATA/provider-routes.json" ]] || { echo 'capture: catalog provider did not start' >&2; exit 1; }
    elif [[ ${HULL_CAPTURE_CONFIGURED_MODEL:-} == 1 ]]; then
      printf '%s\n' '{"default_route":"capture","routes":[{"id":"capture","provider_id":"anthropic","provider":"chat_completions","preset":"lmstudio","model":"claude-haiku-4-5","effort":"medium"}]}' > "$DATA/provider-routes.json"
    elif [[ ${HULL_CAPTURE_CONFIGURED_MODEL:-} == 2 ]]; then
      printf '%s\n' '{"default_route":"capture","routes":[{"id":"capture","provider_id":"first","provider":"chat_completions","preset":"lmstudio","model":"claude-haiku-4-5"},{"id":"second","provider_id":"second","provider":"chat_completions","preset":"lmstudio","model":"gpt-5-1"}]}' > "$DATA/provider-routes.json"
    elif [[ ${HULL_CAPTURE_CONFIGURED_MODEL:-} == siwc-catalog ]]; then
      # Metadata is synthetic and names no saved session; model discovery rejects SIWC before credential lookup.
      if [[ ${HULL_CAPTURE_SIWC_SETTINGS:-} == 1 ]]; then
        printf '%s\n' '{"default_route":"capture-siwc","routes":[{"id":"capture-siwc","provider_id":"capture-siwc","provider":"openai","auth":"openai_siwc","endpoint":"https://api.openai.com/v1","model":"gpt-5-2"},{"id":"capture-siwc-51","provider_id":"capture-siwc-51","provider":"openai","auth":"openai_siwc","endpoint":"https://api.openai.com/v1","model":"gpt-5-1","credential_route":"capture-siwc"},{"id":"capture-siwc-52-mini","provider_id":"capture-siwc-52-mini","provider":"openai","auth":"openai_siwc","endpoint":"https://api.openai.com/v1","model":"gpt-5-2-mini","credential_route":"capture-siwc"}]}' > "$DATA/provider-routes.json"
      else
        printf '%s\n' '{"default_route":"capture-siwc","routes":[{"id":"capture-siwc","provider_id":"capture-siwc","provider":"openai","auth":"openai_siwc","endpoint":"https://api.openai.com/v1","model":"gpt-5-1"}]}' > "$DATA/provider-routes.json"
      fi
      printf '%s\n' '{"version":1,"profiles":{"capture-siwc":{"provider":"openai","credential_ref":"capture-missing-session"}}}' > "$DATA/provider-auth.json"
    elif [[ ${HULL_CAPTURE_CONFIGURED_MODEL:-} == discovery-error ]]; then
      # Reserve a valid loopback port without listening, so discovery gets a local connection error.
      python3 - "$DATA/discovery-port" <<'PYTHON' &
import signal, socket, sys
from pathlib import Path
with socket.socket() as reserved:
    reserved.bind(("127.0.0.1", 0))
    Path(sys.argv[1]).write_text(str(reserved.getsockname()[1]))
    signal.pause()
PYTHON
      CAPTURE_PROVIDER_PID=$!
      for attempt in {1..40}; do
        [[ ! -s "$DATA/discovery-port" ]] || break
        sleep .05
      done
      port=$(< "$DATA/discovery-port")
      [[ $port =~ ^[0-9]+$ ]] || { echo 'capture: missing reserved discovery port' >&2; exit 1; }
      printf '{"default_route":"capture","routes":[{"id":"capture","provider_id":"capture","provider":"chat_completions","preset":"lmstudio","endpoint":"http://127.0.0.1:%s/v1","model":"claude-haiku-4-5"}]}\n' "$port" > "$DATA/provider-routes.json"
    fi
    : > "$DATA/.hull-capture-scratch"
    case ${HULL_CAPTURE_VOICE_PROGRESS:-} in
      1) : > "$DATA/.hull-capture-voice-progress" ;;
      verifying|cancelling|failed) printf %s "$HULL_CAPTURE_VOICE_PROGRESS" > "$DATA/.hull-capture-voice-progress" ;;
    esac
    set -- --data-dir "$DATA" "${APP_ARGS[@]}"
  fi
  if [[ $MODE == recording ]]; then
    if (($#)); then
      echo "recording creates its own seeded scratch; app arguments are unsupported" >&2
      exit 2
    fi
    begin_capture_scratch
    DATA=$(make_scratch hull-recording.)
    HOME_DIR=$(make_scratch hull-home.)
    run_capture_seed
    : > "$DATA/.hull-capture-scratch"
    set -- --data-dir "$DATA"
    export HULL_VOICE_CAPTURE=recording
    [[ -f $SCEN ]] || SCEN="$HERE/$SCEN"
    {
      if ! grep -Eq '^[[:space:]]*cmd\+n[[:space:]]*$' "$SCEN"; then
        printf 'cmd+n\n'
      fi
      cat "$SCEN"
    } > "$DATA/recording.scn"
    SCEN="$DATA/recording.scn"
  elif [[ ${HULL_VOICE_CAPTURE:-} == recording && " $* " == *" --capture-fixture "* ]]; then
    echo "recording needs Runtime-backed data; use dev.sh recording or seed --data-dir explicitly" >&2
    exit 2
  elif [ $# -eq 0 ]; then
    begin_capture_scratch
    DATA=$(make_scratch hull-shot.)
    HOME_DIR=$(make_scratch hull-home.)
    SEED_ARGS=()
    case "${HULL_AWAY_CAPTURE:-}" in
      long) SEED_ARGS=(--away-long-fixture) ;;
      empty) SEED_ARGS=(--away-empty-fixture) ;;
      rows|updates|partial|failed|loading) SEED_ARGS=(--away-fixture) ;;
    esac
    run_capture_seed "${SEED_ARGS[@]}"
    set -- --data-dir "$DATA"
  fi
  ENV_ARGS=("HOME=$HOME_DIR")
  if [[ $MODE == shot ]]; then
    ENV_ARGS+=("HULL_CAPTURE_DATA_DIR=$DATA")
  fi
  if [[ $MODE == shot && ${HULL_CAPTURE_LEARNED_REFRESH_FAILURE:-} == 1 ]]; then
    ENV_ARGS+=("HULL_CAPTURE_LEARNED_REFRESH_FAILURE=1")
  fi
  unset HULL_CAPTURE_LEARNED_REFRESH_FAILURE
  if [[ ${HULL_CAPTURE_CONFIGURED_MODEL:-} == ready ]]; then
    ENV_ARGS+=("OPENAI_API_KEY=capture-only-dummy")
  fi
  if [[ ${HULL_CAPTURE_VIEWER:-} == loading ]]; then
    ENV_ARGS+=("HULL_CAPTURE_VIEWER=loading")
  fi
  if [[ ${HULL_CAPTURE_SIWC_SETTINGS:-} == 1 ]]; then
    ENV_ARGS+=("HULL_CAPTURE_SIWC_SETTINGS=1")
  fi
  if [[ ${HULL_CAPTURE_PROJECT_PICKER_ERROR:-} == 1 ]]; then
    [[ $MODE == shot && ${HULL_CAPTURE_EMPTY_HULL:-} == 1 ]] || {
      echo "capture: chooser error requires shot with HULL_CAPTURE_EMPTY_HULL=1" >&2
      exit 2
    }
    ENV_ARGS+=("HULL_CAPTURE_PROJECT_PICKER_ERROR=1")
  fi
  for name in HULL_CAPTURE_PROJECT_HOME_STATE HULL_CAPTURE_PROJECT_OPEN_BUSY_NOTICE HULL_CAPTURE_FAILED_IMAGE HULL_CAPTURE_FAILED_IMAGE_EDIT_SEEDED HULL_CAPTURE_FAILED_IMAGE_LONG_NAME HULL_CAPTURE_WORK_PLAN HULL_CAPTURE_ATTACHMENT_READ_ERROR HULL_AWAY_CAPTURE HULL_INBOX_CAPTURE_STALE HULL_VOICE_CAPTURE HULL_VOICE_CAPTURE_ELAPSED_SECONDS HULL_INCREASE_CONTRAST; do
    if [[ $name == HULL_AWAY_CAPTURE ]]; then
      case "${HULL_AWAY_CAPTURE:-}" in
        rows|updates|empty|none|long) continue ;;
      esac
    fi
    if [[ ${!name+x} ]]; then
      ENV_ARGS+=("$name=${!name}")
    fi
  done
  if [[ ${HULL_CAPTURE_INBOX_HISTORY_ERROR:-} == 1 ]]; then
    [[ $MODE == shot ]] || { echo 'Inbox history error requires an offscreen scratch shot' >&2; exit 2; }
    ENV_ARGS+=("HULL_CAPTURE_INBOX_HISTORY_ERROR=1")
  fi
  if [[ ${HULL_CAPTURE_INBOX_REFRESH_FAILURE:-} == 1 ]]; then
    [[ $MODE == shot ]] || { echo 'Inbox refresh failure requires an offscreen scratch shot' >&2; exit 2; }
    touch "$DATA/.hull-inbox-refresh-fail"
    ENV_ARGS+=("HULL_CAPTURE_INBOX_REFRESH_FAILURE=1")
  fi
  if [[ ${HULL_CAPTURE_STARTUP_FAILURE:-} == 1 ]]; then
    [[ $MODE == shot && ${HULL_CAPTURE_EMPTY_HULL:-} == 1 ]] || { echo 'Startup failure requires an offscreen empty Hull scratch shot' >&2; exit 2; }
    ENV_ARGS+=("HULL_CAPTURE_STARTUP_FAILURE=$HULL_CAPTURE_STARTUP_FAILURE")
  fi
  if [[ ${HULL_CAPTURE_SWITCHER_INITIAL_ERROR:-} == 1 ]]; then
    [[ $MODE == shot && ${HULL_CAPTURE_EMPTY_HULL:-} == 1 ]] || { echo 'Switcher initial error requires an offscreen empty Hull scratch shot' >&2; exit 2; }
    ENV_ARGS+=("HULL_CAPTURE_SWITCHER_INITIAL_ERROR=1")
  fi
  if [[ ${HULL_CAPTURE_INBOX_PAGE_ERROR:-} == 1 || ${HULL_CAPTURE_INBOX_PAGE_ERROR:-} == once ]]; then
    [[ $MODE == shot && ${HULL_AWAY_CAPTURE:-} == long ]] || { echo 'Inbox page error requires the long scratch fixture' >&2; exit 2; }
    ENV_ARGS+=("HULL_CAPTURE_INBOX_PAGE_ERROR=$HULL_CAPTURE_INBOX_PAGE_ERROR")
  fi
  if [[ ${HULL_CAPTURE_AWAY_PAGE_ERROR:-} == 1 || ${HULL_CAPTURE_AWAY_PAGE_ERROR:-} == once ]]; then
    [[ $MODE == shot && ${HULL_AWAY_CAPTURE:-} == long ]] || { echo 'Away page error requires the long scratch fixture' >&2; exit 2; }
    ENV_ARGS+=("HULL_CAPTURE_AWAY_PAGE_ERROR=$HULL_CAPTURE_AWAY_PAGE_ERROR")
  fi
  TMPDIR="$TMPDIR" \
    HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN="$BIN" "$HERE/capture.sh" \
    "$OUT" "$THEME" "$SIZE" "$SCEN" "${ENV_ARGS[@]}" -- "$@"
  if [[ $MODE == shot && ${SCEN##*/} == ?(host-)agent-stop.scn && ! -f "$DATA/agent-stop-request-received" ]]; then
    echo 'capture: no synthetic turn reached the loopback provider' >&2
    exit 1
  fi
  if [[ $MODE == shot && ${SCEN##*/} == model-picker-mixed-refusal.scn ]]; then
    python3 - "$DATA/catalog-requests.log" <<'PYTHON'
import collections, sys
from pathlib import Path
counts = collections.Counter(Path(sys.argv[1]).read_text().splitlines())
if counts != {"healthy": 1, "denied": 1, "temporary": 2}:
    raise SystemExit(f"unexpected catalog requests: {dict(counts)}")
PYTHON
  fi
  ls "$OUT"/*.png
  ;;
*)
  echo "usage: dev.sh build | dev.sh recording <out-dir> <scenario> [light|dark] [WxH] | dev.sh shot <out-dir> <scenario> [light|dark] [WxH] [-- APP_ARGS ...]" >&2
  exit 2
  ;;
esac
