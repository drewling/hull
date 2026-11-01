# Source map and reuse boundaries

Historical Slice 01 research, checked 2026-10-21. No source code was copied in that research. This is not a current dependency inventory or acceptance report. Current reuse and legal-notice policy is in [CONVENTIONS](../CONVENTIONS.md) and [PROVENANCE](../PROVENANCE.md); current product decisions are in GOAL and the architecture records.

| Reference | Boundary retained from research |
|---|---|
| Zed application | Mixed/GPL-licensed app crates: learn only, do not copy. GPUI framework crates have separate Apache-2.0 terms; verify the actual dependency graph. |
| Zeron | Repository MIT does not establish licences for assets or dependencies. Study narrowly; verify each component before reuse. |
| Jcode | MIT source reference for isolated mechanisms, not the full app, credentials, runtime, identity, or branding. |
| OpenRig / Herdr | Apache-2.0 references for selected domain and lifecycle concepts. Reimplement in Hull's own Rust contracts and retain notices for any actual adaptation. |
| Omnigel / Crews / InstantSME bundle | No confirmed component licence in the inspected bundle. Conceptual study only; do not copy code or prompt text. |
| GPUI, iced, egui, Slint | The 2026-10-21 toolkit comparison is historical; current toolkit decisions and dependency versions belong to ADRs and Cargo manifests. |

The pinned revisions and candidate paths in the accepted Slice 01 proof are historical evidence, not instructions to port. Before actual code reuse, verify the source and transitive licences, preserve required notices, identify modifications, and record only the reuse required by current conventions. Do not infer product acceptance from studying source or its tests.
