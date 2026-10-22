---
title: GPUI as an isolated native viewport
created_at: 2026-10-21
kind: adr
---

# ADR 0004: GPUI as an isolated native viewport

Disposition: accepted 2026-10-21.

Open slice 04 gate: toolkit selection is not a native-performance, accessibility or dependency-licence pass. The measured GPUI gate and fallback below remain conditional.

## Context

Hull requires the quality/interaction bar of Zed and Zeron, a command palette and responsive streaming seat views. [Toolkit research](../research/toolkit.md) compares GPUI, iced, egui and Slint, with pinned primary evidence and inspected Mobbin screens. [GPUI's guide](https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/gpui/README.md) and [Zeron's independent viewport architecture](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/ARCHITECTURE.md) support product fit, not a comparative speed ranking.

## Accepted decision

Use GPUI only in `hull-app`. Keep GPUI entities, actions and platform executors out of domain/store/provider/MCP/runtime contracts. Project runtime survives hiding/closing a view, and background I/O/markdown work cannot block rendering. The app consumes cursor-based snapshots/events and sends typed runtime commands. Runtime authorization is not a click handler or UI focus state.

Create Hull's own components/theme/command registry. Do not import GPL/AGPL Zed app crates. GPUI toolkit manifests declare Apache-2.0, but the complete resolved graph still needs a licence audit and provenance. Current Zeron uses `zeronsh/zui` and a forked component package, not direct Zed. Current Longbridge components target `gpui-pre`, a separate dependency identity. Do not mix these families because names look similar.

Selected U0 baseline, frozen 2026-10-22: published `gpui = "=0.2.2"` in [hull-app's manifest](../../crates/app/Cargo.toml), built with the exact **Rust 1.99.1** [toolchain pin](../../rust-toolchain.toml) and the committed [Cargo.lock](../../Cargo.lock). This selects the existing stable dependency, not an upgrade or a claim that 0.2.2 is the newest release. Use the same resolved family for native build, capability and license evidence. Do not mix `gpui`, `gpui-pre`, Zeron's zui fork or source-head toolkit crates.

Source-head split-platform/accessibility APIs are not evidence they exist in this release. A required capability missing from the selected family needs a separately reviewed exception identifying the exact complete toolkit revision, capabilities and license/build evidence before adoption. Iced remains the first fallback if the bounded native gate fails, not an alternate renderer shipped in parallel. Pin selection does not close the native gate.

## Acceptance and fallback

Before UI adoption, build a real Apple Silicon shell, palette, seat list and variable-height streaming transcript. Prove keyboard/focus/IME/copy behavior, stable list IDs/roles, VoiceOver actions, viewport virtualization and bounded memory/idle CPU. Capture light/dark screenshots against Zed/Zeron and actual cited Mobbin references. Record normalized startup/input/frame/RSS measurements, define thresholds before measurement, and do not substitute framework marketing for evidence. [Gate details](../research/toolkit.md). [ADR 0007](0007-ui-performance-budgets.md) defines the accepted, frozen numerical startup/frame/scroll/memory targets, their measured-versus-provisional provenance and the U0 Rust 1.99.1 calibration process. Its acceptance does not turn the standalone spike into product performance evidence.

The architecture can be accepted with toolkit choice explicitly conditional and runtime independent of it. Slice 04 cannot claim UI acceptance until the native gate passes. Failing application virtualization should first be fixed as an app defect, not used as unsupported evidence that a different toolkit is faster.
