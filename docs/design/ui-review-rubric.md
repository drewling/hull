# UI review rubric

Gate: a new or restructured screen needs a cold score of 9 or more on each criterion below, from the running app beside its reference in [the app map](ia.md). Anyone who did not write the change may score it. Small fixes to an existing screen need a before and after screenshot instead.

Do the user's job in the running app, then score 0 to 10 on what you observed (9 means level with the reference):

1. **Job clarity:** purpose and next action are obvious, with one primary action.
2. **Content:** accurate, useful, no exposed internals, unknown shown as unknown.
3. **States:** empty, loading, error, long content, narrow window, light and dark all hold up.
4. **Control and feedback:** every control responds, current state is clear, no dead controls.
5. **Keyboard and polish:** focus, shortcuts, contrast and VoiceOver work, and spacing, type and icons use theme tokens.

Post one comment with the five scores, a ranked list of gaps below 9 (what the reference does, what Hull does), and the verdict. Record unshown states as not shown.
