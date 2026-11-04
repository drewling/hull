# UI review rubric

Every PR gets the machinery check. Every UI PR also gets scored against this rubric. A UI PR merges only at a score of 9 or above. Applies to UX and UI together.

## Machinery check (all PRs)

Does the diff do what the title says and no more? Block on unrequested layers, files, settings, state, abstractions or dependencies. Extra work goes in a follow-up, not this PR.

## Scoring a UI PR

1. Open the actual screenshot of the running app. A frame that exists but was not looked at does not count.
2. Put it beside the closest reference (Zed, Zeron, Linear, per `docs/design/ia.md`; crops live in `docs/design/ia/`).
3. Score the screens the PR touches on the 10 measures, 0 to 10 each. Any score under 9 names a location in the screenshot, the reference it falls short of, and a fix.
4. Post one comment: the 10 scores, a ranked gap list, and a verdict.

Pass: score only what the PR changes or adds. Each of those measures must reach 9 (average 9 or higher, none under 8), with none of the automatic fails below. Components and screens the PR leaves unchanged keep their baseline score and do not fail it, but the PR must not lower any score. Report the unchanged gaps in the comment and file them in the UI queue as one named item, worst first, so old gaps do get fixed.

Automatic fail: false or misleading content, a contradiction of the screen's spec in `docs/design/screens/`, a regression, internal detail shown to the user (hook lines, hashes, raw ids), or no screenshot.

Product questions come first. Before pixels, ask whether this should exist like this at all. If the answer needs Tayo, route it to product-partner with a recommendation.

## The 10 measures

UX
1. **Job clarity.** A new user knows within five seconds what the screen is for and what to do next.
2. **Necessity and content.** Only what the user needs. Nothing false, no internals, sensible defaults.
3. **State coverage.** Empty, loading, error, long text, many items, narrow window, light and dark all hold up.
4. **Feedback and control.** Every action gets a visible response. The current state is obvious. No dead controls or fake affordances.
5. **Keyboard and accessibility.** Focus order, shortcuts, contrast, hit targets, VoiceOver.
6. **Consistency and discoverability.** Things that look the same behave the same. Features can be found without being told.

UI
7. **Hierarchy and density.** One focal point, a clear reading order, density comparable to the reference.
8. **Layout and spacing.** Alignment, tokens, column width, no clipping, no dead space.
9. **Type and colour.** A consistent scale and weight, a restrained palette, enough contrast.
10. **Component polish.** Icons, radii, borders, controls and motion are finished. No box inside a box, no half-styled parts.

## Calibration

9 means level with the reference, not "fine". When unsure, score the reference's equivalent screen first and compare. Review comments stay in concise plain English per AGENTS.md.
