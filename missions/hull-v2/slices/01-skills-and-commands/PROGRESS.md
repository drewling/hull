# Slice 01 progress

## Current state

Project-scoped skill discovery and on-demand loading have deterministic Runtime coverage and a real-model CLI proof. The shared command registry, CLI help and `/init` preview are implemented. App palette discovery and project/argument display have light/dark evidence. None of these proves the complete app-and-CLI capability.

App palette source work now includes an explicit command-load Retry action, an empty-registry row, and an unavailable diagnostic row that exposes malformed definition paths and reasons while keeping valid entries selectable. Retry is available by button and Enter. The shared `DISCOVERY` fixture test verifies palette selection of `review-diff`, source visibility and argument extraction into the existing New Work route. Focused palette and interaction tests pass (35 total), the full App test suite passes, strict App Clippy passes, and `cargo build -p hull-app` passes. This is source, test and build evidence only. The palette has not been verified in a running App for these new states.

The CLI `/undo` built-in now invokes the existing project-seat retained-file undo operation instead of being advertised as unavailable. It takes no arguments and retains the operation's conflict reporting and explicit warning that shell side effects are not undoable. A real-binary CLI check covers empty-history behavior, argument rejection, and help availability. This is focused dispatch evidence, not proof of the full undo/app flow or Slice 01 acceptance.

PR #1073 adds project-scoped slash suggestions to the Hull composer. With no active project, the guidance is muted and has no ineffective Retry action. Escape dismisses the panel while retaining the draft and composer focus. This is source evidence only; it does not prove keyboard invocation or running-App behavior. The loading/error footer copy and Retry focus-ring treatment remain outside this smaller PR.

Running evidence (3 Nov 2026, debug build of `4a5f7982` with offscreen capture, scratch data dir seeded from this slice's fixtures; shots are not committed). Palette: searching "review" lists `/review-diff` (project command, also defined elsewhere) and `/twg-code-review` (user skill). A no-match search shows "No matches" with Clear search. A "19 definitions skipped" row shows paths. Enter on `/review-diff` opens New Work prefilled. CLI with Haiku low: `/review-diff check auth` stored the original message plus a labelled `hull-command` layer with `$ARGUMENTS` replaced and `@context.md` inlined, and the seat loaded the skill and ran a tool. Defects found: typed arguments land before the prefilled command (`check auth/review-diff`), and Enter on the skipped-definitions row opens no paths view. App path: Cmd+Enter in New Work sent `/review-diff check auth`, showed 'Run started', and the work list titled the task with the command (the run later failed with no reason shown, reported to ui-impl-2). Live refresh: a command file added while the app ran appeared on the next palette open. With the project root missing, the palette dropped project commands silently and kept user skills (no hint). Not shown: palette Retry row in a real full registry error (unit test only).

## Current evidence

The CLI `seat send` regression now records that an admitted custom command's labelled expansion and original text remain in the durable task-input artifact. Malformed command content is rejected before provider dispatch, and a follow-up request contains the authored message ID once. The focused Runtime test passes. This does not verify that the message appears in the durable transcript page or prove the App path; the Slice 01 proof contract remains open.

## Open gaps


- Prove CLI-authored input is visible in the durable transcript page and verify the matching App path. The current Runtime check proves the task-input artifact and follow-up request only; it does not prove transcript-page visibility or App behavior.
- Prove skill and command invocation through the running app, including failed-load recovery, with the same project fixture used by CLI. Source and test evidence above do not satisfy this running-App proof.
- Complete remaining built-in operation dispatch and cross-surface parsing/argument proof. `/undo` now dispatches to the existing CLI seat operation; `/clear` and `/model` remain unavailable here, `/init` is preview-only, and this increment does not prove app dispatch or full operation support.

- All SPEC proof boxes remain open. Existing model evidence is CLI-only and does not establish app submission routing.

CLI real-model run (3 Nov 2026, staging `b59108dd0`, Haiku low, scratch store, no owner data): `.agents/skills/greet` loaded on demand through the `skill` tool and the reply began with the skill's word. `/say Bob @notes.txt` expanded `$1` and the checked `@notes.txt` reference and answered from the file. A second project saw neither (`command is not available`, `skill is unavailable or cannot be loaded`). Gaps: the CLI transcript has no user-role row, so the original message and labelled expansion are not visible there (routed to core-runtime-split), the malformed `broken.md` showed no error on send, and the app transcript was not run. Boxes stay open.

Running App run (3 Nov 2026, staging `3166add37`, `hull-app` 16:48 CST, Haiku low, scratch project with `.agents` skill and command): loading a project skill on request worked (skill tool settled, the Lead stated the skill's code word). A custom command `/greet Captain Ada` with `$ARGUMENTS` and `@notes.txt` was sent raw from the App composer: the stored task input was the plain text with no expansion or file context and the model never saw the file. The same command through the CLI stored a labelled expansion with `<context-file>` and the model quoted the file. Command expansion with file context is CLI-only so far, and a defect is filed. Boxes stay open.
