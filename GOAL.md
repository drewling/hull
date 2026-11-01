# Rust Agent App: Build Brief

## Goal

Build a net-new, lightweight desktop app, fully in Rust, that combines the best features and concepts from several existing projects into one coherent product. It's not a fork of any of them. The end result should be an app, repo and design to the standard of Zeron or Zed, embodying much of the OpenRig philosophy. Target macOS first, with cross-platform support later.

## What to take from each source

- **Zeron:** Rust-based UI, very fast. The benchmark for UI quality.
- **OpenRig:** Missions & Slices, Seats & Pods, queues, reviews, topology & specs, and its approach to teams.
- **Crews:** Coordination functionality.
- **Instant-SME:** Agent/Seat generation.
- **Omnigel:** Probably more to learn from it in general. Local bundle at `/Users/light/Downloads/omnigel-sharing-bundle-0.1.0`. It also contains Crews and Instant-SME.
- **Jcode:** The basis for the agent harness, because it's lightweight and Rust-based. Don't use it as-is. Rebuild it as part of this app's own architecture.

## Requirements

Every feature below should be built streamlined and clean: maximum functionality and properness, without overcomplicating any one of them. Loads of open-source projects already solve parts of this, so learn from what works in them and build it in Rust, simple and well-architected.

I can't stress enough how important research is on this build. Before designing any feature, use Mobbin to find the best UX patterns for it, and use web research to find the latest and best open-source implementations to use as examples wherever possible. Don't design from scratch or from memory when a proven, current example exists.

1. **Fully Rust app and harness**, with one consistent architecture rather than a patchwork of the sources.
2. **Latest MCP support.**
3. **Broad model provider support**, covering a similar set of providers to the ones Jcode supports. Pick a model per seat or task type, fall back automatically when a provider is rate-limited or down, and show cost per mission and per seat. A dead API at 2am shouldn't stall the whole team.
4. **UI/UX on par with Zeron or Zed.** Both are open source, so read their code closely. Pay particular attention to how they set up the UI, structure the codebase and approach architecture, and treat that as the reference. There's no excuse for bad UI. Use Mobbin extensively for UX patterns. Keyboard-first, with a command palette designed in from the start.
5. **Full visibility of seats.** A view of all the seats related to a project, like OpenRig has. See what each one is doing live, open its chat (one view, like the OpenCode desktop chat or Claude Code), take over by typing in it, then hand it back. Keep OpenRig's typing guard so automatic messages don't land in a seat I'm operating.
6. **Missions and slices are optional.** Not all work needs to be a mission. I want to be able to give ad-hoc work too, still done inside the right project and by the right seats, without wrapping it in a mission or slice.
7. **Native routines and scheduling.** Recurring routines (e.g. a daily briefing or a weekly check) and one-off scheduled tasks are built in, run in the right project by the right seats. Scheduled work wakes dormant seats when it's due, and its results show up in the decision inbox or return briefing as appropriate.
8. **A genuine understanding of the user.** I haven't really seen this done elsewhere. I don't want a preference or memory file that bloats with endless instructions. I want a continuously evolving, deepening model of the user's underlying desires and personality: their priorities, the trade-offs they tend to make, their risk tolerance, their taste and how they communicate. It should capture the reasoning behind their decisions rather than a list of rules, so it can act as they would on problems it hasn't seen before. The test: if the user says "take care of things while I'm away, don't let anything get blocked, make the decisions I would make," the app can genuinely do that.
   - **Learn from what they do.** The main signal is behaviour: the decisions the user makes, the answers they give in the decision inbox, and especially the times they correct or override it.
   - **Deeper, not longer.** Distil what it learns into a compact model that gets rewritten and refined over time, not appended to.
   - **Start warm.** Seed it from day one using what already exists (e.g. chat exports, Slack, docs and past decisions), so it doesn't start cold.
