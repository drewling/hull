# Slice 10 progress

## Built

- The Runtime leaves unattended generations unlimited by default and supports explicit per-seat limited or unlimited settings persisted in Store. Interactive user-to-seat messages remain unlimited. An explicitly limited run gets one bounded tools-off landing call after its configured rounds, then stops with `ToolRoundLimit`. The CLI exposes per-seat limit configuration; no app UI control exists yet. The two-turn soft reminder, repeated-failure detection, and stuck-inbox integration remain follow-up work.
- The host Runtime registers `project.apply_patch`. It validates every V4A file change before writing, stages all outputs, and restores earlier installs if a later install fails. Project-root and symlink checks apply, patches are size-bounded, and mutations refuse files whose before-images exceed 8 MiB rather than writing without an undo snapshot. The `seat ID undo` Runtime/CLI path restores unchanged files from the newest retained project mutation round, reports conflicting paths individually, and leaves conflicts untouched. Undo is limited to Runtime-managed project file writes and patches. Shell side effects are not undoable. The seat header overflow menu adds an idle-only `Undo file changes` action, confirmation, per-path conflict feedback, and a selected-seat command-palette action. The action uses the Runtime facade; the app has no direct Store/provider dependencies. Capture scenarios include the header action affordance and light/dark confirmation, conflict, and active-run states. Designer interaction acceptance is still pending. Runtime acceptance covers a real stdio/HTTP MCP tool invocation and explicit setup failure; this is not the full real-model/app acceptance proof.
- The shared app and CLI host bootstrap registers `project.edit`, `project.grep`, `project.glob`, and `project.list_dir` in separate Runtime modules. Edit requires an exact read receipt from the prior provider tool round and writes through the staged mutation/before-image path; search and directory mapping enforce project-root, ignore, symlink, and output limits. Runtime tests cover these behaviors. Real app/CLI model-path acceptance remains open.
- Seat Undo PR #616 is open with main through #612 merged. Strict App Clippy and all 214 App tests passed in an isolated target before #610. After #612, the AuthError compile break is fixed, but strict App Clippy now fails on about 202 `clippy::result_large_err` diagnostics in unchanged `crates/runtime/src/lib.rs` because ProviderError is at least 128 bytes. Main-lead has routed this outside Undo; merge main again after core-impl-2 lands the fix. The release build and six light/dark capture scenarios passed before #610. Formatting and diff checks pass. Designer mouse and keyboard acceptance remains pending.

## Acceptance gaps

- The end-to-end real-app and `hull` proof for editing, searching, directory mapping, compaction, loop-protection stop, and visible cache hit rate has not been demonstrated.
- Required real-cheap-model coverage for model-path tests has not been recorded.

## Next
1. Complete the real-app and `hull` proof for editing, searching, directory mapping, compaction, loop-protection stop, and visible cache hit rate.
2. Record required real-cheap-model coverage for model-path tests.
3. Finish remaining Slice 10 requirements: loop protection, system prompt/context, compaction, and prompt caching.

## Undo snapshot design

- Store before-images for Runtime-managed project-file writes and patches, grouped by seat and tool round. `/undo` checks the project root and current hashes before restoring. It restores unchanged paths and reports changed paths without overwriting them. Keep at most the latest 50 rounds per seat or 256 MiB, whichever limit is reached first. Shell side effects are not undoable.
- Shared Store capture and Runtime staged-write integration persist before-images for `project.write_file`, `project.edit`, and `project.apply_patch`, keyed by seat, run, and one-based tool round. Retention is enforced per seat across projects, evicted history is recorded, and mutations that exceed the 8 MiB per-file before-image limit are refused. The Runtime and CLI undo path is implemented; conflicting paths are reported and left untouched while clean paths can be restored.

## Follow-ups

- Add a seat tool to create routines safely with an explicit project, target, schedule and instruction, saved with command receipts. Creating an ordinary in-project routine needs no per-action approval. Its execution follows the one-switch autonomy contract: keep project-root checks without approval holds. The Routines editor handoff (#459) is the safe first step.
- Composer modes are visible, removable chips. Schedule is the first mode. Turning it on adds a separate mode layer to the harness prompt sent with that message, alongside the base, seat, tool and `AGENTS.md` layers. It never inserts hidden instructions into the user's words. Removing the chip before sending removes that mode layer. The Schedule layer instructs the seat to set up a routine from the user's words using the create-routine tool, with the same command receipts and no consequence-based approval holds, not a separate mode permission gate.
