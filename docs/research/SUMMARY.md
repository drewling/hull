# Research summary for slice 02

Checked 2026-10-21. Each line is the recommendation, with the file holding evidence, links and licences. Everything here is research input. Nothing was built or benchmarked, and where a doc says UNVERIFIED it means that.

## Ground rules from sources (`sources.md`)

- jcode (MIT) and OpenRig (Apache-2.0) may be ported with attribution. Pin a pushed fork SHA: jcode `9aad73a`, OpenRig `e69be7b`. Record every port in `docs/PROVENANCE.md`.
- Zed and Zeron app code is study only. GPUI is Apache-2.0 and may be used.
- Omnigel, Crews and Instant-SME have no licence. Take concepts, copy no code.
- Zeron's real manifest uses `zeronsh/zui` and `gpui-component` forks, not plain Zed. Trust the manifest.

## Decisions slice 02 should make

| Area | Recommendation | Doc |
|---|---|---|
| UI toolkit | GPUI, keep its types inside the app crate. Try stable 0.2.2 first, else pin the whole GPUI family to one reviewed revision. iced is the fallback. Run a bounded spike before slice 04. | `toolkit.md` |
| Harness | Headless runtime, one owner per active seat run with fenced generations. One tool-effect boundary: validate, authorize, record intent, execute, record result. Never auto-replay an effect with an unknown outcome. Live text is not durable truth. | `harness.md` |
| Providers | Small Hull provider interface with streamed events and typed errors. Per-seat primary route plus ordered approved fallbacks. Bounded retry, no silent widening of spend or data sharing. Exhaustion becomes a durable blocked state. Cost per mission and per seat (GOAL 3) is derived from persisted attempt and usage records. | `providers-fallback.md` |
| MCP | Wrap RMCP 3.6.0 behind Hull types. stdio and Streamable HTTP only. Share connections only on identical endpoint, credential, root and capability scope. Server text is untrusted. | `mcp.md` |
| Persistence | One SQLite database as source of truth, with intent and effect records for things outside the DB. Recover stale running rows by lease and reconciliation. Orderly shutdown with a deadline. | `persistence-idle-shutdown.md` |
| Work model | Every obligation has a project and owner seat. Mission and slice are optional and validated against their parent. | `missions-adhoc-work.md` |
| Routines | A routine is a durable work producer with timezone, overlap and missed-run policy. Unique run per scheduled time, leased claim, results go to inbox or briefing. | `routines-scheduling.md` |
| User model | Keep decision episodes (situation, options, choice, correction, reason) separate from a compact derived model. No hidden chain of thought stored. Warm start (GOAL 8) seeds episodes from chat exports, Slack, docs and past decisions, flagged as inferred until confirmed. | `user-model.md` |
| Away mode | Explicit policy over every action path, with optional expiry (no mandatory expiry, see `DECISIONS.md`). Deterministic policy gate, GOAL hard limits never overridable, unknown fails closed. Briefing built from the event log. | `away-mode-briefing.md` |
| Voice | `Transcriber` trait, push-to-talk, local first. Evaluate Candle and sherpa-onnx, keep whisper.cpp as alternate. Audit model weights separately. Never send audio to cloud silently. | `voice.md` |
| Shell | Persistent project and seat context. Top level: Seats, Inbox, Work, Activity. Command palette is a switchboard, not the only path. | `ui-shell-command-palette.md` |
| Seat takeover | Observe, Pause delivery, Take control and Stop work are separate. Taking control needs effective input protection first, then a harness quiescence acknowledgement. Returning control never replays held messages. | `seat-view-takeover.md` |
| Inbox | One cross-project list of questions with who asks, what is blocked, the decision and a suggested answer. Explicit answer protocol, no bulk approval. | `decision-inbox.md` |

## Future goals (not built, keep extension points)

- Plugins: keep seat types, tools, providers and UI behind traits in the core crate so a WASM extension layer can be added later. Study Zed extensions.
- Phone access: design the inbox and notification events as a transport-neutral stream so push and mobile answers can attach later.

## Calls already made (see `DECISIONS.md`)

- Hull's own code is Rust. Thin FFI to native speech engines is allowed behind a trait with a fallback. REVISIT if zero C or C++ is wanted.
- Schedules run only while the app runs, with catch-up on next launch. No LaunchAgent in v1. REVISIT because unattended wake is implied by GOAL items 7 and 10.
- One GitHub account means no formal non-author approval. The reviewer's written verdict is the approval of record.

## Known gaps

- Mobbin evidence: `persistence-idle-shutdown.md` now cites inspected adjacent patterns for paused task resume, session history, draft persistence and restore confirmation. A direct machine-idle shutdown, sleep/wake or crash-recovery screen was not found; see the report for scope limits. Other UI reports cite their scoped screens and describe what they do and do not establish.
- Nothing runtime, performance or compatibility related was measured. The GPUI spike and the voice benchmarks are the first real measurements.
- Whether the `gpui_platform` crate is published is unverified.
- Terminal or PTY view of a seat (GOAL item 5) has no owner yet. PR #6 review flagged it, and the architecture must name one or defer it explicitly to slice 04.
