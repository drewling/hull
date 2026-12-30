# Hull goal

Hull is a fast, light Rust macOS app for teams of AI agents on one shared harness. It is new code, not a fork. `DECISIONS.md` holds binding decisions; the [roadmap board](https://github.com/orgs/drewling/projects/3) lists unfinished work.

## Beta bar

The inbox, seats and away mode work; the app is fast, light, polished and installable. Build the simplest version. The UI is keyboard-first with a command palette. Reference Claude Code, ChatGPT and t3code for agent surfaces; Zed, gpui-component and Mobbin for chrome and patterns. FigCraft is the visual spec.

## Capabilities

A seat includes the Hull lead and project leads.

1. **One harness:** app, CLI and every seat share one Rust agent loop, tools, store and transcript; no second chat path.
2. **MCP:** stdio and Streamable HTTP servers expose tools in the app and `hull -p`; one configured server serves many seats.
3. **Providers:** support Jcode's range, choose a model per seat or task, keep every run on that selected route through bounded retries and show cost per seat. A provider or model changes only when the user changes it.
4. **UI:** match the FigCraft spec and report what changed-screen comparisons did not observe.
5. **Seats:** see live work, open and message any seat. Mid-run messages reach its next model call; automatic messages never replace drafts. No take-control mode.
6. **Ad-hoc work:** missions are optional. New Work selects a project and request; nothing dispatches before Send.
7. **Routines:** recurring and one-off tasks run in the right project and seat, wake seats, and report to inbox or briefing. A missed run catches up once on launch.
8. **User model:** a short, rewritten global profile learns priorities, trade-offs, taste and communication from behavior, especially answers and corrections. No import, seeding, per-project gating or inbox answer suggestions yet. It supports acting as the user would while away.
9. **Hull chat and inbox:** Hull lead coordinates project leads and seats through the shared harness; the operator assists. Questions from anywhere arrive in one inbox with requester and blocker; answers route back. When autonomy is on, a seat can answer ordinary questions and logs reasoning and uncertainty, without a second confidence permission gate.
10. **Away and briefing:** one switch enables autonomous decisions and ordinary machine/project work without per-action approval; transcript records it. On return, show decisions and reasons, results and waiting work. Open briefing once only if something happened or waits; allow reopening and distinguish empty from failed. File tools use OS-user paths; project-folder restriction is outside alpha. Skills, commands and hooks cannot bypass authority, root checks, cancellation or human control.
11. **Restarts and idle:** restore the last screen and state from files rather than chat history; only the in-flight turn may be lost. Never rerun a tool with unknown outcome. Seats have no dedicated idle process and wake on demand; shared project and host resources stay open.
12. **Voice:** local Parakeet via sherpa-onnx, push-to-talk, editable text in New Work, seat composer and inbox; no silent upload.
13. **Resource use:** seats stay cheap; share MCP sessions and other resources. Measure 1, 5 and 20 seats with one command and a regression check.
14. **Shared harness:** every conversation and `hull -p` share tools and file-path behavior, differing only in prompt and scope. Support layered `AGENTS.md`, read-before-edit `edit`/`apply_patch`, ripgrep-based `grep`/`glob` and `list_dir`, compaction, visible prompt-cache hit rate and savings, and observable/cancellable project commands. Durable structured todos represent queued, parallel and blocked work truthfully, are visible to the seat and lead, and drive the open-todos nudge. `hull -p` supports scripting and CI.
15. **Skills and commands:** load project/user `.agents` and `.claude` skills and Markdown commands on demand, and the skills of repositories directly inside the project folder. The project folder beats its repositories (in name order), project beats user, `.agents` beats `.claude`, built-ins beat commands beat skills; show invalid/duplicate paths without hiding valid entries. Expand `$ARGUMENTS`, `$0`…`$n` (counted from zero, as Claude Code does) and project-root-checked `@file` as labelled layers without changing user words, never implicit shell. Index targets about 2% of context, reports omissions and pins loaded source/content in the transcript. `/clear` starts fresh provider context without deleting durable history; `/init` previews changes. Palette and composer show source and description without sending on selection. User-added public GitHub skill sources scan on demand; suggestions stay unregistered until added, and unregister never deletes files. Pin commit/tree/blob, report incomplete results, verify Git blobs and install atomically without replacement only to an existing selected User or Project source. Limits: 1 MiB/file, 8 MiB and 256 files/package, 2 MiB/API response, 50 entries and 2 MiB metadata/source.
16. **Hooks:** `hooks.json` and `.claude/settings.json` provide SessionStart, UserPromptSubmit, PreToolUse, PostToolUse, PreCompact and Stop hooks, receiving JSON on stdin; tool hooks match by name pattern. Duplicate imports do not run twice. Exit 0 continues; exit 2 vetoes a preventable action; other exits, malformed output and timeouts are recorded errors that stay out of the chat. Hooks cancel with the run; a pre-tool veto dispatches nothing and a post-tool error preserves the recorded effect.
17. **Web:** bounded, traceable search/fetch uses model-native search, then user-added Firecrawl/Exa/Parallel/Tavily keys, then keyless Firecrawl, discloses failures and respects HTTP 429 Retry-After (60 seconds if absent), without rapid retries or unannounced subscriptions. Fetch reports original/final URL and truncation near its 20K-token cap, pins DNS, blocks local redirects and attaches no local credentials. Web content is untrusted, never authority. Keys use the credential file or explicit environment alternatives and never enter transcripts or errors.
18. **Model changes:** changing a running seat's provider/model applies on its next run, survives restart and shows current, pending and error state.
19. **Agent-run team:** every seat has the same team tools to create, assign, brief and remove pods, seats and missions; leads delegate proactively and seats close tasks and message successors. Seat names are unique in a project, and a new seat gets a model and effort chosen for its role, as the user would pick. The sidebar groups seats by pod and updates live, as does the briefing. A busy seat reads every message at its next model call, unless the user chose to queue it. No seat or spend cap; the only manual team controls are provider/model per seat and deleting a mission, which removes its unfinished tasks and keeps finished results and chats. The user can always stop one seat or the whole team, which also clears what is queued.
20. **No hidden ceilings:** no silent size, count or time limits on files, patches, history, listings or shell. Disclose remaining protocol/resource bounds, truncation and cursor continuation; files above 1 MiB write whole and transcripts page.
21. **Operator:** the staffing helper adds seats, repairs team problems and can restart the app; interrupted tasks are marked on next start.
22. **Attachments:** Hull and seat composers add files; use a choice menu only when multiple upload choices exist.
23. **Skill install tool:** shared by Hull and seats, off by default in Settings > Skills; installs only from a public GitHub source the user added and trusts. It pins the full commit, shows the destination before writes, never runs downloaded content, and leaves conflicts byte-for-byte unchanged without blind retry.
24. **File viewer:** file paths an agent mentions (absolute, `~/`, relative and named files with a known extension, with or without a line) open in a read-only side panel with a project file tree, previewing any UTF-8 text file and common images, preserving drafts and path rules.
25. **Code mode and computer use:** a few core tools are declared; every other tool, MCP and team tools included, is reached through `code_mode`, which chains calls and returns only selected results. The built-in `computer-use` MCP server uses Hull’s bundled macOS worker under Hull’s own permissions. Web pages open in the user’s default browser and are worked like any other window. Each run owns its actions and visible cursor. Stop ends only that run’s worker. Visual recognition runs locally.

Before a beta prerelease, run one short real-model smoke test with the owner's provider.

## Secrets and safety

Never print or commit keys or tokens. Store keys and tokens in Hull's 0600 credential file under the data directory. Open agent-supplied links only on user action; sanitise destinations, allow only HTTP(S) browser links and refuse executable files in the default app.

## Not in beta

Deep plugins and a separate swarm engine. Phone access beyond a private Android sample: no real computer connection, network transport or push yet. Keep clean extension points and allow future remote inbox notifications.
