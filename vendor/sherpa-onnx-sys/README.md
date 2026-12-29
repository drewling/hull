# sherpa-onnx-sys (static trim)

Vendored trim of upstream `sherpa-onnx-sys` 2.0.4 (https://github.com/k2-fsa/sherpa-onnx),
patched in through the root `Cargo.toml`. It supports static linking on macOS (aarch64, x86_64)
and x86_64 Windows (MSVC). The default Windows archive uses the dynamic MSVC C runtime. Builds
with Rust's `crt-static` target feature select the matching pinned MT archive instead.

`build.rs` downloads the target's prebuilt libraries from the upstream GitHub release and checks
the archive against the SHA-256 pinned in `pinned_archive()`. For offline builds, set
`SHERPA_ONNX_ARCHIVE_DIR` to a folder containing that archive. The same SHA-256 check applies.
`SHERPA_ONNX_LIB_DIR` can point to a trusted build of the libraries and bypasses archive verification.
