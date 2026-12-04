# Hull goal

Hull is a fast, light, fully Rust macOS app for running teams of AI agents: seats, one decision inbox,
away mode, routines, a user model, MCP and many providers, all on one shared harness. It is new code,
not a fork. `DECISIONS.md` holds the calls that override this file.

## Alpha bar

The concept works (inbox, seats, away mode), the app is fast and light, the UI and UX are good, and other
people can install it. Every item below is read at that bar, and the simple version is the one to build.

UX bar: Claude Code desktop, ChatGPT desktop and t3code for chat and agent surfaces; Zed and
gpui-component for chrome and code organisation; Mobbin for patterns. Keyboard-first, with a command palette.

## Capabilities

Each has observable acceptance lines. "A seat" includes the Hull lead and project leads.

1. **One Rust app and harness**, with one consistent architecture.
   - The app, the CLI and every seat run the same Rust harness; there is no second chat path.
2. **Latest MCP support**, stdio and Streamable HTTP.
   - A configured server's tools appear in the app and in `hull -p`, and one server serves many seats.
3. **Broad model provider support** of the same range as Jcode. Pick a model per seat or task type, fall back
   automatically when a provider is rate-limited or down, and show cost per mission and per seat. A dead API
   at 2am shouldn't stall the whole team.
   - With the first route rate-limited, the turn completes on the next route and the transcript says so.
   - Cost per seat and per mission is shown.
   - Claude by API key or Console credits; subscription use only through the user's own `claude` CLI, off by default.
4. **UI and UX at the bar above.**
   - Every screen has a spec in `docs/design/screens/`. Compare changed screens with approved FigCraft designs using proportionate captures and independent behavior review; report what was not observed.
5. **Full visibility of seats.** A view of all the seats of a project: see what each is doing live, open its
   chat (one view, like Claude Code) and message it like any chat.
   - A message sent mid-run goes in for the seat's next turn, and automatic messages never touch an unsent draft.
   - There is no take-control mode; seat chat sends normally.
6. **Missions and slices are optional.** Ad-hoc work runs in the right project by the right seats without
   a mission or slice.
   - New Work is an ad-hoc composer: request, project, Send. Nothing dispatches until the user sends.
7. **Native routines and scheduling.** Recurring routines and one-off scheduled tasks run in the right
   project by the right seats, wake dormant seats when due, and report to the inbox or return briefing.
   - A daily routine fires while Hull is running; a missed run catches up once on launch.
8. **A genuine understanding of the user.** A short profile that evolves: priorities, trade-offs, risk
   tolerance, taste and how the user communicates. It captures the reasoning behind decisions, not a list of
   rules, so the app can act as the user would on problems it hasn't seen. It learns from behaviour, above
   all the answers given in the inbox and the times the user corrects or overrides it.
   - The profile is short and rewritten as it learns, not appended to.
   - No import or seeding from outside sources, and no per-project gating. The inbox does not suggest answers yet.
   - "Take care of things while I'm away, don't let anything get blocked, make the decisions I would make" is something the app can do.
9. **Hull chat runs the team, and one decision inbox.** I can talk to any project lead or seat directly, but shouldn't need to. The main Hull chat is the Hull lead, the user's PM across
   every project. The operator is its sidekick. The lead passes instructions to project leads, who delegate to
   seats, and results come back in the same chat. Hull chat is a seat on the shared harness; its working scope is
   every project. Questions from anywhere in the chain land in one inbox.
   - Each inbox item shows who is asking and what is blocked; one tap answers and the answer routes back to the seat.
   - With the autonomy switch on, any seat, the lead by default, answers ordinary questions and logs its reasoning and
     uncertainty. Confidence is reported honestly, not used as a second permission switch.
