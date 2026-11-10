# Hull alpha audit: the complete change list

Pinned tree: `4887c8c3a`. Eight areas were audited and each finding was verified independently. Where a reviewer revised a finding, the revised severity and fix are used. Findings the reviewers added are included. Nothing was refuted. Every finding ID appears once below, and duplicates across areas are merged into one item that keeps all their evidence.

---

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
- The Anthropic subscription path sends a Claude Agent SDK identity, which contradicts DECISIONS.md.
- There is no licence and no third-party notices, yet release.yml already publishes on any `v*` tag.
- The app is signed with an Apple Development identity and is not notarised, so Gatekeeper blocks it on other Macs.
- The committed cargo config hardcodes `/Users/light/.hull-target` and makes sccache mandatory.

### LOC per crate (total, including tests)

| Crate / area | Today | Alpha target | What mainly changes |
|---|---:|---:|---|
| hull-runtime | 69,630 | ~22,000 | Delete the effect ledger, reconciliation, idle machine and seat control. Use one Tool trait and one turn loop. Move the CLI and voice out. |
| hull-cli (new) | in runtime | ~3,500 | Mechanical move of `cli/`, `bin/`, auth arguments, dotenv and tracing init |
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
hull-voice     capture + local Parakeet transcribe (feature "voice") (~1.5K)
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

`projects(root NOT NULL)`, `pods`, `seats` (model, max_turns, working_dir, lifecycle, last_active_at, todo_json, context_start_seq), `missions`, `slices`, `tasks` (state queued|claimed|running|blocked|done|cancelled, owner_seat, handed_off_from, done_condition, outcome, evidence_json, accepted_at, wake_at, routine_id), `runs` (state running|done|failed|cancelled|interrupted, model, attempt integer, started_at, ended_at, routine_id, error), `messages` (run_id, seq, seat_id, created_at, json), `pending_messages`, `usage` (real columns), `decisions` (one mutable row each, with routed_to_seat), `routines` (next_due_at), `away_intervals` plus a `settings` singleton, `user_profile` plus optional history, `user_evidence`, `activity` (IDs and a short summary only), `drafts`, `undo_files` (only if CLI undo stays), and `portable_definitions`. Each `CREATE TABLE` carries a `-- GOAL n` comment.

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

1. File writes are serialised per project, using a plain per-project mutex.
2. File writes are atomic (temp file plus rename).
3. A tool call from an interrupted run, or from an attempt that already dispatched a tool, is never re-dispatched automatically. Fallback only retries an attempt that dispatched no tool.
4. Secrets never reach transcripts, logs, error text or headers.
5. Escapes outside the project root and through symlinks are rejected.
6. Agent-supplied URLs and paths shown in the Inbox are sanitised and confirmed before they are opened.

---

## 3. Complete change list

Format for each item: **ID**, severity, kind, effort. Then the source findings it merges, the evidence, the fix, and its dependencies. Effort scale: S (hours to 1 day), M (2 to 4 days), L (1 to 2 weeks), XL (more than 2 weeks).

### Phase 0: freeze, rules and cheap blockers

Do these first. Most are small, and several stop real damage now.

**P0-01 Fix the schema-reset identity check before any further schema bump**, blocker, fix, S
- Merges: STORE-01, ARCH-M1.
- Evidence: `store/src/persistence.rs:117-122` decides "is this a Hull DB" by looking for a `receipts` table. Commit `edce3a738` dropped that table at v66. On a version mismatch with no match, `open()` returns SchemaVersionMismatch (`:64-67`). The only test (`:293-313`) uses a fixture that still has `receipts`.
- How: set a fixed `PRAGMA application_id` in `initialize_schema`. If the id matches Hull and `user_version != CURRENT`, reset. If the id is not Hull and the file is not empty, reject. Delete `is_hull_store`, `HULL_LEAD_SCHEMA_VERSION` and the column list. Add one test that creates a store, sets `user_version` to CURRENT-1, reopens it, and asserts a reset. About 40 LOC.
- Depends on: none.

**P0-02 Alpha data policy: move old data aside instead of deleting it**, high, rule, S
- Merges: ARCH-M2.
- Evidence: `persistence.rs:70-76` calls `remove_file` on the DB and the WAL/SHM files on any version mismatch, with no notice. The schema is at v66, and the last four schema commits each bumped it.
- How: rename the old file to `hull.sqlite3.v<N>.bak` (keep one) and show a single notice in the app. After the alpha tag, add an AGENTS.md rule that a schema bump must copy `user_profile` and `routines` across with plain SQL. About 40 LOC.
- Depends on: P0-01.

**P0-03 Anthropic subscription requests impersonate Claude Agent SDK and Claude Code**, blocker, fix, S
- Merges: PRV-01, DOC-01.
- Evidence: `providers/src/adapters/anthropic.rs:45-47` defines the beta header `claude-code-20250219,oauth-2025-04-20` and the system string "You are a Claude agent, built on Anthropic's Claude Agent SDK.", injected at `:248`, `:355`, `:454` and asserted in `anthropic_oauth_tests.rs:389-395`. The client ID and scope `user:sessions:claude_code` are at `anthropic_oauth.rs:16,20`. This contradicts DECISIONS.md:16 ("never sends their identity") and PROVENANCE.md:25 and :39. PROVENANCE.md:43 says the identity was added as a 429 probe whose live outcome is still pending.
- How: this is an owner decision (see Q1). Recommended: remove the identity and the beta header, and support Claude through an API key or Console credits. Drop the unused scopes. Record the outcome as one true DECISIONS line and inject anything that remains in a single helper (P2-28).
- Depends on: owner decision.

**P0-04 Licence and third-party notices, and stop release.yml publishing until then**, blocker, doc, S
- Merges: DOC-02.
- Evidence: there is no LICENSE file. README.md:157-159 and DECISIONS.md:48 say "REVISIT before any public release". GOAL.md:18 says "other people can install it". `.github/workflows/release.yml` already publishes on any `v*` tag. Licence notes are hand-kept in PROVENANCE.md:5-19 and CONVENTIONS.md:27-29.
- How: the owner picks a licence. Add `cargo deny check licenses` to CI, generate THIRD_PARTY_NOTICES with cargo-about in release.yml and bundle it into the .app, and keep the Parakeet NOTICE. Restrict release.yml to `workflow_dispatch` until the licence exists. Fix the README quick start for people outside the team.
- Depends on: owner decision.

**P0-05 Release signing, notarisation and a clean release build**, blocker, fix, M
- Merges: TC-03, TC-M3.
- Evidence: `release.yml:57` runs `scripts/sign-dev app`, which uses the "Apple Development:" identity (`sign-dev:16`) with `--timestamp=none` and no `--options runtime` (`:102`). There is no notarytool or stapler anywhere and no green-CI check. The release compile goes through the committed sccache and dev-rustc wrappers on the shared integrate runner (`release.yml:28-34`) and has no toolchain step.
- How: the owner obtains a Developer ID Application certificate and a notarytool keychain profile. Add `scripts/sign-release` (about 25 lines): `codesign --options runtime --timestamp --entitlements scripts/macos/Hull.entitlements`, then `notarytool submit --wait`, then `stapler staple`. In release.yml, add `git merge-base --is-ancestor $GITHUB_SHA origin/main`, `rustup show active-toolchain`, and empty `RUSTC_WRAPPER` and `RUSTC_WORKSPACE_WRAPPER`. Delete sign-dev's app mode.
- Depends on: Developer ID certificate (Q14).

**P0-06 Make the committed cargo config portable and settle one target-dir story**, high, fix, S
- Merges: TC-01, TC-22, DOC-21.
- Evidence: `.cargo/config.toml:4` sets `target-dir = "/Users/light/.hull-target"`, `:8` sets `rustc-wrapper = "sccache"`, and `:14` sets SCCACHE_CACHE_SIZE. Four conventions disagree: AGENTS.md:34 (`~/.hull-target-dev` and `-staging`), README (`CARGO_TARGET_DIR=target`), ci.yml:113 and release.yml:31. `incremental = false` and `-ld_new` exist only to serve sccache. AGENTS.md:34 says "never run on real data", while `:71` says tests may use real data.
- How: remove target-dir, the wrappers and `[env]` from the committed config. Add `scripts/setup-dev` (about 10 lines) that writes the per-machine `~/.cargo/config.toml`. Then drop `incremental=false` from the profiles, keeping `CARGO_INCREMENTAL=0` only in CI. Drop `-ld_new` once both runners report Xcode 15 or later. State one real-data rule: tests and captures use a scratch `--data-dir`, and real data only when the owner asks.
- Depends on: none. TC-10 (P0-15) settles the workspace-wrapper line.

**P0-07 CI correctness: fixtures in missions/ and the docs-only filter**, high, fix, S
- Merges: TC-M1, DOC-M1, DOC-15.
- Evidence: `ci.yml:92` treats `missions/*` as docs-only and skips fmt, clippy and tests, yet tests read fixtures from `missions/hull-v2/slices/{01,03}/fixtures` (`web_fetch/tests.rs:118,168`, `commands/tests.rs:40,380`, `app shell/palette_interactions.rs:228`). `ci.yml:139` "Run tests" ignores `docs_only`, and when the "Install Rust" step is skipped, CARGO_TARGET_DIR is never set.
- How: move the fixtures to `crates/runtime/tests/fixtures/{web,skills}` and point the app test at them through `CARGO_MANIFEST_DIR`. Narrow the filter to `*.md|docs/*`. Add `&& steps.scope.outputs.docs_only != 'true'` to the tests step, and set CARGO_TARGET_DIR in the job-level `env:`.
- Depends on: none. This blocks every deletion of `missions/`.

**P0-08 MCP and shell tools must see the user's real PATH**, blocker, fix, S
- Merges: MCP-01, HE-M2.
- Evidence: `crates/mcp/src/lib.rs:331` calls `.env_clear()`, and `project_mcp_config.rs:127-136` passes only the configured `env`, so npx and uvx are not found. Shell, background process and hook execution use `project_shell_environment(std::env::vars_os())` (`project_shell.rs:287-312`). That only appends `/usr/bin:/bin:/usr/sbin:/sbin`, so a Hull.app launched from Finder has no `/opt/homebrew/bin`, volta or `~/.cargo/bin`. There is no login-shell capture anywhere.
- How: at startup, run `$SHELL -l -i -c 'env -0'` once with a 5s timeout, cache the result in a OnceLock, and fall back to `vars_os()`. `project_shell_environment` reads from that cache. `parse_stdio_server` overlays the configured env on top, and McpSession keeps `env_clear`. Add one test that launches a server by bare name through a non-standard PATH directory. About 50 LOC. Reference: `zed/crates/util/src/util.rs:393`.
- Depends on: none.

**P0-09 Owner approval bundle for new gates**, medium, rule, S
- Merges: TC-M2.
- Evidence: AGENTS.md:75 says "Adding a gate needs Tayo's say-so". P0-10, P0-11, P0-12, P0-13, P0-16 and P0-18 each add a gate.
- How: present one bundle (PR nextest, `scripts/check` with token and size ratchets, staged clippy denies, cargo-deny in release). After approval, replace AGENTS.md:75 with the list and delete the prose rules at `:86-87` as each one becomes a lint.
- Depends on: owner (Q4).

**P0-10 Run tests on PRs, with per-test timeouts**, high, fix, M
- Merges: TC-02, TC-13.
- Evidence: `ci.yml:139` skips tests on pull_request, and AGENTS.md:26 matches. dev-integrate merges Clippy-green PRs into `dev` without testing them. CI runs on two self-hosted runners with `--test-threads=2` because of flakes (`ci.yml:143-146`). There is no `.config/nextest.toml`, and the job timeout is 90 minutes.
- How: add `.config/nextest.toml` (default slow-timeout 60s with terminate-after 3, and a ci profile with fail-fast=false and a serial group for subprocess tests). Check that the `#[ignore]` child-mode helpers still work under nextest. Measure wall time on hull-local. If it is under about 15 minutes, run `cargo nextest run --workspace --profile ci` on PRs. Otherwise run `-p <changed crates>` on PRs and keep the staging batch. Update AGENTS.md:26.
- Depends on: P0-09, P2-37 (no sleeps), P2-38 (fewer test binaries).

