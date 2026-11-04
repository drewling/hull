<!-- Title: keep the prefix, then plain English: feat(app): Projects now show their seats in the sidebar -->
## What changed, in plain English
Write this for someone who has never seen the code. Two to five short sentences, like telling a friend what you did. Start with what a person can now do or see. No file paths, crate names, type names or jargon (no "runtime-backed", "idempotent", "fixture"). If a technical word is unavoidable, explain it in the same sentence.

**Why it matters:** one line on the benefit.

## Show it
- **Anything visible:** screenshot of the feature running, from `scripts/ui-capture` (before and after if it replaced something). Attach to the PR, not git. Put it next to the matching reference crop (Zed, Zeron, Linear, per ia.md) and name every element that has no counterpart in the reference. Fake affordances (text glyphs standing in for icons, controls that do nothing yet) are removed or called out here.
- Pass A: should this exist like this? Answer the product and UX questions first. Pass B: beside the reference crop, list every gap you can name (location, what, fix). An empty list is not accepted for UI PRs. See docs/design/critique-example.md.
- **Not screenshot-able (runtime, store, CLI, protocol):** clear list of what was built: the commands, APIs or behaviours added, the exact command or test that demonstrates it, and its real output.

## User job (UI only)
Which ia.md job this serves and the reference pattern it follows.

## Polish check (UI only)
In a few lines: what you compared against, what awkward cases you tried (long text, empty, error, small window, light and dark), and what you fixed because of it. See the polish bar in AGENTS.md.

## Checked
- [ ] Formatting CI passed.
- [ ] Tests and strict Clippy passed on the staging head after this batch merged (record once per head, not as a per-PR pre-merge gate).
- [ ] Slice PROGRESS.md updated when the PR changes slice implementation or status.

<details><summary>Details for reviewers</summary>

Technical notes, file names and implementation references go here, not above.

</details>
