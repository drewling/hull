# UI review rubric

Applies to every UI PR, UX and UI together. Authors self-score with it before opening. The machinery check (does the diff do what the title says and no more) is a separate rule for all PRs in AGENTS.md and is not scored here.

## Who gives the merge score

The merge score comes from design-researcher, judging cold. The scorer sees only the running dev build and the reference app for that screen. It does not read the PR description, the author's self-score, earlier review rounds or the designer's comments before it scores. design-designer guides the fixes during the PR and does not give the final merge score, because a seat that helped fix a PR is the one most likely to let it through. If design-researcher is busy, any seat that has not touched the PR can score it. Never the author, and never the designer who guided it. Same rubric, same bar, same comment format.

A UI PR merges only when every screen it touches scores 9 or above as a whole. Not the diff, not the delta: the screen as a person sees it after the PR.

## How to review

1. **Use the running app, not only the frame.** Open the build, do the PR's job as a user would, then look at the frame. A frame that exists but was not looked at does not count.
2. **Put the whole screen beside the closest reference** that `docs/design/ia.md` names for that screen, from the set in `docs/design/references/`. A chat should be compared with a real agent chat, line by line.
3. **Then check it against the screen's spec** in `docs/design/screens/` and the shared patterns in `docs/design/patterns.md`. Every place the running screen contradicts the spec is a defect, whether or not this PR caused it.
4. **Score each measure 0 to 10 on what you see.** Any score of 7 or more names the specific thing it matches in the reference. A score of 9 means level with the reference.
5. **Post one comment:** the 10 scores for the whole screen, what the PR changed, a ranked gap list, and a verdict. Every gap names what the reference does at that spot and what we do instead. A gap list that cites only the spec has not done step 2.

**Score the screen, not the feature.** The PR's change is one part of the screen. In the first round, list every gap anywhere on the screen, in the frame, that keeps any measure under 9, worst first. A later round adds a gap only if the author's fix caused it. A review that only discusses the changed element has not scored the screen.

**Score what is shown.** Measures 3 and 5 count the states this PR adds or changes, plus light and dark. A state no build can show yet goes under "Not shown" and becomes a capture item for main-lead. It does not lower the score, and it is not chased with new fixtures. A touched screen with no frame at all is still the "no screenshot" automatic fail.

## Pass rule

- Every touched screen scores 9 or above on average, no measure under 8. Below that the PR is held. Gaps listed in the comment are reflected in the score, not listed beside a passing number. Source-only proof does not replace a frame, and nobody waives the bar on a reviewer's say.
- Any automatic fail blocks the PR, even if the PR did not cause it. If a PR touches a screen, it fixes that screen's automatic fails or is held.
- Gaps found on screens the PR does not touch are not blockers. Add a line to that screen's slice PROGRESS, worst first, with a named owner.

The reference sets the bar; the spec records how we meet it. A screen can match its spec and still fail because it falls short of the reference. If the spec and reference disagree, the designer fixes the spec.

Automatic fails: false or misleading content, a contradiction of the screen's spec, a place where the reference clearly works better and we have no reason written in the spec, a regression, internal detail shown to the user (hook lines, hashes, raw ids, process output), a duplicate or dead control, or no screenshot.

## Product questions come first

Before pixels, ask whether this should exist like this at all: is it needed, is it discoverable, does the user understand why it is there. If the answer needs Tayo, route it to product-partner with a recommendation. Pixel fixes on something that should not exist are wasted work.

## The 10 measures

### UX

1. **Job clarity.** A new user knows within five seconds what the screen is for and what to do next.
2. **Necessity and content.** Only what the user needs. Nothing false, no internals, sensible defaults.
3. **State coverage.** Empty, loading, error, long text, many items, narrow window, light and dark all hold up.
4. **Feedback and control.** Every action gets a visible response. The current state is obvious. No dead controls or fake affordances.
5. **Keyboard and accessibility.** Focus order, shortcuts, contrast, hit targets, VoiceOver.
6. **Consistency and discoverability.** Things that look the same behave the same. Features can be found without being told.

### UI

7. **Hierarchy and density.** One focal point, a clear reading order, density comparable to the reference.
8. **Layout and spacing.** Alignment, tokens, column width, no clipping, no dead space.
9. **Type and colour.** A consistent scale and weight, a restrained palette, enough contrast.
10. **Component polish.** Icons, radii, borders, controls and motion are finished. No box inside a box, no half-styled parts.

## Calibration

9 means level with the reference, not "fine". When unsure, score the reference's equivalent screen first and compare. Be hyper critical: a scorer who finds few gaps has not looked hard enough. Review comments stay in concise plain English per AGENTS.md.