**P0-11 One ratchet script in CI: tokens, file size, allow counts, crate LOC, schema tables**, high, rule, S
- Merges: TC-08, TC-09, DOC-M2, DOC-25 (ratchet part), APP-28, STORE-28.
- Evidence: `scripts/token-ratchet.sh` is referenced only by AGENTS.md:56 and no workflow runs it. There are 42 files over 800 lines and 131 over 500. `runtime_data/new_work.rs` is 1,835 lines, with inline tests from `:904`. Store has 75 allow attributes and 16 files over 500 lines. App has 19 production `too_many_lines` allows. `smoke.sh` and `test-dev-signing.py` are not wired in either.
- How: extend `token-ratchet.sh` rather than writing new scripts. It counts production lines per file (excluding `tests.rs`, `tests/**` and trailing `mod tests`), `#[allow(clippy::too_many_lines|too_many_arguments)]`, `CREATE TABLE` in `current_schema.sql` (baseline 41), total LOC per crate, `*_generation`/`*_epoch` fields, `on_key_down`, `_for_test`, non-mod `cfg(test)`, `CommandId::new()`, `SourceRevision::new(` and `const MAX_`. Every count may only go down. Run it as one step in ci.yml on PRs. Keep `smoke.sh` as a manual pre-release command (P4-06) and quote its variables.
- Depends on: P0-09.

**P0-12 Clippy reset: drop pedantic, keep a short deny list, use `#[expect]` not `#[allow]`**, medium, simplify, M
- Merges: TC-07, TC-21, TC-14, RT-27.
- Evidence: `pedantic = warn` plus `-D warnings` has produced 239 `#[allow]` (too_many_lines 142, too_many_arguments 56, needless_pass_by_value 39, wildcard_imports 10) and zero `#[expect]`. Runtime alone has 20 and 15 with justification prose (`tool_dispatch.rs:97`, `runtime_control.rs:19`). `unused = "deny"` breaks local iteration even though CI already denies warnings. `ci.yml:146` runs `--doc` with zero doctests in the repo.
- How: remove `pedantic`, keep `all` at warn, and set `unused = "warn"`. Delete the allows that no longer fire in one mechanical PR (about -240 lines). Convert the remaining ones to `#[expect(lint, reason)]` and deny `allow_attributes`. Delete the `--doc` CI line.
- Depends on: P0-09.

**P0-13 Make the AGENTS Rust rules lints: mod.rs, #[path], unwrap, `let _ =`**, high, rule, M
- Merges: TC-06, DOC-19, ARCH-25, ARCH-M5, APP-04, APP-22, HE-M3.
- Evidence: there are 6 `mod.rs` files (core/workflows, providers/adapters, runtime/user_model, app runtime_data, components, user_model_view) and 58 `#[path]` in app, for example `shell.rs:45-46`, which mounts `runtime_data/mod.rs` as `shell::runtime_data`, plus `wake_consumer.rs:9`, `host_conversation.rs:18` and `bootstrap.rs:964`. There are 153 production unwrap/expect calls (app 100, runtime 53) and 336 `let _ =`, for example `voice_capture.rs:250,490`, `project_contexts.rs:493`, `panic_log.rs:72`, `bootstrap.rs:735,847,868`, `voice/src/capture.rs:246,250,302` and `oauth_callback.rs:60`. There are 57 `Result<_, String>` in app. Non-macOS cfg branches exist in a macOS-only app (`keychain.rs:15-19`). No clippy.toml exists.
- How: stage 1 renames the mod.rs files, removes every `#[path]`, and denies `mod_module_files`, `dbg_macro` and `todo`. Add `clippy.toml` with `allow-unwrap-in-tests` and `allow-expect-in-tests`. Stage 2 adds a 15-line `ResultExt::log_err()` (Zed util pattern), converts the non-entity `let _ =` calls, writes `.ok()` for GPUI entity updates, and deletes the non-macOS branches. Stage 3 sets `unwrap_used`, `expect_used` and `let_underscore_must_use` to warn, fixes them crate by crate, then flips to deny. Skip `indexing_slicing`. In `bounded_process.rs`, wrap the expected-ESRCH kills in one `kill_group_best_effort`.
- Depends on: P0-09.

**P0-14 CI token scope**, medium, fix, S
- Merges: TC-04.
- Evidence: `ci.yml:12-13` gives `contents: write` to every event, PR code runs on the owner's Mac with the owner's gh login (`ci.yml:192-194`), and the repo is private.
- How: set `permissions: contents: read` at the top level and grant write only in the push job. Before any outside PR or public visibility, move PR jobs to a dedicated runner user with no gh login, Keychain or Hull data, or to GitHub-hosted runners.
- Depends on: none.

**P0-15 Branch, integration and dev-signing machinery**, medium, delete, M
- Merges: TC-05, TC-10, DOC-M3.
- Evidence: about 390 lines of shell. `ci.yml:40-98` and `:148-197` hold the docs-only and promotion logic, with a concurrency group named `staging-push-3`. `dev-integrate.yml` has 191 lines of force-with-lease merging. `scripts/ci-notify-red` has 60 lines and hardcodes `$HOME/.nvm/.../v22.16.0/bin`. Dev signing goes through `scripts/dev-rustc` (43 lines, which parses rustc arguments), `sign-dev` (122 lines, including an unreferenced live-proof mode) and `test-dev-signing.py` (280 lines). GitHub merge queue is not available on a private personal repo.
- How: delete `ci-notify-red` (rig can poll `gh run list`) and the docs-only PATCH fast path, and rename the concurrency group. Delete `dev-rustc`, the workspace-wrapper line and `test-dev-signing.py`. Reduce `sign-dev` to one function called from `scripts/ui-capture/dev.sh build` and from a `cargo run` runner shim. Keep staging batching and `dev` until P0-10 proves per-PR tests are affordable, then collapse to main only (Q4).
- Depends on: P0-10.

**P0-16 Dependency updates and licence checks**, medium, fix, S
- Merges: TC-20.
- Evidence: there are 36 exact `=` pins and no `dependabot.yml`, `deny.toml` or advisory check.
- How: add dependabot (cargo plus github-actions, weekly, grouped) and `deny.toml` with advisories and a licence allow-list. Run `cargo deny check` in release.yml, not on every PR. Keep the exact pins.
- Depends on: P0-04.

**P0-17 Rewrite AGENTS.md as rules, not roles**, high, rewrite, M
- Merges: DOC-03, DOC-06, TC-23, DOC-M5, DOC-M6, APP-M04, DOC-23.
- Evidence: AGENTS.md defers to an out-of-repo CULTURE.md (`:3`). It covers seat worktrees (`:25`), role-named scorers (`:28`), machine targets (`:34`), a reference path that does not exist (`:67`) and rig behaviour (`:71-76`). It has 4 lines of Rust rules and no GPUI rules. Seven sources describe merging seven different ways (AGENTS.md:27, three `.agents` skills, DECISIONS.md:44 and :47, hull-v1 SPEC:40, README:134, mission.yaml proofPolicy). `:21` allows Store "via the facade", which permits exactly the coupling it means to forbid. `:43` pins model names. The owner's name and paths appear in 39 lines. DECISIONS.md holds stale entries (`:17` "one provider is enough", `:44`, `:46`, `:47`, and the supersession narratives at `:8`).
- How: rewrite AGENTS.md at 89 lines or fewer (a net shrink, per its own `:81`). State the merge flow once. Rewrite `:21` as "crates/app never names hull_store types, including through hull_runtime re-exports". Add at most 15 lines of GPUI traps in our own words (`cx.notify` after state changes, no blocking on the UI thread, actions through keymap.rs, theme tokens only). Any rule enforced by a lint gets a one-line pointer instead of prose. Write "the owner" instead of the name, "cheapest configured route at low effort" instead of model names, and remove machine paths. Prune DECISIONS.md to about 20 rules that still bind. Move seat roles, the scoring rota and branch choreography to the OpenRig rig spec outside the repo.
- Depends on: P0-09 for the gate lines.

**P0-18 Delete process artifacts and move open work to issues**, high, delete, M
- Merges: DOC-04, DOC-14, DOC-16, DOC-20, DOC-24, DOC-25 (SPEC part), DOC-M4, ARCH-21.
- Evidence: 3,425 of 8,989 commits touch `missions/`. Slice 14 PROGRESS.md has 389 lines and 371 ticked micro-items across 1,296 commits, while its own top box ("remove protective machinery") is still unchecked. NOTES.md:19 claims there is no turn-limit CLI, but `cli/args.rs:124-132` implements one. `.agents/skills/{development,orchestration,review}-team` would be loaded as product skills when Hull runs on its own repo (`skills.rs:125,149`). Fifteen doc links point into `missions/` (`screens/away.md:5`, `ia.md:78`, `voice/README.md:7`, `usage.md`, `AGENTS.md:17-18`). The PR template has a PROGRESS checkbox.
- How, in order: (1) P0-07 moves the fixtures. (2) Open boxes become GitHub issues with area labels, and AGENTS.md:35 and :74 point at issues. (3) Lift the behaviour that docs delegate to `missions/` into GOAL or the screen specs, and make the PR fail if `grep -rn 'missions/'` over docs and READMEs is non-empty. (4) Remove the template checkbox. (5) Delete all PROGRESS, NOTES, SPEC, mission.yaml and slice.yaml files and `.agents/skills/`. Leave `project.yaml` unless the owner confirms OpenRig no longer needs it. (6) Optionally add a three-line CI allowlist of markdown paths. Re-scope slice 14 to the structural deletions in Phase 2, measured by table count and production LOC.
- Depends on: P0-07, P0-19.

**P0-19 Merge product intent into one GOAL.md**, high, simplify, M
- Merges: DOC-05, DOC-11, DOC-12, DOC-13, DOC-22, UX-23.
- Evidence: intent is spread over five layers: GOAL (64 lines), GOAL-V2 (86), PRODUCT (29, which calls itself "a summary"), two mission SPECs and 21 slice SPECs. GOAL.md:13 contains `/Users/light/Downloads/...`, and `:51-58` is build process. GOAL-V2.md:41 specifies a hook-timeout result cache, and `:9`, `:69` and `:71` are history. README.md:117 shows a "future suggestions" edge and DECISIONS.md:33-34 an import and holdout, both against GOAL.md:36-37. The UX bar names Zed, Zeron and Mobbin, while the owner's stated bar is Claude Code desktop, ChatGPT desktop and t3code. AGENTS.md:47 says "compare with those, not other apps", while slice 11's SPEC names ChatGPT and Claude Code. GOAL req 4 says to use Mobbin.
- How: write one GOAL.md of at most 150 lines: the alpha bar, numbered capabilities (V1 1-14 plus V2), and 1 to 3 observable acceptance lines each, with send, persistence and secret-safety terms copied verbatim. Hooks reduce to the event table, exit 0 continues, exit 2 blocks, a timeout is a visible error, and hooks cancel with the run. Set the UX bar in one line. Keep Mobbin and add captured Claude Code desktop, ChatGPT desktop and t3code references to `docs/design/references/`. The owner approves it in one PR. In a follow-up, delete PRODUCT.md, GOAL-V2.md and the SPECs. Remove the README suggestions edge and DECISIONS.md:33's import clause and :34.
- Depends on: owner sign-off.

**P0-20 Replace ADRs and stale READMEs with one architecture.md**, medium, doc, M
- Merges: DOC-07, DOC-08, DOC-09, DOC-10, ARCH-22, ARCH-M3, RT-26, STORE-29, APP-27.
- Evidence: there are 7 ADRs, even though DECISIONS.md:44 says "No ADRs", and AGENTS.md:20 still calls them authoritative. ADR-0003 requires receipts, idempotency and an "unknown" effect state, with acceptance "planned, not implemented". The store README asserts seat-control custody and "Staged installation", which does not exist. Dead links: `runtime/README` points to `src/terminal.rs` and `cli/mission_history.rs`, and `app/README` points to `decisions_view/proposal_actions.rs`. `runtime/README:46` describes held-message writes that are gone. App README says list_state is "Routines only", but 17 files use it. PROVENANCE and CONVENTIONS are dated research logs, and `docs/research` and `docs/qa` hold historical evidence with machine paths.
- How: write `docs/architecture.md` (at most 100 lines): the crate graph, one SQLite store and process, the invariants from section 2 with the test that guards each, GPUI as a viewport, the ADR-0007 budgets marked as targets, and a GOAL item to modules to LOC budget table. Delete `docs/adr/`, PROVENANCE (after P0-03), CONVENTIONS, `docs/research` and `docs/qa`, and put the footprint command in the doc comment of `examples/footprint.rs`. Cut each crate README to 15 lines or fewer. Change AGENTS.md:20. Add a relative-link check in CI.
- Depends on: P0-03.

**P0-21 Design docs: short target specs and one rubric**, high, doc, M
- Merges: UX-24, UX-25, DOC-17, DOC-18.
- Evidence: `docs/design` is 19,969 words. `seat-view.md` has 2,927 words and `inbox.md` 2,402, with file:line references and numbered fix tickets. `ia.md:78` points at a "Screen fixes" list that does not exist. Status prose appears in specs (`seat-view.md:24`, `hull.md:66`). Slice 11 PROGRESS is 7,746 words. There are two rubrics: `ui-review-rubric.md` (10 criteria, a 9+ gate on every touched screen) and slice 11 "How to judge" (6 criteria). `usage.md` is 193 lines of hedges and adapter internals.
- How: cap each screen spec at 40 lines (job, primary action, layout sketch, states table, keys), with no file:line references, tickets or status. Cut `ia.md` to about 50 lines and merge `patterns.md` into it. Keep one rubric with 5 criteria, and gate only new or restructured screens (small fixes need a before/after screenshot). Rewrite `usage.md` as about 110 lines of tasks. Add a CI check that fails on spec length and on `:[0-9]+` references in docs/design.
- Depends on: P0-18.

