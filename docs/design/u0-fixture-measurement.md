# U0 fixture measurement harness

This is a local calibration aid for the current fixture-backed shell. It is not U0/U7 acceptance evidence and does not replace the production Runtime, the 100-seat/10,000-variable-height-block workload, or paired runtime-only RSS measurement. No performance result is claimed by this document.

## Scope and interpretation

Launch with `--capture-fixture populated --seat-count 1000 --data-dir <existing-scratch-dir>` to create a deterministic 1,000-seat roster without starting Runtime or writing data. Keep the same release candidate, host, display settings, window size, power/thermal state, and fixture count across comparisons. Record the commit, macOS version, machine/RAM, display refresh/scale, Rust version, and exact commands with each run. Never use Application Support/Hull as the data directory.

`docs/scripts/measure-u0-fixtures.sh` provides three small helpers:

```sh
cargo build --release -p hull-app
./docs/scripts/measure-u0-fixtures.sh launch
# The helper prints its PID. Press Return when the populated, usable shell is visible.
./docs/scripts/measure-u0-fixtures.sh rss <pid> 60
./docs/scripts/measure-u0-fixtures.sh scroll <pid> 60
```

Set `HULL_APP_BIN` to use another executable and `HULL_MEASURE_DIR` to store artifacts elsewhere. By default, CSV/log/trace outputs go under `target/u0-measurements/` and are not committed.

- **Launch:** starts a new process with the populated 1,000-seat fixture and records monotonic time from immediately before process creation to an operator keypress after the shell is visible and usable. The marker is rejected if it arrives less than 100 ms after spawn. `kill -0` only confirms that a PID appears live at the check; it does not prove the process has initialized or that the shell is ready. The operator-calibrated marker is a coarse launch-to-useful-shell proxy, not a readiness signal or first-presented-frame timestamp. Human reaction time and process-creation overhead are included. Repeat with the app fully exited between trials, preserve every observation, and label this marker's uncertainty. Do not call it process-cold storage or native presentation evidence.
- **Idle RSS:** samples the selected process's `ps` RSS in KiB once per second. Let the window settle before sampling and preserve the CSV. This is total process RSS, not UI-incremental RSS, a peak high-water mark, or a comparable runtime-only delta. Do not compare it directly with ADR 0007's paired-runtime budget.
- **Roster scrolling:** attaches Instruments' `Metal System Trace` template for the requested duration. During the capture, scroll through the full roster in alternating directions at a steady pace. Analyze and retain the `.trace` in Instruments, reporting observed frame/hitch distributions and capture resolution. The helper does not synthesize input and does not report average FPS as frame-time evidence. This roster-only trace is a fixture calibration, not the full runtime/transcript acceptance workload.

The shell currently uses a fixed-height `uniform_list` for this roster. The harness intentionally does not add a benchmark dependency, test event loop, runtime stream, or shell-to-Runtime connection. A screenshot, first Render callback, process RSS alone, or average FPS is not sufficient to pass the performance targets. Follow [ADR 0007](../adr/0007-ui-performance-budgets.md) and the [slice 04 measurement protocol](../../missions/hull-v1/slices/04-ui-and-seat-view/PLAN.md#measurement-protocol-and-budget-decision) for accepted budgets, production workload, native presentation evidence, sample counts, and limits. Keep any unavailable metric explicitly unavailable rather than inferring a pass.
