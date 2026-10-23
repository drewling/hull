# Zeron reference: agent surfaces (2026-10-23)

Status: reference input for the design team. Read only. No code copied, no runtime dependency.
Plan item: none (reference report).

## 1. Scope and method

- Question: what Zeron's agent-specific surfaces look like and how they are built. The surfaces are the session list, the agent detail view and subagents.
- Audience: the designer only. Architecture reads are for the architect and are marked as such.
- Method: public repository files at Zeron `main` commit `4cd1591`, read on 2026-10-23, plus the public site. The installed desktop bundle was read for metadata only.
- Not done: the app was not run, no screens were captured, nothing was cloned or built, and no Mobbin search was made (that is the designer's step).
- Not read line by line: Zeron's `crates/ui` source. Its file list was read and is cited where relevant.

## 2. Licence and provenance

- Zeron is MIT. The LICENSE file names "Copyright (c) 2026 Wing" and the repository page carries the MIT label: https://raw.githubusercontent.com/zeronsh/zeron/main/LICENSE and https://github.com/zeronsh/zeron
- Hull's `docs/PROVENANCE.md` line 12 reads "Zed app code, Zeron | GPL/AGPL | Study only. Never copy." That row does not match Zeron's licence. The architect should correct it through an approved PR. This seat did not edit PROVENANCE.
- Zeron's gpui notes say Zed's own `ui`, `markdown`, `theme` and `editor` crates are GPL-3.0. Those are Zed's crates, not Zeron's. Hull should not depend on or copy them: https://raw.githubusercontent.com/zeronsh/zeron/main/docs/research/gpui.md
- Licence of Zeron's own `crates/ui` was not checked separately from the repository MIT licence.

## 3. Pins

- Zeron `main`: `4cd1591`, read 2026-10-23.
- Installed desktop build: version 0.2.114 (bundle identifier `sh.zeron.app`), read from the bundle's Info.plist only. The app was not run.
- Hull's pull request template names Zeron `911ec56e` as the pinned UI reference. That commit was not checked here. The architect should decide whether to keep `911ec56e` or repin to a commit that was read, such as `4cd1591`.

## 4. Product model

From Zeron's architecture document (read at `4cd1591`): https://raw.githubusercontent.com/zeronsh/zeron/main/ARCHITECTURE.md

- The engine runs agents, owns sessions, terminals and repositories. The UI is a viewport that talks to it over one typed RPC. The same protocol serves an in-process engine or a separate daemon.
- The UI is organised around spaces. A space is a device and folder pair.
- The sidebar is the list of sessions, sorted by attention. A searchable spaces dropdown filters it and includes an "All spaces" entry.
- Horizontal tabs are a device-local view on that list. Closing a tab does not archive the session. Archiving is a separate, explicit sidebar action.
- The new-session canvas has a space picker that defaults to the sidebar filter.

## 5. Session list (sidebar)

Sources: the architecture document above and the sidebar view-options note, dated 2026-08-22, at https://raw.githubusercontent.com/zeronsh/zeron/main/docs/research/sidebar-view-options.md

- View options are a single control next to the scope selector. They are grouped as Organize (by device or in one list), Sort (last updated or created) and Show (branch, pull request, harness). Defaults keep the current layout.
- The note keeps scope and view apart. The project or space selector controls scope. The view menu only changes presentation and never retargets the new-session canvas.
- Branch and pull-request state on a row belong to the conversation, not to the current checkout. Where a conversation has no recorded source context, the row shows no badge rather than a guess.
- The right-click Copy submenu offers a Zeron deeplink, a conversation link only when a harness has a verified link, and the session ID.
- Status caveat: the note describes a branch and says "implemented and verified locally". This report did not confirm that `main` at `4cd1591` ships these options.
- The note also compares the sidebars of Codex, T3 Code and Hermes Desktop. Those comparisons are Zeron's, were not re-checked, and are useful only as leads for the designer.

## 6. Agent detail (session view)

Sources: the architecture document and the gpui note, https://raw.githubusercontent.com/zeronsh/zeron/main/docs/research/gpui.md

- The transcript is a session document. Messages hold parts, and the text bodies are edited as text, not overwritten as values. Offline sends wait in the document as durable commands and run when the host device is reachable.
- The sent-command states are send, steer, interrupt and respond to input. A steer with no live run starts the next turn. The designer should plan visible queued and offline states.
- Streamed assistant text is a markdown entity that receives appended deltas. Parsing runs off the UI thread, and a new parse request during a parse is coalesced. This is a Zed pattern that Zeron documents. Zeron's own code was not read for this step.
- The gpui note describes a variable-height list that can pin to the bottom and report whether it is following the tail, as Zed's agent chat does. Zeron's use of that list was not confirmed in its code, so treat follow-tail as a requirement to design for, not as a shipped Zeron behaviour.
- The composer dock includes dictation (`composer_dictation_tests.rs` in `crates/ui/src`). Voice is out of scope for slice 04.
- Appshots is a staged screenshot tile for the composer. Its research note is marked historical: https://raw.githubusercontent.com/zeronsh/zeron/main/docs/research/appshots.md. It is a composer question, not part of the session list or agent detail.
- Remote control: a session started on one device can be followed or driven from another device on the same account. Zeron's architecture document says devices on the same account can read and write each other's workspace files.

## 7. Subagents

Source: the Codex subagent note, with a live validation dated 2026-09-10 against Codex CLI 0.153.4: https://raw.githubusercontent.com/zeronsh/zeron/main/docs/research/codex-subagents.md

- Each child agent gets its own transcript document. The parent transcript does not absorb child output.
- A spawn creates one card in the parent transcript. That card is the parent-side surface. The child's own transcript is where its content appears.
- Follow-up messages reopen the same child document and set its card back to running. No new owner is created.
- Child output that arrives before the card exists is held and shown once the card exists.
- Duplicate completion events are ignored. The parent finishing does not cut off child output.
- Control actions exist for send input, wait, resume and close. The designer should decide whether these appear as buttons, as state, or only in the engine.
- Restarts matter. In the older protocol the parent must resume a child before sending it input after the harness restarts. A UI that shows a child as idle after a restart needs a clear state for that case.

## 8. How it is built

Architect reference only. Nothing here is to be ported.

- Cargo workspace with these crates: `proto` (wire types), `doc` (session and registry documents on Loro CRDT), `sync`, `harness` (one adapter per agent: Claude Code over stream-json, Codex over app-server JSON-RPC, and a mock), `engine` (sessions, run journal, recovery, repositories, worktrees, terminals), `rpc`, `theme`, `voice` and `ui`. Source: ARCHITECTURE.md section 3.
- Harnesses are subprocess adapters around each vendor CLI.
- The UI is built on gpui, pinned to a Zed revision. The gpui note records the Zed crate split and the licences above.
- The architecture document also describes a TypeScript edge for sync and cloud. Hull is a local desktop app, so that layer is out of scope unless the architect decides otherwise.
- Zeron excludes token-usage display from its parity list because it fits poorly with its sync model.

## 9. Design inputs

Inputs, not designs. Each one still needs a Mobbin and Zeron screenshot check before use.

1. Attention-sorted session list with a searchable space filter and an "All spaces" entry.
2. Tabs as a device-local view. Closing a tab and archiving a session are different actions and need different copy.
3. View options in three groups (organise, sort, show), kept apart from scope.
4. Per-row branch and pull-request badges only when the conversation has a recorded source.
5. Subagent spawn card in the parent, with the child's full transcript in its own view.
6. Follow-tail and scroll-to-end behaviour for streaming transcripts.
7. Visible queued and offline states for sends.
8. Copy submenu with the Zeron link, the session ID, and an external link only where it is verified.
9. Staged capture tile in the composer, only if Appshots enters scope.

## 10. Gaps and caveats

- No screens were captured. Visual treatment is unknown from this report. The designer should take screenshots from a build they are allowed to run or from Zeron's public assets.
- The sidebar view-options note describes a branch. Whether `main` ships it was not confirmed.
- The public site's testimonials are marketing and were not used.
- The Codex subagent note depends on specific Codex CLI versions and protocol shapes. Those change with upgrades.
- PROVENANCE line 12 does not match Zeron's MIT licence (section 2).
- Hull's template pin `911ec56e` was not checked (section 3).

## 11. Sources

- https://github.com/zeronsh/zeron (repository page, MIT label, read 2026-10-23)
- https://raw.githubusercontent.com/zeronsh/zeron/main/LICENSE (read 2026-10-23)
- https://raw.githubusercontent.com/zeronsh/zeron/main/ARCHITECTURE.md (read at `4cd1591`, 2026-10-23)
- https://raw.githubusercontent.com/zeronsh/zeron/main/CONTEXT.md (read 2026-10-23)
- https://raw.githubusercontent.com/zeronsh/zeron/main/docs/research/sidebar-view-options.md (research date 2026-08-22)
- https://raw.githubusercontent.com/zeronsh/zeron/main/docs/research/codex-subagents.md (validation date 2026-09-10)
- https://raw.githubusercontent.com/zeronsh/zeron/main/docs/research/gpui.md (read 2026-10-23)
- https://raw.githubusercontent.com/zeronsh/zeron/main/docs/research/appshots.md (read 2026-10-23, marked historical)
- https://zeron.sh (public site, read 2026-10-23)
- Installed desktop bundle metadata: version 0.2.114, read 2026-10-23, not run.
