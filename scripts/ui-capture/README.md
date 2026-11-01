# UI capture

Native screenshots of the built app, taken any time. The app launches in the background, its window is parked off screen, keys go to the process directly, and `screencapture -l` reads the window. It does not take focus, move the owner's windows, or wait for idle time.

## Offscreen mode (preferred)

`HULL_CAPTURE_OFFSCREEN=1` runs the scenario inside the app against a window that is never shown, and reads each `shot` back from the renderer. Nothing depends on window placement, Spaces, focus, Accessibility permission or an unlocked screen, so the limits below do not apply. Build the app with the capture feature first:

```sh
cargo build -p hull-app --features offscreen-capture
HULL_CAPTURE_OFFSCREEN=1 scripts/ui-capture/capture.sh target/shots/light light 1280x800 scripts/ui-capture/workbench.scn -- --data-dir "$CAPTURE_DATA"
```

Same scenario files and tokens. Frames are 2x PNGs named after the shot. `move:x,y`, `click:x,y`, `press:x,y` and `release:x,y` take window points here (`press:` holds the button down so a shot shows the pressed state), `scroll:x,y,dx,dy` dispatches a pixel wheel delta at a window point (negative `dy` scrolls content down), and the pointer starts outside the window, so hover appears only where a scenario puts it. A binary built without the feature ignores the scenario and keeps running. `capture.sh` stops it after `HULL_CAPTURE_TIMEOUT` seconds (default 120) and exits 6. The feature only takes effect on capture runs (`--capture-fixture` or a scratch `--data-dir`) and is never part of a shipped build.

For **simulated Loader visual evidence**, use a scratch Runtime project/seat and set `HULL_CAPTURE_LOADER_ACTIVITY=working|tool|working-then-finished` during an offscreen run, then select the seat. The fixture feeds synthetic activity into the production TranscriptView consumer and renders the production WaitingMark beside an in-memory user message. It does not submit work, write a transcript artifact, invoke a provider or run a tool. `working-then-finished` clears the activity after three seconds through the same consumer. `HULL_CAPTURE_LOADER_REDUCED_MOTION=1` makes the fixture use the production static reduced-motion mark without changing the system preference. Both switches are effective only in the offscreen-capture build with a configured offscreen scenario and isolated launch. Use `SIMULATED` in shot filenames and PR evidence descriptions, not product UI text. These frames prove visual fit only, not actual Runtime dispatch, native interaction, or real-provider acceptance.

The offscreen-only `record NAME` step samples the renderer for five seconds, capped at 30 frames per second, and writes PNG frames plus `NAME/frames.ffconcat` with measured frame durations. Encode that manifest for a sampled-motion clip. This can show animation progression and slot stability, but is not a native interaction recording or proof of continuous real-time smoothness.

## Window mode

For pointer-hover evidence, set `HULL_CAPTURE_ORIGIN=x,y` before `capture.sh` to keep that run's window visible at the requested screen-point origin. Add `move:x,y` steps to its scenario, using screen-point coordinates. The helper still captures only the Hull window with `screencapture -l`. Omitting the variable keeps the default off-screen behavior.

```sh
cargo build -p hull-app
CAPTURE_DATA="$JCODE_SCRATCH_DIR/ui-capture-data"
mkdir -p "$CAPTURE_DATA"
scripts/ui-capture/capture.sh target/shots/light light 1280x800 scripts/ui-capture/workbench.scn -- --capture-fixture populated --data-dir "$CAPTURE_DATA"
scripts/ui-capture/capture.sh target/shots/dark dark 1280x800 scripts/ui-capture/workbench.scn -- --capture-fixture populated --data-dir "$CAPTURE_DATA"
scripts/ui-capture/capture.sh target/shots/rail light 760x480 scripts/ui-capture/workbench.scn -- --capture-fixture populated --data-dir "$CAPTURE_DATA"
scripts/ui-capture/capture.sh target/shots/noproj light 1280x800 scripts/ui-capture/states.scn -- --capture-fixture no-project --data-dir "$CAPTURE_DATA"
scripts/ui-capture/capture.sh target/shots/usage-80 light 1280x800 scripts/ui-capture/workbench.scn -- --capture-fixture populated --capture-usage-fixture 80 --data-dir "$CAPTURE_DATA"
scripts/ui-capture/capture.sh target/shots/usage-95 dark 1280x800 scripts/ui-capture/workbench.scn -- --capture-fixture populated --capture-usage-fixture 95 --data-dir "$CAPTURE_DATA"
```

