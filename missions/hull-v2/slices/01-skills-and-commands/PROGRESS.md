# Slice 01 progress

## Current state

Project-scoped skill discovery and on-demand loading have deterministic Runtime coverage and a real-model CLI proof. The shared command registry, CLI help and `/init` preview are implemented. App palette discovery and project/argument display have light/dark evidence. None of these proves the complete app-and-CLI capability.

App palette source work now includes an explicit command-load Retry action, an empty-registry row, and an unavailable diagnostic row that exposes malformed definition paths and reasons while keeping valid entries selectable. Retry is available by button and Enter. The shared `DISCOVERY` fixture test verifies palette selection of `review-diff`, source visibility and argument extraction into the existing New Work route. Focused palette and interaction tests pass (35 total), the full App test suite passes, strict App Clippy passes, and `cargo build -p hull-app` passes. This is source, test and build evidence only. The palette has not been verified in a running App for these new states.

PR #1073 adds project-scoped slash suggestions to the Hull composer. With no active project, the guidance is muted and has no ineffective Retry action. Escape dismisses the panel while retaining the draft and composer focus. This is source evidence only; it does not prove keyboard invocation or running-App behavior. The loading/error footer copy and Retry focus-ring treatment remain outside this smaller PR.

## Open gaps

- Prove skill and command invocation through the running app, including failed-load recovery, with the same project fixture used by CLI. Source and test evidence above do not satisfy this running-App proof.
- Complete built-in operation dispatch and cross-surface parsing/argument proof. `/init` is preview-only; do not claim apply or full operation support.
- All SPEC proof boxes remain open. Existing model evidence is CLI-only and does not establish app submission routing.
