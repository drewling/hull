# Rust desktop toolkit research

Research checked 2026-10-21 for Slice 01. It recommended GPUI for Hull's macOS-first, keyboard-driven streaming workload, with iced as the first fallback. The recommendation was based on documented capabilities and product fit, not comparative benchmarks.

The current toolkit and dependency-family decisions are recorded in [ADR 0004](../adr/0004-gpui-viewport.md), [ADR 0007](../adr/0007-ui-performance-budgets.md), and the workspace manifests. This historical note is not current dependency or API guidance.

Evidence limits: Slice 01 did not build/launch the app, run VoiceOver, benchmark startup/frame time/memory, or complete a transitive licence audit. GPUI/Metal support is not proof of native AppKit controls or accessible behavior. Study-only Zed application code must not be copied; verify actual dependency licences and record reuse under current [CONVENTIONS](../CONVENTIONS.md).

**Inspected references:** [GPUI/Zed](https://github.com/zed-industries/zed/tree/92447a17cc008225c73619f1c3f0cdefc8ababf3), [Zeron](https://github.com/zeronsh/zeron/tree/911ec56e412786f706f58b7d0bda5729c9d5d488), [iced](https://github.com/iced-rs/iced/tree/be88873d38544455e26c7a104eb757da2cbbac6b), [egui](https://github.com/emilk/egui/tree/db63b6d1765552b345491ae4ee5894de8440cd44), [Slint](https://github.com/slint-ui/slint/tree/277e7676ced5d51262a54f9e1342b40f40badf33). Revisions and product claims are historical, checked 2026-10-21.