Use `--capture-fixture` only for an intentional visual fixture. The data directory is required, must already exist, and must be scratch space outside `~/Library/Application Support/Hull`. Fixture mode starts no Runtime and writes nothing. For real Runtime capture against scratch storage, omit `--capture-fixture` and pass `--data-dir "$CAPTURE_DATA"` after `--`.

`--capture-usage-fixture 80|95` is capture-only and requires `--capture-fixture`. It renders a clearly named `Fixture` provider at the warning or error threshold to verify the ring treatment. These illustrative values are not Runtime data, are never enabled in ordinary launches, and are not stored in the app's data directory.

For a Runtime-backed Recently done capture, seed a fresh scratch project with accepted work and capture the page in both themes plus a narrow scroll pass. The fixture creates six accepted items so the bounded section honestly displays `Latest 5`; its outcomes are authored descriptions, not generated result text:

```sh
SCRATCH_ROOT="${JCODE_SCRATCH_DIR:-$HOME/.jcode/scratch}"
mkdir -p "$SCRATCH_ROOT"
RECENTLY_DONE_DATA=$(mktemp -d "$SCRATCH_ROOT/project-home-recently-done.XXXXXX")
scripts/cargo-gate cargo run -p hull-runtime --example capture_seed -- --recently-done-fixture "$RECENTLY_DONE_DATA"
CARGO_BUILD_RUSTC_WRAPPER= scripts/cargo-gate cargo build --release -p hull-app --features offscreen-capture
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/recently-done-light" light 1280x900 scripts/ui-capture/recently-done.scn -- --data-dir "$RECENTLY_DONE_DATA"
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/recently-done-dark" dark 1280x900 scripts/ui-capture/recently-done.scn -- --data-dir "$RECENTLY_DONE_DATA"
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/recently-done-narrow" light 760x480 scripts/ui-capture/recently-done.scn -- --data-dir "$RECENTLY_DONE_DATA"
```

Use the top and scrolled frames to show both normal page context and the complete accepted-work list. Seed into an empty scratch directory only.

For a real Runtime proposal-review capture, seed an isolated scratch database with the labelled deterministic fake provider, then launch the app against that directory. The proposal rows are real Store-admitted decisions, not UI mocks. `--single-option-proposal-fixture` makes the long rollout question contain one choice for narrow-layout proof:

```sh
mkdir -p "$JCODE_SCRATCH_DIR/inbox-proposal"
cargo run -p hull-runtime --example capture_seed -- --proposal-fixture "$JCODE_SCRATCH_DIR/inbox-proposal"
# For one-option choice-row captures, use a separate empty directory:
mkdir -p "$JCODE_SCRATCH_DIR/inbox-single-option"
cargo run -p hull-runtime --example capture_seed -- --single-option-proposal-fixture "$JCODE_SCRATCH_DIR/inbox-single-option"
cargo build -p hull-app
scripts/ui-capture/capture.sh target/shots/proposal-current light 1280x900 scripts/ui-capture/inbox-proposal-selected.scn -- --data-dir "$JCODE_SCRATCH_DIR/inbox-proposal" --capture-decision <decision-uuid>
# For an accepted or rejected result that belongs in the Answered tab:
scripts/ui-capture/capture.sh target/shots/proposal-accepted light 1280x900 scripts/ui-capture/inbox-proposal-selected.scn -- --data-dir "$JCODE_SCRATCH_DIR/inbox-proposal" --capture-decision <decision-uuid> --capture-answered
```

`--capture-decision UUID` is a capture-only app option that opens that Runtime-backed Inbox item directly. The fixture uses an in-process fake provider and never accesses credentials. Keep screenshot output under `target/shots`, which is ignored by Git, and close each capture app automatically when the script finishes.