**P0-22 Name the trust boundaries and safety invariants in code**, medium, rule, S
- Merges: RT-M06, UX-M5.
- Evidence: the first drafts of RT-02, RT-03, RT-11 and UX-08 would have deleted `project_write_admission_gate` (used at `project_apply_patch.rs:175`, `project_mutation.rs:93`, `project_undo.rs:43`, `portable_instruction_update.rs:26`), no-auto-replay (`tool_dispatch/mcp.rs:130`), atomic replace, and the link-safety code in `review_links.rs` (`:181-344`, `:537`, `:747-775`).
- How: add the six invariants from section 2 to the runtime README and architecture.md, each with one behaviour test. Put a `// Trust boundary: agent-supplied URLs/paths` doc line in `review_links.rs`. Deletion PRs must keep those tests green.
- Depends on: none.

### Phase 1: delete dead, reversed and test-only code

These are small, low-risk PRs. Each one deletes its tests in the same PR.

**P1-01 Remove take-control residue**, high, delete, M
- Merges: RT-07, STORE-10, ARCH-05.
- Evidence: DECISIONS.md:8 rules out take-control. Still present: the tables `seat_control_sessions` and `seat_delivery_controls` (`current_schema.sql:193-213`), read in 8 store modules (`occurrence_admission.rs:312`, `lifecycle.rs:101`, `seat_view.rs:175`, and others); `request/acquire/handback_seat_control` (`runtime seat_view.rs:187-323`, reached only from tests); `seat_control_observations`; ControlHolderId, QuiescenceState, DeliveryGuardState and `control_revision` (80 hits); the ControlBlocked error, raised at 15 sites and matched in `app bootstrap.rs:875`; and app `fixtures.rs:188-237`.
- How: delete all of it, including the EXISTS subqueries, the types, the error variant and its app handling, and `store/seat_view/control.rs`. Seat state becomes running, idle or interrupted, derived from runs. About -1.5K LOC.
- Depends on: none.

**P1-02 Delete public APIs and enum variants nothing uses**, medium, delete, S
- Merges: ARCH-16, STORE-27, RT-14, PRV-09.
- Evidence: `set_seat_working_directory` has zero references. `close_queue_item`, `handoff`, `recovery_snapshot`, `load_host_run_context`, `complete_project_mutation_snapshot`, `open_with_lock_wait` and `seat_usage_page` have no production caller. `call_events_mut` is test-only. Thirteen RuntimeCommand variants have no producer: AcceptWork, AttachWorkEvidence, CancelDecision, CreateMission, CreatePod, CreateSlice, GenerateRoutes, HandoffWork, RenamePod, RenameSeat, RetryInterrupted, SetObligationBlocked and SetSeatPod, behind a `#[allow(too_many_lines)]` match at `lib.rs:640`. Eleven providers items have no external use: the Keychain stores, `parse_retry_after`, SseDecoder/SseError, ProviderProtocolDiagnostic, SafeProviderHttpErrorMessage and the four Anthropic*Shape enums.
- How: delete them, or make them `pub(crate)`. Keep `begin_host_run` for P2-05 and replace `seat_usage_page` in P2-21. Replace the RuntimeCommand enum with direct typed methods for the dozen commands that are used. Team mutations go only through the lead tools. Add a dead-pub CI script, not `unreachable_pub`, which does not flag re-exports.
- Depends on: none.

**P1-03 Remove legacy shims, require a project root, and stop rootless projects from running in cwd**, high, delete, S
- Merges: ARCH-15, STORE-24, APP-18, APP-M01.
- Evidence: `runtime_host.rs:210-212` returns `std::env::current_dir()` as the root of a rootless project, which is `/` when launched from Finder. `projects.root` is nullable (`current_schema.sql:116`) and `create_project` takes no root (`project_work.rs:235`). Also: `LEGACY_SEAT_SYSTEM_PROMPT` (`lib.rs:234`, matched at `generation_activation.rs:184`); `legacy_rootless_*` and `start_at_with_legacy_fallback` (`runtime_host.rs:24-58`, `project_home.rs:295,379`, `project_contexts.rs:74`); `manifest_hash` as an Option "for old imports" (`project_definition.rs:80`); the legacy bare scope JSON and its test (`core events.rs:29,493-498`); the v57 detection; 27 `serde(default)` on persisted-only types; "markerless legacy" provider defaults (`provider_connection.rs:294`); and the test `legacy_rootless_project_recovers_when_fallback_folder_returns`.
- How: make `projects.root` and `manifest_hash` NOT NULL, require a root in create_project, delete every legacy path and its tests, and show only the missing-folder notice. Add a CI ban list for removed identifiers. About -600 LOC.
- Depends on: P0-01.

**P1-04 Delete the idle and dormancy state machine**, high, delete, S
- Merges: RT-08.
- Evidence: `lifecycle.rs:1` ("policy for F5b"), IdleBlockers, IdlePolicy, IdleDecision and `reconcile_seat_idle` (8 arguments). Its only caller is `cli/pipe.rs:392`, which discards the result and feeds it a synthetic revision (`:421`). The app never calls it, and the app has no idle setting, which is a GOAL 11 gap.
- How: delete it and the SeatLifecycleState revision CAS. Derive "dormant" when a seat has no active run and `last_activity` is older than a configurable `idle_after`. Waking is just delivering a message. Keep the CLI idle exit as a tokio timer. Add the idle setting in P3-15.
- Depends on: none.

**P1-05 Speculative domain variants, tzdata pinning, duplicate counters and dead branches**, medium, delete, S
- Merges: CORE-01, CORE-02, CORE-04, STORE-M5.
- Evidence: `decision.rs:113-118` has three constraints never constructed. PinnedAction is test-only. `BlockedWorkContext.count` duplicates `len()`. `DecisionValue::Count` and `Scope` are only matched (`briefing/projection.rs:263-268`, `presentation.rs:10-11`). `IANA_TZDATA_REVISION` has 18 references even though jiff bundles tzdb. Five hand-rolled revision types and macros exist (Generation, AwayPolicyRevision, DraftRevision, `checked_counter!`, `positive_revision!`, `voice_id!`), and RigId is unused. `tool_activity.rs:53-56` compares a value to itself. `execution.rs:378,590` discards a result. Two StoreError variants are never constructed.
- How: delete them, keeping zone validation and DST gap and fold handling. Add one `revision!` macro next to `opaque_id!`. Add a fixture test that no stored Count or Scope payloads exist. About -400 LOC.
- Depends on: none.

**P1-06 Delete dead capability negotiation**, medium, delete, M
- Merges: PRV-07.
- Evidence: both adapters return `[Streaming, ToolCalls]` unconditionally (`anthropic.rs:160-164`, `openai.rs:161-165`), as does the only route builder (`provider_routes.rs:385-386`). The runtime checks this in `wake_runtime.rs:549-572`, `host_conversation.rs:194-207` and `manual_compaction.rs:242`, and those checks can never fail. There are 155 `Capability::` references in fixtures.
- How: delete Capability, CapabilityRequirements, CapabilityAvailability, RouteCapabilities and the two Route fields. Add `supports_tools` to the catalog later only if needed. Rename `fallback.rs` to `route.rs`.
- Depends on: none.

**P1-07 Test-only files, seams and ticket names out of production**, medium, fix, M
- Merges: RT-22, RT-23, TC-16, TC-18, TC-24, APP-20, PRV-11.
- Evidence: `src/host_config_acceptance.rs` and `src/fallback_shutdown_regression.rs` are mounted with `#[path]` and supply most of the runtime's "53 prod unwraps". `lib.rs:447-448` has a duplicated `#[cfg(test)]` and test hook fields in RuntimeInner. `app_tool_flow.rs` (877 lines), `bootstrap/fixtures.rs` and `cli/pipe_foreground_tests.rs` (566 lines) are test-only but look like production. There are 144 `#[cfg(test)]` in app production files, 18 `*_for_test` fns, and 6 fault hooks in `project_event_subscription.rs:30-73`. RuntimeHostData has 5 cfg(test) fields. `PROJECT_PAGE_SIZE = if cfg!(test){2}` sits at `shell.rs:55`. Env names include `HULL_F5C_*`, `slice05-*`, F5b and Slice04. `tests/user_model_learning.rs` is an `#[ignore]` private-data eval. `openai_siwc.rs:33-35` reads `HULL_DISABLE_OPENAI_SIWC_KEYCHAIN` in production, and `shared.rs:24,205` has a cfg(test) task_local.
- How: move test-only files to `tests.rs`, `tests/*.rs` or `test_support.rs`. Replace hooks with public-API tests using ScriptedProvider (P2-36). Rename ticket codes to behaviour names. Move the eval to `evals/` as `user_model_predicts_held_out_answers`. Replace the Keychain-disable env var with one `--profile` or `HULL_KEYCHAIN_SERVICE_SUFFIX` that namespaces every Keychain service. Rename `user_model/mod.rs`.
- Depends on: P2-36 for the hook rewrites.

**P1-08 Capture and fixture machinery out of production render paths**, high, delete, M
- Merges: APP-07, TC-17, APP-26.
- Evidence: there are 74 `offscreen-capture` cfg sites in 13 files. Env reads sit in render paths: `HULL_CAPTURE_PROJECT_HOME_STATE` (`project_home_rendering.rs:805-826`), `HULL_AWAY_CAPTURE`, `HULL_USER_MODEL_CAPTURE_ERROR` (under `debug_assertions`) and `HULL_VOICE_CAPTURE`. `voice_controls/fixture.rs` sniffs argv. There is a `theme.rs:355-375` CAPTURE_MODE static and `main.rs:62-80 HULL_CAPTURE_SKIP_DOTENV`. The dotenv loader falls back to `CARGO_MANIFEST_DIR` in release builds. Capture is load-bearing for UI review (commit `79b64a354`).
- How: step 1 adds `hull seed --data-dir <scratch> --scenario <name>` (or uses the `capture_seed` example) and switches the capture scripts to it, proving parity. Step 2 deletes `capture_fixtures.rs`, `away_capture.rs`, `bootstrap/fixtures.rs`, `voice_controls/fixture.rs`, CAPTURE_MODE and the branches. All scenario reads move into `offscreen_capture.rs`, which produces one CaptureScenario passed in at construction. Gate dotenv with `cfg(any(debug_assertions, feature="dev-env"))` and drop the manifest-dir fallback. About -900 LOC.
- Depends on: none.

**P1-09 Delete defensive leaf machinery and the C build step**, medium, delete, S
- Merges: APP-19, APP-M03.
- Evidence: `review_links.rs:748-821` re-checks device and inode before a Finder reveal, and its own comment admits the race remains. `shell/launch_readiness.rs` (170 LOC) is a perf signpost compiled through `build.rs`, `src/launch_signpost.c` and `cc`. SHARED_RUNTIME_HOST is a static Weak singleton (`runtime_host.rs:29-51`).
- How: reveal the path directly and show any dispatch error. Keep URL confirmation and `safe_reference_text`. Delete the signpost, build.rs, the C file and `cc`, and use a tracing span instead. Hold the host in a gpui Global. About -350 LOC.
- Depends on: P0-22.

**P1-10 Misnamed modules and one-line wrappers**, low, simplify, S
- Merges: APP-24, UX-M4, CORE-07.
- Evidence: ShortcutsView is the whole Settings screen (`shortcuts_view.rs:431`, 1,986 LOC with provider_profiles), and it exports `reveal_file_in_file_manager`, which the Inbox uses (`review_links.rs:410`). `src/sidebar.rs` holds 10 constants. `project_home_age.rs`, `fixture_appearance` and `work_start_error.rs` are one-line wrappers. The `hull_` prefixes are redundant. `core/formatting.rs` is used only by `app routines_view`.
- How: rename to `settings_view/sections/{providers,shortcuts}.rs`. Move reveal to `platform.rs`, `formatting.rs` to `app/format.rs`, and the sidebar constants to `theme.rs`. Inline the wrappers and add a one-line crate doc for core ("no IO, UI, device or provider code").
- Depends on: none.

**P1-11 MCP build script that only probes python3**, low, delete, S
- Merges: MCP-06.
- Evidence: `crates/mcp/build.rs` spawns `python3 --version` on every build only to set `cfg(has_python3)` for `tests/protocol.rs:100`.
- How: check for python3 at test start, or use an rmcp in-process server as a dev-dependency, and delete build.rs.
- Depends on: none.

### Phase 2: rewrite and collapse