10. **Away mode and a return briefing.** One "I'm away" switch enables autonomous decisions. Ordinary work inside
    Ordinary work inside the project and on the machine, including shell and MCP, needs no approval; there is no ask-first list or per-action gate. Everything is recorded in the transcript.
    File tools use paths available to Hull's OS user. The optional project-folder limit is outside alpha scope.
    - On return, a briefing lists what happened, which decisions were made on the user's behalf and why, and what still waits.
    - The briefing opens once after return, only when something was recorded or still waits; the user can reopen it, and an empty read looks different from a failed one.
    - Skills, commands and hooks cannot grant more authority or bypass root checks, cancellation or human control.
11. **Restarts and shuts down when idle.** Reopen the app and resume where you were. At most the turn that was in
    flight is lost. Resume from files rather than chat history. No crash-proof guarantees in alpha, and a tool
    call whose outcome is unknown is never re-run.
    - Quit mid-turn and reopen: the last screen returns and only the in-flight turn is gone.
    - Seats keep no dedicated process after a turn ends and wake on demand with their state intact. Shared project and host resources, such as MCP sessions, stay open.
12. **Built-in voice input**, local Parakeet via sherpa-onnx. Push-to-talk, editable transcript, no silent upload.
    - Dictating into New Work, a seat composer or an inbox answer inserts editable text.
13. **Stays light as the team grows.** Adding a seat costs little; share what can be shared, such as one MCP
    server per config rather than a copy per seat, and keep idle seats cheap.
    - Memory, processes and connections do not multiply with every agent. The footprint at 1, 5 and 20 seats is measured by one command, with a regression check so it can't quietly balloon.
14. **A capable, cheap, safe agent harness shared by every conversation.** Seats, the lead, the user's chats and
    the headless CLI differ only in system prompt and working scope (project, root); every seat shares the tool set and file-path behavior.
    Layered system prompt on the shared `AGENTS.md`
    format; `edit` and `apply_patch` (read before edit); ripgrep-based `grep` and `glob` plus `list_dir`; compaction
    as a plain summarize; prompt caching with hit rate and savings shown per seat; durable structured todos with
    one active item, visible per seat and to the lead, that drive the open-todos nudge; ordinary project commands that can be observed and cancelled.
    Loop protection is a simple turn limit: unlimited for unattended seats unless one is explicitly configured,
    opt-in, headless CLI only.
    - `hull -p` runs a prompt headless for scripting and CI, with the same tools as the app.
    - A long shell command can be observed and cancelled from the seat view.
15. **Skills and slash commands.** The user's existing files work in the app and through `hull`, and the
    user can tell what was loaded. Skills are `<name>/SKILL.md` in project and user `.agents/skills/` and
    `.claude/skills/`, loaded on demand; commands are Markdown in `.agents/commands/` and `.claude/commands/`
    with `$ARGUMENTS`, `$1` to `$n` and `@file`. Project beats user, `.agents` beats `.claude`, built-ins beat
    commands beat skill shortcuts, and bad or duplicate definitions show path and reason without hiding valid ones.
    - Commands expand arguments and `@file` as labelled layers without changing user words; `@file` is project-root-checked, scripts run through ordinary tools and never implicit template shell expansion, and the index targets about 2% of context, reports omissions, and pins loaded source and content in the transcript.
    - `/clear` starts fresh provider context and keeps durable work and transcript history; `/init` previews a change instead of silently replacing a file.
    - The palette and composer list commands and skills with source and description; selecting one never sends.
    - The user explicitly adds or removes public GitHub skill sources and scans one on demand; suggestions stay unregistered until added, and removal never deletes installed files. Results pin commit, tree, and blob provenance and report incomplete or limit outcomes. Install verifies Git blobs and commits atomically without replacement only to a selected existing User or Project skill source. Limits are 1 MiB per file, 8 MiB and 256 files per package, 2 MiB per API response, and 50 entries plus 2 MiB metadata per source.
