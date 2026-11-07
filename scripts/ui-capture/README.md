# UI capture

Use the shared dev app for screenshots. Do not build a separate app for a capture.

```sh
scripts/ui-capture/dev.sh shot ~/.jcode/scratch/frames/mine scripts/ui-capture/workbench.scn dark
```

`shot` prints the app binary SHA and build time, then writes PNGs to the output directory. With no app arguments it creates a fresh scratch data directory. `workbench.scn` is the standard offscreen scenario. For a Runtime-backed state, seed a fresh scratch directory with the shared `capture_seed` executable, then pass it after `--`:

```sh
SCRATCH_ROOT="${JCODE_SCRATCH_DIR:-$HOME/.jcode/scratch}"
DATA=$(mktemp -d "$SCRATCH_ROOT/hull-seed.XXXXXX")
"${HULL_DEV_TARGET:-$HOME/.hull-target-dev}/debug/examples/capture_seed" "$DATA"
scripts/ui-capture/dev.sh shot "$SCRATCH_ROOT/frames/seeded" scripts/ui-capture/workbench.scn dark 1280x800 -- --data-dir "$DATA"
```

Use only the fixture flags required by the screen being reviewed, and keep their seed and scenario support in place for active UI work. Seed scratch data, never the normal Hull data directory.

`dev.sh shot` invokes the offscreen renderer, which does not open or move a native window and does not need Accessibility permission. `capture.sh` is its internal worker; use `dev.sh shot` rather than launching the worker directly.

For the capture-only Runtime-backed Seat View Unknown state, seed an isolated scratch directory as above, then add `--capture-fixture unknown-run` to the app arguments after `--data-dir "$DATA"`. This loads the real Runtime snapshot and overrides only the selected seat's run projection in memory. Capture it with the existing `workbench.scn` route; Stale fixtures remain unchanged.

When changing offscreen-capture Rust code or fixtures, compile with `cargo check -p hull-app --features offscreen-capture`; the default app check does not include that code.
