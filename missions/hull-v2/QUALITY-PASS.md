# Quality pass

Approved 2026-10-26. Finish and land current open PRs, then pause new feature starts. Preserve branches, sessions and unpushed drafts. Compaction, remove-limits, Pods, sidebar tree, 03b, seat-view additions and the operator resume after this pass. Lean refactors of the existing app and harness, not a rebuild. Normal whole-capability PRs, local checks, one review and existing UI evidence apply. No new gate or test suite.

## Order and ownership

A1 through A5 are strictly sequential, before any additional screen. For split ownership, the Runtime facade lands first, then the app consumer. Do not stack overlapping branches or start the next A item before the previous item lands. Independent B/C work can proceed after its owner's current PR; A work has priority for an owner shared with B/C.

| Order | Item | Owner | Done check |
| --- | --- | --- | --- |
| A1 | App talks only to Runtime | core-impl: facade first; ui-impl-2: app consumer second | App has no direct `hull_store`/`hull_providers` dependency or import. Existing app flows use host-authorized Runtime APIs with honest errors and unchanged durable behavior. |
| A2, after A1 | One live projection path | core-impl: event/projection seam; ui-impl-2: app | One event cursor drives live state; no competing timer/snapshot mutation path. A real state change appears once, reconnect/restart catches up and selection stays stable. |
| A3, after A2 | Keymap and named actions | ui-impl-2 | One key table and keymap file drive named actions and Settings > Shortcuts. Existing key paths work, conflicts are visible and displayed bindings match actual dispatch. |
| A4, after A3 | Shared screen states, list navigation and formatting | design-designer: shared-state consumer and formatting/list patterns; ui-impl-2: coordinated app integration | Touched screens reuse loading/empty/error states, one list-navigation pattern and one format module. Mouse/keyboard selection and awkward text behave consistently. |
| A5, after A4 | Theme tokens | design-designer: token patterns; ui-impl: application | Touched raw pixel/color values move to `theme.rs` tokens. Running light/dark screens preserve density, focus/hover and small-window behavior against the existing references. |
| B6/B7, after owner's current PR and A duties | Error causes and hot-path panics | core-impl: Runtime; core-impl-2: Store/providers; core-impl-3: app | Errors retain their underlying cause and useful context. Production hot paths propagate or degrade gracefully instead of panicking on owned state; recovery behavior remains intact. |
| B8, after core-impl-3's B6/B7 | Blocking-in-async audit | core-impl-3 | Blocking file/process/CPU work leaves async executor threads through existing appropriate seams. Cancellation stays responsive in the exercised long operation; no detached work leaks. |
| B9, after #592 | Shared adapter base | core-impl-2 | Providers share duplicated transport/setup behavior without erasing their wire differences. Existing auth, stream, tool, usage and cancellation paths still produce honest results. |
| B10, independent | Tracing | core-qa | Existing run/tool/provider paths have correlated, useful diagnostics with no credentials or private payload leaks. A failed operation can be followed across its actual boundaries. |
| C12/C13, with each touched file | File/function splits and lint suppressions | Owner already changing that file | Large files shrink into cohesive modules; unnecessary suppressions disappear or have a concrete local reason. No broad churn or separate cleanup stack colliding with the active owner. |
| C14, after plan lands; final sweep last | Docs split and crate READMEs | design-architect | One authoritative location per contract, focused crate entry points and working links. Delete/merge stale or duplicate wording, do not add parallel design accounts. Final sweep compares merged code with docs and reports tracked Markdown files/lines/bytes before and after. |
| C15, independent | Sleep tests and screenshot tool | core-qa: tests; design-designer: capture workflow | Replace timing-only sleeps with observable readiness where worthwhile. Window-only capture reliably targets the intended Hull window and produces current usable artifacts. |
| C16, first available baseline | Footprint | core-qa | Record reproducible idle/active process and memory measurements with build/workload context; compare after the pass using the same method, without inventing a new acceptance threshold. |
| B11, last code cleanup | Avoidable clones | Owner of each affected file, coordinated by main-lead | Remove measured or clearly unnecessary hot-path copies after interfaces settle, without changing ownership/lifetimes unsafely or replacing clarity with complexity. |

## Documentation follows code

Every refactor updates the one document that describes changed behavior in the same PR: GOAL, AGENTS, architecture, usage, IA or the relevant SPEC. Delete or merge stale text instead of appending a second account. Keep planned features distinct from working behavior and leave unsupported proof boxes unchecked. As refactor PRs merge, design-architect compares their diffs with the owning docs and removes outdated limits, ask-first and transcript/terminal descriptions in small batches. The final pass reports remaining discrepancies and document size before/after to main-lead. Queued feature specs remain parked until the pass says go. This is a review, not another gate.

## State

Checked through main `88115190` on 2026-10-26, including merged #632-#643, #645 and #646. #641 makes bounded provider error-body reads cancellation-aware; it does not close the whole B8 audit. #643 establishes shared loading/empty/error components with Routines as their first consumer, not whole-app adoption.

