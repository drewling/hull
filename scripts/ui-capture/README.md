# UI capture

Use the shared dev app for screenshots. Do not build a separate app for a capture.

```sh
scripts/ui-capture/dev.sh shot ~/.jcode/scratch/frames/mine scripts/ui-capture/workbench.scn dark
```

`shot` prints the app binary SHA and build time, then writes PNGs to the output directory. With no app arguments it seeds a fresh scratch data directory through the shared Runtime example. `workbench.scn` is the standard offscreen scenario. For a Runtime-backed state, seed a fresh scratch directory with the shared `capture_seed` executable, then pass it after `--`:

```sh
SCRATCH_ROOT="${JCODE_SCRATCH_DIR:-$HOME/.jcode/scratch}"
DATA=$(mktemp -d "$SCRATCH_ROOT/hull-seed.XXXXXX")
"${HULL_DEV_TARGET:-$HOME/.hull-target-dev}/debug/examples/capture_seed" "$DATA"
scripts/ui-capture/dev.sh shot "$SCRATCH_ROOT/frames/seeded" scripts/ui-capture/workbench.scn dark 1280x800 -- --data-dir "$DATA"
```

Capture scripts use Runtime-backed scratch data instead of static seat snapshots. To capture an empty install, pass an empty scratch directory explicitly with `-- --data-dir PATH`. Seed scratch data, never the normal Hull data directory.
For a simulated recording in the real New Work composer, use `dev.sh recording <out-dir> <scenario> [light|dark] [WxH]`. It creates and seeds its own scratch directory and opens New Work before playing the scenario. App arguments are rejected. Voice previews never open the microphone. Loading/error previews are initialized once on connected view state; Retry uses the normal Runtime path. Use a seeded failing provider route for Update now error captures.

The busy project-folder notice can be captured deterministically with the real shell notice component:

```sh
HULL_CAPTURE_PROJECT_OPEN_BUSY_NOTICE=1 scripts/ui-capture/dev.sh shot "$HOME/.jcode/scratch/frames/project-open-busy" scripts/ui-capture/project-open-busy-notice.scn dark
```

`dev.sh shot` invokes the offscreen renderer, which does not open or move a native window and does not need Accessibility permission. `capture.sh` is its internal worker; use `dev.sh shot` rather than launching the worker directly.

When changing offscreen-capture Rust code or fixtures, compile with `cargo check -p hull-app --features offscreen-capture`; the default app check does not include that code.
