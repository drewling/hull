# Hull alpha audit: the complete change list

Pinned tree: `4887c8c3a`. Eight areas were audited and each finding was verified independently. Where a reviewer revised a finding, the revised severity and fix are used. Findings the reviewers added are included. Nothing was refuted. Every finding ID appears once below, and duplicates across areas are merged into one item that keeps all their evidence.

---

## 0. Work order (read this first)

Finish the exit boxes first, then reduce machinery under the kept features in parallel. The lead keeps status on queue rows. Recheck current main before each item; delete completed section 3 entries.

**Rules that keep the work from looping** (adapted from ArtCraft's agent rules)
1. One item, one cohesive PR.
2. Claim an item with a comment on its row before writing code; if you stop, say so there.
3. Premise first: before more than 30 minutes on a bug, reproduce it on the newest main build (check its SHA; old builds, a waiting Keychain prompt and leftover test windows look like hangs). If it doesn't reproduce, close the row.
4. Loop rule: an item that failed twice or has run about an hour with no merge goes to the product owner (dev-design) as three lines (problem, tried, evidence); it decides within 15 minutes: drop, shrink or redefine. Follow it; never park an item silently.
5. Deletion first. Keep changes simple and retain tests for the behaviour they protect.
6. Keep tests that guard retained behaviour; delete tests that pin removed machinery in the same PR. Add none for sign-in.
7. Every open PR carries its state in its description: what is done, what is left, the next action, draft or ready. That is the handover; sessions can be reset at any time.
8. When an item is done, delete its entry from section 3 (Complete change list) in the same change, or right after as a docs edit straight to main. The list only holds open work.

**First: finish exit boxes** in section 5, including real core-loop and microphone evidence where available.

**Next: machinery reduction, in parallel.** Use families B and C in `~/.openrig/evidence/hull/OVERBUILT-MASTER-LIST.md` as the work list. Runtime owns C1-C5 (admission, run lifecycle, dual tool systems, single-flight and effect/reconciliation machinery); Store owns C6-C9 (CommandId/CAS, cursors, outbox/wake ledger and StoreError); App owns B-side code under seat, decisions, routines and provider views; Cleanup removes tests pinning deleted machinery and lowers ratchets. Check current main first, preserve every kept feature and its FigCraft appearance, remove code rather than adding gates, and report lines removed and ratchet impact in each PR.

**Then: UI matches FigCraft.** Complete the remaining section 3 visual journeys and shared motion without adding unrequested states or review gates.

## 1. Verdict

Hull does what GOAL asks for. It does it with roughly twice the code it needs. Most of the extra code is protective machinery that GOAL.md item 11 rules out for alpha: "At most the turn that was in flight is lost. No crash-proof guarantees."

**What is good.** The crate graph is acyclic and points the right way (`core <- store/providers/mcp/voice <- runtime <- app`). The leaf crates are small and clean. hull-mcp runs on rmcp, and the Provider trait is leaner than jcode's. Production `unwrap` is effectively zero outside app and runtime test-in-src files. There is one process-spawn path, compaction is already a plain summarize, the ripgrep crates are used correctly, and web_fetch has DNS pinning. GPUI entities, gpui-component inputs and buttons, the token ratchet, offscreen capture and the footprint example are all the right base.

**Where the bloat is.**

1. **Store.** It is a DDD event-sourcing system on SQLite: 41 tables, schema v66, about 54 event variants, 106 error variants, CommandId idempotency keys (1,134 references) and revision CAS (1,654 references). Every change is written twice, once to state and once to fat JSON events. Some JSON scans grow with the whole history of a project, and they run on every message, on every chat turn and on every opened transcript.
2. **Runtime.** It carries a write-ahead effect ledger (three SQLite transactions per tool call), startup reconciliation, cancellation that persists before it signals, an idle state machine, seat-control custody, source-hash pins, and a 34-variant tool enum with a 760-line if/else dispatcher.
3. **App.** A 14K-LOC `runtime_data` layer re-implements orchestration: it picks run IDs, races broadcasts, runs its own wake loop, and polls durable event cursors to refresh a sidebar. AppShell is a god object with about 86 fields. The keymap is a parallel action system built on about 60 raw key-string comparisons. Widgets that gpui-component 0.8.0 already ships are hand-built.
4. **Process.** 38% of commits touch `missions/`. One PROGRESS file has 1,296 commits. AGENTS.md reads as a team operations manual. None of its Rust rules are enforced, and the tree breaks all of them.

**Direct GOAL breaches.**

- Hull chat is a separate, text-only chat system (GOAL 9).
- The app launches into Project home, not Hull chat, and it never restores the last screen (GOAL 9 and 11).
- There is no first-run path.
- Questions can only be answered in a separate Inbox.
- Per-seat cost is not wired, and the default models have no price (GOAL 3 and 14).
- There is no OpenAI-compatible adapter (GOAL 3).
- MCP stdio servers start with an empty PATH, so npx and uvx configs fail.

**Release blockers outside code quality.**

- The schema-reset check probes a table that was dropped, so the next schema bump locks every install out.
- The app is signed with an Apple Development identity and is not notarised, so Gatekeeper blocks it on other Macs.

### LOC per crate (total, including tests)

| Crate / area | Today | Alpha target | What mainly changes |
|---|---:|---:|---|
| hull-runtime | 69,630 | ~22,000 | Delete the effect ledger, reconciliation, idle machine and seat control. Use one Tool trait and one turn loop. Move the CLI and voice out. |
| hull-store | 35,137 | ~10,000 | Go from 41 tables to about 19 plain tables, with no fat event journal, CommandId or revision CAS |
| hull-app | 71,739 | ~42,000 | Thin Workspace shell, GPUI actions, a global theme, gpui-component widgets, no cursor or epoch machinery |
| hull-providers | 9,515 | ~7,000 | Shared OAuth helpers, one model catalog, plain error messages, plus one OpenAI-compatible adapter |
| hull-core | ~7,300 | ~4,000 | Voice and formatting move out, speculative variants deleted, one time library |
| hull-mcp | 1,050 | ~1,000 | Concurrent calls, a smaller session key, a tolerant config |
| hull-voice + vendored sherpa | 930 + 3,698 | ~1,600 + ~400 | Plain transcribe function, behind a `voice` feature, fork trimmed to macOS |
| **Workspace** | **195,284** | **~90-110K** | Production code goes from about 110K to about 70-75K. Tests go from about 85K to about 35K. |
| Markdown docs (maintained) | 4,060 lines | ~1,400 lines | About 9 docs. `missions/`, ADRs, research, qa, PROVENANCE, CONVENTIONS, PRODUCT and GOAL-V2 are deleted. |

The plan rewrites one crate: hull-store, one table group at a time behind the Runtime API. It refactors everything else. Since alpha has no migrations, fresh data is allowed. That is what makes a store replacement cheap.

---

## 2. Target architecture for alpha

### Crates and dependency direction

```
hull-core      ids, messages, domain records, pure validation      (~3K prod)  no IO, UI, device or provider code
hull-store     ~19 plain tables, one Mutex<Connection>, WAL         (~8K prod)  sync; no project-file IO
hull-providers adapters (Anthropic, OpenAI Responses, OpenAI-compat), auth + Keychain,
               model catalog, fallback classification              (~5K prod)
hull-mcp       rmcp sessions shared across seats                    (~1K)
hull-voice     local Parakeet transcribe and model install (feature "transcribe", used behind the app's "voice")
hull-runtime   the harness: agent_loop, tools/, prompt+compaction, hooks/skills/commands,
               scheduler, away+briefing, user-model rewrite, web    (~16K prod + ~6K tests)
hull-cli       `hull -p`, `hull run`, `hull auth`, `hull init`, used subcommands (~3K)
hull-app       GPUI Workspace shell + one Entity per destination    (~30K prod)
(optional) hull-ui  theme tokens + shared components, like zed/crates/ui  (~3K)
```

The rule for surfaces: hull-cli and hull-app depend only on hull-runtime's public API and on hull-core DTOs. Neither may name a hull_store type, including through re-exports.

### Runtime modules (target)

- `agent_loop.rs`, about 1.2K LOC. One loop: build the prompt, maybe compact, stream the provider (falling back on rate limit, transient error or max tokens), run tools, append to the transcript, repeat until there are no tool calls or the turn limit is reached. `turn_loop.rs` is kept as it is.
- `tools/`: one file per tool family behind `RuntimeTool { name, schema, scope: Host|Project|ProjectLead, execute }`. Dispatch is at most 150 LOC.
- `prompt.rs`, `compaction.rs`, `hooks.rs` (pure decisions) and a small `hook_runtime.rs`. Skills and commands live here, and so does slash-command expansion, so every surface gets it.
- `scheduler.rs`: one task that admits due routines, dispatches tasks whose `wake_at` has passed, and derives idle state.
- `runs.rs`: ActiveRun `{ token, owner, project, done }`, a per-seat busy set, and a TaskTracker for shutdown.
- `fallback.rs` (or it lives in providers), `seat_messages.rs`, `user_model.rs` (profile rewrite), `away.rs` and `briefing.rs`.
- `lib.rs` only declares modules and exposes the facade, at about 150 LOC.

### Store tables (about 19)

`projects(root NOT NULL)`, `pods`, `seats` (model, max_turns, working_dir, lifecycle, last_active_at, todo_json, context_start_seq), `missions`, `slices`, `tasks` (state queued|claimed|running|blocked|done|cancelled, owner_seat, handed_off_from, done_condition, outcome, evidence_json, accepted_at, wake_at, routine_id), `runs` (state running|done|failed|cancelled|interrupted, model, attempt integer, started_at, ended_at, routine_id, error), `messages` (run_id, seq, seat_id, created_at, json), `pending_messages`, `usage` (real columns), `decisions` (one mutable row each, with routed_to_seat), `routines` (next_due_at), `away_intervals` plus a `settings` singleton, `user_profile` plus optional history, `user_evidence`, `activity` (IDs and a short summary only), `drafts`, and `portable_definitions`. Each `CREATE TABLE` carries a `-- GOAL n` comment.

### Data flow

```
view action -> Runtime intent method (send_to_seat, start_work, answer_decision, set_away ...)
   -> runtime picks IDs -> agent_loop / store (spawn_blocking)
   -> RunHandle (mpsc deltas for that run)  +  one broadcast<RuntimeEvent> for coarse invalidation
   -> app Entity models (ProjectModel, SeatModel, InboxModel) re-read snapshots -> cx.notify
On Lagged: re-read the snapshot. On restart: one UPDATE marks running runs interrupted and
appends a synthetic "interrupted, outcome unknown" tool_result for any unmatched tool_use.
```

Each surface owns one tokio runtime. The app keeps `runtime_host.rs`, as Zed does with `gpui_tokio`. The CLI uses `#[tokio::main]`. The runtime spawns its scheduler on the handle it is given.

### Invariants that must survive every deletion

1. File edits and patches reject files changed since the authorized read. Mutation serialization uses one shared synchronous mutex inside blocking store work; no mutex is held across `.await`.
2. File writes are atomic (temp file plus rename).
3. A tool call from an interrupted run, or from an attempt that already dispatched a tool, is never re-dispatched automatically. Fallback only retries an attempt that dispatched no tool.
4. Secrets never reach transcripts, logs, error text or headers.
5. File tools are unrestricted by default. When the planned project-folder limit is implemented, it must reject escapes outside the selected project root, including through symlinks.
6. Agent-supplied URLs and paths shown in the Inbox are sanitised and confirmed before they are opened.

---

## 3. Complete change list

### Near-term cuts

- **P2-17 · Runtime:** Collapse redundant `generation_admission.rs` admission and project single-flight machinery. Preserve shutdown drain, rejection of late writes and one MCP child.
- **P2-23 · Runtime:** Consolidate duplicate `tool_dispatch.rs` paths without weakening distinct Host, trusted BuiltinWeb or MCP checks. Keep web provenance, MCP project/session/catalog identity, hooks, targets, cancellation, read-before-edit and skill validation.
- **P2-14 · App + Runtime:** Move remaining orchestration and read admission from `crates/app/src/runtime_data` into Runtime; preserve scoped snapshots, exact counts, paging and stale-response protection.
- **P2-09 · Store:** Simplify decision cursor state around `decision/commands.rs`; preserve manual answers, full override reasons, Away, drafts and transactional continuation.
- **P2-16 · Store:** Remove demonstrably redundant CommandId and CAS checks, starting in `generation_admission.rs`. Preserve Run Now and decision Retry identity, edit and admission fences, pending sends, drafts and atomic writes.
- **P2-10 · Store:** After #4428, remove only proven duplicate reads or serialization in `todo.rs` and `seat_model.rs`. Retain model/todo CAS, revision-bound paging, next-turn promotion, and draft, edit and admission safety.
- **P1-07 · Cleanup:** Simplify `shell/destination_persistence/restore.rs` without racing mounted shell state; retain deterministic stale-read coverage. #4444 removed `AppLaunch.fixture`; keep `AppShell.capture_mode` until a replacement preserves mounted behavior.
- **P3-23 · Cleanup (picker), App (composer):** Collapse duplicate picker projections in `model_picker/choices.rs`. Preserve the selected provider/model route and cached rows during refresh; unify configured/discovered rows and match picker and slash-skill states to live FigCraft.

### Remaining harness and store work

- **P2-44 · App/Cleanup:** Move only concrete behavior-equivalent non-text shortcuts to GPUI actions. Keep priority-, hold- and key-up-sensitive paths in their existing handlers, including RoutineEditor Escape and Settings arrows. Preserve overlay priority and editable bindings.
- **P2-11 · Store + Runtime:** Remove only demonstrated duplicate scheduled-path work. Keep routine identity, dispatch eligibility/deadline and recorded interruption separate from task state; preserve atomic due advancement, one scheduled task, catch-up, DST skips and no replay. Do not add task state or change Run Now identity or decision wakes. Follow up cross-project save: switching projects discards the form and Retry, even before a RoutineId exists; the earlier save may still have landed.
- **P2-15:** Hide `Store` and `StoreError` from the Runtime constructor, classifiers and fixtures only where a production replacement removes the dependency without shifting imports or adding a test-only builder. CLI `/init` already validates its project root locally (#4231).
- **P2-20:** Consolidate StoreError variants with their callers; preserve public classifications.
- **P2-51:** Implement and verify Hull direct access to project-scoped MCP using existing project, session and root guards. Built-ins and cross-seat user skills are covered. Refusal-labelled bound-root MCP and the optional project-folder file-tool limit (#3283) are outside alpha.
- **P2-53:** Address full-array rescans and unbounded single references in outcome evidence paging. Preserve authorization, continuation and explicit resource errors; do not restore the former 64 KiB declaration/finalization cap.
- **P2-71:** Simplify team definitions and work admission. Preserve next-turn model behavior, stable IDs, project ownership, collision and active-work checks, and the team-file UX.
- **P2-72:** Reduce remaining Inbox, Away, Learned and Routines ledger and cursor machinery through P2-09 and P2-11; preserve behavior and FigCraft.
- **P2-73:** Finish unifying tools and run lifecycle across seats, chat, providers and composer; preserve FigCraft, edit/restore draft ordering, shutdown drain and MCP-child safety.

### Remaining app and design work

- **P2-43:** Move destination state into its view entities and stop mirroring sidebar state in `shell.rs`.
- **P2-74:** Keep the accessible opaque palette until native in-content glass is supported. Revisit only a concrete behavior-equivalent action cut or supported native material; no simulated glass or dispatch workaround.
- **P3-18:** Address only reproduced Welcome differences after #4397: [signed 760 dark comparison](https://github.com/tayoonabule/hull/pull/4397#issuecomment-7203396367) found a taller composer, broader resting glow, heavier placeholder/card text, tighter no-model chip and different rail glyphs. Retain the current suggestion card typography and inset: [#4441](https://github.com/tayoonabule/hull/pull/4441#issuecomment-7205169613) aligned the 13 pt semibold title size, and the remaining weight/inset differences do not justify overriding shared tokens. Do not add an overlay to approximate progressive glow. Check rail scale/pitch and Hull layout against FigCraft in light, wide, closed, hover, native focus and scroll states; do not redo the layout.
- **P3-21:** Verify both composer focus treatments in native light and dark, including keyboard vs pointer and reduced motion. Use opaque blue/white Send as the alpha fallback (#4414), with inset keyboard ring, Disabled/Stop and separate composer focus. Keep the final shared glass Send design open (threads `128849023468` / `128849023462`); no approved glass candidate, gradient/glow workaround or parallel implementation. Compare the fallback on the signed merged build against master `64424509657`. Match the active recording Stop to solid status red with a contrast-aware icon (`64424530641`); leave the agent-run Stop unchanged.
- **P3-24:** Keep foreground Shell Running header-only (`562640749969` / `562640749995`): signed `fa234860b` showed the same expanded row display its marker only after completion. Do not add foreground Shell streaming or redraw Running. Use the running-with-output references (`128849024724` light / `128849024748` dark) only for tools proven to emit visible partial results. Verify redaction, reduced motion and narrow reflow separately. Keep the Compaction divider, not the obsolete hidden summary or its toggle. Match Follow latest glass in Default/Hover/Pressed/Focus (`64424539236`) where native in-content material is supported; preserve its focus stroke and accessible fallback without simulating glass.
- **P3-26:** Fix the reproduced Work Plan clipping at 760×480 on signed `702c4afdc`: bound the existing popover so wheel and Tab can reveal Load more; Return appends once without losing focus to the transcript or jumping to the top. Compare the seat breadcrumb and remaining Work Plan states against live FigCraft, including native loading.
- **P3-27:** Simplify OAuth in `openai_siwc.rs` without changing provider behavior, losing credentials or automatically retrying sign-in.
- **P3-28:** Verify Settings catalog journeys for configured OpenAI, Anthropic and OpenAI-compatible routes. Keep one renderer and the shared latest-per-family filter, with older selected models still visible. Mounted coverage is partial; an unlinked scratch account does not establish a catalog failure.
- **P3-30:** Verify native reduced motion at launch and on window activation; keep one shared timing set for transcript scrolling.
- **P3-31:** Verify an independent JPEG send and seat-chat PNG/JPEG sends with a configured provider, plus unsupported-file, provider-error and remaining FigCraft states. Signed `1f419379d` verified generic/image copy, scoped draft and oversize replacement; native Hull PNG already worked. Do not repeat the copy pass.
- **P3-34:** Verify native Show more appends conversation evidence without duplication and Retry cannot reopen a stale revision or bypass authorization. Signed scratch builds showed distinct named files, readable conversation text and the unsupported archive fallback (`e9552658a`); changing selection dismissed the old Retry, and Retry reopened the restored file (`d5ee849a2`). Full FigCraft parity remains unverified.
- **P3-36:** Consolidate notices into shared informational toasts; retain existing Retry, drafts and durable activity until recovery is available at its source. Do not repeat the native picker Retry probe without a deterministic trigger. Reproduce expand/scroll jumps on newest main before changing them; keep distinct GPUI scroll calls absent a reproduced defect. Keep accessible tabs/segments without simulated refraction or a new native overlay where GPUI lacks in-content material.
- **P3-38:** Use one read-only panel for confirmed local links and project-tree selections, reusing Markdown, text and PNG/JPEG. Preserve draft, scroll and return focus, originating project and authorization; no remote prefetch or expanded file-tool/MCP scope. Provide external open for unsupported files and plain Retry for read failures; no file management. Keep titlebar Folder as the entry when the File browser is closed; hide only that redundant control while the browser is open (FigCraft `128849024834`). Retain Lucide `panel-left` (14 px in the existing 24 px control, selected styling unchanged) for Show/Hide project files within the preview. Verify closed → open → close at wide and narrow widths with the existing header follow-up. In Source view, use the tokenized line-number gutter (master `128849023514`): fixed horizontally, synced vertically with source. Center loading, read-error and unsupported groups within the reading area (live status frames starting at `562640741005`); preserve existing actions. Match the shared 56 px file header with icon well, filename/path and unchanged actions (master `562640739724`, thread `128849024772`). Check tree navigation, open, close, resize and all three status groups in wide/narrow light/dark against live FigCraft (toggle master `562640739724`, thread `128849023465`; wide `562640739735`/`562640742293`, narrow `562640743557`/`562640746538`).

> **FigCraft reference:** Use the live “Hull · Product design” document, saved at `/Users/light/Documents/Hull-design/Hull · Product design.figcraft`. The [historical frame, thread and approval index](https://github.com/tayoonabule/hull/blob/d30aacec55eb777f886ce0e04f267983b121517e/docs/alpha-audit.md#3-complete-change-list) covers the sidebar, shell, Settings, composer, menus and transcript. Those references are not a second work list or evidence of app parity.

## 4. What to keep

**Architecture and runtime**
- The crate dependency direction. Runtime as the single facade.
- `bounded_process.rs`, one spawn path with process-group kill.
- `turn_loop.rs`, compaction as a plain summarize with tool-output pruning, and queued mid-run seat messages (GOAL 5).
- Route fallback on RateLimited, Transient and MaxTokens.
- `tool_schema.rs` as the one schema check.
- The pure `hooks.rs` decision functions. Skills, commands and hooks read standard file formats, with no plugin platform.
- `project_file_read/open.rs` symlink-escape rejection, the `project_apply_patch` parse/write split, ripgrep-crate search, and web_fetch DNS pinning with the local-redirect block.
- `examples/footprint.rs` and the footprint baseline as a number.
- Production code with effectively zero unwrap, and behaviour-sentence test names.

**Store**
- One SQLite file, WAL, `foreign_keys=ON`, an exclusive fs4 coordinator lock with its clear error, and a synchronous Store called through `spawn_blocking`.
- Fresh-schema-only initialisation from one SQL file.
- Enum CHECK constraints, the transcripts `(run_id, seq)` shape, the partial-unique-index idea, and the projects, pods, missions and slices tables.
- Durable todos with one active item, the mutex-hold warning, and typed StoreError with `is_kind`.

**Providers, MCP, core, voice**
- The object-safe Provider trait with its cancellation contract, the SSE decoder, retry-after and rate-limit parsing, bounded body reads, and integer pricing stamped with the catalog revision.
- The cross-process OAuth refresh lock, SIWC JWKS validation, Hull-owned Keychain, and redacted Debug output.
- rmcp with `reinit_on_expired_session=false`, catalog-revision guards, and shared MCP sessions (GOAL 13).
- `opaque_id!` UUIDv7 ids, Scope parse-don't-validate, every DomainEvent having a producer, and core with no IO.
- Local Parakeet transcription with SHA-pinned archives, and cpal plus ringbuf capture.
- The jiff bundled tz and the DST rules in DECISIONS.

**App and UX**
- Major surfaces already as Entities. gpui-component Input, Button, PopupMenu, Tooltip and Kbd. Transcript and file viewer Markdown use `gpui_kit::base::text::TextView` directly.
- `format.rs`, `list_nav`, `list_state`, `theme.rs` tokens with increase-contrast, the token ratchet, and the editable keymap feature.
- tokio confined to one runtime thread bridged into GPUI. `panic_log.rs`.
- Offscreen capture as an opt-in feature, `scripts/ui-capture/dev.sh`, and the `capture_seed` example.
- Honest unknown states ("Cost unknown", "at least $X", skeletons). Status dot only when running. Inbox J/K, number keys, Enter and Esc. Stop replacing Send. Drafts surviving restart. Copy on turns and code.
- The context ring with cache hit rate, the 720px chat column, the compaction divider, one autonomy switch and no approval gates, the plain-wording and no-em-dash rules, independent visual and behavior review, and the Cmd-K palette with no-match guidance. Chat-completions can report total prompt tokens while the ring is omitted: transient usage retains normalized input and optional cache fields, not the reported total, and the ring requires both cache-read and cache-write counts. Do not infer an omitted cache field as zero.
- Inbox link safety: URL confirmation, `safe_reference_text`, sanitised references.

**Tests and tooling**
- fmt and strict Clippy on PRs, SHA-pinned actions, the pinned toolchain, and `[lints] workspace = true`.
- Real-binary CLI tests, crash and restart child-process tests, the store single-instance test, the real MCP stdio fixture, and `smoke.sh`.

**Docs**
- The GOAL capability list and alpha bar. The AGENTS product principles (`:9-11`, `:72`, `:81-83`) and Rust rules (`:86-89`, once enforced). The DECISIONS entry format and its core calls.
- Screen specs as one-page targets, `patterns.md`, the ia.md job-to-reference mapping, the Mobbin references, and the README structure.
- The slice 14 direction (delete bias, line budgets).

---

## 5. Alpha release checklist

**Build and distribution**
- [x] Verify the exact downloadable artifact, source SHA and applicable CI; clearly label ad-hoc signing, lack of notarization and platform requirements. (QA verified checksum and signature of dev-000315 against its source SHA and CI; ad-hoc signed, not notarized, macOS 26+, Apple Silicon.)
- [x] Release binary loads no dotenv or `CARGO_MANIFEST_DIR` paths.

**Install and first run**
- [x] A downloaded zip installs and opens using the documented ad-hoc macOS steps; report any Gatekeeper interaction honestly. (Gatekeeper blocks the first open; the dialog's default button is Move to Bin, so the steps say: choose Done, then Privacy & Security -> Open Anyway. Done by the owner and by QA.)
- [x] First run reaches Hull chat, connects a provider, sends and continues without requiring a project; Open folder remains available (P3-01, P3-02). (QA: signed main `12b72e96b`, fresh setup with real provider auth: GPT-6 Luna answered twice in Hull chat with no project; Open folder visible. A real-data copy also opened to Hull chat and continued. Evidence: `/Users/light/.openrig/evidence/hull/p4-03-current-main-20261125`.)
- [x] The README quick start works for someone outside the team. (QA followed it from a scratch clone, fixed the path in #3817; provider sign-in is the owner's one-time step.)

**Data safety and restart**
- [x] Killing the app mid-tool and relaunching marks the run interrupted. The next provider request is well-formed, and the tool is not re-run.
- [x] Secret-pattern grep: the operator reports zero hits in the real Hull data directory, including SQLite/WAL, artifacts and panic log; #3796 found none in a fresh no-provider scratch CLI status run. This is a pattern-limited scan, not proof against unknown credential formats; network headers and provider errors were not independently inspected.

**Crash and error handling**
- [x] `panic_log.rs` writes a bounded, redacted panic file. No `unwrap` or `expect` in production code (lint deny, P0-13).
- [x] No unlogged `let _ =` on fallible calls. Provider errors show the provider's own scrubbed message.
- [x] One plain message for runtime start failure, with expandable details. No internal vocabulary in user copy (P3-10). Signed main `ea1c6d4ff`, scratch data path was a regular file: one plain summary and expandable, specific details; collapsed and expanded captures at `/Users/light/.openrig/evidence/hull/p3-10-startfail-current-main-20261125/`.

**Performance budgets** (targets in architecture.md, measured by the footprint example and a 50k-event store test)
- [x] Cold launch to first usable frame: five scratch launches of `e2e3b042` had a tracing-span median of 882.671ms, all under 2s; Welcome was observed without resizing. No startup stall was observed in this batch; the earlier intermittent stall's cause remains unknown.
- [x] Per-seat RSS is no worse than the baseline of about 267 KiB per added seat plus 20%: `5139f930` measured 64.0 KiB at 5 and 56.4 KiB at 20 seats against a 320.4 KiB limit.
- [x] Idle CPU is near zero: five-sample medians at 1, 5 and 20 seats were 0.397%, 0.394% and 0.396% on `5139f930`.
- [x] No 250ms polling (P2-13). The sidebar refresh retry loop is gone (#3834); a source grep on main 00607c0 leaves only voice timing and a test timeout. (dev-cleanup, QA)
- [x] At 50k events: the first transcript page and chat history page load in under 20 ms (measured 0.3-0.7 ms), and the Away briefing in under 100 ms (measured 65 ms, down from 160 ms). Loading all 50k messages at once (156 ms) is not a user path. No store call holds the mutex over 100 ms in debug. (Measured by dev-store on main 00607c019; targets set by the product owner on 25 Nov.)
- [x] Per-tool-call overhead: a scripted project glob at `b077d47b8` made two Store calls, one to persist the assistant tool-call message and one to persist its result; dispatch and post-tool hooks made zero with no hooks configured. No write-ahead ledger calls. Other tools and configured hooks can make their own Store calls.

**Capabilities (GOAL acceptance)**
- [x] Hull chat delegates, shows delegation rows and answers questions inline (P3-03). (QA, signed shared build 9c275c96 on a copy of real data: delegation row 'Messaged QA helper', inline question, answer and continuation verified.)
- [x] Inbox answer routes back. Away mode answers, logs its reasoning and shows the briefing. Signed `69c731416`, real-data copy: Inbox answer Hi reached Hull; Away chose Brief with reasoning and showed it in the return briefing (exit queue row `qitem-20261124033647-f0c71ca352036d88`).
- [x] A routine wakes a dormant seat, and the result lands in the inbox or briefing (P2-11).
- [x] Per-seat and per-mission cost and cache hit rate are visible for the default models.
- [x] `hull -p` pipe mode works headless: 17 focused CLI tests passed on `23bdd6db`, including a local mock provider, piped context and a second turn.
- [x] Voice dictation works with the `voice` feature on. On signed build 9c275c96, acoustic loopback (not a human voice) produced editable text: “Hull voice test one two three” was transcribed as “Hall of voice test one two three”. Existing model and microphone permission were available; installer and permission prompts were not exercised. Missing-model and existing-model-no-network tests passed.
- [x] The manual pre-release `smoke.sh --real-model` passed on `12b72e96b` using OpenAI `gpt-6-luna`, low effort, with a signed CLI and scratch data. Evidence: `/Users/light/.openrig/evidence/hull/qitem-20261125085303-f22a7d27dc8a22ec/smoke.log` (P4-03).

**Docs and repo hygiene**
- [x] About 9 maintained docs, link check green, no `missions/` and no ADRs (P0-17 to P0-19).
- [x] README screenshots are recaptured from release source SHA da138e034 (dev-000354), using a seeded offscreen development build, not the downloadable binary (P3-13).
- [x] CI green with PR tests, the ratchet script and the lint denies, and ratchet baselines no worse than at freeze. (Verified by review-code: main Rust CI run 45571739602 green on da138e03, fmt, clippy, ratchet, tests; no baseline counter worse than at the freeze, e.g. store_error_variants 107->70, too_many_lines 466->305.)

---

## 6. Open questions only the owner can decide

| # | Question | Recommendation |
|---|---|---|
| Q7 | Should user-model learning default to on? | On by default, with a visible off switch in Settings. "Use" follows away mode. A model that does nothing by default cannot deliver away mode. |
| Q12 | Hull chat home vs "Hull" naming: keep "Hull chat" as the sidebar label? | Keep "Hull chat" per GOAL, use "Hull" only for the app, and never name a demo project "Hull". |
| Q13 | Delete `docs/adr/` and fold still-true lines into DECISIONS, and remove `project.yaml` if OpenRig no longer needs it? | Delete the ADRs now (they actively defend machinery being removed). Leave `project.yaml` until the rig is confirmed to no longer read it. |
| Q14 | After the alpha tag, carry `user_profile` and `routines` across schema bumps? | Yes, with a plain SQL copy of those two tables (not a migration framework). Everything else may still start fresh. |
| Q15 | Keep the full shortcut recorder or editor for alpha? | No. A read-only list plus "Open keymap file". Rebinding still works through the file. |
| Q16 | Which CLI subcommands stay (`seat send`, `transcript`, `inbox`)? | Keep any subcommand referenced by scripts or the rig. Fold the rest into `hull -p` flags. Decide after the grep in P2-31. |

## 7. Gate and restriction inventory

The owner requested this inventory, including justified and uncertain restrictions. It is not a release gate. Entries describe observed behavior at the cited revision, not proof that a restriction is effective on every path. Keep required safety invariants when removing an unsupported restriction.

### Store and decision paths

Reviewed at `76a0f4d87`; paths below are under `crates/store/src` unless stated otherwise.

- **Uncertain:** `decision.rs:106-115` permits only User to read Host decisions, introduced in `ad117540f` (#3261). The current Runtime Away tool supplies User on this path, so an effective agent-facing denial is not established.
- **Uncertain:** `briefing.rs:66-69` permits only User to read the return briefing, introduced in `ed79ca639` (#303). GOAL 10 specifies a user briefing but does not explicitly prohibit agent reads; current Runtime supplies User, so an effective denial is not established.
- **Uncertain:** `work_lifecycle.rs:189-203` limits task execution input to User. The extraction is `da5ac2be0`; earlier policy origin and whether other delegation paths make this restrictive remain unverified.
- **Justified:** `work_lifecycle.rs:10-16` requires explicit User work acceptance, as required by DECISIONS. `away.rs:28-32` and `decision/commands.rs:293-298` enforce the user-controlled Away switch and prevent automatic answers while it is off, per GOAL 10.
- **Justified integrity:** `pending_messages.rs:130-155` checks sender run ownership and target membership; `todo.rs:95-102` checks owner and live run. These prevent impersonation and wrong-target writes, consistent with P2-51.
- **Not an effective lead-only gate:** `todo.rs:30-41` limits a Seat actor's ordinary API to itself, while User can read an authorized project; origin `bedcb0c93` (#503). `todo.rs:58-70` and `crates/runtime/src/team_composition/reads.rs:410-420` also allow another validated project run owner to read a seat plan. The `for_project_lead` name is stale.
- **Uncertain limits:** `decision.rs:13,114` caps authorized projects at 10,000; `todo.rs:90-94` and `crates/core/src/todo.rs:6` cap a serialized plan at 1 MB. Origin and necessity were not established; assess against GOAL 20 without assuming either is an authorization gate.

### Runtime and tools

Reviewed at `e9cc76564`; paths below are under `crates/runtime/src` unless stated otherwise.

- **User choice:** GOAL 10 and DECISIONS reject a general per-action approval or ask-first gate for ordinary work, including shell and configured MCP. `tool_dispatch.rs:48-107,236-353` applies identity, scope, schema and cancellation checks, not an interactive approval. Configured `PreToolUse` hooks may deny or transform calls (`hooks.rs:327-358`, `hook_runtime.rs:282-300`); hooks are an intended capability, not a default permission screen.
- **User choice:** `project_file_read/paging/tests.rs:160-178` accepts parent, absolute and symlink paths under the default OS-user file scope. DECISIONS makes the optional project-root limit default-off and planned; do not describe current file tools as a sandbox.
- **Narrow privacy controls, P3-24:** `project_shell.rs:295-332` provides a bounded environment, `bounded_process.rs:67` clears the inherited environment, `crates/providers/src/route.rs:47-70` redacts route Debug output, and `web_fetch.rs:23-27,133-164` rejects credential-bearing URLs and filters targets. These do not universally sanitize arbitrary tool output. `crates/app/src/transcript/presentation/tool_calls.rs:217-254` can expose arbitrary results despite the broad `docs/RUST.md` secret invariant; do not claim universal protection.
- **Technical boundary:** process cancellation and timeout kill process groups; `bounded_process.rs:431-455` and `tools.rs:509-515` disclose that descendants using `setsid` may escape. Foreground shell has no timeout unless supplied (`project_shell.rs:53-63`). Fixed-executable bounded processes and environment filtering are safety boundaries, not interactive approval gates.
- **Uncertain limits, possible GOAL 20 gap:** `shell.rs:12-14,58,205-233,415-420` limits active shells to 128 and retains a 64 KiB output ring; older bytes are marked as a gap but cannot be recovered by cursor. GOAL 20 requires visible and continuable truncation; assess that mismatch. `hooks.rs:10-11,235-242` defaults hooks to 60 seconds with a 24-hour maximum and 64 KiB output. The exact numeric origins for those limits were not established; do not remove them blindly.
- **Bounded and disclosed:** `web_fetch.rs:23-27` limits input to 2 MiB, output to 80 KiB and duration to 30 seconds, alongside local-target protections. `project_file_read/paging.rs:9-10,31-56` uses 64 KiB continuation pages with version and offset; `project_search.rs:199,282-299` skips files over 1 MiB and reports them. Recheck that continuation and disclosure meet GOAL rather than assuming a cap is an approval gate.

### Settings, visual verification and release

Design reviewed `a81bdce36`; classification of audit-only requirements is not a decision to remove them.

- **Justified:** GOAL and AGENTS require screen specs, independent comparison with approved designs using actual app evidence, proportionate checks for focused fixes, keyboard and focus states, confirmation of agent-supplied URLs and paths, scratch test data, and no silent deletion. Report unobserved accessibility behavior rather than assigning a numeric score.
- **Justified:** GOAL and DECISIONS limit manual team controls to seat provider/model, require no ordinary-work approval list, protect credentials from transcripts and errors, and require local voice without silent upload. A model download requires an explicit user action.
- **Audit-authored, authority uncertain:** P3-20 asks for representative Settings captures, relevant keyboard and accessibility checks, and restoration of the last Settings page. No GOAL requirement for persistent last Settings page was found; #3433 preserves the page during the view lifetime, not demonstrably across restart.
- **Audit convention:** P3-20 frame classifications distinguish approved, proposed and obsolete work; GOAL does not independently require owner approval of each frame. The previously held Voice states were subsequently approved in the shared snapshot according to the operator; individual later error-copy adaptations were not separately illustrated.
- **Design-authored, uncertain:** provider marks were omitted over vendor trademark concerns, documented in `docs/design/screens/settings-shortcuts.md`. The design frames show marks; no GOAL or DECISIONS prohibition was found. Assess actual licences and the approved design rather than treating the concern as an automatic gate.
- **Design choice, now implemented:** an empty or incomplete Voice model folder has no removal control; the explicit Download again click replaces it, and only an incomplete model that carries Hull's own NOTICE.txt (or an empty folder), after the new one is downloaded and verified (#3522 installer). Links, plain files and model-named files with no Hull NOTICE.txt are left untouched and shown that way from first render. Nothing is removed on page open.
- **Script limitation:** `scripts/ui-capture/capture.sh:66-77` rejects unsigned and ad-hoc binaries. This is not a blanket signing gate. The user directs use of the existing shared signer when available and already authorized, without Keychain prompts or new credential authority; use another safe scratch route or report a concrete blocker if unavailable. An unlocked desktop can be a real environment constraint, not a universal approval rule.
- **Corrected assumptions:** absence of an accessibility-tree ref alone does not establish a product accessibility defect; a signing requirement for P3-18 review and a 45px density requirement were retracted. Native interaction and actual design parity still require evidence.
- **Applicable scope:** #3433 Settings and #3434 Hull welcome are material screen restructures and need independent comparison against approved designs and actual behavior. #3424 existing overlays, #3456 rail spacing and the #3543 Voice install card are focused changes; use proportionate evidence. P3-17, P3-18, P3-20 and P3-23 retain their own open behavior until demonstrated.
- **Approval supersedes stale labels:** the user approved all designs in saved snapshot `6a3ec08b2d07e63011384e2c09f19145197b593106e06b8efc23faaa05008eb6`, including saved Voice install, first-run and rail examples called proposed above. This does not prove implementation parity or approve later separately authored error copy, and does not revive explicitly obsolete hidden compaction summaries.
- **User choice:** #3454 replaces the earlier local-build-only release restriction with labelled ad-hoc, non-notarized prereleases. Verify each artifact against its own source SHA and applicable CI, not an unrelated newer main run.

### Team process

Process review at `e9cc76564`; current GitHub policy APIs returned 403, so server-side protection cannot be inferred from local text.

- **Required:** CI runs fmt, strict Clippy, full `scripts/check` and workspace nextest; main downloads require successful CI for the exact source SHA and immutable release tags. Clean-install core-loop evidence is an alpha acceptance requirement, not a prerequisite for unrelated source review or artifact inspection.
- **Uncertain review enforcement:** DECISIONS says one review while AGENTS calls review advisory; the user explicitly requested independent review. Branch-protection and ruleset APIs returned 403, so actual server-side approval requirements are unverified. Honor real protections without inventing a GitHub approval.
- **Stale queue holds:** #3444 is merged despite a retained release hold; #3424's integration row cites an older head; #3335 was merged despite old slot wording. #3447's test-only repair row is blocked on its own green CI even for further investigation; verify that dependency rather than extending it to all work. Reconcile each against current evidence.
- **Stale signing recommendation:** the old Developer ID decision request and audit signing recommendations do not gate the user-authorized ad-hoc prerelease. Developer ID and notarization remain distinct product choices, not silently completed.
- **Removed invented hold:** a blanket freeze on independent merges while main CI was red appeared in `~/.config/openrig-pi/teams/hull/landing-policy.md`; it was removed after the user requested an inventory. Exact-head required CI and independent review still apply. Investigate main failures and revert causally implicated changes when warranted.
- **Superseded:** the old local-build-only release restriction was replaced by the user's authorization for ad-hoc main downloads in #3454. The team culture was corrected; published artifacts still need source-SHA and applicable CI verification.
- **Corrected:** a lead-only Away profile hold was withdrawn after the user clarified that Away profile context is intended for all seats. #3451 implements that behavior; no new provider or seat distribution restriction was authorized.