#### 2a. Store hot paths and store replacement

**P2-01 Transcript timestamps without scanning the event journal**, blocker, fix, S
- Merges: STORE-M1.
- Evidence: `seat_view/queries.rs:136-147` runs a correlated `json_extract` scan of every project event for every message row on a page, because transcripts have no time column (`current_schema.sql:272-278`). The same pattern appears in the roster (`project_work/roster.rs:234-243`) and decision history (`decision/queries.rs:269,363`). It holds the single store mutex, so every write blocks behind it.
- How: add `created_at` to transcripts, write it at insert (`transcript.rs:49`) and select it directly. Page the roster by `(created_at, id)`. Add a CI check that `json_extract(` never runs on `events` in store src.
- Depends on: P0-01.

**P2-02 Chat turns and compaction without replaying the whole journal**, blocker, fix, S
- Merges: STORE-M2, STORE-23.
- Evidence: `runtime transcript_artifacts.rs:41-60` deserialises every project event from cursor 0 to find the last TranscriptContextCleared. It runs on every chat turn admission (`generation_admission.rs:154`) and on manual compaction (`manual_compaction.rs:123`). `manual_context_compaction.rs` is 298 LOC with its own source types.
- How: add `seats.context_start_seq`. Compaction inserts a summary message and advances it in one transaction, and history loads `WHERE seq >= context_start_seq`. Delete TranscriptContextCleared, the journal scan and the ChatHistorySource and ManualCompactionSource types. About -500 LOC.
- Depends on: P0-01.

**P2-03 Away policy as two plain tables, and delete aggregate versioning**, high, rewrite, S
- Merges: STORE-04, STORE-02.
- Evidence: `away.rs:138-200` replays every owner-global event on every decision command (`load_presence`). `next_aggregate_version` (`lib.rs:669-686`) runs an unindexed `json_extract` MAX over events in 34 call expressions, including every transcript message and usage report. That measured about 90ms per scan at 50k events. Nothing outside the store reads the value, and only `away.rs:204,237` reads it inside.
- How: add a `settings` singleton (away, current interval, revision) and `away_intervals(id, started_at, ended_at)`. Derive blockers at briefing time. Then delete `next_aggregate_version` and the envelope fields aggregate, aggregate_version, correlation, causation and schema_version. `away.rs` and its tests go from about 730 to about 150 LOC.
- Depends on: P0-01.

**P2-04 Replace the fat event journal with a slim activity log and real columns**, high, rewrite, XL
- Merges: STORE-03, STORE-19, STORE-22, STORE-30, STORE-M6, ARCH-02.
- Evidence: there are 41 tables, 54 DomainEvent variants and 130 `append_event` sites. Full Message and outcome payloads are duplicated into events (`transcript.rs:49-63`, EffectSettled, UsageRecorded). CHECK constraints `json_extract` scope and actor and hardcode the lead UUID (`current_schema.sql:31-45`, `:174-191`, `:240`, `:271`). The briefing replays payload JSON (`briefing.rs:81-113`, `projection.rs:343`). One Mutex<Connection> serialises O(history) reads ahead of every write.
- How: replace one table group at a time behind the Runtime API, in the order effects/runs, work, decisions, routines, user model. Each PR moves the data its readers borrow from events into columns, then removes its event variants. End state: the roughly 19 tables in section 2, plus `activity(id, at, project_id, seat_id, kind, ref_id, summary_json)` for briefing and history only. The briefing is three queries (activity in the window, decisions the lead answered, open items). Identify the Hull lead by `project_id IS NULL AND role='lead'` with a partial unique index. Lower the mutex-hold warning to 100ms in debug, and add one 50k-event test asserting that `transcript_page`, `away_policy` and history load in under 20ms. Gate with the CREATE TABLE ratchet.
- Depends on: P2-01, P2-02, P2-03. The table-group items below run inside this.

**P2-05 Hull chat becomes a seat on the shared harness**, blocker, rewrite, L
- Merges: RT-01, STORE-14, ARCH-01, UX-02, APP-16.
- Evidence: `host_conversation.rs:1-4` says the path "never creates project runs, events, transcripts, tools". It has its own prompts (`:22-23`) and a single action, `hull_delegate_project_lead`. It has its own tables `host_conversation_turns` and `host_conversation_draft` (`current_schema.sql:41-59`, text only, with an "uncertain" state) and its own broadcast (`runtime_builder.rs:228`). The app side has its own renderer (`hull_conversation/render.rs:523-663`: prompt, reply and status only, with no tool, delegation or question rows), its own find and copy, and 4 generation counters. It totals about 4.8K LOC. `begin_host_run` and `load_host_run_context` exist but nothing calls them. GOAL.md:38 says Hull chat is "never a separate chat-only system". The delegation strings in `hull.md` have zero matches in code.
- How: run Hull chat as `SeatId::HULL_LEAD` through `agent_loop` using `begin_host_run` and the normal transcripts. Give it host tools: `list_projects`, `delegate_to_lead`, `ask_lead`, `read_task_result`, plus the inbox and operator tools. Carry over the "never claim a task was recorded unless the action succeeds" rule into the lead prompt. Render it with TranscriptView in a no-chrome mode. Delegation is the delegate tool's row in `tool_calls.rs`, with a seat link and live status. Move `find.rs` into `transcript/` so both chats get Cmd-F. Keep per-command retry as a row adapter until `send_tests.rs` passes. Replace the draft table with `drafts(seat_id PK, text, revision)`. Delete `host_conversation*`, its tables, HostConversationStreamEvent and `render_turn`. About -3.5K LOC, with hull_conversation at about 900.
- Depends on: P2-07, P2-10.

**P2-06 Effect ledger and startup reconciliation become one UPDATE plus synthetic results**, high, delete, L
- Merges: RT-02, RT-03, STORE-05, STORE-M4, ARCH-03, RT-M04.
- Evidence: three SQLite transactions run per tool call, including read-only ones (`tool_dispatch.rs:394/409`, `455`, `855`). MCP goes through the same path via `hull_mcp::EffectBroker` (`mcp.rs:78,99,130`). The effects table has intent/dispatched/settled/unknown states. There is a `tool_call_no_dispatch` table, `effect_outbox.rs` (378), `completed_outcome_landing.rs` (444), `startup_snapshot*` (about 1.3K), `startup_reconciliation.rs` (255) with bounded passes and DEFAULT_STARTUP_RECOVERY_LIMIT, lazy reconcile calls (`lib.rs:697`, `manual_compaction.rs:56`, `routines.rs:283`, `cli/pipe.rs:418`), recovery-owner validation (`run_state.rs:326`), and 'Uncertain' in 39 files. `hook_runtime.rs:32-60` keeps PreToolUseRetryState keyed by content hash. ADR-0003 says its acceptance tests were "planned, not implemented". GOAL-V2 Decision C says to mark running tasks interrupted on restart.
- How: move the per-project write lock into `project_mutation.rs` as a plain `HashMap<ProjectId, Arc<Mutex<()>>>` (invariant 1). At Store::open, in one transaction, mark running runs, attempts and wakes interrupted, and append a synthetic tool_result for each unmatched tool_use: "Interrupted by app restart; outcome unknown. Inspect state before retrying." Keep a per-attempt in-memory "tool dispatched" flag, so fallback retries only clean attempts (`attempt_start.rs:170`, `execution.rs:615`). Delete the ledger fns in both dispatch paths, EffectBroker, InvocationError::Uncertain, EffectOutcomeUncertain, ToolOutcome::Unknown, the AdmissionUncertain and DispatchAdmitted stages, the effects and `tool_call_no_dispatch` tables, `startup_snapshot/`, `startup_reconciliation.rs`, the recovery lease and transitions, and PreToolUseRetryState with the non-replayable timeout logic (hook_runtime at most 350 LOC). Keep one test: restart mid-tool, then the next provider request is well-formed and the tool is not re-run. About -4K production and -3K test LOC.
- Depends on: P0-22.

**P2-07 Runs: one table with real columns, no attempts aggregate**, high, simplify, L
- Merges: STORE-06.
- Evidence: `runs.context_json` has an 18-line json CHECK with the lead UUID (`current_schema.sql:174-191`). Runs have an `uncertain` state and no timestamps. `execution.rs` (803), `run_state.rs` (639), `attempt_start.rs`, `generation_admission.rs` and `completed_outcome_landing.rs` add up to about 2.3K LOC.
- How: use the runs columns from section 2, with fallback incrementing `attempt` and updating `model`. Add a partial unique index for one running run per seat. Repoint usage and transcripts to `run_id` plus an attempt integer. Target about 500 LOC.
- Depends on: P2-06.

**P2-08 Work: one tasks table**, high, rewrite, L
- Merges: STORE-07, ARCH-04.
- Evidence: work is spread over `tasks`, `queue_items` (a linked list with DEFERRABLE FKs), `work_intents`, `work_execution_inputs`, `work_evidence`, `work_outcomes`, `work_acceptances`, `work_cancellations` and `away_interval_blockers`, with about 11 events and about 20 errors, including "task does not have a W2a work intent". It totals about 2.4K to 6.8K LOC. `handoff_with_context` is production code (`lib.rs:700`, `tools/handoff.rs:104`).
- How: one tasks table (section 2). Handoff is one transaction that closes the row, inserts the successor, and appends the handoff context as a pending message for the new seat. Edit GOAL-V2.md:65 ("task rows" instead of "QueueItem events") in the same PR. Target about 1.5-2K LOC.
- Depends on: P2-07.

**P2-09 Decisions: one mutable row per question**, high, rewrite, L
- Merges: STORE-08, ARCH-19.
- Evidence: `decision_snapshots` is keyed by `(decision_id, cursor)` with an FK to events (`current_schema.sql:9-19`). The inbox query uses an as-of `MAX(cursor)` correlated subquery (`decision/queries.rs:43-52`). DecisionBlockerPin and expected_revision appear on every command. The store family is about 2.1K LOC.
- How: `decisions(...)` with `routed_to_seat`. Escalation is an in-place update (GOAL.md:38 escalation is kept). Answering sets the answer and the asker task's `wake_at`. History comes from activity rows and `before_id` paging. Delete the snapshots and the inbox, history and outbox cursors. Store target about 500-800 LOC.
- Depends on: P2-04.

**P2-10 Seat state as columns**, medium, simplify, M
- Merges: STORE-11.
- Evidence: `seat_lifecycle`, `seat_turn_limits`, `seat_todo_plans` and the `model_route_current/pending/revision/outcome` columns (5 outcomes) total about 1.7K LOC.
- How: put these on seats: `model`, `max_turns`, `working_dir`, `lifecycle`, `last_active_at`, and `todo_json` validated by the existing `core/todo.rs` type (one active item). Read the model at turn admission. About 350 LOC.
- Depends on: P2-04.

**P2-11 Routines and the scheduler: one flat table and one loop owned by the runtime**, high, simplify, L
- Merges: RT-25, STORE-12, STORE-13, ARCH-07, ARCH-18.
- Evidence: runtime has `routines.rs` (771), `routine_scheduler.rs` (407), `routine_scheduler_task.rs` (292), `tools/routine.rs` (791) and `wake_runtime.rs` (656), about 2.9K. Store routines are about 3K, with 11 occurrence dispositions and 3 `json_extract` indexes. `wake_intents` has attempts, backoff and `attempts_exhausted`, with continuation_context carrying handoff and answer context. There are three loops: app `wake_consumer.rs` (5s poll, plus 792 test LOC), `cli/pipe.rs:332-356` (its own 30s retry), and the SchedulerClock task. `lib.rs:191` publicly exports the backoff policy.
- How: use `routines(id, project_id, seat_id, prompt, schedule, tz, paused, next_due_at, last_run_id, deleted_at)` plus `runs.routine_id`. One runtime scheduler started by `Runtime::start` on the handle it is given, driven by Notify plus `sleep_until`. On each tick, in one transaction: create a task for each due routine (missed occurrences collapse into one run), advance `next_due_at`, dispatch tasks whose `wake_at` has passed, and compute "due" seats with one query. Wake context becomes `pending_messages`. Keep the DST rules. Delete `wake_intents`, `occurrence_*`, `wake_consumer.rs`, the CLI loop, the public backoff API and SchedulerClock. About 900 LOC runtime and about 500 store.
- Depends on: P2-08, P2-13.

