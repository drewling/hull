<!-- Title: keep the prefix, then plain English: feat(app): Projects now show their seats in the sidebar -->
## What was built
Plain description a non-engineer can follow, in a few lines, no internal names or file paths. What can the user (or the next seat) now do that they could not before?

## Show it
- **Anything visible:** screenshot of the feature running, from `scripts/ui-capture` (before and after if it replaced something). Attach to the PR, not git. Put it next to the matching reference crop (Zed, Zeron, Linear, per ia.md) and name every element that has no counterpart in the reference. Fake affordances (text glyphs standing in for icons, controls that do nothing yet) are removed or called out here.
- **Not screenshot-able (runtime, store, CLI, protocol):** clear list of what was built: the commands, APIs or behaviours added, the exact command or test that demonstrates it, and its real output.

## User job (UI only)
Which ia.md job this serves and the reference pattern it follows.

## Checked
- [ ] clippy -D warnings and tests on touched crates (fmt is the only CI)
- [ ] Slice PROGRESS.md updated
