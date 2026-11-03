# Slice 01 progress

## Current state

Project-scoped skill discovery and on-demand loading have deterministic Runtime coverage and a real-model CLI proof. The shared command registry, CLI help and `/init` preview are implemented. App palette discovery and project/argument display have light/dark evidence. None of these proves the complete app-and-CLI capability.

App palette source work now includes an explicit command-load Retry action, an empty-registry row, and an unavailable diagnostic row that exposes malformed definition paths and reasons while keeping valid entries selectable. Retry is available by button and Enter. The shared `DISCOVERY` fixture test verifies palette selection of `review-diff`, source visibility and argument extraction into the existing New Work route. Focused palette and interaction tests pass (35 total), the full App test suite passes, strict App Clippy passes, and `cargo build -p hull-app` passes. This is source, test and build evidence only. The palette has not been verified in a running App for these new states.

The CLI `/undo` built-in now invokes the existing project-seat retained-file undo operation instead of being advertised as unavailable. It takes no arguments and retains the operation's conflict reporting and explicit warning that shell side effects are not undoable. A real-binary CLI check covers empty-history behavior, argument rejection, and help availability. This is focused dispatch evidence, not proof of the full undo/app flow or Slice 01 acceptance.

PR #1073 adds project-scoped slash suggestions to the Hull composer. With no active project, the guidance is muted and has no ineffective Retry action. Escape dismisses the panel while retaining the draft and composer focus. This is source evidence only; it does not prove keyboard invocation or running-App behavior. The loading/error footer copy and Retry focus-ring treatment remain outside this smaller PR.

## Open gaps

- Prove skill and command invocation through the running app, including failed-load recovery, with the same project fixture used by CLI. Source and test evidence above do not satisfy this running-App proof.
- Complete remaining built-in operation dispatch and cross-surface parsing/argument proof. `/undo` now dispatches to the existing CLI seat operation; `/clear` and `/model` remain unavailable here, `/init` is preview-only, and this increment does not prove app dispatch or full operation support.

- All SPEC proof boxes remain open. Existing model evidence is CLI-only and does not establish app submission routing.
