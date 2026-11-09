# UI review rubric

For every UI PR, the author self-scores before opening. The merge score is a cold assessment of each whole touched screen from the running shared dev build and its reference in [the app map](ia.md), not the PR text, self-score or prior reviews. Design-researcher scores; if busy, an uninvolved seat may score. Neither the author nor the guiding designer scores the merge. Follow AGENTS.md for the gate and screenshot requirements.

Do the user's job in the running app, inspect the full-screen frame beside the reference, and check the screen spec and [shared patterns](patterns.md). Score the following 0 to 10 on observed evidence. A 9 means level with the reference.

1. **Job clarity:** purpose and next action are clear.
2. **Necessity and content:** useful, accurate content and sensible defaults, without exposed internals.
3. **States:** changed states, long content, window sizes and light/dark themes hold up.
4. **Feedback and control:** actions respond and current state is clear; no dead controls.
5. **Keyboard and accessibility:** focus, shortcuts, contrast, targets and VoiceOver work.
6. **Consistency and discovery:** familiar behavior and findable actions.
7. **Hierarchy and density:** clear focal point and reading order, comparable to the reference.
8. **Layout and spacing:** alignment, tokens and widths, without clipping or wasted space.
9. **Type and color:** coherent scale, restrained palette and readable contrast.
10. **Component polish:** finished icons, controls, borders, radii and motion.

Each whole touched screen must score 9 or higher to merge. Post one concise comment with the scores, a ranked list of all whole-screen gaps below 9, and the verdict. For each gap say what the reference does and what Hull does instead. Fix the gaps and re-score after a new commit. Record unshown states as not shown rather than inventing fixtures. Report gaps on untouched screens in their slice progress, not as blockers for this PR.
