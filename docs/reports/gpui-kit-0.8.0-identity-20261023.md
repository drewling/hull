# gpui-pre and gpui-kit 0.8.0: primary-source identity and licence, 2026-10-23

Selection only. No build, download wiring or dependency change. Policy, not a cleared upgrade.

## gpui-kit 0.8.0
- crates.io: https://crates.io/api/v1/crates/gpui-kit/0.8.0. Published 2026-10-19. Not yanked. Licence "Apache-2.0". Repository https://github.com/longbridge/gpui-kit. Docs https://docs.rs/gpui-kit.
- Published .crate sha256 3cdcb78553bef878... matches the crates.io checksum (full value 3cdcb78553bef8785669e572e79759b0eab47fdd9d318fe0cce1def798189432).
- Cargo.toml in the .crate: `license = "Apache-2.0"`, `repository = "https://github.com/longbridge/gpui-kit"`.
- Source repo: longbridge/gpui-kit, latest commit 47ae1ef, 2026-10-23. Repo root holds LICENSE-APACHE. GitHub reports the licence as NOASSERTION (it does not parse the file), so cite the file, not the API field.
- LICENSE-DOCS.md (repo root) licenses documentation prose and illustrations in website/ under CC BY 4.0. It does not cover the crate's code.
- Dependencies (declared): gpui, gpui-base, gpui-component, gpui-fast, gpui-kit-assets, gpui_macros. These carry their own licences and must be checked before adoption.

## gpui-pre 0.3.9
- crates.io: https://crates.io/api/v1/crates/gpui-pre/0.3.9. Published 2026-10-12. Not yanked. Licence "Apache-2.0". Repository https://github.com/zed-industries/zed. Description: a snapshot of zed@93d7456.
- Published .crate sha256 34f61c1cfd36fc9c... matches the crates.io checksum (full value 34f61c1cfd36fc9c436af09308c963822ae27a45a84feb21a77ba5c9e051f1c0).
- Cargo.toml in the .crate: `license = "Apache-2.0"`, `repository = "https://github.com/zed-industries/zed"`. The .crate contains LICENSE-APACHE.
- Source repo zed-industries/zed contains LICENSE-APACHE at crates/gpui. The gpui crate's Cargo.toml there reads `license = "Apache-2.0"`.
- Relation to Zed app code: gpui-pre is the GPUI framework only, not Zed app crates. The PROVENANCE rule for Zed app code (GPL/AGPL, study only) does not apply to gpui-pre's own crate, but this does not show that every crate in the Zed workspace is Apache-2.0.

## Open items for the reviewer
- gpui-kit depends on gpui-component, gpui-base, gpui-fast and gpui-kit-assets. Each has its own licence entry to confirm before any adoption.
- gpui-pre 0.3.9 describes itself as a snapshot of zed@93d7456. Its relation to any other published gpui crate was not checked here (not verified).
- Build, feature and compile checks are not run. This is identity and licence only.
