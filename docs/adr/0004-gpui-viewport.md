---
title: GPUI as an isolated native viewport
created_at: 2026-10-21
kind: adr
---

# ADR 0004: GPUI as an isolated native viewport

Disposition: accepted 2026-10-21, dependency selection updated by owner direction 2026-10-23.

## Accepted decision

Use the owner-selected `gpui-pre` toolkit family with `gpui-kit` 0.8.0 in `hull-app`, on the single Rust 1.99 toolchain (current repository pin 1.99.1). Use latest stable dependencies and integrate the manifest and lockfile together. This supersedes the earlier GPUI 0.2.2 selection. Dependency integration and native acceptance are implementation work, not results claimed by this ADR.

Keep GPUI entities, actions and platform executors out of domain, Store, provider, MCP and Runtime contracts. Project Runtime survives hiding or closing a view. Background I/O, inference and markdown processing do not block rendering. The app consumes cursor-based snapshots and sends typed Runtime commands. Runtime authorization is not a click handler or focus state.

Use Hull's existing components, semantic theme tokens, settings and command registry. Integrate the selected component toolkit into those authorities rather than creating parallel systems. Read Zed and Zeron to understand their implementation quality. Copying and dependencies follow actual licences and [CONVENTIONS](../CONVENTIONS.md), with required legal notices retained once.

Commit to this toolkit. Fix capability, accessibility, virtualization and integration defects in the selected path. There is no iced escape clause, second renderer or timebox-then-drop decision.

## Native acceptance

Build the Apple Silicon shell, palette, seat list and variable-height streaming transcript. Prove keyboard, focus, IME, copy behavior, stable list IDs, VoiceOver actions, virtualization and bounded memory and idle CPU. Capture native light and dark surfaces against Zed and Zeron. Record startup, input, frame and RSS measurements against [ADR 0007](0007-ui-performance-budgets.md). Toolkit selection is not a performance or accessibility pass.

The dated [toolkit research](../research/toolkit.md) and [GPUI spike](../research/gpui-spike.md) remain historical evidence. Measurements against GPUI 0.2.2 do not establish acceptance of the new dependency family. Slice 04 closes only when the actual selected app passes its native contract.
