# Hull agent rules

Hull is a fast, light Rust + GPUI macOS app for running teams of AI agents on one shared harness.
`GOAL.md` and the live FigCraft design define the product. Every change keeps their accepted capabilities.

## Authority

- `GOAL.md`: capabilities and alpha bar. `DECISIONS.md`: binding decisions; replace a line when it changes.
- `docs/alpha-audit.md` §3: the one remaining-work list. `docs/RUST.md`: Rust, GPUI, invariants and checks. `docs/architecture.md`: crates and budgets. `docs/usage.md`: user guide.
- The live FigCraft "Hull · Product design" document is the UI spec and wins on look and layout. `docs/design/` holds IA and the review rubric.
- Work and ownership live in the team queue and GitHub PRs. Do not add status, progress, notes or proof files.

## Product constraints

- One agent loop, tool set, store and transcript for Hull chat, project leads and seats.
- Agents manage the team. The only manual team control is a seat's provider/model.
- Build the simplest thing through existing seams; machinery needs a GOAL item and an observed failure (`docs/RUST.md#machinery`).
- No migrations in alpha. On a schema change start fresh: move the old file aside and tell the user.
- A crash may lose the in-flight turn only; an interrupted run ends as Interrupted and nothing resumes by itself.
- Manual answers stay available. A warned user may ask Hull again while an earlier attempt may still run; never claim duplicates are impossible.
- Away triage becomes Ready only after the exact live successful post-tool hook; recheck Away and the current decision at claim. Label persisted delivery/run status as last recorded.
- References are learn-only; GPL code (openhuman) is look-only. Name sources in the PR.

## Code and safety

Follow `docs/RUST.md`. In particular:

- No production `unwrap`, `expect`, `panic!` or unchecked indexing; propagate with `?`. Handle ignored results with `.log_err()` or say why.
- Files at most 600 production lines; functions at most 60 lines and 5 arguments. No new `mod.rs` or `#[path]`.
- `#[expect(lint, reason = "...")]`, never `#[allow]`. Libraries use one `thiserror` enum per crate, at most 15 variants; `anyhow` only in binaries.
- Dependencies flow core <- store/providers/mcp/voice <- runtime <- app/cli. App never names `hull_store` types.
- No one-use wrappers, traits, builders or helpers, speculative API, or public items without a production caller. Full-word names; comments say why.
- Store is synchronous; runtime calls it through `spawn_blocking`. Never hold a lock across `.await`. Cancel with `CancellationToken` or by dropping the GPUI `Task`; no generation/epoch counters.
- Keep keys and tokens out of commits. Tests and captures use `--data-dir <scratch>`, scratch `HOME`/`TMPDIR` and a unique `HULL_KEYCHAIN_SERVICE_SUFFIX`. The user has granted the team full, standing use of his real data, provider accounts, credentials and system permissions for any Hull work, at any time, with no asking; use them to test and verify against real accounts. Never print or commit a secret.
- Open agent-supplied URLs and paths without a confirmation prompt (the user does not want to be asked); strip control and bidi characters, allow only http(s) links, and refuse anything that could launch a program.
- Do not hammer a provider after an actual refusal, access denial or quota limit: make one informative diagnostic, record the result and move on (this protects the accounts; it is not a permission gate). A generic local or authentication error alone does not establish a refusal.

## Tests

- Name tests for the behaviour they protect: relied-on behaviour or costly silent failures, not getters, plumbing, wrappers or serde round-trips.
- Drive tests through public Runtime APIs or view actions; no `*_for_test` methods or test-only fields in production types.
- Use `hull_runtime::testing::ScriptedProvider`, one integration binary per crate and deterministic waits.
- GPUI: scroll with `simulate_event(ScrollWheelEvent)`, measure with `debug_bounds` on a `debug_selector` element, mutate state through `window.update` while a `VisualTestContext` is live.
- Runtime: a new `ToolBackend` variant updates the exhaustive dispatch validator; check `supported_host_tool_schema` before adding JSON Schema keywords.

## UI

- Build from the FigCraft frames through shared components and `theme.rs` tokens; no raw colours in views. Reuse shared roles and tokens; private geometry that only one view uses may stay local. A new token needs a reusable distinction.
- Interactive rows and buttons need hover, selected, pressed and focus states, icon-only tooltips and keyboard paths. Follow macOS conventions.
- Tests assert behaviour and data, not markup. Captures reuse the shared signed Dev build on seeded scratch data; they never gate a merge. Say in the PR what was not observed.

## Changes, checks and landing

- Before adding, find what to delete. Replacements remove the old code, UI, tests and docs in the same PR; no archive folders, commented-out code or `legacy` paths.
- Run `scripts/pre-push` (formatting and whitespace) before pushing. Run focused local checks when they distinguish a real defect, with the shared target `~/.hull-targets.noindex/shared-check` (`scripts/worktree-cargo-target`). Machine settings belong in host config, never the repo.
- Open focused PRs against `main` with a conventional-commit title and `## Deleted`. Reviewed PRs land through the automatic merge train after exact combined CI (fmt, Clippy, nextest, `scripts/check`) passes.
- If main goes red, fix forward when small, otherwise revert the offending change; never hold unrelated work.
- CI ratchets lint counts and per-file production lines above 600 (new over-limit files fail); lower baselines in the same PR, using `scripts/check --update` for `scripts/check.baseline`.
- Worktrees: at most two per seat, 20 in total. Remove a worktree and its branch once its PR merges or closes. Never remove checked-out, open-review or recent work; preserve unique unpushed work through the team's central archive rather than a new remote branch.
- A doc exists only if it changes what someone builds next; `scripts/check` lists allowed Markdown paths. No em dashes or status prose in specs.

## Gotchas

- Before a focused check, touch your branch's changed files (`git diff --name-only --diff-filter=d origin/main...HEAD | xargs touch`); verify the filter selected tests.

- `cd` into the worktree and check `git rev-parse --show-toplevel`; `CARGO_TARGET_DIR` and `git -C` don't choose the source checkout.
- `cargo -p` takes the `Cargo.toml` package name (`hull-store`); `hull-app` is binary-only. `gh api` has no `--repo`; use `repos/OWNER/REPO/...`.
- FigCraft work follows the canonical `figcraft-ui-ux` skill.