For typed review-link rows and bounded in-app previews, seed a fresh Runtime-backed project. The seed output includes the decision UUID. Point `HULL_APP_BIN` at the verified shared dev app rather than building a per-PR app:

```sh
SCRATCH_ROOT="${JCODE_SCRATCH_DIR:-$HOME/.jcode/scratch}"
REVIEW_LINK_DATA=$(mktemp -d "$SCRATCH_ROOT/inbox-review-links.XXXXXX")
scripts/cargo-gate cargo run -p hull-runtime --example capture_seed -- --review-links-fixture "$REVIEW_LINK_DATA"
REVIEW_CAPTURE_OUT="$SCRATCH_ROOT/inbox-review-links.$$.frames"
REVIEW_CAPTURE_LABEL="hull.cap.review-links.$$"
REVIEW_CAPTURE_LOG="$SCRATCH_ROOT/inbox-review-links.$$.log"
REVIEW_CAPTURE_STATUS="$SCRATCH_ROOT/inbox-review-links.$$.status"
launchctl submit -l "$REVIEW_CAPTURE_LABEL" -- /bin/bash -c '
  export HOME="$1"
  export PATH=/usr/bin:/bin:/usr/sbin:/sbin
  export HULL_CAPTURE_OFFSCREEN=1
  export HULL_APP_BIN="$HOME/.hull-target-dev/release/hull-app"
  status=0
  "$2" "$3" light 1280x900 "$4" -- --data-dir "$5" --capture-decision "$6" >"$7" 2>&1 || status=$?
  printf "%s\n" "$status" >"$8"
  exit "$status"
' hull-capture "$HOME" "$PWD/scripts/ui-capture/capture.sh" \
  "$REVIEW_CAPTURE_OUT" \
  "$PWD/scripts/ui-capture/inbox-proposal-selected.scn" \
  "$REVIEW_LINK_DATA" "<decision-uuid-from-seed-output>" "$REVIEW_CAPTURE_LOG" "$REVIEW_CAPTURE_STATUS"
# Wait for the launchd worker to finish, then inspect its log and PNGs.
deadline=$((SECONDS + 600))
while [[ ! -f "$REVIEW_CAPTURE_STATUS" ]]; do
  if (( SECONDS >= deadline )); then
    launchctl remove "$REVIEW_CAPTURE_LABEL" >/dev/null 2>&1 || true
    printf 'Capture timed out. Inspect %s\n' "$REVIEW_CAPTURE_LOG" >&2
    exit 1
  fi
  sleep 1
done
launchctl remove "$REVIEW_CAPTURE_LABEL" >/dev/null 2>&1 || true
if [[ $(<"$REVIEW_CAPTURE_STATUS") != 0 ]]; then cat "$REVIEW_CAPTURE_LOG"; exit 1; fi
printf 'Frames: %s\nLog: %s\n' "$REVIEW_CAPTURE_OUT" "$REVIEW_CAPTURE_LOG"
```

The single open decision contains an `example.com` URL, a project note, and a matching bounded artifact. The URL is inert until explicitly activated; local targets are previewed in the app.

For a Runtime-backed project sidebar capture with two pods, assigned and unassigned seats, and nested mission/slice rows, seed a fresh scratch directory with the dedicated fixture. The fourth seat is intentionally unassigned so the multi-pod view shows `Ungrouped` from the stored roster. The fixture also creates two missions and multiple slices for scope navigation and parent-key checks:

```sh
SCRATCH_ROOT="${JCODE_SCRATCH_DIR:-$HOME/.jcode/scratch}"
SIDEBAR_DATA="$SCRATCH_ROOT/sidebar-runtime"
mkdir -p "$SIDEBAR_DATA"
scripts/cargo-gate cargo run -p hull-runtime --example capture_seed -- --sidebar-fixture "$SIDEBAR_DATA"
CARGO_BUILD_RUSTC_WRAPPER= scripts/cargo-gate cargo build --release -p hull-app --features offscreen-capture
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/sidebar-light" light 1280x900 scripts/ui-capture/workbench.scn -- --data-dir "$SIDEBAR_DATA"
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/sidebar-dark" dark 1280x900 scripts/ui-capture/workbench.scn -- --data-dir "$SIDEBAR_DATA"
# This scenario clicks the second slice, re-focuses its sidebar row after the scope transition, presses Left to focus its parent mission, then Enter.
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/sidebar-tree" light 1280x900 scripts/ui-capture/sidebar-tree-parent.scn -- --data-dir "$SIDEBAR_DATA"
```

