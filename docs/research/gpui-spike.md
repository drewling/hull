# GPUI 0.2.2 macOS integration spike

**Date:** 2026-10-21
**Branch:** `spike/gpui`
**Scope:** Throwaway standalone prototype in `/Users/light/.jcode/scratch/hull-gpui-spike-20261021`. No prototype source or dependency files are part of this PR.

## Result

**Stable `gpui = 0.2.2` passed the bounded integration spike.** It built and ran as a native Apple Silicon macOS app, displayed a virtualized `uniform_list` with 10,000 synthetic rows, refreshed the visible row contents every 100 ms, and opened a stub command palette from `cmd-k`. The palette opening was confirmed visually in the running app.

The crate version was pinned exactly (`gpui = "=0.2.2"`). The tested API surface included `Application`, `Render`, `uniform_list`, `Timer`, `actions!`, `KeyBinding`, and a view `FocusHandle`. The app remained a small standalone program and did not import Zed application code.

The prototype uses a context-free `cmd-k` binding for its single-window command. During manual verification, focusing the GPUI window through the desktop helper did not always make its process frontmost. Explicitly activating the `hull-gpui-spike` process before sending the key resolved the apparent non-dispatch. With the process frontmost, the action listener ran and the palette appeared. This was a desktop focus/test setup issue, not evidence of a stable GPUI keyboard API gap.

## Build and runtime evidence

| Check | Result |
| --- | --- |
| Host | macOS 27.2, Apple Silicon `arm64` |
| Toolchain | Rust `1.97.1` (Cargo resolver/build output), Xcode `27.1` (build `27A9275`) |
| Clean release build | `cargo clean` removed 1.2 GiB of build outputs; subsequent `cargo build --release` completed in **85.97 s real** (1m25s Cargo-reported). This includes compiling the dependency graph. |
| Warm release build | Final source formatted with `cargo fmt --check`; `cargo build --release` completed successfully in **2.07 s**. |
| Binary | **5,692,672 bytes**, Mach-O 64-bit executable, arm64 |
| First render | **92 ms** from the prototype's process-start `Instant` to its first `Render` call on the final traced run. This is an instrumented first-render proxy, not a separately measured process-to-visible cold-start metric. Earlier launches were 81–119 ms. |
| License audit | `cargo deny --config deny.toml check licenses` passed. The completed audit reported 0 errors and 0 warnings (670 dependency-tree notes). The temporary root crate was marked `publish = false`; the license allowlist was reviewed for the resolved tree. |
| Scroll observation | Manual mouse-wheel testing moved through visible rows in the virtualized list (observed row indexes 19 through 93 across captures) without blank rows or visible redraw stalls. This is a qualitative smoke test only, not a frame-time or input-to-paint benchmark. |
| Streaming observation | The displayed frame counter advanced continuously at 100 ms intervals while the window remained open. |

The clean-build and first-render numbers are measurements of this standalone spike on one local machine, not comparative performance claims or adoption thresholds. Cargo also reports future-incompatibility warnings for transitive `block v0.1.6` and `proc-macro-error2 v2.0.1`.

## Screenshot evidence

Screenshots are local artifacts outside the Hull checkout:

- Palette open: `/Users/light/.jcode/scratch/hull-gpui-spike-20261021/palette.png`
- Scrolled virtualized list: `/Users/light/.jcode/scratch/hull-gpui-spike-20261021/list-scroll.png`

The prototype window was 900 by 640 points. The screenshots show the expected rows, live frame counter, and command palette. The row separators only span the row content width in this prototype, leaving unused horizontal space. This layout was not tuned because the spike's question was toolkit integration, not UI polish.

## API friction and decision

- Stable GPUI supplied the required native window, keyboard action, timer-driven state updates, and viewport-backed `uniform_list`; no required API gap was found.
- The minimal `uniform_list` example uses fixed-height rows. It does **not** verify variable-height transcript blocks, stable scroll anchoring, or the larger acceptance workload in `docs/research/toolkit.md`.
- The app-level first-render measurement is intentionally a proxy. Startup-to-visible latency, frame-time distribution, input-to-paint latency, memory, and idle CPU/wakeups were not measured.
- A macOS app must be made the actual frontmost process before desktop key injection. Window enumeration or a screenshot alone was insufficient to establish that condition.
- `cargo deny` audited licenses only. This was not a full security/advisory review or a product dependency approval.

The stable crate passed the required integration spike, so the pinned GPUI head at `92447a17cc008225c73619f1c3f0cdefc8ababf3` was **not built**. This follows the fallback condition in `docs/research/toolkit.md`: try pinned head only if stable fails or lacks a required capability. No dependency recommendation beyond the bounded macOS integration result is implied. Accessibility/VoiceOver, text entry and IME behavior, palette search/selection/execute/Escape/focus-return, resizing, lifecycle, and the full streaming acceptance profile remain open for the later slice-level checks.