**P2-12 User model: a short rewritten profile plus evidence**, high, rewrite, L
- Merges: RT-12, STORE-09, ARCH-06, CORE-03.
- Evidence: there are five tables (aggregates, episodes, revisions, sources, behavior cursors), ModelSource with parser_version and permissions, UserModelRewriteDispatchPin threaded through `generate()`, and per-project scope by default (`app runtime_data/decisions.rs:393-419`). Core is 1.36K, store 1.95K, runtime 987 and app 3.7K. The only source is internal (manual answers). GOAL 8 says the profile is short and rewritten, with no import and no per-project gating. App controls (`set_user_model_controls`, `remove_user_model_source`) are live.
- How: `user_profile(scope PK, text, previous_text, revision, updated_at)`, with one global scope by default, and `user_evidence(scope, decision_id, kind, text, at)`. Keep a controls row (paused, reset). The rewrite runs every N rows or on demand as one provider call within the 16 KiB cap. Delete sources, cursors, aggregates, belief_revision, controls and source types and the rewrite pin. About 1.5-2K LOC in total.
- Depends on: P2-09. The UI side is P3-09.

**P2-13 Event delivery: one runtime event stream, no durable cursors in the UI**, high, simplify, L
- Merges: RT-15, STORE-21, APP-12, ARCH-10, ARCH-M4.
- Evidence: there are broadcasts for provisional, admitted and host_conversation (`runtime_builder.rs:226-228`), plus `tool_activity` and `call_events.rs:64`. ProjectEventSubscription and ProjectListEventSubscription poll every 250ms under the store mutex. App `project_list_events.rs` (587, `load_consistent_project_window`), `project_events.rs` (671) and its tests (737) depend on this, as do 58 EventCursor uses and "Cursor" in 553 places. Lagged is handled four different ways. `bootstrap.rs:855` ignores Lagged, so a run shows as started only when it completes.
- How: send_to_seat and start_work return a RunHandle with an mpsc of that run's deltas. Add one `broadcast<RuntimeEvent{ProjectChanged, SeatChanged, RunStateChanged, InboxChanged}>`. On Lagged, the only rule is to re-read the snapshot. Delete ToolActivityRegistry, the admitted and host channels, `project_events` and `project_list_events` in both crates, and every cursor type except `before_id` paging for transcripts and decision history. About -3.5K LOC.
- Depends on: P2-14.

