# Hull agent rules

Hull is a fast, light Rust + GPUI macOS app for running teams of AI agents on one shared harness.
`GOAL.md` is the product. Every change keeps its capabilities; delete whole any feature GOAL does not name.

## Product constraints

- Keep one agent loop, tool set, store and transcript for Hull chat, project leads and seats.
- Agents manage the team. The only manual team control is a seat's provider/model.
- Build the simplest thing through existing seams. Machinery needs a GOAL item and observed failure; see `docs/RUST.md#machinery`.
- No migrations in alpha. Start fresh for schema changes; never silently delete user data. Move the old file aside and tell the user.
- A crash may lose the in-flight turn only. Never automatically rerun a tool call with an unknown outcome.
- UX bar: Claude Code desktop, ChatGPT desktop and t3code for chat/agent surfaces; Zed and gpui-component for chrome/code organisation.
- References are learn-only. Write our own code; GPL code (openhuman) is look-only. Dependencies are fine. Name sources in the PR.

## Authority

- `GOAL.md`: capabilities, acceptance and alpha bar. `DECISIONS.md`: binding decisions only; replace a line when it changes.
- `docs/RUST.md`: Rust, GPUI, safety invariants and checks. `docs/architecture.md`: crates, budgets and GOAL mapping.
- `docs/alpha-audit.md`: open change list to alpha. `docs/usage.md`: user guide.
- `docs/design/`: `ia.md`, 40-line screen specs and `ui-review-rubric.md`.
- `crates/<name>/README.md`: at most 15 lines describing ownership, entry file, allowed dependencies and one trap.
- Open work is GitHub issues. Do not add status, progress, notes or proof files.

## Required commands

- `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D warnings`.
- `cargo nextest run -p <crate>` for each changed crate before pushing.
- `scripts/check --fast` before pushing; CI runs `scripts/check` in full.
- Machine-specific target and sccache settings belong in `~/.cargo/config.toml`, never committed.
- Tests and captures use `--data-dir <scratch>` so they don't overwrite the user's data. Reading or scanning the real data dir is fine whenever it helps (read-only; never print secrets).
- Screenshots: `scripts/ui-capture/dev.sh shot <out-dir> <scenario> [light|dark]`. Do not commit them to git; attach them to the PR description or a PR comment when taken. Attaching is not required to merge.

## Code and safety

Follow `docs/RUST.md` for the Rust, GPUI, layering, test and machinery rules. In particular:

- No production `unwrap`, `expect`, `panic!` or unchecked indexing; propagate with `?`. Handle ignored results with `.log_err()` or explain why.
- Files are at most 600 production lines; functions at most 60 lines and 5 arguments. No new `mod.rs` or `#[path]`.
- Use `#[expect(lint, reason = "...")]`, never `#[allow]`. Libraries use one `thiserror` enum per crate, at most 15 variants; `anyhow` is for binaries only.
- Dependencies flow core <- store/providers/mcp/voice <- runtime <- app/cli. App never names `hull_store` types, including through `hull_runtime` re-exports.
- No one-use wrappers, traits, builders or helpers; no speculative API; no public item without a production caller. Use full-word names and comments that explain why.
- Store is synchronous; runtime calls it through `spawn_blocking`. Never hold a lock across `.await`. Cancel with `CancellationToken` or by dropping the GPUI `Task`; no generation/epoch counters.
- Never print or commit keys/tokens, or send another product's identity, prompt or headers. The Claude subscription request shape is the exception documented in `DECISIONS.md`.
- Preserve every invariant in `docs/RUST.md#invariants`; removing one needs the owner.

## Tests

- Name tests for the behaviour they protect. Test relied-on behaviour or costly silent failures, not getters, plumbing, wrappers, derived serde round-trips or implementation mirrors.
- Drive tests through public Runtime APIs or view actions; no `*_for_test` methods or test-only fields in production types.
- Use `hull_runtime::testing::ScriptedProvider`, one integration binary per crate and deterministic waits. Model-path end-to-end runs once on the cheapest configured route at low effort.

## Deletion and checks

- Before adding, find what to delete. Replacements remove old code, UI, tests and docs in the same PR.
- Delete outright; no archive folders, commented-out code or `legacy` paths. Delete tests guarding machinery deleted in the same PR.
- Keep PRs cohesive around an end-to-end outcome; include the replaced code and tests in the same change rather than splitting to hit a line target.
- `scripts/check.baseline` counts only go down. Markdown length is not gated. After lowering one, run `scripts/check --update` and commit it; raising one requires a visible baseline diff explained in the PR.

## UI

- Start from the screen spec in `docs/design/screens/` and its references in `ia.md`.
- Use `theme.rs` tokens; no raw colours or `px(` literals in views.
- Interactive rows and buttons need hover, selected, pressed and focus states, icon-only tooltips and keyboard paths. Follow macOS conventions.
- Tests assert behaviour/data, not markup/layout. Captures use real components on seeded scratch data.
- Confirm agent-supplied URLs and paths before opening; strip control and bidi characters.

## Pull requests

- Open focused PRs against `main`, with a conventional-commit title describing the user-visible change. Follow `.github/pull_request_template.md`, including `## Deleted`.
- The owner merges when CI is green (fmt, clippy, nextest, `scripts/check`). For UI changes, independently compare the actual changed behavior and proportionate captures with the approved design; report unobserved states instead of assigning scores.
- If main goes red, the lead announces it and preserves the failure evidence. If the cause is established, the owner either reverts the causally implicated change and its tests or fixes forward, whichever lands a green main sooner: a small fix (a few lines, one extra CI run) goes forward; a large or unclear one is reverted first. If not, the lead decides which open PRs overlap the failure: only those hold, and an unrelated red gets its own fix row. That row is independent and non-blocking: it never holds other integration, and it is worked in parallel. Never bypass required checks. Every pushed branch ends merged or deleted.

## Documentation

- A doc exists only if it changes what someone builds next. `scripts/check` lists allowed Markdown paths; anything else fails CI.
- No em dashes or status prose in specs. Fix bugs in code, not with new rules; prefer machine checks over prose.