The base frame shows the actual multi-pod roster, mission tree, and Runtime-backed Project Home sections available from the fixture. Active work is shown only when the Runtime has persisted task/scope evidence; unavailable sources remain explicit. The keyboard scenario restores row focus after opening the slice scope before testing Left-to-parent and Enter. Never present project-wide rows as scope-specific. Use a fresh scratch directory for each seed.

For the revoked default-lead recovery state, seed a separate scratch project with the real Runtime lifecycle API, then capture its Project Home in both themes:

```sh
SCRATCH_ROOT="${JCODE_SCRATCH_DIR:-$HOME/.jcode/scratch}"
LEAD_DATA="$SCRATCH_ROOT/revoked-lead-runtime"
mkdir -p "$LEAD_DATA"
scripts/cargo-gate cargo run -p hull-runtime --example capture_seed -- --revoked-lead-fixture "$LEAD_DATA"
CARGO_BUILD_RUSTC_WRAPPER= scripts/cargo-gate cargo build --release -p hull-app --features offscreen-capture
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/revoked-lead-light" light 1280x900 scripts/ui-capture/workbench.scn -- --data-dir "$LEAD_DATA"
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/revoked-lead-dark" dark 1280x900 scripts/ui-capture/workbench.scn -- --data-dir "$LEAD_DATA"
```

The seed revokes the actual dedicated lead after creating the regular project and team data, so the capture exercises the same persisted Runtime state as a reopened project.

For a pathless Project Home, seed a real Runtime project with no saved root, then capture the static view in both themes using the existing offscreen renderer:

```sh
SCRATCH_ROOT="${JCODE_SCRATCH_DIR:-$HOME/.jcode/scratch}"
ROOTLESS_DATA=$(mktemp -d "$SCRATCH_ROOT/rootless-project-home.XXXXXX")
scripts/cargo-gate cargo run -p hull-runtime --example capture_seed -- --rootless-project-fixture "$ROOTLESS_DATA"
CARGO_BUILD_RUSTC_WRAPPER= scripts/cargo-gate cargo build --release -p hull-app --features offscreen-capture
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/SIMULATED-rootless-project-home-light" light 1280x900 scripts/ui-capture/project-home-rootless.scn HULL_CAPTURE_NO_LEGACY_ROOTLESS_FALLBACK=1 -- --data-dir "$ROOTLESS_DATA"
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/SIMULATED-rootless-project-home-dark" dark 1280x900 scripts/ui-capture/project-home-rootless.scn HULL_CAPTURE_NO_LEGACY_ROOTLESS_FALLBACK=1 -- --data-dir "$ROOTLESS_DATA"
```

The persisted project record has `root: None`, matching the mounted pathless recovery case. The offscreen-only environment switch disables RuntimeHost's normal current-directory fallback for this capture, so the frame renders the missing-root notice instead of the legacy-folder notice. It is honored only by an offscreen-capture build with `HULL_OFFSCREEN_SCENARIO` set. Label these frames `SIMULATED` and `offscreen`. They prove the rendered state only, not retry, project switching, keyboard focus, or an end-to-end recovery flow.

For a seat Undo capture, seed disposable projects with completed Runtime mutation snapshots. The conflict fixture leaves one long path changed after the recorded seat write, so a real undo restores the clean file and reports that path without overwriting it:

