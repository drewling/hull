# UI capture

Native screenshots of the built app, taken any time. The app launches in the background, its window is parked off screen, keys go to the process directly, and `screencapture -l` reads the window. It does not take focus, move the owner's windows, or wait for idle time.

## Shared dev build (use this first)

One signed release build with the capture feature lives in `~/.hull-target-dev`. CI rebuilds it on every push to `dev` (`.github/workflows/dev-build.yml`). A started build always finishes, then the next one builds the latest `dev`, so a binary is always there. Do not build it by hand or build your own release binary for screenshots. To get your change into the build, merge your branch into `dev` and push.

```sh
scripts/ui-capture/dev.sh shot ~/.jcode/scratch/frames/mine scripts/ui-capture/workbench.scn dark
```

`shot` prints the binary SHA and mtime, then writes the PNGs. Default store is a fresh scratch dir. Pass `-- --data-dir <dir>` to use a seeded one.

## Owner-authorized OpenRouter proof

For the owner-authorized OpenRouter proof, prepare `provider-routes.json` in its scratch data dir, then set `HULL_CAPTURE_OPENROUTER_KEY_FROM_REPO_ENV=1` when calling `capture.sh`. Its exec wrapper reads the single simple, unquoted `OPENROUTER_API_KEY` from the repository `.env` and gives it only to the app process. This mode requires an existing absolute `--data-dir` outside the normal Hull data directory, skips the app's own dotenv loading, and always sets `HULL_DISABLE_OPENAI_SIWC_KEYCHAIN=1`.

```sh
HULL_APP_BIN="$HOME/.hull-target-dev/release/hull-app" \
HULL_CAPTURE_OPENROUTER_KEY_FROM_REPO_ENV=1 \
scripts/ui-capture/capture.sh "$JCODE_SCRATCH_DIR/shots" light 1280x800 scripts/ui-capture/workbench.scn -- --data-dir "$SCRATCH_DATA"
```

This proof-only route runs `capture.sh` directly through `env` and its exec wrapper. It does not call `launch.sh` or `launchctl`; the script's app-environment array is not launchd configuration. Ordinary app launches for captures or tests continue to follow `AGENTS.md`. The script resolves the path and rejects overlap with the default `~/Library/Application Support/Hull` store, but cannot determine whether another directory is a valuable custom store. Only pass the proof's authorized scratch directory. Never copy the key to a file, pass it in arguments, expose it through a global environment, or print it.

## Offscreen mode

`HULL_CAPTURE_OFFSCREEN=1` runs the scenario inside the app against a window that is never shown, and reads each `shot` back from the renderer. Nothing depends on window placement, Spaces, focus, Accessibility permission or an unlocked screen, so the limits below do not apply. Build the app with the capture feature first:

```sh
cargo build -p hull-app --features offscreen-capture
HULL_CAPTURE_OFFSCREEN=1 scripts/ui-capture/capture.sh target/shots/light light 1280x800 scripts/ui-capture/workbench.scn -- --data-dir "$CAPTURE_DATA"
```

For a scratch Runtime capture that must not read repository `.env` credentials, pass
`HULL_CAPTURE_SKIP_DOTENV=1` before `--`. Hull honors this only when the app has accepted a
scratch `--data-dir`; ordinary launches still load the usual development credentials.

```sh
HULL_CAPTURE_OFFSCREEN=1 scripts/ui-capture/capture.sh target/shots/scratch light 1280x800 scripts/ui-capture/workbench.scn HULL_CAPTURE_SKIP_DOTENV=1 -- --data-dir "$CAPTURE_DATA"
```

Same scenario files and tokens. Frames are 2x PNGs named after the shot. `move:x,y`, `click:x,y`, `press:x,y` and `release:x,y` take window points here (`press:` holds the button down so a shot shows the pressed state), `scroll:x,y,dx,dy` dispatches a pixel wheel delta at a window point (negative `dy` scrolls content down), and the pointer starts outside the window, so hover appears only where a scenario puts it. A binary built without the feature ignores the scenario and keeps running. `capture.sh` stops it after `HULL_CAPTURE_TIMEOUT` seconds (default 120) and exits 6. The feature only takes effect on capture runs (`--capture-fixture` or a scratch `--data-dir`) and is never part of a shipped build.

Each offscreen `shot` and `record` sample requests a repaint before reading the renderer. As a workaround for older capture builds that may return a stale frame, put `move:-1,-1` immediately before every `shot`; the pointer stays outside the window, avoiding a hover change.

