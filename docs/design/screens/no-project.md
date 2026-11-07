# No project open

User job: "Open a project folder so Hull can show its work." This is the same state on Project Home, Inbox and Routines when there is no selected project. It is separate from Inbox's per-tab empty states and from runtime load errors.

## Content and order

Keep the existing Hull empty-state treatment. Do not add a card, new illustration, or new layout.

1. Title: "No project open"
2. Supporting line: "Choose a folder to add a project."
3. Primary action: **Open folder**, with the existing Cmd+O hint. Opens the existing project-folder picker.
4. When picker feedback exists, show the existing message inline after Open folder and before the secondary action. Keep its existing error color and compact type. Do not replace it with a dialog or toast.
5. Secondary action: **Sign in to a provider**, styled as the existing ghost accent action. Opens Settings.

Project Home, Inbox and Routines use the same copy, actions, order, picker feedback, and keyboard behavior. Canceling the picker leaves the state unchanged. A picker failure leaves Open folder available and shows the existing `project_notice` message.

## Keyboard and focus

- When this no-project state becomes active, focus Open folder after it has been rendered.
- Enter and Space activate it through the standard button behavior. Cmd+O continues to open the folder picker.
- Do not move focus if the user has already changed it while the state is being rendered.
- Tab reaches the secondary provider action after the primary action and any inline feedback.

## Boundaries

This state is only for `AppScreen::NoProject`. Keep the current loading and load-error behavior. Keep Inbox's three per-tab empty states unchanged when a project is selected. Project Home's active-project states are unaffected.

## References

- [Unify agent home](../references/unify-agent-home.jpg): use as the reference for a clear primary task and project navigation context. Do not copy its web composer or its project-specific content.
- [Searchable getting started](../references/searchable-getting-started.jpg): use as a reference for first-run folder guidance, not as a request to redesign Hull's shell.
- Hull's existing `empty_state` component and theme tokens remain the visual source of truth.

## Evidence

Capture the no-project state on Project Home, Inbox and Routines in light and dark from the shared dev build. Include a keyboard-focused Open folder frame and one frame with picker feedback visible. These frames prove only the state shown.

Code: `crates/app/src/shell/widgets.rs`, `crates/app/src/shell/render.rs`, `crates/app/src/shell/destination_navigation.rs`.