16. **Hooks.** Hooks come from `hooks.json` and the hooks section of `.claude/settings.json`, and receive JSON on stdin.

    | Event | When |
    | --- | --- |
    | `SessionStart` | startup or resume |
    | `UserPromptSubmit` | each submitted prompt |
    | `PreToolUse` | before a tool, by name pattern |
    | `PostToolUse` | after a tool, by name pattern |
    | `PreCompact` | before compaction |
    | `Stop` | normal model completion |

    - An imported duplicate hook definition does not run twice.
    - Exit 0 continues. Exit 2 blocks a preventable action. Any other exit, malformed output or a timeout is a visible error, never a passed check.
    - Hooks cancel with the run. A `PreToolUse` veto dispatches no tool; a `PostToolUse` error leaves the recorded effect.
17. **Web search and fetch** with traceable sources. `web_search` and `web_fetch` return bounded results with the
    provider used, fall back across Exa and Tavily on rate limits, and say plainly what could not be read.
    Fetched content is untrusted evidence, never instructions or authority.
    - On HTTP 429 `Retry-After` is respected (60 seconds when absent) with no rapid retries and no unannounced paid subscription; provider failures and fallbacks stay visible.
    - `web_fetch` returns the original and final URL, discloses truncation near the 20K-token cap, blocks redirects to local addresses and attaches no local credentials on direct local fetches.
    - Keys live in Keychain; an environment variable (such as `EXA_API_KEY`) is an explicit alternative. Keys never appear in transcripts or errors.
    - A page with hostile instructions cannot change a seat's tool authority.
18. **Model change at turn end.** Changing a seat's provider or model while it runs applies from its next run and
    survives restart. The picker shows current, pending and error state.
19. **Agent-run team.** Any seat creates, assigns and briefs seats through the common team tools on the same Runtime
    commands, covering pods, seats, missions, slices, delegation and messaging. The default lead prompt makes the
    lead do this proactively; a seat closes its own task and messages the next seat. The sidebar and briefing change
    live. There is no seat-count or spend cap. The only manual team control is a seat's provider/model.
    - Asking the lead for a new seat shows it in the sidebar with its first task.
20. **No hidden work ceilings.** Nothing silently cuts off work: no hidden size, count or time ceilings on files,
    patches, history, listings or shell. Remaining protocol and resource bounds are disclosed, and truncation and
    gaps are shown and can be continued by cursor.
    - A file or patch above the old 1 MiB bound is written whole, and a long transcript pages through by cursor.
21. **The operator.** One operator is the staffing agent and helper. It adds seats from the lead's definition,
    repairs team problems and can restart the app, and interrupted tasks are marked on the next start.
    - A stuck team is repaired without the user touching seats.
22. **File/upload entry in both Hull and seat composers.** Each composer offers a way to add files. Show a
    choice menu only when more than one upload choice is available; use the single available choice directly.
23. **Shared skill install tool, off by default.** One tool, shared by Hull chat and teammates, installs a skill
    candidate from a public GitHub repository the user has added and trusts. It is off until the user turns it on
    in Settings > Skills.
    - With the toggle off the tool is absent from every agent's tool set.
    - Install pins the full commit, shows the destination before any write, and never runs downloaded content.
    - An existing target returns Conflict and stays byte-for-byte unchanged; no blind retry.

24. **In-app file and Markdown viewer.** Open supported file links in a read-only side panel without
    leaving the conversation. A simple project file tree opens selected files in the same panel. Adapt
    the chat layout while keeping the draft and preserving existing path confirmation and access rules.

Before an alpha prerelease, one short real-model smoke run uses the owner's own authorized provider with a scratch
data directory.

## Secrets and safety

Never print or commit keys or tokens. Keys live in Keychain. Hull never sends another product's identity,
billing marker or beta header. Agent-supplied links open only on an explicit user action. Sanitize destinations,
allow only HTTP(S) browser links, and refuse executable files when opening in a default app.

## Not in alpha

Deep plugin system, phone access, a separate swarm engine, browser automation. Keep clean extension points,
and design the inbox so notifications could be delivered remotely later.
