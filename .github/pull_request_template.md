<!-- Title: keep the prefix, then plain English: feat(app): Projects now show their seats in the sidebar -->
## What changed, in plain English
Write this for someone who has never seen the code. Two to five short sentences, like telling a friend what you did. Start with what a person can now do or see. No file paths, crate names, type names or jargon (no "runtime-backed", "idempotent", "fixture"). If a technical word is unavoidable, explain it in the same sentence.

**Why it matters:** one line on the benefit.

## Show it
- **Anything visible:** screenshot of the feature running, from `scripts/ui-capture` (before and after if it replaced something). Attach to the PR, not git. Put it next to the matching reference crop (Zed, Zeron, Linear, per ia.md) and name every element that has no counterpart in the reference. Fake affordances (text glyphs standing in for icons, controls that do nothing yet) are removed or called out here.
- **Not screenshot-able (runtime, store, CLI, protocol):** clear list of what was built: the commands, APIs or behaviours added, the exact command or test that demonstrates it, and its real output.

## User job (UI only)
Which ia.md job this serves and the reference pattern it follows.

## Design check (UI only)
One line each, answering the eight questions in AGENTS.md (long names, alignment, controls, state, wayfinding, empty/loading/error, space and contrast, distinct screenshots). Say "n/a" only if truly not relevant.

## Checked
- [ ] clippy -D warnings and tests on touched crates (fmt is the only CI)
- [ ] Slice PROGRESS.md updated

<details><summary>Details for reviewers</summary>

Technical notes, file names and implementation references go here, not above.

</details>