9. **One decision inbox.** I talk to the advisor lead, who delegates to project leads, who delegate to seats. Questions from anywhere in that chain escalate up and land in one inbox. Each item shows who's asking, what's blocked and the answer the app thinks I'd give. I accept it with one tap and the answer routes back to the right seat. When the one autonomy switch is on, the lead answers ordinary questions itself and logs its reasoning and uncertainty for review. Confidence is reported honestly, not used as a second permission switch.
10. **Away mode and a return briefing.** An explicit "I'm away" switch enables autonomous decisions. Ordinary work inside the project and on the machine needs no approval prompts, including shell and MCP tools. There is no ask-first list or consequence-based approval hold. Existing project-root checks stay. When I'm back, a briefing: what happened, which decisions were made on my behalf and why, and what's still waiting.
11. **Survives restarts and shuts down when idle.** Quitting, a crash or the laptop sleeping loses nothing; seats pick up where they were. Keep OpenRig's approach of resuming from files rather than chat history. Seats and rigs that sit dormant for a set amount of time (configurable) shut down automatically, then start back up with their state intact when they're needed again.
12. **Built-in voice input**, along the lines of Dots by OpenAI, Wispr Flow, or our earlier work on Blip (though Blip isn't a good reference). Start with popular Rust voice-recognition implementations, then look at other languages.
13. **Stays light as the team grows.** Adding a seat should cost little. Memory, processes and connections shouldn't multiply with every agent. Share what can safely be shared (e.g. one MCP server serving many seats, not a copy per seat), keep idle seats cheap, and measure the footprint so it can't quietly balloon. Jcode handles this well. Treat it as a design constraint throughout, not a later optimisation.
14. **A capable, cheap, safe agent harness, shared by every conversation.** Seats, the lead, the user's own chats and the headless CLI all run this one harness and differ only in system prompt and tool set. Layered system prompt on the shared `AGENTS.md` format, atomic editing (`edit` and `apply_patch`, read before edit, undo), ripgrep-based `grep` and `glob`, `list_dir`, loop protection with unlimited unattended seats unless a limit is explicitly configured (opt-in, headless CLI only), context compaction, and prompt caching with the hit rate and savings shown per seat. Also a headless `hull -p` pipe mode for scripting and CI. Durable structured todos have one active item, survive restarts, appear per seat and to the lead, and drive the open-todos nudge. Seats can run ordinary project commands, observe and cancel long-running work, and reach the same essential built-in and configured MCP tools from the app and CLI. Detail in slices 09, 10 and 12. Hooks, skills and slash commands, and web search are later (see GOAL-V2.md).

## Approach

Pull and port what's useful from the existing repos and my forks of them (on my GitHub, locally, or online), without ending up with a fragmented architecture. Work methodically:

1. Identify the patterns and concepts we need from each source, plus the best current open-source examples found through web research, and capture them in a short spec.
2. Design the target architecture: the crate layout and a core domain model covering projects, missions, slices, seats and pods, with missions and slices optional.
3. Port code into that shape. Many of these projects are already in Rust, so a fair amount should carry across with adaptation rather than a rewrite. Rewrite only where needed.
4. Test.

It needs to be thorough, but done this way it should be fairly efficient.

## Build order

Build in phases. Each phase has to work end to end, and be verified, before the next one starts. Don't scaffold later phases early, but keep the architecture ready for them.

1. **Foundation:** the harness, providers and fallback, MCP, the core domain model, persistence, resuming after restarts, and idle shutdown.
2. **UI and seat view:** the main app shell to the Zed/Zeron standard, and full visibility of seats.
3. **Doing the work:** projects, missions and ad-hoc work, the decision inbox, and routines and scheduling.
4. **User model:** the understanding of the user, then proposed answers in the decision inbox.
5. **Autonomy:** away mode and the return briefing.
6. **Voice.**

## Running this build

This will run unattended for long stretches, so it needs to be self-sufficient and self-verifying:

- Don't stop and wait for me. Make the call you think I'd make, log it with the reasoning in a decisions file, and keep going. Flag anything you'd want me to revisit in that log.
- Verify your own work. Every slice ends with the build and tests passing and a check against its spec.
- For UI work, screenshot the app and review it against the Zed, Zeron and Mobbin references. Fix anything that falls short before moving on.
- Keep specs, status and decisions in files so the work can resume cleanly after any interruption.

## Future goals (not part of this build)

- **A deep plugin system.** Plugins that extend the app properly (seat types, tools, providers, UI), not just add commands. Don't build it now, but keep clean extension points in the architecture so it can be added later. References to study when the time comes: Zed's WebAssembly extensions and DeepSeek's plugin system.
- **Remote access from my phone.** I travel a lot, so the app shouldn't stop being useful when I leave the laptop. Push notifications for the decision inbox, and the ability to answer or send a voice note from mobile. Don't build it now, but design the decision inbox and notifications so they can be delivered remotely later.
- **Use Hull to build Hull.** Once real providers work and the harness tools are in (pipe mode and seat tools, slices 09 and 10), try Hull on its own development, starting with small features. Test it either visually end to end in the app or through the CLI (`hull -p`). Not part of this build, nothing to do now. Treat it as the first real-world test when the time comes.
