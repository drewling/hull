# GOAL 13 footprint evidence

The accepted 1/5/20-seat production-host baseline and historical split-path observations are recorded in [Slice 13 progress](../../missions/hull-v1/slices/13-emergency-stabilise/PROGRESS.md) and this document's git history; the current 1/10-seat runner does not reproduce them. No absolute memory budget is set; a 20% change is an investigation trigger, not a pass/fail threshold. Same-host cross-project isolation remains unproven.

## Current desktop measurement

Build the release app, then run the single matrix command:

```sh
cargo build --locked --release -p hull-app
HULL_CAPTURE_SKIP_DOTENV=1 HULL_DISABLE_OPENAI_SIWC_KEYCHAIN=1 cargo run --locked -p hull-runtime --example footprint -- --app-bin "${CARGO_TARGET_DIR:-$HOME/.hull-target}/release/hull-app"
```

The runner launches the real `hull-app` against isolated SQLite stores seeded with 1 and 10 durable seats, five samples each. Startup is measured from launchd submission until the app opens its database. Idle RSS is sampled after ten seconds. It does not start provider work. Raw observations are written to `$JCODE_SCRATCH_DIR/hull-footprint-<timestamp>/observations.csv` (or `~/.jcode/scratch` when unset); the summary prints cohort medians and per-added-seat RSS delta. The CSV retains every sample. Results are descriptive measurements, not budget passes. Compare only like builds and hosts, and keep concurrent load and outliers visible.

## Previous release desktop-host sample (2026-11-03)

Built from the Item 8 worktree with `cargo build --locked --release -p hull-app`. Host: macOS 27.2 arm64, Rust 1.99.1. Release `hull-app` SHA-256: `fa488190301a1296ac70fa6fe666bfedfad371d8d24124ee0a498a716d9c5bc4`.

| Durable seats | Startup to SQLite open, median (range), ms | Idle RSS after 10 seconds, median (range), KiB |
|---:|---:|---:|
| 1 | 474.159 (428.282-1,466.042) | 114,480 (114,368-114,688) |
| 10 | 436.435 (431.198-596.159) | 116,880 (116,640-116,944) |

Median idle RSS increased by 2,400 KiB across nine added seats, or 266.7 KiB per added seat. The 1-seat 1,466 ms startup sample is retained in the range. Raw CSV: `~/.jcode/scratch/hull-footprint-1793697229/observations.csv`, SHA-256 `3fcb319ec01284fafafcbd157d7779ff4c51fdc4d7b4d2c7f647073beec3b051`. The run did not continuously monitor host load; results are descriptive, not a budget pass. Startup ends at SQLite open and is not the separate displayed-shell readiness check in Slice 4 progress.

## Compact runner verification (2026-11-03)

Built the release app with `cargo build --locked --release -p hull-app` on macOS 27.2 arm64 with Rust 1.99.1; app SHA-256 `48053be8f7c41b030d462415bb2eb8c6056ec6df55c57b7d3f5207a3a02a8076`. Five samples per cohort produced median startup-to-SQLite-open times of 1,724.989 ms (1 seat) and 3,055.819 ms (10 seats), median idle RSS of 114,176 and 114,464 KiB, and a 32.0 KiB per-added-seat median delta. Raw CSV has ten observations plus its header at `~/.jcode/scratch/hull-footprint-1793720139/observations.csv`, SHA-256 `c7d5f86b620481f4dedbf56eb8dc8727810ebf4a66d9967a68cadb3e544a1fb6`. Host load was not continuously monitored, so this validates the compact command, not a budget or a replacement for the earlier sample.

## Historical evidence

Slice 13 accepted a 15-sample 1/5/20 production desktop-host matrix. Its full workload, host, raw artifact hashes, and limits are recorded in the Slice 13 progress report. The older 2026-10-31 split-path runs were debug-profile measurements using separate Runtime and CLI paths. They did not establish a unified host curve, MCP pool reuse, or project/root/auth isolation, and must not be combined with the desktop-host results.

Runtime diagnostics must not log prompts, tool payloads, commands, credentials, endpoints, or auth headers.
