# sherpa-onnx-sys (macOS static trim)

Vendored trim of upstream `sherpa-onnx-sys` 2.0.0 (https://github.com/k2-fsa/sherpa-onnx),
patched in through the root `Cargo.toml`. It keeps only the macOS (aarch64, x86_64) static link path.
Tauri, Android, iOS, Windows, Linux and the `shared` feature are removed.

`build.rs` downloads the prebuilt `sherpa-onnx-v2.0.0-osx-*-static-lib.tar.bz2` from the upstream
GitHub release and refuses it unless its SHA-256 matches the hashes pinned in `pinned_archive()`.
Overrides: `SHERPA_ONNX_ARCHIVE_DIR` (local archive, still verified) and `SHERPA_ONNX_LIB_DIR`
(trusted, unverified). Upgrading means new hashes there.
