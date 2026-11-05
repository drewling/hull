<!-- Title: keep the prefix, then plain English: feat(app): Projects now show their seats in the sidebar -->
## What changed, in plain English
Write this for someone who has never seen the code. Two to five short sentences, like telling a friend what you did. Start with what a person can now do or see. No file paths, crate names, type names or jargon (no "runtime-backed", "idempotent", "fixture"). If a technical word is unavoidable, explain it in the same sentence.

**Why it matters:** one line on the benefit.

## Show it
- **Anything visible:** one full-screen after frame of the running app from `scripts/ui-capture`, plus a before frame only if it replaced visible UI. Attach to the PR, not git. Score your own screen with `docs/design/ui-review-rubric.md` beside the reference ia.md names, and fix what you find.
- **Not screenshot-able (runtime, store, CLI, protocol):** clear list of what was built: the commands, APIs or behaviours added, the exact command or test that demonstrates it, and its real output.

## User job (UI only)
Which ia.md job this serves and the reference pattern it follows.

## What still looks rough (UI only)
One or two honest lines. Nothing is fine if true.

## Checked
- [ ] Formatting CI passed.
- [ ] Relevant tests passed on this head (PR CI runs fmt and strict Clippy).
- [ ] Slice PROGRESS.md updated when the PR changes slice implementation or status.

<details><summary>Details for reviewers</summary>

Technical notes, file names and implementation references go here, not above.

</details>
