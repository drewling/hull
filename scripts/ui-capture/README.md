# UI capture

`dev.sh shot` runs a checked-in scenario against a signed, offscreen app build and writes PNGs. It always creates fresh scratch data and a fresh HOME, so a capture cannot read or change normal Hull data.

```sh
capture_root="$(mktemp -d)"
scripts/ui-capture/dev.sh shot "$capture_root/workbench" scripts/ui-capture/workbench.scn dark 1280x1000
```

For the shared build of `main`, use the command above. For a branch, build and sign its own target first:

```sh
capture_root="$(mktemp -d)"
HULL_DEV_TARGET="$capture_root/target" scripts/ui-capture/dev.sh build
HULL_DEV_TARGET="$capture_root/target" scripts/ui-capture/dev.sh shot "$capture_root/workbench" scripts/ui-capture/workbench.scn dark 1280x1000
```

`recording` opens the New Work composer and plays a scenario with the same isolation:

```sh
capture_root="$(mktemp -d)"
scripts/ui-capture/dev.sh recording "$capture_root/voice" scripts/ui-capture/voice-recording-escape.scn dark 760x800
```

The runner prints the app revision and build time before every capture. Inspect each PNG before using it in documentation or a release. The capture build uses a solid sidebar and can render native glass black. For images that include the composer or glass controls, capture the window of a signed build compiled without the `offscreen-capture` feature. `capture.sh` is an internal worker. Do not run it directly or pass `--data-dir` to `shot`.

## Scenarios and fixtures

Scenario files are executable, checked-in UI specifications. Use the scenario that describes the state you need, then set only the fixture values `dev.sh` accepts. Fixture data is synthetic and stays inside the new scratch store.

Common examples:

```sh
capture_root="$(mktemp -d)"
HULL_CAPTURE_EMPTY_HULL=1 scripts/ui-capture/dev.sh shot "$capture_root/empty" scripts/ui-capture/empty-hull.scn light 1280x800
HULL_CAPTURE_WORK_PLAN=working scripts/ui-capture/dev.sh shot "$capture_root/work-plan" scripts/ui-capture/work-plan.scn dark 1280x1000
HULL_CAPTURE_CONFIGURED_MODEL=ready scripts/ui-capture/dev.sh shot "$capture_root/composer" scripts/ui-capture/composer-ready-draft.scn dark 1280x800
```

Use `hover:x,y`, `click:x,y`, `scroll <dx> <dy>`, `down:x,y`, and `up:x,y` in scenarios for pointer input. `click-button <accessible name>`, `wait-for-button`, `wait-for-visible`, `wait-for-focused-button`, and `wait-for-input-value` make a scenario wait for the expected UI before a `shot <name>`. Coordinates are logical window points.

When changing capture code or fixtures, run:

```sh
cargo check -p hull-app --features offscreen-capture
```