| Scope | Landed evidence | Still to finish |
| --- | --- | --- |
| A1/A2 | #608 removes app Store/provider dependencies; #609 supplies the Runtime cursor stream. | ui-impl-2: app adoption and real reconnect/catch-up without a competing projection path. |
| A3/A4 | #621 supplies named actions, editable bindings and Settings > Shortcuts. #635 shares relative ages, Inbox/palette/sidebar stepping and pressed list styling. #643 adds shared loading/empty/error presentation in Routines only. | ui-impl-2: remaining command paths; screen owners coordinated by main-lead: Inbox/project-home/seat-view shared-state adoption. Local text editing and focus traversal stay separate. |
| A5 | #602/#622/#623 supply tokens and consumers; #640 applies them to Inbox details and proposals. | ui-impl: remaining touched surfaces and running-app evidence. No all-screen completion claim. |
| B6/B7 | #610/#613/#617-#620 retain causes or remove specific hot-path expects; #629 covers app project errors; #637 retains project-read I/O, UTF-8 and worker causes. | core-impl: Runtime; core-impl-3: app. core-impl-2 reports no other concrete Store/provider cause or hot-path panic gap. #646 landed a defensive protocol-error branch and documented fixed client/endpoint invariants; it did not demonstrate a reachable System-role panic in the request path. Retained causes remain subject to the [redacted diagnostic boundary](../../docs/architecture/durability-and-events.md). |
| B8/B9 | #632/#633 offload skills and hook configuration; #634/#639 offload CLI send and routine-definition file I/O; #645 offloads ProjectShell root validation. #604 shares adapter mechanics without merging wire protocols; #641 adds cancellation to bounded error-body reads. | core-impl-3: remaining blocking paths and cancellation accounting; no further concrete B9 transport gap reported by core-impl-2. Offloading is not proof a running filesystem operation can be interrupted. |
| B10/C15/C16 | #611 supplies correlated diagnostics and a preliminary [footprint baseline](../../docs/qa/footprint-baseline.md). #615 adds offscreen capture; #625/#628 replace targeted timing waits. | core-qa: comparable post-pass footprint and remaining worthwhile sleep replacements; design-designer: native UI acceptance. Offscreen capture is not native interaction proof. |
| C12/C13/C14 | #626/#630/#638 isolate Store migrations/snapshots/wake queries; #627/#631 isolate Runtime artifacts/route preparation; #636 separates CLI grammar/tests; #642 separates immutable routine inputs. Source maps follow those boundaries. | Existing file owners: remaining hot spots below, only cohesive changes that help finish. Routine transactions stay atomic, with concrete local allowance reasons. design-architect: incremental docs and final sweep. |
| B11 | Deferred until interfaces settle. | main-lead coordinates file owners for avoidable hot-path copies, not speculative rewrites. |

#616's seat Undo remains a scoped capability, not evidence that all actions or screen states are shared. The [app](../../crates/app/README.md), [Runtime](../../crates/runtime/README.md) and [Store](../../crates/store/README.md) source maps own implementation entry points. No architecture or usage contract changed in these relocations.

### Remaining structural targets

Tracked Rust source bytes at `dff9a11c`, before #641's provider-only changes, not a new size gate. Production modules over 50,000 bytes are grouped by owner below; embedded tests contribute to these sizes. Prefer finishing the owner's active capability over another splitting stack.

| Owner | Current files and bytes |
| --- | --- |
| core-impl | Runtime `lib.rs` 265,273; `cli.rs` 77,676, with CLI B8 edits coordinated with core-impl-3. |
| core-impl-2 | Store `lib.rs` 252,577; `routine.rs` 110,124; `seat_view.rs` 90,414; `user_model.rs` 85,779; `decision.rs` 76,862; `briefing.rs` 53,840. Preserve atomic command boundaries rather than splitting for line count. |
| ui-impl-2 / design-designer / ui-impl | App `shell.rs` 116,970; `user_model_view.rs` 110,326; `routines_view.rs` 83,435; `decisions_view.rs` 78,477; `palette.rs` 71,133; `runtime_data/new_work.rs` 59,608; `seat_view.rs` 50,348. Main-lead routes A2/A4/A5 ownership before edits. |
| main-lead to route if needed | Core `user_model.rs` 58,015. |

Separate test-heavy files over the same threshold are Runtime `tests.rs` 215,410 and `tests/user_model_facade.rs` 53,604, provider `adapters/tests.rs` 61,648 and Store `tests/transactions.rs` 57,925. Their size alone is not a reason to delete behavior coverage. The finite Store C13 review found `settle_effect`, `load_unsettled_effects` and `held_delivery` already free of local suppressions. Removed the obsolete line-count allowance from the existing staged-install coordinator without changing its helpers or transaction boundaries. Routine atomic-command allowances retain concrete local reasons; no further split is justified by this review. Other C13 review stays with touched Runtime/app functions; no blanket cleanup is claimed.

The final code-aligned documentation sweep and whole-pass size report remain last. Queued features, including remove-limits, stay parked until main-lead resumes the numeric queue.