Before either capture mode launches, `capture.sh` requires a valid Apple Development signature with identifier `com.hull.desktop.app`. Every capture launch also disables the OpenAI SIWC Keychain path, including scratch Runtime captures. Do not pass an override for `HULL_DISABLE_OPENAI_SIWC_KEYCHAIN`.

For **simulated New Work recording evidence**, set `HULL_VOICE_CAPTURE=recording` for an offscreen run with `--capture-fixture populated`. Set `HULL_VOICE_CAPTURE_ELAPSED_SECONDS=65` to show 1:05; it defaults to 7 seconds. The app rejects fixture mode unless `--data-dir` names an existing scratch directory outside the normal Hull data directory; `capture.sh` passes this argument through. In fixture mode, `AppShell` does not start `RuntimeHost`, and the overlay reuses the production `ComposerPill` with inert handlers. It does not read or write Store data there, or invoke provider, microphone, or transcription paths. The release `offscreen-capture` binary is a capture harness, not a shipped build. Its environment-driven simulated state and busy/send guard are compiled in, so do not use it for general app or live-voice behavior. Use the shared dev binary and put `SIMULATED` in the shot filename and PR evidence description.

```sh
SCRATCH_ROOT="${JCODE_SCRATCH_DIR:-$HOME/.jcode/scratch}"
CAPTURE_DATA=$(mktemp -d "$SCRATCH_ROOT/new-work-recording-data.XXXXXX")
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN="$HOME/.hull-target-dev/release/hull-app" \
scripts/ui-capture/capture.sh "$SCRATCH_ROOT/SIMULATED-new-work-recording" light 1280x900 scripts/ui-capture/workbench.scn HULL_VOICE_CAPTURE=recording -- --capture-fixture populated --data-dir "$CAPTURE_DATA"
```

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
```

Use `--capture-fixture` only for an intentional visual fixture. The data directory is required, must already exist, and must be scratch space outside `~/Library/Application Support/Hull`. Fixture mode starts no Runtime and writes nothing. For real Runtime capture against scratch storage, omit `--capture-fixture` and pass `--data-dir "$CAPTURE_DATA"` after `--`.

`--capture-decision UUID` is a capture-only app option that opens that Runtime-backed Inbox item directly. Keep screenshot output under `target/shots`, which is ignored by Git, and close each capture app automatically when the script finishes.

For typed review-link rows, URL confirmation, and local target activation, seed a fresh Runtime-backed project. The dev-build workflow refreshes `capture_seed` at `$HOME/.hull-target-dev/debug/examples/capture_seed`; use that shared binary instead of `cargo run`, which would build into the current worktree's default target. The seed output includes the decision UUID. Point `HULL_APP_BIN` at the verified shared dev app rather than building a per-PR app:

```sh
SCRATCH_ROOT="${JCODE_SCRATCH_DIR:-$HOME/.jcode/scratch}"
REVIEW_LINK_DATA=$(mktemp -d "$SCRATCH_ROOT/inbox-review-links.XXXXXX")
"${HULL_DEV_TARGET:-$HOME/.hull-target-dev}/debug/examples/capture_seed" --review-links-fixture "$REVIEW_LINK_DATA"
HULL_APP_BIN="$HOME/.hull-target-dev/release/hull-app" scripts/ui-capture/capture.sh "$SCRATCH_ROOT/inbox-review-links" light 1280x900 scripts/ui-capture/inbox-proposal-selected.scn -- --data-dir "$REVIEW_LINK_DATA" --capture-decision "<decision-uuid-from-seed-output>"
```

The single open decision contains an `example.com` URL, a project note, and a matching bounded artifact. The URL asks for confirmation after activation; local targets reveal in Finder only after explicit, validated activation.

For a Runtime-backed project sidebar capture with two pods, assigned and unassigned seats, and nested mission/slice rows, seed a fresh scratch directory with the dedicated fixture. The fourth seat is intentionally unassigned so the multi-pod view shows `Ungrouped` from the stored roster. The fixture also creates two missions and multiple slices for scope navigation and parent-key checks:

```sh
SCRATCH_ROOT="${JCODE_SCRATCH_DIR:-$HOME/.jcode/scratch}"
SIDEBAR_DATA="$SCRATCH_ROOT/sidebar-runtime"
mkdir -p "$SIDEBAR_DATA"
"${HULL_DEV_TARGET:-$HOME/.hull-target-dev}/debug/examples/capture_seed" --sidebar-fixture "$SIDEBAR_DATA"
cargo build --release -p hull-app --features offscreen-capture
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
"${HULL_DEV_TARGET:-$HOME/.hull-target-dev}/debug/examples/capture_seed" --revoked-lead-fixture "$LEAD_DATA"
cargo build --release -p hull-app --features offscreen-capture
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/revoked-lead-light" light 1280x900 scripts/ui-capture/workbench.scn -- --data-dir "$LEAD_DATA"
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/revoked-lead-dark" dark 1280x900 scripts/ui-capture/workbench.scn -- --data-dir "$LEAD_DATA"
```

The seed revokes the actual dedicated lead after creating the regular project and team data, so the capture exercises the same persisted Runtime state as a reopened project.

For a pathless Project Home, seed a real Runtime project with no saved root, then capture the static view in both themes using the existing offscreen renderer:

```sh
SCRATCH_ROOT="${JCODE_SCRATCH_DIR:-$HOME/.jcode/scratch}"
ROOTLESS_DATA=$(mktemp -d "$SCRATCH_ROOT/rootless-project-home.XXXXXX")
"${HULL_DEV_TARGET:-$HOME/.hull-target-dev}/debug/examples/capture_seed" --rootless-project-fixture "$ROOTLESS_DATA"
cargo build --release -p hull-app --features offscreen-capture
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/SIMULATED-rootless-project-home-light" light 1280x900 scripts/ui-capture/project-home-rootless.scn HULL_CAPTURE_NO_LEGACY_ROOTLESS_FALLBACK=1 -- --data-dir "$ROOTLESS_DATA"
HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN=/Users/light/.hull-target/release/hull-app scripts/ui-capture/capture.sh "$SCRATCH_ROOT/SIMULATED-rootless-project-home-dark" dark 1280x900 scripts/ui-capture/project-home-rootless.scn HULL_CAPTURE_NO_LEGACY_ROOTLESS_FALLBACK=1 -- --data-dir "$ROOTLESS_DATA"
```

The persisted project record has `root: None`, matching the mounted pathless recovery case. The offscreen-only environment switch disables RuntimeHost's normal current-directory fallback for this capture, so the frame renders the missing-root notice instead of the legacy-folder notice. It is honored only by an offscreen-capture build with `HULL_OFFSCREEN_SCENARIO` set. Label these frames `SIMULATED` and `offscreen`. They prove the rendered state only, not retry, project switching, keyboard focus, or an end-to-end recovery flow.

Limits:

- The screen must be unlocked, because macOS does not composite window buffers while locked.
- The owner must not be in a full-screen app. A new window then opens on another Space, where Accessibility exposes no window and posted keys are not delivered. `capture.sh` exits 5 ("no accessible window"). Retry when the owner is back on a desktop Space. It never switches Spaces itself.
- The terminal running it needs Accessibility permission. `park` uses the Accessibility API directly, not System Events.
- Posted keys can be dropped silently, which was seen while a Space transition was settling. The run exits 0 but every frame is identical. A scenario that should change the screen and produces identical frames proves nothing. Compare the frames before grading (`cmp a.png b.png`) and rerun.
- Off-screen captures cannot cover hover states. Use `HULL_CAPTURE_ORIGIN` to keep the target window visible and scenario `move:x,y` steps to generate pointer events.

`keys.swift`, `wid.swift` and `park.swift` are compiled into `$HOME/.hull-target-dev/ui-capture/` on first use, outside Documents so macOS does not prompt for Documents-folder access. Set `HULL_CAPTURE_TOOLS` to override this location.

Boards for a PR grade: `scripts/ui-capture/board.sh <out.png> 20% ring,palette,picked <run1-dir> <run2-dir>` puts each run on its own row with the frames labeled.

## Seeded states for screen walks

Seed a fresh scratch directory, then launch or capture with `--data-dir`:

- Populated Away briefing: `cargo run -p hull-runtime --example capture_seed -- --away-fixture <dir>`, then press F1 in the capture scenario. The seed starts Away, opens the questions, then returns, so the briefing lists them as "Waiting for a response".
- Seat view with transcript and Project home with seats: the default seed (no flag) creates four seats, task titles, and a committed transcript with a todo plan on Builder, plus open questions.