**P2-14 Intent-level Runtime API; the app stops orchestrating**, high, rewrite, L
- Merges: APP-02, ARCH-09, APP-M02, APP-M05.
- Evidence: `runtime_data` is 14,154 LOC. `bootstrap.rs:813-875` picks run and attempt IDs, spawns generate, and races `subscribe_run_admitted` with a 5-field filter. `ProjectRuntimeContexts` (`project_contexts.rs:71-120`) is a `RwLock<HashMap<ProjectId,Runtime>>` with recovery state. `read_admission.rs` (210) is a 4-slot gate that doubles as drain-on-shutdown. Dropping a gpui Task does not cancel the tokio read (`transcript.rs:11-19`). Prompt-command expansion exists only in the app (`bootstrap/prompt_commands.rs`).
- How: each surface keeps one tokio host (the app's `runtime_host.rs`, like `zed/gpui_tokio`). `Runtime::start(handle, data_dir)` provides intent methods (`send_to_seat`, `start_work`, `answer_decision`, `set_away`, ...), and the runtime picks IDs and owns the multi-project host. Wrap `executor.spawn` in an AbortOnDrop JoinHandle (about 15 LOC). Replace `read_admission` with a TaskTracker. Move slash-command expansion into the runtime send path. App ProjectModel, SeatModel and InboxModel are gpui Entities. Target `runtime_data` about 3-4K LOC.
- Depends on: P2-17.

**P2-15 The Runtime facade stops leaking Store**, medium, fix, M
- Merges: APP-03, ARCH-12.
- Evidence: `runtime/src/lib.rs:171-190` re-exports Store, StoreError, CommitReceipt and about 80 Input, Page and Cursor types. The app matches StoreError at `runtime_data/decisions.rs:29-42`, `:268-276` and `bootstrap.rs:875`. App tests open Store directly (`project_events.rs:57`, `new_work.rs:1111,1276`, `todo.rs:66`, `app_tool_flow.rs:314`).
- How: add `RuntimeError::kind() -> {NotFound, Conflict, Unauthorized, Unavailable, Invalid}` and DTOs. Drop the store re-exports. Provide `hull_runtime::test_support::open_temp_runtime()` behind a feature. Add a CI deny list for `hull_runtime::Store\b|StoreError|DecisionInboxCursor|EventCursor` in crates/app.
- Depends on: P2-14.

**P2-16 CommandId and revision CAS only where a user edit can race**, medium, simplify, M
- Merges: RT-09, STORE-18.
- Evidence: `CommandId::new()` appears 202 times in runtime and 220 in app, and is 1,134 references overall. There are 73 expected_revision, 58 control_revision and 59 RevisionConflict references, 22 `revision` columns and 19 pinned `cursor<=` reads. The legitimate uses are the events correlation id, routine occurrence UNIQUE and the app's pending routine command (`routines_view.rs:281-300`).
- How: mint a CommandId once in the app only for user commands held across a pending state (routine create and run-now, decision answer, seat message). Do read-modify-write inside one Store transaction. Keep CAS for drafts, routine edits and the profile, each with a comment naming the race. Use plain keyset paging. About -1.4K LOC.
- Depends on: P2-04.

**P2-17 Cancellation and shutdown: one token per run, one TaskTracker**, high, simplify, M
- Merges: RT-06, RT-16, ARCH-13.
- Evidence: ActiveRun (`lib.rs:320-333`) has 6 atomics, a Notify and a Mutex plus an AsyncMutex. `cancel()` is about 70 lines of lock juggling (`runtime_lifecycle.rs:191-330`). There are RunReservation, CancelWaiterGuard, an admission_gate, `begin_public_operation` at 92 sites, and Weak-map gates for project context registration and writes. StoreWorkerPool puts a semaphore of 4 in front of one `Mutex<Connection>` (`store_workers.rs:9-60`, `call`/`call_inner` pass-through).
- How: `ActiveRun { token, owner, project, done }`. `cancel` calls `token.cancel()` and awaits `done`, and the loop persists the terminal state once. Wrap only generate, the seat-message worker and the scheduler in a `tokio_util` TaskTracker, then on shutdown close it, wait, and drop the last `Arc<Store>`. Store calls become `spawn_blocking`. Keep a per-seat busy set. Delete StoreWorkerPool, reservations, gates, `fallback_shutdown_regression.rs` and the cfg(test) hooks. About -800 LOC.
- Depends on: P2-06.

**P2-18 Undo: single-phase, out of the Store, or git**, high, rewrite, M
- Merges: RT-11, STORE-15.
- Evidence: `tool_dispatch.rs:120-130` checks pending mutation snapshots before every dispatch. `project_mutation_rounds` and `project_mutation_snapshots` store BLOBs with pending and installed states and retention pruning. The store does project file IO with tempfile (`project_mutation.rs:32-75`). A pending snapshot blocks startup (`startup_reconciliation.rs:115`). The store side is 1,010 LOC. `hull undo` (`cli.rs:285-297`) runs in a separate process.
- How: move file writes into the runtime tools and keep atomic temp-plus-rename (invariant 2). Then either drop undo and the CLI subcommand (git is the undo, Q6), or keep one `undo_files(seat_id, path, before, turn_id)` overwritten every turn, with no pending state, pruning or gate. Remove `tempfile` from hull-store.
- Depends on: P2-06, owner (Q6).

**P2-19 Portable project definitions without a hash-CAS mirror**, medium, simplify, M
- Merges: STORE-16, RT-M05.
- Evidence: store `project_definition.rs` (766) plus tests is 980 LOC, with source_hash and manifest_hash CAS and its own three errors. Runtime `project_definition.rs` (842) has four size caps and change-during-read detection (`:19-22`, `:109`).
- How: parse the manifest, read the referenced files with the single file cap, and insert in one transaction. Use one optional `definition_files(project_id, path, hash)` if change detection is needed. About 350 runtime and 200 store LOC.
- Depends on: P1-03.

**P2-20 StoreError down to about 12 variants**, medium, simplify, M
- Merges: STORE-20.
- Evidence: `lib.rs:163-410` has 106 variants with slice jargon ("W2a work intent", "owner fence is stale"). The runtime matches individual variants (`ask_user.rs:414`, `team_composition/reads.rs:185,304`).
- How: shrink the enum alongside each table-group deletion, update the runtime matchers in the same PR, and finish at NotFound, Conflict, Invalid, Busy, AlreadyRunning, SchemaMismatch, SqliteTooOld, Sqlite, Io, Serde, Poisoned and Caused. Add a CI count of 15 or fewer.
- Depends on: P2-04.

**P2-21 Usage: one row per response, and wire per-seat cost**, high, fix, M
- Merges: STORE-17, STORE-M3.
- Evidence: `usage_records` uses report_key and revision with cursor paging (`usage.rs`, `usage_read.rs`, `mission_usage.rs`, 315 LOC). `mission_usage.rs:30,47` filters by `json_extract(context_json)` and sums JSON in Rust. `seat_usage_page` is the only per-seat read and nothing calls it in production. The app has no cache hit rate or seat cost (GOAL 3 and 14).
- How: `usage(run_id, attempt, seat_id, mission_id, model, input, output, cache_read, cache_write, cost_usd, at)`, written once per provider response. Add `usage_totals(project, Seat|Mission)` as SQL `SUM ... GROUP BY`, wire it through the Runtime into the seat view and roster, and show "tokens only" when the price is unknown.
- Depends on: P2-07, P2-28.

**P2-22 Store open path**, low, simplify, S
- Merges: STORE-25.
- Evidence: a recursive symlink resolver with depth 40 (`persistence.rs:218-264`), pragma read-back verification (`:80-98`), and `synchronous=FULL`.
- How: create_dir_all, the fs4 lock, open, then `WAL; synchronous=NORMAL; foreign_keys=ON; busy_timeout`, then the schema. Keep the coordinator lock and the mutex-hold warning. Goes from 423 to about 120 LOC.
- Depends on: P0-01.

#### 2b. Harness engine

**P2-23 One Tool trait, one short dispatcher, and simpler read-before-edit**, high, rewrite, L
- Merges: RT-04, RT-10, RT-M01.
- Evidence: ToolBackend (`tools.rs:213`) has 34 variants, and `dispatch_tool` (`tool_dispatch.rs:110-870`) is a 760-line else-if chain with two allows, so adding one tool touches 7 files. Authorization (MCP project scope `:302-316`, lead-only team tools `:422-444`) lives in that chain. Read receipts are one-shot and only valid for the next round (`project_edit.rs:21-60`, page-scoped `:29,188-206`). The edit tool streams page-scoped replacements through its own line-ending engine (`:382-705`, 864 LOC).
- How: `RuntimeTool { name, schema, scope: Host|Project|ProjectLead, execute(ctx, args) }`, with one file per tool family under `tools/`. Dispatch checks scope once, runs pre-hooks, executes, runs post-hooks and appends the result, in at most 150 LOC. MCP is an impl that carries its project. Read-before-edit becomes `HashMap<(SeatId, PathBuf), ContentHash>` set on read (a paged read records the whole-file hash) and on write. An edit fails with "file changed since you read it" when the hash differs. Edit reads the whole file under the cap, does an exact unique match with one normalized fallback, applies the dominant line ending, and writes atomically (about 250 LOC). All tools together come to about 5K LOC. Add an AGENTS rule: "a tool is one file plus one registration line".
- Depends on: P2-06.

**P2-24 One agent loop; lib.rs back to a facade**, high, rewrite, L
- Merges: RT-05, ARCH-14, RT-M02.
- Evidence: `generation_inner.rs:35-902` has 31 `let mut` flags. `generate()` takes 21 positional arguments with runs of None and false, and passes a placeholder route (`generation_commands.rs:34-56`). Admission and activation are spread over about 16 files totalling about 5.2K LOC. `lib.rs` (957) holds ActiveRun, QueuedSeatMessages, RuntimeInner, the fallback predicate (`:237-245`), the submit match and constants.
- How: `TurnRequest { seat, project, messages, route_plan, tools_enabled }`, `agent_loop.rs` (about 1.2K LOC) and `fallback.rs` (about 150). Keep `turn_loop.rs` and QueuedSeatMessages (GOAL 5). `lib.rs` keeps the facade only (about 150 LOC), with `runs.rs` and `seat_messages.rs` split out. The engine core is about 2.5K LOC.
- Depends on: P2-06, P2-17, P2-25, P2-16.

**P2-25 No source-hash pins on runs**, high, simplify, M
- Merges: RT-13.
- Evidence: 113 SourceRevision references in production. Placeholder hashes: `sha256(b"pending route resolution")` (`generation_commands.rs:42-45`), `b"hull-cli-lifecycle-v1"` (`cli/pipe.rs:421`) and `b"project-mcp-config-v1"` (`project_mcp_config.rs:81`).
- How: record `route_id` and `model` on the run. Read AGENTS.md and instructions fresh each turn. Delete SourceRevision from the Generate, routine and CLI signatures and from `portable_instruction_update` pinning. About -300 LOC in runtime, more in core and store.
- Depends on: P2-07.

**P2-26 Hook results as a typed transcript entry, not fake tool calls**, medium, simplify, S
- Merges: RT-17.
- Evidence: `hook_runtime/audit.rs` writes fake `hull_hook.PreToolUse` calls and filters them back out (`is_hook_audit_message`). `seat_view.rs:44` de-dupes diagnostics. `generation_admission.rs:14` builds stable synthetic IDs.
- How: add a HookNote entry kind that the prompt builder skips, and build the default system prompt per turn. Delete `audit.rs` and the filters. About -200 LOC.
- Depends on: P1-03.

**P2-27 One per-file cap instead of per-field caps**, low, simplify, S
- Merges: RT-18.
- Evidence: 60 `const MAX_*` in runtime. Examples are `commands.rs:19-28` (`MAX_COMMAND_METADATA_READ_BYTES = 8*1024+3`, `MAX_CUSTOM_COMMANDS=4096`) and `skills.rs:18-24`.
- How: keep `MAX_PROJECT_FILE_BYTES`, one count cap per discovered directory, and the context budgets the spec defines (skill index, web_fetch). Delete the rest. Skills plus commands come to about 1.1K LOC.
- Depends on: none.

**P2-28 One model catalog with prices for every offered model**, high, fix, M
- Merges: PRV-04, PRV-05.
- Evidence: both default routes, `gpt-6-luna` and `claude-haiku-5-5` (`provider_routes.rs:60,72`), and opus have no rates. `pricing.rs:40-77` knows 3 models and `model_capabilities.rs` knows 6. Model IDs are also hardcoded at `anthropic.rs:172,200`, `openai.rs:173,202,281`, `model_chip.rs`, `model_picker.rs` and `choices.rs`.
- How: `providers/src/catalog.rs` holds `const MODELS: &[ModelInfo]` (context window, max output, rates, native_search, exact_token_count). Delete `model_capabilities.rs` and fold pricing into the catalog. Add a test that every default-route and picker model has rates, and a CI grep that model literals appear only in the catalog and tests.
- Depends on: none.

**P2-29 Provider adapters: shared request helper, real error messages, file split**, medium, simplify, M
- Merges: PRV-03, PRV-06, PRV-08, PRV-12.
- Evidence: three Anthropic methods repeat credential, header, identity and error handling (`anthropic.rs:209-276`, `318-392`, `424-490`). `safe_message.rs` and the OpenAI `safe_*` allowlists (`openai.rs:901-978`) drop `error.message`, so a low credit balance never reaches the user. There are diagnostic Shape enums. `openai.rs` is 982 lines with stream state at `:563-980`. Providers code is about 63% tests.
- How: `authorized_post` and `map_http_error` in `anthropic.rs`. Add one `provider_message(body)`: error.message truncated to about 300 chars, with `sk-`, `Bearer`, `key=` and URL query strings scrubbed. Collapse ProviderErrorClass into FailureKind and turn diagnostics into `tracing::debug!`. Move OpenAI stream state to `openai/stream.rs`. Each PR deletes the tests for what it removes, and wire-level tests stay. About -450 LOC.
- Depends on: P0-03.

**P2-30 Provider config and auth: shared helpers, one config file, providers owns resolution**, medium, simplify, M
- Merges: PRV-02, RT-20, ARCH-23.
- Evidence: two OAuth stacks, `anthropic_oauth.rs` (664) and `openai_siwc.rs` (902), duplicate the error enum, Keychain store, refresh, sign-in and sign-out, with 1.66K test LOC. Runtime holds about 2.9K LOC of config and auth: `provider_connection.rs` (998, a lock file, CAS replace, a TEMP_SEQUENCE counter, "markerless legacy"), `provider_routes.rs` (549), `route_config.rs`, `auth.rs` (838), `seat_credentials.rs` and `startup_env.rs`. Keychain logic sits in both crates. The CLI and the app can both write routes.
- How: `adapters/oauth/common.rs` (about 300 LOC) holds PKCE and state, a generic JSON-in-Keychain store, `locked_refresh` and one OAuthError. Keep two thin managers, with SIWC keeping registration, id_token and revocation. Do not build a hook framework. Use one providers config written with tempfile and rename, re-read and merged per key before each write. hull-providers exposes `resolve(route) -> Arc<dyn Provider>`, and the runtime keeps seat-to-route selection. About -1.5K LOC net.
- Depends on: P2-31.

**P2-31 Move the CLI into its own crate and trim subcommands**, high, split, M
- Merges: ARCH-08, RT-28.
- Evidence: runtime declares `[[bin]] hull`. `cli/` is about 4.5K LOC plus 624 for bin. `auth.rs` parses CLI arguments. Runtime depends on tracing-subscriber and dotenvy. `args.rs` (322) and `help.rs` (176) are hand-written. `seat_send.rs:136-150` re-hashes route files.
- How: create `crates/cli` (hull-cli, bin `hull`) and move `cli/`, `bin/`, auth argument parsing, startup_env and tracing init into it. Grep `missions/`, `.agents` and `scripts/` for each subcommand, keep every one that is referenced, and fold the rest into `hull -p` flags. Use clap derive. Runtime is about -5.5K LOC and cli about 3K.
- Depends on: none. Do it early in Phase 2.

**P2-32 Voice: a plain transcribe function behind a feature, and a trimmed fork**, medium, simplify, M
- Merges: RT-21, VOI-01, VOI-02, APP-17, UX-17, APP-M06.
- Evidence: `runtime/voice.rs` (480) and `voice_model_install.rs` (550) pull bzip2 and tar into the harness. The core voice types are 697 LOC: an AudioDisclosure that only ever holds LocalOnly, a ConsentRequired error for a cloud path that does not exist, a TranscriptionSession trait with one impl, and a 4-state cancellation fence. The vendored sherpa fork is 3.7K LOC, mostly Tauri, Android, iOS and Windows code plus a 836-line README. There are per-screen VoiceHost impls for seat (173), decisions (493), new_work (299) and bootstrap (111). gpui-component 0.8.0 ships a `speech` module.
- How: move voice and install out of the runtime into hull-voice and the app. Core keeps VoiceTarget, TranscriptText and the ids. Write `transcribe(&ParakeetTranscriber, samples, rate)` run on `spawn_blocking`, and replace the fence with a CancellationToken plus a re-check after capture starts. Gate it behind a default-on `voice` feature so CLI and CI builds skip sherpa and cpal. Trim the fork to the macOS static path (about 300-400 LOC) and record the reason in DECISIONS. Dictation becomes a ComposerPill capability, so the per-screen voice files go away. Spike `gpui_component::speech` and note any gap in a `ponytail:` comment. About -2.5K LOC excluding vendor.
- Depends on: P2-42.

**P2-33 Core types and one time library**, low, simplify, L
- Merges: CORE-05, CORE-06, ARCH-17.
- Evidence: HostRunContext has a hand-written Serialize and Deserialize (`context.rs:62,79`). `ViewAvailability<T>` has 4 states with 121 uses. chrono is a dependency of all 7 crates, and jiff of core, runtime and app.
- How: one RunContext with a tagged `RunTarget`. Replace ViewAvailability with Option or Result once P2-06 removes "Unknown". Change Timestamp to `jiff::Timestamp` and remove chrono one crate at a time, checking with cargo-tree.
- Depends on: P2-06, P1-05.

**P2-34 MCP: concurrent calls, a small session key, simpler checks, catalog freshness, one connect helper**, high, fix, S
- Merges: MCP-02, MCP-03, MCP-04, MCP-05, RT-19.
- Evidence: one `Mutex<Service>` is held across `call_tool_once` (`lib.rs:209`, `516-548`) together with `max_concurrent_requests=1` (`:365`), so one slow tool blocks every seat. SessionKey has 6 fields, including a constant authorization hash (`project_mcp_config.rs:80-81`), plus TransportIdentity and EndpointMismatch. Cancel, closed and deadline are checked four times (`lib.rs:504-547`). Images are inlined as base64 text, and `list_changed` is ignored (`:385`, `:560-570`). The connect loop is duplicated (`runtime_builder.rs:103-165`, `host_config/project_context.rs:240-310`) with 11 `let _ = close`.
- How: store `peer: Peer<RoleClient>` for calls and keep the Mutex only for close. Snapshot the catalog revision under the RwLock so StaleCatalog still holds. Key on `{ project, server, config_revision }`. Use one `interrupted()` check before and after the broker. Add a small ClientHandler that sets a dirty flag on list_changed, and map images to a placeholder. Write one `connect_mcp_servers` that returns `McpSetupError{server, cause}` and logs close errors. Net about -150 LOC.
- Depends on: P2-06.

**P2-35 OpenAI-compatible Chat Completions adapter**, high, fix, M
- Merges: PRV-10, ARCH-11.
- Evidence: only Anthropic Messages and OpenAI Responses adapters exist, and nothing in the repo calls `chat/completions`. OpenRouter is accepted only through Responses (`route_config.rs:207-224`). GOAL.md:28 asks for a provider set like jcode's.
- How: add one `adapters/chat_completions.rs` (about 450-600 LOC) that reuses `shared.rs`, with a configurable base_url and key reference. Ship Ollama, LM Studio, OpenRouter, Groq, DeepSeek, Together and Gemini-OpenAI as config presets.
- Depends on: P2-29, P2-28.

#### 2c. Tests

**P2-36 One scripted fake provider**, high, rewrite, M
- Merges: TC-11.
- Evidence: there are 51 `impl .*Provider for`, and only three of them are real. Examples: `runtime/src/tests.rs` 6 and `route_fallback.rs` 5, with app fakes such as ParallelSeatProvider, AppToolFlowProvider and BlockingSeatProvider. There is no test-support feature.
- How: `hull_providers::testing::ScriptedProvider` (turns, recorded requests, an optional Notify gate) behind `test-support`, re-exported as `hull_runtime::testing`. Migrate file by file and keep bespoke fakes only where needed. About -2K LOC.
- Depends on: none.

**P2-37 Deterministic tests instead of wall-clock polling**, medium, rewrite, L
- Merges: TC-12.
- Evidence: there are 35 sleeps, 17 deadline loops, about 25 `wait_for_*` helpers and 66 tokio runtimes in app tests. `routines_view/tests.rs:9-46` sleeps on its own runtime. CI uses `--test-threads=2` because of flakes.
- How: use gpui's `run_until_parked` and `advance_clock`, a paused tokio clock, and channels. Keep one `eventually()` per crate for subprocess tests. Add `disallowed-methods` for `thread::sleep` and `tokio::time::sleep`. Drop `--test-threads=2`.
- Depends on: P2-36.

**P2-38 One integration binary per crate, and fewer serde round-trips**, low, simplify, S
- Merges: TC-19.
- Evidence: `autotests=false` with 16 `[[test]]` targets (runtime 9, store 6, core 1), `#[path]` registries, and 34 round-trip tests (`core/tests/public_contract.rs`).
- How: one `tests/integration.rs` per crate. Keep round-trips only for persisted and CLI-boundary types. About -300 LOC.
- Depends on: P0-13.

**P2-39 Delete the tests that pin removed machinery, in the same PR as the machinery**, high, delete, L
- Merges: RT-24, STORE-26, APP-21, TC-15.
- Evidence: runtime has about 31.5K test LOC across 9 binaries, with 91 names about uncertain, reconcile, replay or admission. Store has 10,661 test LOC and 152 tests, including 10,001-event and 1 MB replay tests and `transaction_replay.rs` (430). App has about 32K test LOC (`routines_view/tests.rs` 889, `wake_consumer/tests.rs` 792, `project_events/tests.rs` 737). In total 83 test names guard admission, cursor or revision behaviour.
- How: this is a sequencing rule, not a keyword purge. Each Phase 1 and 2 PR deletes its own pinning tests. Keep outcome tests: a run completes, cancel stops work, restart marks the run interrupted and does not re-run the tool, an answered decision resumes work, single-instance, fallback on 429, compaction, read-before-edit, hook veto, routine wake and pipe mode. Move inline test modules over 150 lines into sibling `tests.rs` files. Targets: runtime about 6K, store about 2K, app about 10K test LOC.
- Depends on: each machinery item.

#### 2d. App architecture

**P2-40 Theme as a gpui Global**, high, rewrite, L
- Merges: APP-09.
- Evidence: 262 `theme: &Theme` parameters. `set_theme` exists on SeatView, TranscriptView and SeatTodoView. `Theme::for_appearance` is rebuilt in `about.rs`, `transcript.rs`, `shortcuts_view.rs` and per frame. There are zero `cx.theme()` uses.
- How: `impl Global for Theme`, set in main and from an appearance and contrast handler that calls `apply_to_kit` only there. Add an `ActiveHullTheme` trait and replace the parameters mechanically. About -600 LOC.
- Depends on: none.

**P2-41 render() reads only**, high, fix, M
- Merges: APP-08.
- Evidence: `render.rs:63-73` sets the window title, rebuilds the theme and calls `apply_to_kit` every frame. `theme.rs:173-185` has an AppliedKitTheme guard against an infinite re-render. `render.rs:674-760` bumps `seat_view_epoch` and creates SeatView inside render.
- How: create or replace SeatView in `select_seat`, set the title on destination change, and apply the theme in the appearance handler. Delete `seat_view_theme_key`, `seat_view_dto` and the epoch. Add a review-checklist rule: no `cx.new` or `set_global` inside render.
- Depends on: P2-40.

**P2-42 Composer as an Entity**, medium, rewrite, M
- Merges: APP-14.
- Evidence: ComposerPillProps has about 40 fields and 19 `Rc<dyn Fn>` handlers (`composer_pill.rs:204-268`, a 1,719-line file). Three parents wire it separately (`new_work.rs:737`, `seat_view/presentation.rs:299`, `hull_conversation/composer.rs:49`).
- How: an Entity that owns its TextareaState, model chip and voice, and emits `ComposerEvent::{Send, Stop, ModelChanged, OpenProviderSettings}`. About 700 LOC in total.
- Depends on: P2-40.

**P2-43 Shell becomes a thin Workspace with one Entity per destination, organised by feature**, high, split, XL
- Merges: APP-01, APP-23, ARCH-24.
- Evidence: AppShell (`shell.rs:176-265`) has about 86 fields, 10 tasks, 5 epochs and a `struct_excessive_bools` allow. The shell module is 15,782 LOC. Project home spans 4 files (about 3.2K LOC), and so does the Inbox (about 6K). 23 files are over 800 lines and 52 over 500.
- How, one PR each with tests moved: (1) Sidebar entity, (2) ProjectHomeView, (3) AwayView, (4) CommandPalette, (5) `active: Destination`, holding one Entity per destination. Use one folder per surface (`inbox/{model,view,detail}.rs`) with production files at 600 lines or fewer. Remove each allow when its function is split. The target shell is 2K LOC or less.
- Depends on: P2-40, P2-41.

**P2-44 Keyboard handling on GPUI actions and key contexts**, high, rewrite, L
- Merges: APP-10, UX-14, UX-15.
- Evidence: a custom ActionId enum (`keymap.rs:10`, 864 LOC) and one gpui action, against 41 `on_key_down` handlers and about 60-94 raw key comparisons. There are 3 `key_context` uses. `key_handling.rs` is 815, `keyboard.rs` 427 and `key_dispatch.rs` 164. Key-up swallowing hacks sit at `shell.rs:73-75`. `main.rs:51,165-172` already proves the target pattern. The shortcut recorder includes conflict and reset state.
- How: `actions!` per area with `KeyBinding::new(.., Some(context))` defaults, a `.key_context()` on each view root and `.on_action`. User overrides load through `cx.bind_keys`, with a one-time migration of the saved format. Start with the Inbox. Settings > Shortcuts becomes a read-only grouped list with "Open keymap file". About -1.6K LOC.
- Depends on: P2-43 for the shell parts.

**P2-45 Delete generation and epoch counters next to owned tasks**, high, delete, M
- Merges: APP-11.
- Evidence: 43 `*_generation` or `*_epoch` u64 fields next to 33 `Option<Task>`. For example `transcript.rs:532-533` bumps the counter and then drops the task. There are 45 `.detach()` calls.
- How: where a spawn is stored, delete the counter. Where it is detached, store it and then delete the counter. Keep at most 5 for channel results, each with a one-line reason. About -500 LOC.
- Depends on: P2-14 (AbortOnDrop).

**P2-46 Adopt the gpui-component 0.8.0 widgets Hull hand-builds**, high, rewrite, L
- Merges: APP-13, UX-16, UX-M1.
- Evidence: the pinned 0.8.0 ships sidebar, command, list, setting, title_bar, spinner, empty, skeleton, notification, tab, dialog, virtual_list, diff, questionnaire, message_scroller and speech. Hull uses only input, button, tooltip, menu, scroll, switch, kbd and text. It hand-builds the sidebar (about 2K LOC), the palette (about 2.4K), `hull_spinner`, empty and loading states (duplicated at `shell/widgets.rs:597`), tabs (4 renderers), the title bar, focus_trap and list_nav. `components/` is only 362 LOC. There are 138 raw `px(<digit>)`.
- How: adopt one module at a time, verified with capture and score, in order of least risk: Spinner, Empty/Skeleton, TitleBar, List+ListDelegate for palette results, setting::Settings, tab, dialog and notification, message_scroller, then try SidebarMenu. Add `page_header` and `row` to components. Each kept hand-roll gets a `ponytail:` comment naming the gap. Add a check that bans `px(<digit>` outside `theme.rs` and components. Record a keep or adopt verdict per module in architecture.md. Roughly -3K LOC.
- Depends on: P2-40.

**P2-47 View code out of the data layer**, high, split, M
- Merges: APP-05, UX-20.
- Evidence: NewWorkComposer has `impl Render` in `runtime_data/new_work.rs:821` (1,835 lines). `model_picker.rs` (617) and 7 runtime_data files import gpui. User copy lives in `runtime_data/new_work.rs:64-75` and `802-928`.
- How: move the views into `new_work_view/` and put model_picker next to the composer. `runtime_data` returns typed states, views own their strings, and the host module contains no gpui.
- Depends on: P2-14.

**P2-48 The fixtures module becomes the real view model**, high, rewrite, M
- Merges: APP-06, UX-19.
- Evidence: `fixtures.rs:48-63` defines AppSeat `{id: String, age: String}`. AppSnapshot is used 42 times alongside `runtime_seats` (`shell.rs:195,223`), joined by string compares (`render.rs:119,685`, `sidebar_rendering.rs:515,538`). The Human variant carries `#[allow(dead_code)]` and is used by capture and palette tests. There is also `SidebarEntry::Seat{fixture_index}` and a second screen enum, AppScreen.
- How: delete AppSnapshot and AppSeat and key by SeatId with `hull_core::SeatView`, formatting age in render. Rename the remainder to `view_model.rs` or `seat_status.rs`, rename `fixture_index` to `row_index`, and gate Human with `cfg(any(test, feature="offscreen-capture"))`. Fold AppScreen into AppDestination. About -300 LOC.
- Depends on: P1-08.

**P2-49 Child views emit events instead of calling AppShell**, low, fix, S
- Merges: APP-15.
- Evidence: RoutinesView, ShortcutsView, ProviderProfiles and NewWorkComposer hold `WeakEntity<AppShell>`. There is one EventEmitter in the crate.
- How: add an EventEmitter per child and `cx.subscribe` in the shell, then delete those fields.
- Depends on: none.

**P2-50 Screen geometry out of the token file**, low, simplify, S
- Merges: APP-25.
- Evidence: 28 of the 73 constants in `theme.rs` are screen-specific. `shell.rs:34-42` imports 25 of them. There are 131 raw `px` literals.
- How: `theme.rs` keeps spacing, type, radius, colour and control heights, and geometry moves into each view. Extend the ratchet to count `px\([0-9]`.
- Depends on: P2-46.

### Phase 3: the UX core loop

**P3-01 Launch into Hull chat and restore the last screen**, blocker, fix, S
- Merges: UX-01, UX-M2.
- Evidence: `destination_navigation.rs:37-50` always returns ProjectHome. ia.md:20 says "Pick up where I left off", GOAL 9 says Hull chat is primary, and GOAL 11 says "resume where you were". The README hero shows Project home.
- How: persist the last destination with its IDs and restore it, validating that it still exists. Otherwise fall back to Hull chat. Fixture mode passes its destination through AppLaunch. Update the ia.md Launch row and its test. About 40 LOC.
- Depends on: P2-05 for chat quality (this can land first).

**P3-02 First-run path and one provider notice**, blocker, fix, M
- Merges: UX-03, UX-M3.
- Evidence: there is no onboarding. Sign-in is a ghost link on No project. `hull.md:12` defers project-free startup. `seat.webp` stacks 3-4 provider errors. Two recovery implementations disagree on copy (`hull_conversation.rs:387-402` and `seat_view/provider_recovery.rs:145-160`), plus "Saved model unavailable" and "No model" chips.
- How: one `provider_notice(status) -> (message, action)` rendered as a single composer banner (about -150 LOC). First run: connect a provider, then open a folder, then land in Hull chat with the project lead staffed. About 200 LOC new.
- Depends on: P2-30 for the profile flows.

**P3-03 Answer questions in the thread that asked them**, blocker, rewrite, M
- Merges: UX-04.
- Evidence: inbox questions render read-only in the transcript (`transcript/presentation.rs:511-571`), and answers exist only in `decisions_view/answer.rs`. Hull chat shows nothing. gpui-component ships `questionnaire`.
- How: build the answer block on `gpui_component::questionnaire` if it fits, otherwise move it to `components/answer.rs`. Render it under the question row in both chats, submitting through the same decision command. The Inbox stays as the aggregate view.
- Depends on: P2-05, P2-09.

**P3-04 Show edits as diffs**, high, fix, S
- Merges: UX-18.
- Evidence: there is no diff rendering anywhere in the app. edit and apply_patch show as generic tool cards. gpui-component ships `diff`.
- How: `gpui_component::diff::{DiffState, Diff}`, collapsed by default inside the `tool_calls.rs` row, with a patch synthesised for edit. About 80 LOC.
- Depends on: P2-46.

**P3-05 Role naming and seat header**, high, fix, S
- Merges: UX-06, UX-13.
- Evidence: `header_role` maps operator to "Project lead" (`seat_view/presentation.rs:24-27`, test `:544`). The fixture project is named "Hull" (`capture_fixtures.rs:33,133`), so the hero shows "Hull" three times. The header can read "Designer" over "Designer" (`:159-170`).
- How: operator shows as "Operator". Rename the fixture project. Drop the duplicate workspace label. When there is no task, the title is the display name and the role is omitted if it matches. Show model and cost only when known. Put the 5 user-facing nouns in ia.md.
- Depends on: none.

**P3-06 Sidebar: one-line seat rows and fewer sections**, high, fix, M
- Merges: UX-11, UX-10, UX-05.
- Evidence: "No current task" appears 5 times as the primary line (`sidebar_rows.rs:424`), mandated by `sidebar.md:45`. There is a TOOLS section with Routines and Learned (`sidebar_rendering.rs:343`). There is a Missions tree (`missions.rs` 218, `project_scope_slices.rs` 94) with pods and an "Ungrouped" group. ProjectScope is a destination. GOAL 3 needs per-mission cost and GOAL 6 keeps missions optional.
- How: one 28-32px line per seat, with the role as primary text and the task trailing in muted text when present. Delete the "No current task" string. Remove TOOLS: Routines goes in the project menu and palette, Learned in Settings. Remove the sidebar Missions tree and pod grouping. A mission shows as an Active work row with cost and waiting count that opens the ProjectScope view. About -300 LOC.
- Depends on: P2-43, owner (Q5).

**P3-07 New work: drop the seat and model pickers**, high, simplify, M
- Merges: UX-07.
- Evidence: the modal shows project, "Seat · Auto", "No model", Run now/Schedule, Dictate and Send, plus "model route is unavailable". It is about 3K LOC. AGENTS.md:13 says agents manage the team.
- How: keep project, text, Send and Schedule, and rely on Auto admission (`new_work.rs:570`). Then decide whether Cmd-N should focus the lead's chat with Schedule in ComposerPill (Q8). About 1.2K LOC.
- Depends on: P2-47, P2-42.

**P3-08 Inbox trim**, medium, simplify, M
- Merges: UX-08, UX-26.
- Evidence: decisions_view is 6,096 LOC. The Elsewhere tab is a store filter for questions owned by others. Snooze lasts only for the session (`decisions_view.rs:193/243/520`). There is a stopped-run retry (`loop_stop_retry` 268). The manual refresh button (`presentation.rs:81-85`) is unnecessary because the view is event-driven. Answer looks disabled while a choice row is focused.
- How: replace Elsewhere with a collapsed "Hull is handling N" in Waiting, or move it into the briefing. Delete or persist snooze. Move stopped-run retry to an operator-posted question. Keep `review_links`' safety and trim only its presentation. Remove refresh, keep Retry on error, show key hints in tooltips, and make Answer primary whenever a choice is highlighted. About 4.5K LOC.
- Depends on: P0-22, owner (Q9).

**P3-09 "What Hull has learned" becomes a Settings section**, high, simplify, M
- Merges: UX-09.
- Evidence: `user_model_view/` is 3,333 LOC with a scope segment and Learn and Use toggles, both off by default (`core/user_model/controls.rs:3`, `render.rs:245-346`). GOAL 8 calls for no per-project gating.
- How: one "Learn from my answers" switch (default per Q7). Use follows away mode. One global profile with per-belief Correct and Forget. Move it under Settings. About 1.5K LOC.
- Depends on: P2-12.

**P3-10 Plain words in user copy**, high, fix, S
- Merges: UX-12.
- Evidence: 53 literals contain "route" (`new_work.rs:64,67,75,287,802`, `decisions.rs:331`). Also "Some scopes unavailable" and "queued request" (`project_active_work_rendering.rs:112,441`), "status unknown" (`project_home.rs:202`) and "Runtime driver/executor" (`runtime_host.rs:74,142`).
- How: fix them by hand ("model", "Waiting to start", "Hull couldn't start its agents" with expandable details). Add a test that scans literals in a curated list of view files against an allowlist.
- Depends on: P2-47.

**P3-11 Project home: consistent status and less duplication**, medium, fix, M
- Merges: UX-21, UX-M6.
- Evidence: the header says "0 working · 4 idle · 1 status unknown" next to three "Pending · 1 queued request" rows. Needs you duplicates the Inbox (`project_home_rendering.rs:498-612`), and ia.md:66 keeps it deliberately. Project home is about 3.2K LOC.
- How: derive the header counts and Active work from one per-seat status value, add a test that queued work is never counted as idle, and drop "Some scopes unavailable". Then propose replacing Needs you with "N waiting in Inbox", editing ia.md:66 in the same PR (Q5).
- Depends on: P2-13.

**P3-12 Away state visible where the user works**, low, fix, S
- Merges: UX-27.
- Evidence: away is a toggle in the sidebar footer. The away files total about 1.5K LOC.
- How: add one indicator in the Hull chat header or composer footer, bound to the same state, with the toggle in one place. About 30 LOC.
- Depends on: P2-05.

**P3-13 Recapture README screenshots from the pinned build**, medium, fix, S
- Merges: UX-22.
- Evidence: screenshots show a sidebar "Needs you" list that no code renders and grey dots on idle seats (the code draws Running only). There is no Hull chat shot. They were last changed at `41630279a`.
- How: recapture with `scripts/ui-capture/dev.sh` in the order Hull chat with delegation, seat with tool rows and a diff, Inbox, palette. Put the build SHA in the caption.
- Depends on: P3-01 to P3-06.

**P3-14 Configurable idle setting (GOAL 11 gap)**, medium, fix, S
- Merges: none (gap recorded in the RT-08 review).
- Evidence: GOAL.md:40 asks for configurable idle shutdown, and the app has no setting.
- How: an `idle_after` value in Settings, read by the derived dormancy rule from P1-04.
- Depends on: P1-04.

### Phase 4: release hardening

**P4-01 A tolerant `.mcp.json`**, high, fix, S
- Merges: HE-M1.
- Evidence: `deny_unknown_fields` on file and server (`project_mcp_config.rs:24,31`). One bad server fails the whole file (`:61-67`). Only stdio and http are accepted (`:82-96`). Exactly one `Authorization: Bearer` header is allowed (`:186-200`).
- How: warn on unknown keys. Return a Result per server and show each failure in the UI while the rest load. Allow arbitrary headers, keeping their values out of Debug output. Give "sse" a clear per-server error.
- Depends on: P0-08.

**P4-02 Default web search must not impersonate a browser**, medium, fix, S
- Merges: RT-M03.
- Evidence: `web_search.rs:31-32,498` scrapes `html.duckduckgo.com` with a Chrome/120 user agent. GOAL-V2.md:51 specifies Exa and Tavily.
- How: use an honest `Hull/<version>` user agent, or drop DuckDuckGo and return "configure Exa or Tavily, or use a model with native search". Keyless search only behind an opt-in (Q10). About -150 LOC.
- Depends on: none.

**P4-03 Pre-release real-model smoke and the footprint check**, medium, fix, S
- Merges: none (release gate from the TC-09 revision and the keep list).
- Evidence: `smoke.sh` covers skills, commands, hooks, web, MCP, undo and ask_user and is never run. `examples/footprint.rs` measures about 267 KiB per seat.
- How: both run as manual pre-release steps in the checklist, or from release.yml on the integrate runner. Fail if per-seat RSS regresses more than 20% against `architecture.md`.
- Depends on: P0-05.

---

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
- rmcp with `reinit_on_expired_session=false`, the BeforeDispatch/Uncertain split in MCP, catalog-revision guards, and shared MCP sessions (GOAL 13).
- `opaque_id!` UUIDv7 ids, Scope parse-don't-validate, every DomainEvent having a producer, and core with no IO.
- Local Parakeet transcription with SHA-pinned archives, and cpal plus ringbuf capture.
- The jiff bundled tz and the DST rules in DECISIONS.

**App and UX**
- Major surfaces already as Entities. gpui-component Input, Button, PopupMenu, Tooltip and Kbd. `components/markdown.rs` on TextView.
- `format.rs`, `list_nav`, `list_state`, `theme.rs` tokens with increase-contrast, the token ratchet, and the editable keymap feature.
- tokio confined to one runtime thread bridged into GPUI. `panic_log.rs`.
- Offscreen capture as an opt-in feature, `scripts/ui-capture/dev.sh`, and the `capture_seed` example.
- Honest unknown states ("Cost unknown", "at least $X", skeletons). Status dot only when running. Inbox J/K, number keys, Enter and Esc. Stop replacing Send. Drafts surviving restart. Copy on turns and code.
- The context ring with cache hit rate, the 720px chat column, the compaction divider, one autonomy switch and no approval gates, the plain-wording and no-em-dash rules, cold independent scoring (with a smaller rubric), and the Cmd-K palette with no-match guidance.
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

**Legal and distribution**
- [ ] LICENSE committed. THIRD_PARTY_NOTICES generated by cargo-about and bundled in the .app. Parakeet NOTICE written by `hull voice install` (P0-04).
- [ ] The Anthropic request shape decided, and the code and DECISIONS agree (P0-03).
- [ ] `cargo deny check` (advisories and licences) passes in the release job (P0-16).

**Build, signing, notarisation**
- [ ] A fresh clone builds on a second Mac with no sccache and no home-path config (P0-06).
- [ ] Release built only from a tag on main, with toolchain pinned, no dev wrappers and a clean cache (P0-05).
- [ ] Signed with Developer ID, `--options runtime`, a secure timestamp and minimal entitlements (audio input only).
- [ ] `notarytool submit --wait` succeeds and the ticket is stapled. `spctl -a -vv Hull.app` reports "accepted" on a machine that has never seen Hull.
- [ ] Release binary loads no dotenv or `CARGO_MANIFEST_DIR` paths (P1-08).

**Install and first run**
- [ ] A downloaded zip opens without a Gatekeeper override.
- [ ] First run leads to: connect a provider, open a folder, land in Hull chat with the project lead staffed (P3-01, P3-02).
- [ ] The README quick start works for someone outside the team, and `usage.md` is a task guide (P0-21).
- [ ] A Finder-launched app finds `cargo`, `node`, `npx`, `uv` and `gh` for shell, hooks and MCP (P0-08). A typical Claude Code `.mcp.json` loads, and a bad entry fails alone (P4-01).

**Data safety and restart**
- [ ] Schema identity uses `application_id`. A reopen at CURRENT-1 resets cleanly (P0-01).
- [ ] An upgrade moves old data aside and shows a notice (P0-02).
- [ ] Killing the app mid-tool and relaunching marks the run interrupted. The next provider request is well-formed, and the tool is not re-run (P2-06).
- [ ] Each of the six invariant tests from section 2 passes (P0-22).
- [ ] No secrets appear in transcripts, logs, error text or headers (grep test over a smoke run's data dir).

**Crash and error handling**
- [ ] `panic_log.rs` writes a bounded, redacted panic file. No `unwrap` or `expect` in production code (lint deny, P0-13).
- [ ] No unlogged `let _ =` on fallible calls. Provider errors show the provider's own scrubbed message (P2-29).
- [ ] One plain message for runtime start failure, with expandable details. No internal vocabulary in user copy (P3-10).

**Performance budgets** (targets in architecture.md, measured by the footprint example and a 50k-event store test)
- [ ] Cold launch to first usable frame within the ADR-0007 target, measured by a tracing span (P1-09).
- [ ] Per-seat RSS is no worse than the baseline of about 267 KiB per added seat plus 20%. Idle CPU is near zero, with no 250ms polling (P2-13).
- [ ] `transcript_page`, away state and chat history load in under 20ms at 50k events. No store call holds the mutex over 100ms in debug (P2-01 to P2-04).
- [ ] Per-tool-call overhead has no extra DB round trips (P2-06, P2-18).

**Capabilities (GOAL acceptance)**
- [ ] Hull chat delegates, shows delegation rows and answers questions inline (P2-05, P3-03).
- [ ] Inbox answer routes back. Away mode answers, logs its reasoning and shows the briefing.
- [ ] A routine wakes a dormant seat, and the result lands in the inbox or briefing (P2-11).
- [ ] Per-seat and per-mission cost and cache hit rate are visible for the default models (P2-21, P2-28).
- [ ] Fallback works across at least two vendors plus one OpenAI-compatible route (P2-35).
- [ ] `hull -p` pipe mode works headless (P2-31). Voice dictation works with the `voice` feature on (P2-32).
- [ ] The manual pre-release `smoke.sh` passes against a real model (P4-03).

**Docs and repo hygiene**
- [ ] About 9 maintained docs, link check green, no `missions/` and no ADRs (P0-17 to P0-21).
- [ ] README screenshots are recaptured from the release SHA (P3-13).
- [ ] CI green with PR tests, the ratchet script and the lint denies, and ratchet baselines no worse than at freeze.

---

## 6. Open questions only the owner can decide

| # | Question | Recommendation |
|---|---|---|
| Q1 | Keep the Anthropic subscription OAuth request shape (Claude Agent SDK identity, claude-code beta header), or support Claude only by API key or Console credits? | Drop the identity and beta header. Ship API key and Console. Revisit subscription support only with explicit written terms. Record one DECISIONS line either way. |
| Q2 | Which licence? | A permissive licence (MIT or Apache-2.0) fits the "others install it" alpha and the GPL look-only policy for references. Block release.yml until it is chosen. |
| Q3 | Get a paid Apple Developer ID for notarisation now? | Yes. Without it there is no alpha other people can install. |
| Q4 | Approve the gate bundle (PR nextest, ratchet script, staged lint denies, cargo-deny at release). After that, collapse staging and dev to main only? | Approve the bundle now. Keep staging and dev until PR test time is measured under about 15 minutes, then collapse. A merge queue is not available on a private personal repo, so manual owner merge is the gate. |
| Q5 | Cut missions and pods from the sidebar, and replace Project home's "Needs you" with an Inbox link (reversing ia.md:66)? | Yes to both. Missions stay in the runtime as Active work rows with cost. One place for questions (Inbox plus inline in the thread). |
| Q6 | Undo: keep `hull undo` with a single-phase `undo_files` table, or rely on git? | Rely on git for alpha (GOAL 14 says "undo only if trivial"). Delete the CLI subcommand. Add a single-phase table only if users ask. |
| Q7 | Should user-model learning default to on? | On by default, with a visible off switch in Settings. "Use" follows away mode. A model that does nothing by default cannot deliver away mode. |
| Q8 | Keep the New work modal, or make Cmd-N focus the lead's chat with Schedule in the composer? | Make it the lead's chat. Schedule moves into the composer. Delete the modal once one-off scheduling is proven there. |
| Q9 | Inbox: drop the Elsewhere tab and the session-only snooze? | Replace Elsewhere with a collapsed "Hull is handling N" in Waiting. Delete snooze for alpha. |
| Q10 | Keep keyless DuckDuckGo search? | Drop it. Use native model search or Exa/Tavily, and give a clear message when neither is set. |
| Q11 | Ship voice in the alpha build? | Yes, it is GOAL 12. Default-on `voice` feature for the app, off for CLI and CI builds. Trim the sherpa fork to macOS. |
| Q12 | Hull chat home vs "Hull" naming: keep "Hull chat" as the sidebar label? | Keep "Hull chat" per GOAL, use "Hull" only for the app, and never name a demo project "Hull". |
| Q13 | Delete `docs/adr/` and fold still-true lines into DECISIONS, and remove `project.yaml` if OpenRig no longer needs it? | Delete the ADRs now (they actively defend machinery being removed). Leave `project.yaml` until the rig is confirmed to no longer read it. |
| Q14 | After the alpha tag, carry `user_profile` and `routines` across schema bumps? | Yes, with a plain SQL copy of those two tables (not a migration framework). Everything else may still start fresh. |
| Q15 | Keep the full shortcut recorder or editor for alpha? | No. A read-only list plus "Open keymap file". Rebinding still works through the file. |
| Q16 | Which CLI subcommands stay (`seat send`, `transcript`, `inbox`)? | Keep any subcommand referenced by scripts or the rig. Fold the rest into `hull -p` flags. Decide after the grep in P2-31. |