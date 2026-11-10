# Hull agent rules

Hull is a fast, light Rust + GPUI macOS app for running teams of AI agents: seats, one decision
inbox, away mode, routines, a user model, MCP and many providers, all on one shared harness.
This file is about writing Hull's code. Seat roles, worktrees, queues, review rotas and branch
choreography are team operations; they live in the OpenRig rig spec, not in this repo.

## Product constraints

- `GOAL.md` is the product. Every change keeps its capabilities. A feature GOAL does not name is deleted whole.
- Build plain: the simplest thing that works, through existing seams. Machinery (ledgers, receipts,
  leases, revisions, replay, reconciliation, admission gates, retry state, caches, extra channels)
  needs a GOAL item and an observed failure. See `docs/RUST.md#machinery`.
- One harness: Hull chat, project leads and every seat use the same agent loop, tools, tables and
  transcript view. Never a second chat path.
- Agents manage the team. The only manual team control is a seat's provider/model.
- No migrations in alpha: a schema change starts fresh data. Never delete user data silently;
  move the old file aside and tell the user.
- A crash loses at most the in-flight turn. No crash-proof guarantees, but never auto-re-run a tool
  call whose outcome is unknown.
- UX bar: Claude Code desktop, ChatGPT desktop and t3code for chat and agent surfaces; Zed and
  gpui-component for chrome and code organisation.
- References are learn-only: write our own code. GPL code (openhuman) is look-only. Crates as
  dependencies are fine. Name sources in the PR.

## Where things are

- `GOAL.md`: capabilities, acceptance lines, alpha bar. `DECISIONS.md`: still-binding calls only;
  replace a line in place when it changes.
- `docs/RUST.md`: Rust and GPUI rules, safety invariants, and the check behind each rule.
- `docs/alpha-audit.md`: the open change list to alpha. Delete it when alpha ships.
- `docs/usage.md`: user guide. The crate graph is in `docs/RUST.md#layering`.
- `docs/design/`: `ia.md` (screens, jobs, references), `screens/*.md`, `patterns.md`, `ui-review-rubric.md`.
- `crates/<name>/README.md`: at most 15 lines (what it owns, entry file, allowed deps, one trap).
- Open work is GitHub issues. No PROGRESS, NOTES, status or proof files.

## Commands

- `cargo fmt --all` and `cargo clippy --workspace --all-targets -- -D warnings`.
- `cargo nextest run -p <crate>` for each crate you touched, before pushing.
- `scripts/check --fast` before pushing. CI runs `scripts/check` in full plus `scripts/pr-rules`.
- Target dir and sccache are per-machine settings in `~/.cargo/config.toml`, never committed.
- Tests and captures use `--data-dir <scratch>`. Real data only when the owner asks.
- Screenshots: `scripts/ui-capture/dev.sh shot <out-dir> <scenario> [light|dark]`, out of git.

## Code rules (each has a check; details and reasons in docs/RUST.md)

1. No `unwrap`, `expect`, `panic!` or unchecked indexing in production. Propagate with `?`.
   Ignoring a result is `.log_err()` or a comment saying why.
2. Files at most 600 production lines. Functions at most 60 lines and 5 arguments. Split by feature.
3. No new `mod.rs` or `#[path]`. The module tree is the file tree (both counted; they only go down).
4. `#[expect(lint, reason = "...")]`, never `#[allow]`.
5. Libraries return one `thiserror` enum per crate, at most 15 variants, each constructed somewhere.
   `anyhow` only in binaries.
6. Dependencies point one way: core <- store/providers/mcp/voice <- runtime <- app/cli.
   The app never names `hull_store` types, even through re-exports.
7. No wrapper, one-impl trait, builder or helper used once. No speculative variants, fields or
   parameters. No `pub` item without a production caller.
8. Full-word names. No slice, mission or work-package codes in code, tests or fixtures.
   Comments say why, never what.
9. Store is sync; runtime calls it via `spawn_blocking`. Never hold a lock across `.await`.
   Cancel with a `CancellationToken` or by dropping the `Task`; no generation/epoch counters.
10. GPUI: `render` only reads state; commands are gpui actions with a `key_context`; the theme
    is a global; use the gpui-component widget when one exists.
11. Never print or commit keys or tokens. Never send another product's identity, prompt or headers.
12. Keep every safety invariant in `docs/RUST.md#invariants`. Removing one needs the owner.

## Deletion first

- Before adding, find what to delete. A replacement deletes the old code, UI, tests and docs in the same PR.
- Delete outright; git is the backup. No archive folders, commented-out code or `legacy` paths.
- Deleting machinery deletes the tests that guard it, in the same PR.
- Deletion PRs have no size cap. New behaviour aims for about 300 changed lines; more than +400 net
  production lines needs the owner's `large-change` label.
- Ratchets only go down. After lowering a count, run `scripts/check --update` and commit the
  baseline. Raising one needs the owner's `ratchet-raise` label.

## Pull requests

- Open PRs against `staging`; green `staging` promotes to `main`. No stacks.
- Title: conventional-commit prefix, then what the user can now do, in plain English.
- Body follows `.github/pull_request_template.md`. `## Deleted` is required.
- Merge when CI is green (fmt, clippy, nextest, `scripts/check`, `scripts/pr-rules`) and, for a PR
  that adds or restructures a screen, the cold rubric score is 9+. The owner merges. Review is advisory.
- If staging goes red, revert the change and its tests. Every pushed branch ends merged or deleted.

## Tests

- Name tests for the behaviour they protect.
- Test only behaviour people rely on or a costly silent failure. No tests for getters, plumbing,
  wrappers, serde round-trips of derived types, or implementation mirrors.
- Drive tests through public APIs (Runtime methods, view actions). No `*_for_test` methods or
  `#[cfg(test)]` fields in production types.
- One fake provider: `hull_runtime::testing::ScriptedProvider`. No sleeps; wait on a channel,
  `Notify`, a paused tokio clock or `run_until_parked`.
- One integration test binary per crate. Model-path end-to-end runs once on the cheapest
  configured route at low effort.

## UI

- Start from the screen spec in `docs/design/screens/` and the references `ia.md` names.
- Use `theme.rs` tokens; no raw colours or `px(` literals in views.
- Every interactive row and button has hover, selected, pressed and focus states, a tooltip if
  icon-only, and a keyboard path. Follow macOS conventions.
- Tests assert behaviour and data, not markup or layout. Captures use real components on a seeded
  scratch data dir.
- Agent-supplied URLs and paths are a trust boundary: confirm before opening, strip control and
  bidi characters.

## Docs

- A doc exists only if it changes what someone builds next. `scripts/check` lists the allowed
  Markdown paths; anything else fails CI.
- No em dashes. Plain words. No status prose ("pending", "not proof") in specs.
- A bug is fixed in code, not with a new rule. Prefer a machine check over prose.
  A change to this file removes at least as much as it adds.
