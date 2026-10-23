# gpui-kit 0.8.0 dependency identity, from published manifests (2026-10-23)

Method: published `.crate` manifests read from static.crates.io. No build. Versions are exact pins as published.

## gpui identity (the key risk)
- gpui-kit 0.8.0 depends on `gpui` as `=0.3.9` with `package = "gpui-pre"`. The crate name seen in code is `gpui`, the source package is `gpui-pre`.
- gpui-base, gpui-component and gpui-kit-assets depend on the same `gpui` = `=0.3.9` (`gpui-pre`). They all resolve to one gpui-pre 0.3.9.
- gpui_macros is `=0.3.9` with `package = "gpui-pre-macros"` in gpui-kit, gpui-base and gpui-component.
- Dev-dependencies repeat `gpui-pre` 0.3.9 and `gpui-fast` 0.1.10.

## Second GPUI universe (opt-in)
- `gpui-fast` 0.1.10 is a separate crate. Its library target is named `gpui` (lib name `gpui`, src/gpui.rs) and depends on `gpui-fast-macros` `^0.1.10`.
- gpui-kit's `gpui-fast` feature switches on `dep:gpui-fast`, `dep:gpui-fast-platform`, `dep:gpui-fast-web` and the gpui-fast flags on gpui-base, gpui-component and gpui-kit-assets.
- Result: with the `gpui-fast` feature on, two crates named `gpui` (lib target) can enter the graph: gpui-pre 0.3.9 and gpui-fast 0.1.10. This is the duplicate type universe risk. Keep the feature off unless the architect accepts two GPUI type sets.
- The `gpui-fast` feature also pulls `gpui-fast-platform` and `gpui-fast-web`. Their manifests were not read here.

## Default feature set of gpui-kit 0.8.0
- default = `component`, `assets`. Both use gpui-pre 0.3.9. `gpui-fast` is not in default. So the default build uses one gpui identity.
- `component` pulls gpui-component 0.8.0, which pulls gpui-base 0.8.0 and gpui-kit-assets 0.8.0.

## Compatibility with gpui-pre 0.3.9
- The pin is exact (`=0.3.9`) and the same across all gpui-kit crates. Using gpui-pre 0.3.9 directly is compatible with gpui-kit 0.8.0 at the manifest level.
- Any Hull crate that depends on gpui-pre at a different exact version would conflict with the `=0.3.9` pin. Hull should depend on the same exact version, or not depend on gpui-pre directly.

## Licences (declared in each published manifest)
- gpui-pre 0.3.9, gpui-pre-macros 0.3.9: Apache-2.0 (tarball). gpui-base 0.8.0, gpui-component 0.8.0, gpui-kit-assets 0.8.0, gpui-fast 0.1.10: Apache-2.0.

## Not verified
- gpui-fast-platform and gpui-fast-web manifests (only read as names in the gpui-kit feature list).
- Windows-only and macOS-only dependency blocks of gpui-pre were not reviewed beyond the names.
- Transitive dependency licences were not checked.

## Rust toolchain
- Official stable channel (static.rust-lang.org channel-rust-stable.toml): rustc `1.99.1 (58cf8f9c3 2026-10-13)`. This matches the owner policy of 1.99.
- Note: the `version` line near the top of the channel file is Cargo's, `0.100.0`. Use the `[pkg.rustc]` entry.
