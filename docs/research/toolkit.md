# Rust desktop toolkit decision input

Research checked 2026-10-21 UTC. Scope: slice 01 mini-requirement 3. This is a recommendation for slice 02, not a shipped dependency choice or performance certification. No product code or benchmark was run.

## Recommendation

**Use GPUI for Hull's macOS-first application, subject to a bounded integration spike before the UI slice. Keep every GPUI type inside the app boundary.** GPUI's keyboard actions, custom elements, virtualized lists, Metal backend and test contexts fit Hull's editor-like, streaming, keyboard-first workload. Zeron is an independent application implementing the same kind of agent viewport with this family of toolkit. This is a product-fit inference from [GPUI's own guide][gpui-readme] and [Zeron's architecture][zeron-architecture], not proof that GPUI is faster than iced, egui or Slint.

Use **iced as the first fallback**, not a second renderer shipped alongside GPUI. Its pure-Rust message/update architecture, asynchronous tasks, widgets, Metal-capable wgpu backend and software fallback are credible alternatives. Its own guide still calls it experimental, so switching would trade integration risks rather than eliminate them. Compare [iced's guide][iced-readme] with [GPUI's guide][gpui-readme].

**Version discipline:** crates.io reports GPUI 0.2.2 as the latest stable publication, updated 2025-10-22. That is not interchangeable with October 2026 source documentation. The inspected upstream revision has split `gpui_platform`/platform crates and new accessibility documentation. Prefer the stable release if it passes the required spike. If current accessibility/platform APIs are needed, slice 02 must record a justified exception to the latest-stable preference and pin the entire GPUI family to one reviewed revision, initially `92447a17cc008225c73619f1c3f0cdefc8ababf3`. Do not mix examples or crates from the stable, upstream-head and Zeron-fork lines. Sources: [registry metadata][gpui-registry], [current GPUI guide][gpui-readme], [platform manifest][platform-cargo]. No current-head build or stable/head API compatibility has been verified here.

## Compared options

All source observations below are pinned in the evidence ledger. Maturity describes published project evidence, not measured defect rates.

| Toolkit | Runtime and performance evidence | Maturity and macOS quality evidence | Licence | Hull fit and cost |
| --- | --- | --- | --- | --- |
| **GPUI** | Hybrid retained/immediate model, GPU rendering, custom elements and large-list support. macOS backend uses Metal. These are mechanisms, not comparative benchmark results. | Powers Zed and the independently maintained Zeron viewport. Upstream explicitly says pre-1.0 and frequent breaking changes. macOS needs Xcode/Metal tooling and, on the inspected split platform, `font-kit` for rendered glyphs. | `gpui` and `gpui_platform` manifests declare Apache-2.0. Audit transitive crates before adoption, do not infer the whole Zed workspace is permissive. | Best reference-product alignment. Hull must own its shell, theme and components instead of importing Zed's app crates. [Guide][gpui-readme], [manifest][gpui-cargo], [platform][platform-cargo], [Zeron][zeron-architecture]. |
| **iced** | Elm-style state/messages/view/update. Built-in wgpu renderer supports Metal and tiny-skia offers software fallback. | Cross-platform desktop support and built-in text inputs, scrolling and async actions. Upstream still labels the software experimental. The README links Halloy as an application example. No native macOS behavior or performance was exercised here. | MIT. | Strong all-Rust fallback. Would need Hull-specific transcript virtualization, command routing, macOS polish and accessibility verification rather than assuming toolkit widgets meet the bar. [Guide][iced-readme], [licence][iced-license]. |
| **egui / eframe** | Immediate-mode UI, eframe native integration, egui-wgpu renderer. Upstream explains that large scrollback can be costly unless only visible content is laid out, and that repainting is demand-driven when idle. | Used for professional tools such as Rerun, according to its guide. Optional AccessKit is enabled by default in eframe. Breaking changes remain expected. Native-looking UI is an explicit non-goal, not a platform-support deficiency. | MIT OR Apache-2.0, not simply Apache as GitHub's summary field suggests. Fonts have separate licences. | Good for custom visualization and internal diagnostics. Less aligned with Hull's macOS-native-feeling workbench as the default shell. Do not claim it is intrinsically slow or impossible to style. [Guide, performance caveats and licence section][egui-readme], [manifest][egui-cargo]. |
| **Slint** | Declarative `.slint` UI compiled to native code with Rust business logic. Offers configurable GPU/software renderers and ahead-of-time property optimization. | Advertises a stable 1.x API, live preview and macOS desktop examples. These claims are not an independent usability or latency evaluation. | Framework is triple-licensed: GPLv3, royalty-free terms or commercial terms. Docs/examples are MIT. Royalty-free desktop use requires disclosure. | Strong separation and tooling, but adds a UI DSL to the all-Rust brief and non-permissive licence conditions to review. Do not describe proprietary desktop use as necessarily paid. Not preferred over GPUI/iced for this brief. [Guide][slint-readme], [licence][slint-license]. |

### Published versions, not source-head versions

Queried the registry API on 2026-10-21: [GPUI 0.2.2][gpui-registry], [iced 0.14.0][iced-registry], [egui 0.37.0][egui-registry], [Slint 1.18.1][slint-registry]. `gpui_platform` lookup did not return a crate record during this check, so its registry availability is **not verified**. Source manifests are insufficient evidence that a version is published. Resolve this before writing dependency declarations.

## What the references actually implement

### Zed/GPUI: study architecture, import only permitted toolkit crates

At the inspected Zed commit:

- `crates/gpui/README.md`: `Application`, views as `Entity` values implementing `Render`, lower-level custom `Element` rendering, keyboard `Action` registration and `#[gpui::test]`/`TestAppContext`.
- `crates/gpui/src/_ownership_and_data_flow.rs`: state is owned by `App`, accessed via typed entity handles, with `observe`/`notify` and typed `subscribe`/`emit`. **Hull consequence:** use entities for view-local projections, not as the durable domain or resume format. [Ownership source][gpui-ownership].
- `crates/gpui/src/_accessibility.rs`: AccessKit integration requires stable global element IDs and non-empty roles, with accessible actions distinct from keyboard actions. Reusing one `text!` invocation across a list without unique IDs can drop accessibility nodes in release builds. **Hull consequence:** seat/task IDs should identify repeated rows, and roles/actions are first-class component requirements. A framework's AccessKit support does not establish Hull's VoiceOver usability. [Accessibility source][gpui-a11y].
- `crates/gpui_platform/Cargo.toml`, `crates/gpui_macos/src/window.rs`, `crates/gpui_apple/src/metal_renderer.rs`: inspect platform integration rather than treating GPU acceleration as evidence of native AppKit widgets. [Platform manifest][platform-cargo], [macOS window][gpui-window], [Metal renderer][gpui-metal].

Do not copy Zed's `ui`, `editor`, `workspace`, theme or command-palette app implementation into Hull. Follow the mission's study-only boundary for Zed application code, verify every imported crate's licence and record any actual reuse in `docs/PROVENANCE.md`. This research copies no product code.

### Zeron: a useful independent deployment, with fork drift

Zeron's architecture separates engine/runtime from the UI viewport and describes `gpui::list()` transcript virtualization, stable block IDs, height memoization and asynchronous markdown work. These are useful patterns, not measured outcomes from this investigation. Keep Hull's runtime independent of the GUI, expose typed snapshots/events and perform parsing/model I/O off the UI thread. Do not import Zeron's Loro sync or daemon RPC system just because its UI uses them. [Architecture sections 1, 3 and 4][zeron-architecture].

**Important correction:** `ARCHITECTURE.md` says GPUI is a pinned Zed revision, but the actual [Cargo.toml lines 71-105][zeron-cargo] at `911ec56e...` pins:

- `gpui`, `gpui_platform`, `gpui_tokio` to **`zeronsh/zui`**, revision `361ff20b919fdfb80199ee6d9aed725300cb7d54`.
- `gpui-base` to **`zeronsh/gpui-component`**, revision `701ca97af7983bf85343d2d1d404ab528b18ec96`.

The manifest comments describe rendering, clipping and GPU-memory fixes in that fork. Prefer the manifest over the stale architecture shorthand. Those comments are maintainer claims, not independently verified fixes. Do not silently adopt the fork or assume its patches exist upstream. Zeron's MIT repository licence also does not replace dependencies' individual licences. [Manifest][zeron-cargo], [Zeron licence][zeron-license].

### Component library compatibility is a decision, not free scaffolding

The current `longbridge/gpui-component` repository is evolving into GPUI Kit. Its component crate declares Apache-2.0, but its [workspace manifest][components-cargo] pins **`gpui-pre = 0.3.9`** and exposes an additional `gpui-fast` line. That is a different dependency identity from upstream `gpui = 0.2.2` or upstream git. Do not add it to Hull until the graph resolves to one compatible toolkit family and required input widgets pass real macOS checks. It is a source of patterns and an optional candidate, not an approved dependency. [Component manifest][component-cargo], [Apache licence][components-license]. Documentation has a separate licence and must not be assumed Apache.

## Mobbin: toolkit-independent interaction requirements

Native Mobbin `search_screens` queried `command palette` on 2026-10-21, web platform. The returned full images were downloaded and visually inspected. These are onboarding illustrations, **not tests of an interactive app** and not proof that any Rust toolkit supplies the behavior.

1. [Superhuman Mail: command introduction][mobbin-superhuman] shows a query area, one visually selected action, a list of commands and right-aligned shortcut labels. **Acceptance input:** Hull's toolkit spike must support a focusable palette, visible selection, query input and shortcut labels. Do not copy the marketing gradient or infer unobserved keyboard behavior from the image.
2. [Fey: keyboard command introduction][mobbin-fey] shows a selected underlying item, a contextual command panel and a highlighted column of shortcut keys. **Acceptance input:** command context must remain visibly tied to the selected seat/project, and shortcuts should be discoverable. The screen does not prove a particular modal-dismiss or focus-return implementation.

Hull must test actual open/search/select/execute/Escape/focus-return behavior and text-input shortcut conflicts, because neither screenshot establishes those interactions. Visual-world decisions and full Mobbin shell/seat flows belong to the UI research owner, not this toolkit comparison.

## Adoption gate for slice 02 / before slice 04

A bounded spike should build one minimal macOS shell with a command palette, a seat list and a streaming transcript. Do not scaffold later product features. The following are **proposed checks, not results**:

| Requirement | Observable check | Failure / decision consequence |
| --- | --- | --- |
| Reproducible native build | Build on local Apple Silicon with documented Rust/Xcode versions and a locked, licence-audited graph. Resolve stable GPUI vs split-platform git at one revision. | If unsupported APIs, duplicate GPUI identities or prohibited transitive licences remain, adjust the pinned family or evaluate iced. |
| Keyboard-first shell | Open palette, type, change selection, execute, Escape, restore focus. Repeat while composer has selection/IME composition. | Fix focus/action routing before app-wide shortcuts proliferate. |
| Accessibility and native input | VoiceOver reads seat row name/state and palette actions. Test keyboard navigation, copy/paste, text selection, marked CJK input, resizing and high-DPI text. | AccessKit existence alone does not pass. Missing critical behavior prevents toolkit sign-off. |
| Streaming responsiveness | Use 100 synthetic seats and 10,000 variable-height transcript blocks with repeated streaming updates. Record hardware/build mode, startup-to-visible time, frame-time distribution, input-to-paint and resident memory. | Do not rank toolkits from unnormalized demo timings. Agree thresholds in the slice 02 ADR before measuring. |
| Bounded rendering | Verify viewport-only transcript work, stable scroll anchors when reading older content, no full transcript parse on every token and no unbounded UI event backlog. | First fix application projection/virtualization, not assume renderer replacement is the answer. |
| Idle and lifecycle | After streams stop, measure CPU/wakeups and memory settling. Close/reopen the window and suspend/resume the machine without losing runtime state. | UI ownership must not terminate durable work or keep dormant seats alive accidentally. |
| Independent visual evidence | Screenshot shell, palette and transcript in light/dark themes, compare against Zed/Zeron and cited Mobbin patterns. | The renderer choice never substitutes for design QA. |

No application launch, VoiceOver session, startup/RSS/frame benchmark, full dependency licence audit or source compilation was performed in slice 01. That is deliberate scope, not a pass. The recommended toolkit can change if the real acceptance workflow fails.

## Evidence ledger

Retrieved with GitHub's API, native Mobbin MCP and Context7 on **2026-10-21 UTC**. Source commit dates are repository revision timestamps, not publication dates or assurances of crate stability. Context7 supplied current docs.rs keyboard-action/input-handler/test-context examples, but commit-pinned source is authoritative where latest documentation differs.

| Primary project | Inspected revision | Revision timestamp UTC | Key evidence |
| --- | --- | --- | --- |
| Zed/GPUI | `92447a17cc008225c73619f1c3f0cdefc8ababf3` | 2026-10-21 03:45:20 | README, crate/platform manifests, ownership and accessibility source |
| Zeron | `911ec56e412786f706f58b7d0bda5729c9d5d488` | 2026-10-19 18:04:47 | ARCHITECTURE, Cargo.toml and MIT licence |
| iced | `be88873d38544455e26c7a104eb757da2cbbac6b` | 2026-10-20 14:33:31 | README and MIT licence |
| egui | `db63b6d1765552b345491ae4ee5894de8440cd44` | 2026-10-19 07:54:29 | README and workspace manifest |
| Slint | `277e7676ced5d51262a54f9e1342b40f40badf33` | 2026-10-20 21:31:20 | README and LICENSE.md |
| Longbridge components | `4d63c733f77b6803a57d2ff56fa6f85cb751c9b4` | 2026-10-20 14:10:21 | Workspace/component manifests and LICENSE-APACHE |

[gpui-readme]: https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/gpui/README.md
[gpui-cargo]: https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/gpui/Cargo.toml
[platform-cargo]: https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/gpui_platform/Cargo.toml
[gpui-ownership]: https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/gpui/src/_ownership_and_data_flow.rs
[gpui-a11y]: https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/gpui/src/_accessibility.rs
[gpui-window]: https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/gpui_macos/src/window.rs
[gpui-metal]: https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/gpui_apple/src/metal_renderer.rs
[zeron-architecture]: https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/ARCHITECTURE.md
[zeron-cargo]: https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/Cargo.toml#L71-L105
[zeron-license]: https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/LICENSE
[iced-readme]: https://github.com/iced-rs/iced/blob/be88873d38544455e26c7a104eb757da2cbbac6b/README.md
[iced-license]: https://github.com/iced-rs/iced/blob/be88873d38544455e26c7a104eb757da2cbbac6b/LICENSE
[egui-readme]: https://github.com/emilk/egui/blob/db63b6d1765552b345491ae4ee5894de8440cd44/README.md
[egui-cargo]: https://github.com/emilk/egui/blob/db63b6d1765552b345491ae4ee5894de8440cd44/Cargo.toml
[slint-readme]: https://github.com/slint-ui/slint/blob/277e7676ced5d51262a54f9e1342b40f40badf33/README.md
[slint-license]: https://github.com/slint-ui/slint/blob/277e7676ced5d51262a54f9e1342b40f40badf33/LICENSE.md
[components-cargo]: https://github.com/longbridge/gpui-component/blob/4d63c733f77b6803a57d2ff56fa6f85cb751c9b4/Cargo.toml
[component-cargo]: https://github.com/longbridge/gpui-component/blob/4d63c733f77b6803a57d2ff56fa6f85cb751c9b4/crates/component/Cargo.toml
[components-license]: https://github.com/longbridge/gpui-component/blob/4d63c733f77b6803a57d2ff56fa6f85cb751c9b4/LICENSE-APACHE
[gpui-registry]: https://crates.io/api/v1/crates/gpui
[iced-registry]: https://crates.io/api/v1/crates/iced
[egui-registry]: https://crates.io/api/v1/crates/egui
[slint-registry]: https://crates.io/api/v1/crates/slint
[mobbin-superhuman]: https://mobbin.com/screens/85dc5994-9360-428d-9092-7425e070ed7f
[mobbin-fey]: https://mobbin.com/screens/ff52ac90-4d18-4765-98da-df1e362a5ee1
