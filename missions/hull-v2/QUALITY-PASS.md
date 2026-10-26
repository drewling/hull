# Quality pass

Approved 2026-10-26. Finish and land current open PRs, then pause new feature starts. Preserve branches, sessions and unpushed drafts. Compaction, remove-limits, Pods, sidebar tree, 03b, seat-view additions and the operator resume after this pass. Lean refactors of the existing app and harness, not a rebuild. Normal whole-capability PRs, local checks, one review and existing UI evidence apply. No new gate or test suite.

## Order and ownership

A1 through A5 are strictly sequential, before any additional screen. For split ownership, the Runtime facade lands first, then the app consumer. Do not stack overlapping branches or start the next A item before the previous item lands. Independent B/C work can proceed after its owner's current PR; A work has priority for an owner shared with B/C.

| Order | Item | Owner | Done check |
| --- | --- | --- | --- |
| A1 | App talks only to Runtime | core-impl: facade first; ui-impl-2: app consumer second | App has no direct `hull_store`/`hull_providers` dependency or import. Existing app flows use host-authorized Runtime APIs with honest errors and unchanged durable behavior. |
| A2, after A1 | One live projection path | core-impl: event/projection seam; ui-impl: app | One event cursor drives live state; no competing timer/snapshot mutation path. A real state change appears once, reconnect/restart catches up and selection stays stable. |
| A3, after A2 | Keymap and named actions | ui-impl | One key table and keymap file drive named actions and Settings > Shortcuts. Existing key paths work, conflicts are visible and displayed bindings match actual dispatch. |
| A4, after A3 | Shared screen states, list navigation and formatting | ui-impl-2 | Touched screens reuse loading/empty/error states, one list-navigation pattern and one format module. Mouse/keyboard selection and awkward text behave consistently. |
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

C14 structural docs: seven crate entry guides replace the historical foundation SDK draft, with one source map and links to the owning contracts. A1 is implemented in PR #608: app imports and dependencies use the Runtime facade, including test fixtures, with CommitReceipt exported at the facade boundary. The app guide no longer records direct Store/provider dependencies. The final code-aligned documentation sweep remains. Other quality items are not claimed complete here. Current open work lands first. The remove-limits SPEC/PROGRESS and PR-body drafts are preserved locally in scratch and remain unpublished during this pass. Main-lead coordinates conflicting file ownership and resumes the numeric feature queue after the pass, not individual seats acting on stale queued assignments.

B10 tracing and the first C16 idle/active footprint samples are implemented on `qa/quality-pass-observability` and pending review. The sample is preliminary; the comparable post-pass measurement and the wider GOAL13 workload matrix remain open. See [the footprint baseline](../../docs/qa/footprint-baseline.md).