```sh
SCRATCH_ROOT="${JCODE_SCRATCH_DIR:-$HOME/.jcode/scratch}"
mkdir -p "$SCRATCH_ROOT"
UNDO_SUCCESS=$(mktemp -d "$SCRATCH_ROOT/undo-success.XXXXXX")
UNDO_SUCCESS_DARK=$(mktemp -d "$SCRATCH_ROOT/undo-success-dark.XXXXXX")
UNDO_CONFLICT=$(mktemp -d "$SCRATCH_ROOT/undo-conflict.XXXXXX")
UNDO_CONFLICT_LIGHT=$(mktemp -d "$SCRATCH_ROOT/undo-conflict-light.XXXXXX")
UNDO_RUNNING=$(mktemp -d "$SCRATCH_ROOT/undo-running.XXXXXX")
scripts/cargo-gate cargo run -p hull-runtime --example capture_seed -- --undo-success-fixture "$UNDO_SUCCESS"
scripts/cargo-gate cargo run -p hull-runtime --example capture_seed -- --undo-success-fixture "$UNDO_SUCCESS_DARK"
scripts/cargo-gate cargo run -p hull-runtime --example capture_seed -- --undo-conflict-fixture "$UNDO_CONFLICT"
scripts/cargo-gate cargo run -p hull-runtime --example capture_seed -- --undo-conflict-fixture "$UNDO_CONFLICT_LIGHT"
scripts/cargo-gate cargo run -p hull-runtime --example capture_seed -- "$UNDO_RUNNING"
CARGO_BUILD_RUSTC_WRAPPER= scripts/cargo-gate cargo build --release -p hull-app
HULL_CAPTURE_ORIGIN=40,80 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/undo-shot-light" light 1280x900 scripts/ui-capture/undo.scn -- --data-dir "$UNDO_SUCCESS"
HULL_CAPTURE_ORIGIN=40,80 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/undo-shot-dark" dark 1280x900 scripts/ui-capture/undo.scn -- --data-dir "$UNDO_SUCCESS_DARK"
HULL_CAPTURE_ORIGIN=40,80 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/undo-shot-conflict-light" light 1280x900 scripts/ui-capture/undo-result.scn -- --data-dir "$UNDO_CONFLICT_LIGHT"
HULL_CAPTURE_ORIGIN=40,80 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/undo-shot-conflict-dark" dark 1280x900 scripts/ui-capture/undo-result.scn -- --data-dir "$UNDO_CONFLICT"
HULL_CAPTURE_ORIGIN=40,80 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/undo-running-light" light 1280x900 scripts/ui-capture/undo-running.scn -- --data-dir "$UNDO_RUNNING"
HULL_CAPTURE_ORIGIN=40,80 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/undo-running-dark" dark 1280x900 scripts/ui-capture/undo-running.scn -- --data-dir "$UNDO_RUNNING"
```

The `undo.scn` flow selects a seat, captures the available action in the seat header overflow, then invokes it from the keyboard palette and captures the confirmation. Use `undo-result.scn` with the conflict fixture for the per-path result, and `undo-running.scn` with a real active-run fixture to verify the idle-only menu action is disabled while the transcript remains read-only. Use a fresh fixture directory for each run because confirming Undo changes its Store data. The capture seed writes only to its requested scratch directory and uses the normal Store snapshot APIs. Never point it at the user's Hull data directory.

Limits:

- The screen must be unlocked, because macOS does not composite window buffers while locked.
- The owner must not be in a full-screen app. A new window then opens on another Space, where Accessibility exposes no window and posted keys are not delivered. `capture.sh` exits 5 ("no accessible window"). Retry when the owner is back on a desktop Space. It never switches Spaces itself.
- The terminal running it needs Accessibility permission. `park` uses the Accessibility API directly, not System Events.
- Posted keys can be dropped silently, which was seen while a Space transition was settling. The run exits 0 but every frame is identical. A scenario that should change the screen and produces identical frames proves nothing. Compare the frames before grading (`cmp a.png b.png`) and rerun.
- Off-screen captures cannot cover hover states. Use `HULL_CAPTURE_ORIGIN` to keep the target window visible and scenario `move:x,y` steps to generate pointer events.

`keys.swift`, `wid.swift` and `park.swift` are compiled into `target/ui-capture/` on first use.

Boards for a PR grade: `scripts/ui-capture/board.sh <out.png> 20% ring,palette,picked <run1-dir> <run2-dir>` puts each run on its own row with the frames labeled.
