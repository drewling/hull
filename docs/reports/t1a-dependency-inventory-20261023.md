# T1a direct-dependency inventory

Checked 2026-10-23 against the workspace manifests and the official crates.io API. This is an inventory and update decision record, not build or compatibility evidence. T1a owns non-app direct dependencies and the shared lockfile. The app/toolkit migration is reserved for T2, so app pins are listed but intentionally not changed here.

## Current pin and latest stable

| Direct crate | Current manifest pin | Latest stable, non-yanked | Latest declared Rust version | T1a action |
|---|---:|---:|---:|---|
| apple-native-keyring-store | 1.0.2 | 1.0.2 | 1.85 | Keep |
| base64 | 0.23.1 | 0.23.1 | 1.71 | Keep |
| chrono | 0.4.45 | 0.4.45 | 1.62 | Keep |
| fs4 | 1.1.0 | 1.1.0 | 1.75 | Keep |
| futures-util | 0.3.34 | 0.3.34 | 1.71 | Keep |
| getrandom | 0.4.3 | 0.4.3 | 1.85 | Keep |
| httpdate | 1.0.3 | 1.0.3 | 1.56 | Keep |
| jiff | 0.2.38 | 0.2.38 | 1.70 | Keep exact timezone contract pin |
| jiff-tzdb | 0.1.9 | 0.1.9 | 1.70 | Keep exact bundled IANA 2026e data pin |
| jsonwebtoken | 11.1.0 | 11.1.0 | 1.88 | Keep |
| keyring-core | 1.0.1 | 1.0.1 | 1.85 | Keep |
| reqwest | 0.13.5 | 0.13.5 | 1.85 | Keep |
| rmcp | 3.6.0 | 3.7.0 | 1.88 | Update, feature set unchanged |
| rusqlite | 0.40.2 | 0.40.2 | Not declared | Keep |
| serde | 1.0.229 | 1.0.229 | 1.56 | Keep |
| serde_json | 1.0.154 | 1.0.154 | 1.71 | Keep |
| sha2 | 0.11.1 | 0.11.1 | 1.88 | Keep |
| tempfile | 3.27.0 | 3.27.0 | 1.63 | Keep |
| thiserror | 2.0.21 | 2.0.21 | 1.77 | Keep |
| tokio | 1.54.0 | 1.54.1 | 1.85 | Update, features unchanged |
| tokio-util | 0.7.20 | 0.7.20 | 1.85 | Keep |
| url | 2.5.8 | 2.5.8 | 1.63 | Keep |
| uuid | 1.26.1 | 1.29.0 | 1.89 | Update, serde/v7 features unchanged |

## App boundary

| Direct crate | Current manifest pin | Latest stable observed | Action |
|---|---:|---:|---|
| gpui | 0.2.2 | 0.2.2 | Do not update in T1a. T2 replaces it atomically with selected gpui-pre/gpui-kit. |
| objc2-app-kit | 0.3.2 | 0.3.2 | Keep in T1a; latest already. |

The root workspace already declares Rust 1.99 and rust-toolchain.toml pins 1.99.1 from F7. App and non-app crates inherit `rust-version.workspace = true`. Active validation docs state the single-toolchain policy; remaining mentions of 1.88 are historical evidence or explanatory text, not active gates. The stale pre-F7 state in `docs/architecture/toolkit-migration.md` is corrected in this change.

## Inventory method and scope

Scanned root `Cargo.toml` and every `crates/*/Cargo.toml`, including target-specific and dev-dependencies. The workspace dependencies are consumed across core, MCP, providers, runtime, and store. `apple-native-keyring-store` is macOS-targeted; `tempfile` is used by tests. The application dependencies are recorded separately because T2 owns that manifest.

Latest versions, yanked status, publication timestamps, and declared Rust versions were queried from `https://crates.io/api/v1/crates/{crate}` and the exact-version endpoint `https://crates.io/api/v1/crates/{crate}/{version}` on 2026-10-23. The latest UUID release observed was 1.29.0, published that day, so the earlier 1.28.0 inventory result was superseded before this record. The three non-app pins that lagged the latest stable version are rmcp 3.7.0, tokio 1.54.1, and uuid 1.29.0. No Jiff update is proposed because the exact Jiff/tzdb versions encode the frozen bundled-timezone behavior and are already latest stable.

## Upgrade compatibility notes

The official RMCP 3.7.0 release notes list authentication metadata support and a transport fix preserving HTTP 401/403 status for JSON-RPC error bodies. Tokio 1.54.1 reverts the 1.54.0 timer change that removed a runtime handle from timers, relevant to Hull's shared Tokio runtime bridge. These are release-note context, not proof of Hull API compatibility. The UUID 1.29.0 pin is the current latest stable, non-yanked version according to crates.io; Hull retains the existing `serde` and `v7` features. The exact workspace build and full tests remain the compatibility test for all three.

Sources: [crates.io API](https://crates.io/api/v1/crates), [RMCP 3.7.0 release](https://github.com/modelcontextprotocol/rust-sdk/releases/tag/rmcp-v3.7.0), [Tokio 1.54.1 changelog](https://docs.rs/crate/tokio/1.54.1/source/CHANGELOG.md), [UUID crate](https://crates.io/crates/uuid/1.29.0).

This source-only inventory does not establish compilation, API compatibility, license clearance of the complete resolved graph, or runtime behavior. Those are gated on the exact lockfile candidate using `docs/scripts/cargo-gate` and Rust 1.99.1.
