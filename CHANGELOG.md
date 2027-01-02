# Changelog

Each release on the [Releases page](https://github.com/drewling/hull/releases) publishes its section from this file. Write for people who use Hull: what they can now do, what works better and what was fixed.

## v0.1.1-beta.95 (2026-12-31) — In Orbit

### Improved

- The search field in Find in chat now follows the curve of the bar, with even spacing around its left edge.

## v0.1.1-beta.94 (2026-12-31) — Spot On

### Improved

- Find in chat now floats at the top right without shifting your conversation. Press Return or Shift-Return to move between matches, even in long replies and code blocks.

## v0.1.1-beta.93 (2026-12-31) — Spotlight

### Improved

- Hull and project leads now get a reminder to remove seats they created for one-off jobs once the work is done and the seats are no longer needed.

### Fixed

- The browser page confirming sign-in now shows the current Hull icon.
- The Dictation privacy note now says audio stays on this device.

## v0.1.1-beta.92 (2026-12-30) — Like Clockwork

### New

- Tell Hull chat “Move the weekly review to Friday at nine” or “Delete that review.” You don’t need to know which seat owns it. Edits keep the routine’s progress and history. Deleting stops future runs without interrupting work already underway.

### Improved

- Repeat a routine every few minutes, hours, days, weeks or months. Keep it going, stop after a number of runs or pick an end date and time. The editor shows the schedule and next run before you save.

## v0.1.1-beta.91 (2026-12-30) — On Repeat

### New

- Ask Hull to repeat a check every few hours for a set number of runs or until a time you choose. One routine shows your progress and keeps earlier results together. You can also set it up in the routine editor.

### Fixed

- An unanswered question now appears once in the Away briefing. Open it from Waiting instead of seeing a second update with an internal ID.

## v0.1.1-beta.90 (2026-12-30) — Fuel Gauge

### New

- The sidebar shows how much is left on your Claude and ChatGPT subscriptions. Hover or focus one for each limit, when it resets and when it was last checked. The figures are the ones the provider reports; when it reports none, Hull says so.

### Fixed

- The Inbox’s Answer button keeps its rounded corners when you point at it, press it or while it is disabled.

## v0.1.1-beta.89 (2026-12-29) — Right Tool

### New

- Ask Hull chat to change the model for one seat, a pod or a whole team. It applies from each seat’s next turn and tells you what changed.

### Improved

- When Hull adds seats, it chooses a model and reasoning effort to suit each role and tells you why. A choice you make yourself still wins.
- Jumping to an earlier turn from the list beside a chat now glides there, like jumping to a later one.

### Fixed

- Scrolling through a chat with long replies no longer jumps.
- Loading older history no longer flashes a message at the top of the chat.
- When one answer covers more than one request, each recipient is now told, so it isn’t mistaken for an answer about their request alone.

## v0.1.1-beta.88 (2026-12-29) — Name Tags

### Improved

- Web search cards now show each result’s title and website instead of rows of “[URL redacted]”. Click a title to open the page in your browser; links that carry logins, access tokens or other unrecognised parameters stay unclickable.

### Fixed

- A seat now reaches another project’s lead reliably, without guessing its name.
- Removed a stray line at the right edge of the sidebar.
- The list of turns beside a chat now starts near the top, as far down as it is from the left.

## v0.1.1-beta.87 (2026-12-29) — Glass Jaw

### Fixed

- Fixed Hull quitting on launch on macOS 26.

## v0.1.1-beta.86 (2026-12-28) — Short List

### Improved

- Choose which models the model menu offers: open an account in Settings > Providers and switch off the ones you don’t want.

## v0.1.1-beta.85 (2026-12-27) — Head Room

### Improved

- A withdrawn question now reads like an answered one: who asked, the question, then why it was withdrawn and when.

### Fixed

- Seat chats and the Inbox no longer leave an empty band at the top of the window.
- The list of turns beside a chat stays below the title bar, and its previews no longer show Markdown symbols.
- Agents now find skills kept in a repository inside your project folder.

## v0.1.1-beta.84 (2026-12-27) — Shush

### Improved

- Chats no longer show hook notes or hook failures, including the notes in older chats. A blocked prompt or tool call still says so.

## v0.1.1-beta.83 (2026-12-27) — Small Things

### Fixed

- A routine that reports back can now be scheduled from `hull -p`. Command-line results show in Delivered, as work started in the app does. When a report can’t be requested, the agent is told why.
- Closing an Away briefing after a visit to Settings returns you to where you opened it, not to a Settings page that “Back to Hull” can’t leave.
- The microphone works as soon as the voice model finishes downloading, without switching apps or reopening Hull.

## v0.1.1-beta.82 (2026-12-27) — Travelling Light

### Improved

- A long routine result now shows all at once, with no “Load next result page” button, and an Away briefing loads in one go.
- Agents carry shorter instructions into every turn.
- Agents can no longer record or replay the screen or create virtual displays. Screenshots, clicking and typing are unchanged.
- The agent cursor’s path styles and timing presets are gone. You can still ask for a slower glide or a pause after clicks.
- Agents use `git worktree list` to see kept worktrees. Hull protects them as before.
- `hull -p` stream JSON no longer includes `provider_usage`.

### Fixed

- Downloading the voice model works again. A change to the source archive had made every new install fail.
- A web address carrying a password is now hidden entirely in tool output, including when it is escaped inside JSON.

## v0.1.1-beta.81 (2026-12-27) — On Schedule

### Fixed

- Agents now recognise when a scheduled routine runs and no longer tell you it’s still waiting to start.

## v0.1.1-beta.80 (2026-12-27) — Straight Answers

### Fixed

- Asking Hull chat to schedule project work later saves a routine instead of leaving an agent waiting on a timer that a quit would lose.
- A shell step in a project is no longer refused because an agent sent an empty project ID.
- Shell commands run in bash, so common comparisons such as `diff <(…) <(…)` work.

## v0.1.1-beta.79 (2026-12-27) — Full Stop

### Fixed

- When you stop a seat or a team, the seats and whoever asked them for work are now told, so nobody keeps promising a report that won’t come.
- Hull reports a finished job once, even when a teammate sends it the result early.
- Scheduling guidance now makes clear that the work, and any file reading, waits for the scheduled time.
- Hull is less likely to claim a teammate skipped a step that its answer simply did not mention.
- Seats recover from a mistyped tool name more easily and have clearer macOS shell guidance.

## v0.1.1-beta.78 (2026-12-27) — One Piece

### Fixed

- A follow-up that changes work your team is still doing now joins that work, so you get one report that includes it instead of an early partial one.
- Leads are less likely to hold up a finished report with a timer while waiting for teammates.
- Asking Hull for something later, such as “in a minute”, now more reliably saves a routine that survives quitting, and Hull says where the result will appear.
- Hull now passes on a teammate’s one-word answer instead of questioning whether the work was done.

## v0.1.1-beta.77 (2026-12-27) — Say When

### Improved

- Buttons in light mode now show a soft fill at rest, so you can see them on white pages and grey cards without hovering.

### Fixed

- When a lead answers a teammate’s result while waiting on a separate command, Hull avoids starting another turn for that same result.
- If a teammate’s reply is waiting unread, Hull asks the sender to read it before assigning more work to that teammate.
- After you stop a request, Hull marks its instructions as ended so they’re less likely to affect later replies.
- Message receipts now distinguish delivery from work starting. Hull also separates a teammate’s full reply from its own guidance when checking a requested format.
- Scheduling confirmations now explain where to find the result in the project’s Delivered view.
- Leads get clearer instructions to respect your choice of teammates and report a blocked assignment before editing files. Hull also flags a seat ID used in place of a project ID.

## v0.1.1-beta.76 (2026-12-27) — Clean Edges

### Improved

- Glass buttons, menus, toasts and the composer now show one edge instead of two.
- Command results, Inbox answers and scheduled routines now arrive through the same queue as messages, so they follow the same rules when you stop, quit or restart.

### Fixed

- Stop now ends a turn that is stuck reading a project's instructions, hooks or skills, for example behind a macOS permission prompt.
- A Hull or project chat is now told the results of a command even when the turn that started it failed.

## v0.1.1-beta.75 (2026-12-27) — Less Is More

### Improved

- Agents start each turn with far fewer tools and reach the rest from short scripts, so requests are smaller and several lookups can happen at once.
- An answered question in chat now shows the same finished card as Inbox.
- Each request between agents is now recorded once with its status, so answers are less likely to be lost or sent twice. Underway also shows work waiting on a question, a teammate or a command.
- Pages now scroll to the top of the window, without the blank strip and fade under the title bar.
- Project lists, routines and work plans load in one go.
- Export setup and Import setup are gone from Settings. Setup files you already saved are left where they are.
- Seats no longer mark files as being edited. Hull still refuses to overwrite a file that changed since a seat read it, and asks the seat to read it again.
- Hull no longer reads `.hull/project.json` or mission slices in team files.

### Fixed

- While you were away no longer cuts a table cell in half in a long report.
- Older Inbox answers in chat history show what was answered instead of Hull's internal instructions.
- Hull checks a delegated answer before saying it follows an exact format.

## v0.1.1-beta.74 (2026-12-27) — Welcome Back

### Fixed

- When Hull answers an Inbox question while you’re away, it leaves the task report to the agent doing the work.
- New answers in chat show who answered and why, including when Hull answered for you.
- While you were away now formats headings and tables in completed reports. Choose Open to read the full report if a cell is cut short.
- Quick Entry's message box now names the project you are sending to.

## v0.1.1-beta.73 (2026-12-26) — Clear Out

### Improved

- A seat now remembers just its account and model. Each model appears once per account in the picker, which no longer asks your provider again for every model you have used. Your seats keep the model, effort and speed they had.
- Settings > Instructions shows your instructions and the Hull chat, lead and seat prompts straight away. Everything else is under Advanced, and the tools list is gone.
- Hull now has 14 editable instructions and guides. If you edited a prompt that Hull no longer uses, Settings shows you where to find your text.
- Effort, speed and Quick Entry's Send to now use the same menu as everything else, and a long menu fades at its edges instead of slicing a row.
- Typing `/model` now takes an account and a model.
- Importing a setup no longer adds API-key connections. It lists them for you to sign in to.

### Fixed

- A hook that fails now shows one note in chat instead of two.
- The model picker no longer warns about a saved model you did not choose.

## v0.1.1-beta.72 (2026-12-26) — Top Shelf

### Improved

- Controls that were plain text, such as Back, Edit and view source, are now buttons.
- Dropdown menus now share one look, with clearer groups, and open with your current choice in view.
- When a hook cannot find a program, Hull shows its name when it can identify it safely.

### Fixed

- Pane dividers now run to the top of the window, and scrolled content fades under the title bar instead of being cut off.
- Hull no longer stalls for several seconds after launch when it has a long history.
- Agents now get a reminder to end their turn while a background command runs. Hull wakes them when it finishes.

## v0.1.1-beta.71 (2026-12-26) — Clean Exit

### Improved

- The switch between Edit and What a seat receives in Settings > Instructions now looks and works like the one in Inbox, including arrow keys.

### Fixed

- Ending Hull from outside the app, for example with `kill`, now quits it properly, so background commands stop with it instead of running on unseen.

## v0.1.1-beta.70 (2026-12-26) — Loose Ends

### Fixed

- If you quit Hull while a background command is running, the agent now knows on your next message that Hull stopped tracking it, instead of waiting for a result that will never arrive.
- When a teammate's report already answers your question, Hull and leads pass it on without rereading their history.

## v0.1.1-beta.69 (2026-12-26) — Source First

### Fixed

- When you ask for figures from a command's output alone, seats are told to wait for that output before reporting figures.
- If you change a report while its command runs, the seat can acknowledge the change without running another command just to wait.
- Leads are reminded to keep a teammate's caveats when passing on a report.

## v0.1.1-beta.68 (2026-12-26) — Quiet Wait

### Fixed

- When you send a follow-up while a background command is running, Hull reminds the agent that the result will arrive automatically.
- When a shell request combines fields that belong to different actions, Hull now says which field to remove and which action accepts it.

## v0.1.1-beta.67 (2026-12-26) — Full Report

### Fixed

- A teammate's report includes every detail you asked for, including ones you added along the way.
- While a long command runs in the background, seats wait for its output before reporting figures from it, and say what is still pending only once.

## v0.1.1-beta.66 (2026-12-26) — One Answer

### Fixed

- When a teammate adds your follow-up to an open request, you get one answer covering both. Delivered shows the result without a separate “still waiting” report.
- A reply written in separate parts no longer runs them together into one paragraph.

## v0.1.1-beta.65 (2026-12-26) — Whole Picture

### New

- Review uncommitted changes together in Project files > Changes. Choose a file to jump to its diff or load it if it falls outside the current view.

### Improved

- Hull asks seats to check which data they counted and to verify totals that arrive without supporting details.

## v0.1.1-beta.64 (2026-12-26) — Next Step

### New

- Project files > Changes shows the seat's branch and how many commits are still to push, with one button for what comes next: Commit, Push or Open pull request. The seat does the work and reports in its chat.

### Improved

- A clean checkout with unpushed commits says so in the seat header.

### Fixed

- A lead that gets a second request from the same sender can tell the two apart, so its first handoff no longer fails.
- A follow-up that joins work already under way shows who has it in Underway instead of "Status unknown".

## v0.1.1-beta.63 (2026-12-26) — Loose Ends

### New

- A seat's header now shows how many files it has changed and not committed. Click it to see them.

### Improved

- Changes are easier to read: removed lines are red, and Git's file header and the meaningless line numbers are gone.

### Fixed

- A lead answering a follow-up no longer keeps checking on a teammate whose result is already on its way.

## v0.1.1-beta.62 (2026-12-26) — Tidy House

### New

- See every prompt and instruction Hull sends, including exactly what a seat receives, edit the ones that are yours to change, and reset them at any time.
- A chat that spans days now shows date breaks, old failures read as history, and agents know how long it has been since their last turn.

### Improved

- The sidebar runs the full height of the window with one row rhythm, clear project groups, quieter seat icons and a Hull chat row that stands apart.
- Projects are ordered by when you last messaged them.
- New seats get an icon that does not look like a teammate's.
- Commands an agent starts, such as a local server, keep running after its turn and after you stop a later one. When a chat is idle, Stop ends them.
- Computer use has fewer tools to get lost in, and a window with nothing to read still returns its picture.
- Opening a web page keeps your app in front from before the link opens.

### Fixed

- Hull gets your shell back after a login shell that failed to load, without opening Terminal, and says when a command did not run.
- The Inbox list reaches the edges of its pane.
- Images in chat have clean rounded corners.
- A turn that ends without a reply no longer leaves an empty message.

## v0.1.1-beta.61 (2026-12-26) — Common Ground

### New

- Tell Hull when something it learned about you is wrong, straight from the Learned page.
- Browse project files now works from Project Home and other screens in a project.
- MCP servers show their own icons in Settings.

### Improved

- More Claude Code hooks now run, including Bash and Write|Edit matchers. Project hooks run automatically, so only open projects you trust, and a hook that crashes or times out no longer blocks the action.
- MCP entries in Hull's mcp.json now accept more Claude Code and Codex syntax, including `${VAR}` values, and a server that cannot load says why.
- Linked skill folders now appear, and skills no longer need a name or description.
- Commands and skills take arguments the way Claude Code does (`$0` replaces `$1` as the first), and commands in subfolders are found.
- Instruction files now include `@` imports, `CLAUDE.local.md`, `.claude/CLAUDE.md` and `.claude/rules/`.
- There is no default model setting any more. Each chat and seat keeps its own model.
- Dialog headings stand apart from their content, and close buttons line up with them.

### Fixed

- Changing effort for one seat no longer changes it for others.
- Switching model keeps your effort and speed, and Hull shows what it actually sends.
- Messages, scheduled wakes and command-line work run on the receiving seat's own model, effort and speed.
- Clicking a web button by element now presses it, or says it could not.
- Typing into a browser behind other apps is more reliable, and Hull says when emoji or new lines cannot.
- Agents are told when a covered window may be showing an old picture.
- A browser that jumps forward is put back behind your app faster.
- Installing an update no longer interrupts the reply to a finished background command, and `hull run` no longer exits before it.
- A second Inbox question waiting behind the first no longer shows as a failure.
- Selects and buttons show a single outline.
- The shortcut recorder shows "Type shortcut" in full.

## v0.1.1-beta.60 (2026-12-25) — Tidy Shelves

### Improved

- Settings pages group related options into clear, headed sections, with plainer wording throughout. Export and Import setup moved to the end of General.
- Each provider has its own page. Your selected models stay visible when you collapse the list.
- Skills are grouped into yours, this project's and built-in ones, and the whole row opens a skill.
- Hooks says when each one runs, marks any that can never run and can create your first hooks file.
- Learned updates itself, shows your profile as short points and lists what it is based on.
- The project files button now sits in the chat header, beside the team chats button.

### Fixed

- Model names match across the menu, composer and Settings. When names on one account match, hover over the name to see the model ID.
- The Settings sidebar spaces every row evenly.
- A question about a seat now leaves Needs you when that seat is removed.
- A message answered while a seat was finishing no longer adds a second "nothing more to do" reply, and a chat no longer shows as unread when there is nothing new to read.
- Quitting while the database is busy no longer waits more than once for the same lock.
- When an agent opens a web page, Hull brings your previous app back to the front. The browser can still briefly take focus.
- A page reloaded in Aside's pop-up window no longer stays blank.
- Command-A now selects the full value in a focused background web field. Some browser windows still drop input when the page lacks focus.
- Holding a modifier key such as Command no longer changes an agent’s clicks or typed text.

## v0.1.1-beta.59 (2026-12-25) — Glimmer

### Improved

- The step running now in a chat has a soft shimmer across its label, so you can tell at a glance what is in progress. It stays still with Reduce Motion or Increase contrast.

### Fixed

- Clearing a result in Delivered with the mouse no longer opens it too, and Return then opens the next one.
- A result whose report is only a heading is listed under that heading instead of "Result".
- When a script calls an unknown tool, Hull suggests a matching name or shows the agent how to find available tools.
- An agent using your Mac can press a shortcut written as one key, such as Command-A, and typing after it clicks a web form field lands in that field.

## v0.1.1-beta.58 (2026-12-25) — Loose Ends

### Improved

- Models served through OpenRouter, Gemini, LM Studio, Ollama and Together now get smaller copies of your pictures, as Claude and ChatGPT already do.

### Fixed

- Deleting a running mission now also stops the commands it left running in the background.
- A window that misses a frame now redraws instead of sitting on an old picture.
- When a sign-in renewal is answered by something else, such as a Wi-Fi login page, Hull treats it as a connection problem instead of a failed sign-in.
- The status line at the top of a chat no longer hides under its buttons.

## v0.1.1-beta.57 (2026-12-25) — Shipshape

### Improved

- Chats with images use much less memory while waiting for a reply.
- An agent sees a command it started in the background as soon as it finishes, even while still working.
- Opening a project shows that it is loading instead of "No project open".
- When Hull changes a project's team file, the agent is told which file, so its report can say so.
- Use default and Follow macOS in Settings now look like buttons.

### Fixed

- Work cut off by quitting Hull now reads as interrupted, not stopped.
- If the connection drops while Hull is shortening a long chat, it waits and carries on.
- Agents can reload or close a tab showing a local page they opened.
- Agents no longer close a tab that has moved to a different site.
- Opening About again brings up the window you already have.
- Clearing a result in Delivered keeps keyboard focus in the list.

## v0.1.1-beta.56 (2026-12-25) — Carry On

### New

- Type / anywhere in a message to pick a skill.
- Missions open on the project page with their goal, finish line and tasks, and you can delete one.

### Improved

- In a long chat, scrolling, typing and switching seats together used about 20% less CPU time in our test.
- Settings pages group things with space and headings instead of a line under every row, and every page is tidier.
- Regular buttons and composer chips use Liquid Glass.
- Activity rows in chat have no box and line up with the text. Pictures an agent only looked at stay inside them.
- Delivered shows more in place, and Clear takes the date's place so nothing overlaps.
- The project header shows only what helps.
- Dictated words appear where typed text goes, without moving the composer.
- Agents can act and check the screen in one call. If opening a page brings the browser forward, Hull switches back. Agents can close or reload their tab in the background.
- Routines due while your Mac sleeps wait for it to wake properly.

### Fixed

- Computer use captures hidden windows directly and prepares text recognition at startup to reduce delays on the first read.
- When several requests share one reply, each gets the right answer, stays open until its work is done, and shows once in Delivered.
- A background command's result goes to whoever asked for it.
- Hull now tells agents to put one-off exceptions in the request and keep the seat’s standing instructions intact.

## v0.1.1-beta.55 (2026-12-24) — Clear View

### New

- Pick a theme from previews of System, Light and Dark.
- Increase contrast and Reduce transparency are in Settings > Appearance. Both follow macOS until you change them.

### Improved

- Every Settings page has the same layout and plainer words. Input is now General, and Hooks lets you pick which project it shows.
- Buttons look like buttons before you point at them.
- A waiting question looks the same in the Inbox, on the project page and in the Away briefing. Select it to open it.
- Pages and empty screens line up, so titles stay put as you move between them.
- The project page puts seats that need you first, and one click opens them.
- Cost and pull request status appear only when there is something to show.
- Icons are one size, the sidebar's edges line up, its highlight picks up the background and its tooltips no longer cover the rows.
- The working loader is a little larger.

### Fixed

- Keyboard shortcuts keep working after the item you had selected leaves the screen.
- The Inbox no longer warns about earlier attempts or asks you to run a question again.

## v0.1.1-beta.54 (2026-12-23) — Head Start

### Improved

- With Claude subscription sign-in, chats with screenshots answer sooner, most when several seats work at once. Claude keeps attached images and PDFs for a day.
- With ChatGPT sign-in, a message sent after a pause in a long chat starts answering sooner.
- Hull compresses long chats before sending them to Claude.
- Hull skips drawing offscreen paragraphs while you select text in a long reply.
- Agents work on web pages in your default browser, whichever it is. The separate private browser and its `browser-use` tools are gone.
- A working seat reads every message at its next step, whether it comes from you, Hull chat or another seat. Messages you choose to queue still wait for their own turn.
- A command that runs for more than two minutes moves to the background, so the seat can carry on with other work.

### Fixed

- Quitting or updating Hull keeps the messages waiting for a busy seat, with their files. The seat reads them in order when Hull opens again.
- Team seats no longer add projects to your sidebar. Only Hull chat adds one.
- Commands agents run stop when asked, so scripts no longer hang after their work is done.
- Find shows the match inside a very long reply instead of jumping to its start.
- A command that leaves a process behind reports its real result instead of an unknown outcome.

## v0.1.1-beta.53 (2026-12-23) — Light Load

### Improved

- Very long replies scroll far more smoothly.

### Fixed

- A command-line run that finished keeps its answer when a connected tool server is slow to close.

## v0.1.1-beta.52 (2026-12-23) — Second Wind

### New

- Choose Fast for OpenAI seats, or Ultrafast where the model and your plan offer it. The picker shows what each uses from your plan.
- Agents can open WebP images, and you can attach them.

### Improved

- With ChatGPT sign-in, Hull can send just the new steps in a tool task, cutting the wait between steps.
- Long replies stream with far less work.
- Hull does less work when you scroll past code and command output or search a long chat.
- Hull ends its turn once the team has the work, instead of carrying on with the same job.
- Agents get reporting instructions with each assignment and can update plans in fewer steps.

### Fixed

- Hull retries stalled uploads on a fresh connection and gives slow uploads more time.
- When your internet drops, work waits and continues once it is back.
- Hull starts even while macOS is still asking for permission to open a project folder.
- A command-line message to a busy seat now reaches it instead of leaving a task behind.

## v0.1.1-beta.51 (2026-12-22) — Travel Light

### New

- A Mac notification tells you when work you asked for finishes or fails while you are in another app.
- A dot marks leads and seats that have replied since you last looked.
- Words appear while you dictate.
- Choose Hull’s Dock icon in Settings, Appearance.

### Improved

- Long chats full of screenshots send far less with every step, and replies no longer wait for Hull to measure the request first.
- Delivered, missions and answered questions are simpler: each result has a readable title and its own page, and you can clear it and undo.
- Hull finishes answering you before it handles updates from the team.
- Leads can see how full each seat is and start one fresh for unrelated work.
- Long code and long command output no longer hold up the window, and Find keeps up as you type.

### Fixed

- The new version starts normally after an in-app update, so its memory setting applies.
- The buttons in the About window sit centred in their pill.

## v0.1.1-beta.50 (2026-12-22) — No Waiting

### New

- Send a message while a seat is working and it answers straight away, then carries on with its task.
- Agents controlling your Mac now use the Hull cursor. It swings as it moves, carries the seat’s name and no longer draws circles.
- A new About window puts updates and the command line tool in one place.

### Improved

- Agents keep working while Hull summarises a long chat.
- New chats start without waiting for an MCP server that never answers, and agents can run independent MCP lookups at the same time.
- Clicks and window reads in Mac apps are much quicker, and screenshots are smaller and only taken when needed.
- Image-heavy chats answer much sooner, and updating a plan no longer makes the model re-read the chat.
- The Working animation uses far less processor time.
- Files appear before their Git status, screens keep their content while refreshing, and the first dictation starts sooner.

### Fixed

- A dropped connection is retried. If it still fails, you see it once, with a Continue button.
- Hull notices a silent or dead provider connection much sooner and tells you while it waits.
- Your place in a chat stays put when a teammate finishes.
- Searching all chats reaches your oldest messages, even after removing teammates.
- Agents see the end of long command output, where errors usually are.
- Computer and browser use recover after a stalled or stopped step.
- Each model appears once in the Default model menu.
- Old database backups are cleared away after upgrades.
- Hull gives freed memory back to macOS. After updating from an earlier version, quit and open Hull once for this to take effect.

## v0.1.1-beta.49 (2026-12-22) — Home Turf

### Improved

- Long conversations with Claude that include screenshots answer sooner. Hull no longer sends the whole conversation an extra time before every reply just to measure it.
- Clicks, key presses and scrolling in Mac apps take about half as long.

### Fixed

- New teammates get a model chosen for their role. Leads were creating every seat on their own model, which was usually your default.
- When an agent opens a page for you, it uses your default browser instead of picking Safari or Chrome. Private background sessions use your default when it’s Chrome, Brave, Edge or Chromium.
- A stalled size check can no longer hold up a reply for minutes. Hull stops waiting after 30 seconds and carries on.

## v0.1.1-beta.48 (2026-12-22) — Still Running

### Fixed

- When you steer a seat during a command, the command keeps showing **Running** with live output. Its original row shows the result as soon as it finishes, even if the seat is busy.
- Agents now get clearer instructions to wait for the result without repeatedly checking the command.

## v0.1.1-beta.47 (2026-12-22) — Relay Race

### Fixed

- When the project lead waits for a teammate, `hull -p` now waits for the lead’s final answer in both text and streaming output.
- Teammates get clearer instructions about which work to do themselves when you ask the lead to delegate.
- Background command results now appear in the original command’s details. They no longer show up as messages from you that you can rewind to.

## v0.1.1-beta.46 (2026-12-22) — Course Correction

### New

- Use Steer on a queued one-way update from the teammate who sent the current assignment. The seat reads it at the next model call and keeps working.

### Improved

- Hull can start a response sooner when there’s plenty of room in the conversation. Timing logs separate setup, token counting, retries and the wait for the first output.
- Agents can tune the demonstration pointer’s path and effects, pace typing and clicks, and check what changed in a window. They can also request JPEG screenshots and record across sessions in the same turn.

### Fixed

- Hull and teammates can find assignments they sent in earlier turns and link corrections to them. The sender can see whether the correction was linked or queued as separate work.
- Updated the JavaScript engine used by Code Mode to fix memory safety issues.

## v0.1.1-beta.45 (2026-12-22) — Hands Free

### Improved

- Hull now handles Mac apps and browser tabs with tools built into the app. Agents can read text in screenshots and record demonstrations without downloading extra software.
- Browser work can run in a separate Chromium profile. Stop ends the current turn’s browser and desktop actions while other seats keep working.

## v0.1.1-beta.44 (2026-12-22) — Right on Cue

### Improved

- Teammates can correct a running assignment without requesting another reply. The seat reads the correction at its next model call, after the current response or tools finish.
- Agents get guidance to group predictable steps in a desktop demo and use direct sources for API, file and data tasks.
- Seat headers leave more room for the title and pull request. Check cache details in the context ring and usage in Project Home.

### Fixed

- On macOS, agents can show a separate pointer during a desktop demonstration while you keep control of your mouse. Stop ends the remaining clicks for that turn.
- Stopping a seat with a follow-up waiting on its current task no longer leaves the seat marked as running.
- A separate assignment now says “Queued” while the seat is busy. “Next model call” is reserved for messages that can join the current turn.

## v0.1.1-beta.43 (2026-12-22) — Room Check

### New

- A green dot on a collapsed project folder tells you someone is working. It stays until the last teammate stops.

### Improved

- Hover over the context ring to see the model, tokens used and left, and when Hull will summarize the conversation. The cache hit rate has its own row.
- The Hull symbol moves differently while an agent is thinking, working or compacting. Live reasoning no longer repeats the Thinking label.

### Fixed

- The context ring keeps the latest valid reading between tool calls and when you revisit a busy seat. Switching models or compacting clears the old count.
- When a provider reports a smaller reply limit for your account, Hull now respects it when budgeting the response.

## v0.1.1-beta.42 (2026-12-22) — Staying Power

### New

- Choose when Hull summarizes long conversations in Settings → Providers. The default is 90% of the selected model’s context window, with room for its reply.

### Improved

- Hull uses the maximum window your signed-in OpenAI account reports. Long conversations can continue past the old 256k cutoff, and summaries leave out private reasoning and display details.
- When building a team, agents can refresh a provider’s model list and check image support and output limits. New seats use your reasoning defaults unless you specify an effort.
- The Mac menu bar now shows the new Hull symbol.

### Fixed

- Runs stay on the model and account you chose, even after a rate limit, outage or interrupted response.
- Newer Claude models use their listed output allowance instead of cutting off at 4,096 tokens.
- Enabling a model no longer copies the reasoning effort from another model.

## v0.1.1-beta.41 (2026-12-22) — Fresh Coat

### Improved

- Hull has a new icon and logo across the app, website and guide.
- Agents can search large skill collections on demand, leaving more room for your conversation.

### Fixed

- Open a message recipient directly from chat, even on older messages that didn’t need a reply. Back takes you to the sender.
- Each image in a series of tool results opens in the image viewer. The repeated “Saved image” label is gone.
- The composer keeps its neutral background when you switch to another app.

## v0.1.1-beta.40 (2026-12-22) — Second Wind

### Improved

- Links open in your browser, including local HTML pages from chat, Delivered and the file tree.
- Large conversations keep more recent work in context before Hull summarizes older messages.
- When a response stream drops, Hull can retry the response without repeating completed tool calls.
- Agents can update a step or add one to a work plan without rewriting the rest.
- Response failures now distinguish a dropped connection, a malformed event and an unfinished or invalid tool call.

### Fixed

- Code Mode can read large window lists and other tool results in pages without loading everything into JavaScript.
- Hull now tries compacting the conversation once when a provider rejects a request because it exceeds the context limit.
- Ended tasks no longer count as pending when nothing can continue them. After an interruption, send a new message to continue.

## v0.1.1-beta.39 (2026-12-21) — Full Story

### Fixed

- Compaction failures and other composer errors without a transcript entry now show the complete error message.

## v0.1.1-beta.38 (2026-12-20) — Clear Wait

### Fixed

- Provider timeouts now say the request timed out, including when compacting a conversation.

## v0.1.1-beta.37 (2026-12-20) — Clear Memory

### Fixed

- `/compact` on a conversation that still fits in recent context now says there is nothing to compact yet, instead of writing a summary that calls recent work missing.

## v0.1.1-beta.36 (2026-12-20) — Room to Think

### Improved

- Long conversations compact older context sooner while keeping the transcript available.
- Hull shows when a conversation is being compacted, and `/compact` now works in Hull chat.
- The context usage popup makes used and remaining space easier to scan.
- Agents load only the skill references they need, and a skill loaded twice in one conversation is sent to the model once.

### Fixed

- The context meter keeps trustworthy readings when a provider omits optional cache details.
- Tile resize handles work on the first drag without changing the selected conversation.

## v0.1.1-beta.35 (2026-12-20) — Safe Returns

### Fixed

- Background command results finishing as Hull closes are kept for the seat instead of being lost during shutdown.

## v0.1.1-beta.34 (2026-12-20) — Clear Direction

### Fixed

- When an instruction file is too large, the send failure notice names the file and says to shorten it, instead of a cut-off path.

## v0.1.1-beta.33 (2026-12-20) — Clear Limits

### Fixed

- Oversized instruction files and instruction sets that exceed ChatGPT sign-in's limit now report which files to shorten, instead of a misleading file or provider error. The message shows as soon as the send fails.
- Large instruction sets in non-Latin scripts no longer fail on ChatGPT sign-in with "The provider returned an unexpected response."

## v0.1.1-beta.32 (2026-12-20)

### Fixed

- Hull now shows a warning in the conversation when instructions are cut short, naming the file's full path.

## v0.1.1-beta.31 (2026-12-20) — Steady Signals

### Improved

- Long streaming replies with images do less repeated work, keeping the conversation responsive.
- Team and seat lookups do less work as projects grow.
- Settings lets you remove an old search key from the Keychain when you no longer need it.

### Fixed

- The first quit shortcut shows the confirmation reliably.
- Screen capture permission is requested when you enable or test computer use, and appearance changes follow macOS settings without repeated checks.
- Project file saves protect existing files if a save is interrupted or the target changes.

## v0.1.1-beta.30 (2026-12-20) — Open Pages

### Improved

- Browse large text files a page at a time, including links to specific lines.
- Settings loads only the page you open and lists every built-in tool by name.
- Hull keeps drafts and work dismissals separate from general preferences, and responds to work and power changes without repeated background checks.
- Provider fallbacks and MCP connections do less work before an answer begins.

### Fixed

- File references preserve valid names, and image previews follow the images actually present in a conversation.
- Learned preferences remain available between updates, and Inbox corrections can be retried without retyping.
- Provider interruptions do not replay visible output, a failed MCP server no longer blocks unrelated servers, and older MCP servers that need the legacy connection reconnect.
- Settings reports unreadable preferences without overwriting them, and Edit JSON opens the MCP configuration directly.

## v0.1.1-beta.29 (2026-12-19) — Clear Returns

### Improved

- Open files attached to Delivered results in the same viewer used throughout Hull, including images and PDFs.
- Agents can create routines for their own work or delegate them, and requested routine results appear in Delivered.
- Finished missions can be removed, and removing a pod keeps its seats in the team.

### Fixed

- Messages sent to a busy seat stay with the right task, and requested results remain visible when work is delegated.
- Quitting Hull interrupts active work with a clear confirmation. Updates wait for active work to finish.
- Hull restores the selected project without opening unrelated projects, and can start even when the login shell is unavailable.
- Pending messages recover independently across projects, and stopped wake-ups no longer appear as pending work.
- Finished background commands keep their results while their seat is busy, including through a restart.

## v0.1.1-beta.28 (2026-12-19) — Clearer Work

### New

- Ask an open Inbox question when the agent needs a fact rather than a choice. Recurring reports can be marked for Delivered when creating or editing a routine.

### Improved

- Agents can update individual plan steps, keep blocked or parallel work accurate, and continue the right plan without bringing old steps into a new task.
- Agents can delegate to standing seats, follow a named request without setting up a separate slice, and inspect a task’s latest attempt alongside its saved outcome.
- Skill discovery keeps working when a source is unavailable. GitHub skill installs need less repeated information and show the complete destination before writing.
- Background shell commands return their result to the work that started them, without a message from the seat to itself.

### Fixed

- File previews and web fetches give clearer next steps when their contents cannot be read.
- Delivered keeps requested results and accepted history while leaving internal or unsolicited work in history.
- Tools found in a project follow the same precedence when listed and called.

## v0.1.1-beta.27 (2026-12-19) — Clearer Handoffs

### Improved

- Seats can keep working until they finish, need an answer, are stopped or encounter an error. Previously configured turn limits no longer cut their work short.
- Teammates can send progress and one-way instructions without creating extra reply work. Urgent updates can interrupt the current task.

### Fixed

- Progress updates stay visible without starting an extra turn, and final results arrive separately. Ordinary final answers appear in Delivered without a separate completion step.
- A run reports the same outcome in its conversation and to its caller when saving the result fails.

## v0.1.1-beta.26 (2026-12-19) — More Room

### Improved

- Starting a fresh task no longer loads the seat’s old conversation.

### Fixed

- Hull counts the request it actually sends when deciding whether to compact context, and can recover from separate context-limit errors in a long turn.
- A PreToolUse or UserPromptSubmit hook that blocks with exit 2 shows as a block instead of a hook failure. Its reason is included when it passes Hull’s sensitive-text filter.
- A reply that hits the output limit right after a skill loads automatically now finishes instead of failing.

## v0.1.1-beta.25 (2026-12-18) — Clear Signals

### Improved

- Opening a project lead no longer waits for the rest of Project Home. Hook settings are reused between actions and changes take effect before the next action.
- The context meter keeps its latest reading during a response and shows a detailed breakdown on hover or keyboard focus.

### Fixed

- Switching seats shows the selected conversation immediately, without briefly covering it with the previous seat’s chat.
- Failed, stopped and interrupted runs keep one clear status in conversation history, including after restarting Hull.
- Long Delivered previews display link labels and table text without Markdown syntax. Revisions keep the mission and slice of the original result.
- When data was saved by a newer Hull, startup explains that Hull needs an update instead of offering a retry.

## v0.1.1-beta.24 (2026-12-18) — Staying Put

### Improved

- Scheduled routines can start while Hull updates its understanding of your preferences. Preference updates keep room for new observations without discarding your corrections.
- Hook matchers accept a trailing wildcard, and `*` matches every event. Settings › Hooks lists matchers Hull can't use.

### Fixed

- Separate results in the same slice stay visible, while revisions of a result appear together.
- File links and images in messages keep the folder they came from when a seat changes its working directory, including links in messages you and teammates send.
- Returning from Settings restores the seat you were viewing, even if the team changed while Settings was open.
- Seats use their own model settings for CLI work and messages. Project instructions and seat briefs resolve from their intended folders without being repeated.
- Interrupted provider streams report a connection failure, and a long server-requested retry wait switches to your fallback model, or stops with an explanation when there isn't one.

## v0.1.1-beta.23 (2026-12-18) — Second Wind

### Improved

- If a connection drops before a reply starts, Hull shows when it will retry. You can stop the run or send a correction while it waits. An outage no longer sends Hull through every model on the same connection.
- Hull can pick up a teammate’s answer while other seats are still working. A seat can also interrupt outdated work with an update that needs no reply.
- Asking for a skill leaves the seat’s full allowance of tool rounds available for the task.
- Long runs with frequent tool calls and Work Plan edits do less work to refresh the project view.

### Fixed

- Switching seats closes the file viewer and Work Plan. Returning to a seat keeps its draft and plan intact.
- Relative file links use the seat’s working folder. Hull flags ambiguous project links and can show saved images from tool results.
- Failed responses keep their explanation when you switch chats or reopen Hull. Connection failures and invalid responses have separate messages.
- When Hull switches models, it uses the new model’s settings and recalculates how much conversation fits.

## v0.1.1-beta.22 (2026-12-18) — The Latest Edition

### Fixed

- Follow-ups on a slice now update one Delivered card under the slice name. Mission and slice summaries use that name too.

## v0.1.1-beta.21 (2026-12-18) — Special Delivery

### Improved

- Delivered can show a report and the parts you requested separately, while the team's internal checks stay in chat.
- Hull releases now have names alongside their version numbers on GitHub and the changelog page.

### Fixed

- Mission and slice rows keep showing the finished result when you page through Delivered. Dismissing a result also updates its row.
- Claude checks the combined size of images and files before sending. If older attachments no longer fit, Hull leaves them out of the request and keeps the originals in chat.

## v0.1.1-beta.20 (2026-12-18)

### New

- Open a mission or slice to see its results and answer its questions. Back returns you to the work you were looking at.
- Attach PDFs and data files up to 32 MiB. Hull keeps a local copy of large files so seats can read the parts they need.
- Code Mode can compare several images in order, inspect one tool’s arguments and retrieve more output from a completed script without repeating its actions.

### Improved

- Delivered puts results and files first and filters out internal team handoffs. Missions stay within reach when several results arrive.
- Find installed skills by describing the task in the composer, command palette or Settings. Search also handles reordered words and small typos.
- The CLI can page through projects and seats, and MCP clients can continue through long project lists.

### Fixed

- A seat working on a mission or slice can ask you a question again. The question waits on that mission and slice until you answer.
- Failed attachment-only messages can be recovered without losing a newer draft. Switching to a text-only model leaves earlier images saved for later.
- Inbox alerts and the badge now refresh together after missed changes. Permanently deleting a project clears its saved drafts and project-specific environment credentials.
- MCP connection tests use the active session. A stalled reconnect leaves local tools available, and you can retry after fixing the configuration or reconnecting to download computer vision support.
- An idle browser connection no longer blocks sign-in. When instructions alone exceed a model’s input limit, Hull names the files involved.
- Website and guide downloads skip releases missing the Mac archive or its checksum.

## v0.1.1-beta.19 (2026-12-18)

### Improved

- Seats can search text files larger than 1 MiB and list more than 500 files in the same folder.
- A Code Mode script can read a file and use what it found to edit or patch the file in the same script.

### Fixed

- The menu bar counts a seat as working while its background command runs. When a command finishes while the seat is busy, its output stays available for an hour after Hull queues the result.
- Running a one-time routine early keeps its scheduled date visible. Hull also shows when a missed run has expired.
- Run now stays disabled for a pending request when you switch projects or reopen Hull. You can use it again once the run ends.
- Check for Updates refreshes an offer you already have. After a failed download, Try again checks for the latest version.
- Hull waits for your latest drafts to save before quitting or restarting for an update.

## v0.1.1-beta.18 (2026-12-17)

### Improved

- Seats search further back in chat before asking for another page of results.
- File searches accept text such as `/api/users` and explain which argument to correct when a search fails.
- Code Mode keeps text a script shared before it failed and reports how many calls it refused after the 32-call limit.

### Fixed

- Stop seat and Stop team also stop background commands. Updates and Keep awake now account for commands that outlive a turn. Hull retries a failed completion message without running the command again; if it still fails, the seat shows as failed and its next turn tries again.
- An interrupted routine shows as interrupted and can run again at its next scheduled time.
- Search results outside a seat’s working folder open the matching file, even when another checkout contains a file with the same name.
- Hull keeps worktrees with ignored files and asks you to finish or stop background commands before removing a seat.
- Slash commands leave email addresses alone. Use `@"release notes.md"` to include a file with spaces in its name.

## v0.1.1-beta.17 (2026-12-17)

### Improved

- Dictate for as long as you like. There is no 60-second limit or countdown, and a several-minute recording comes back in full a few seconds after you stop.
- Attach images up to 32 MB, so a full-resolution screenshot goes through. Each model still gets a copy sized to what it accepts.
- Long chats keep more after they are summarized: the summary grows with the model's context window instead of stopping at 4,000 tokens.
- Project instructions are no longer cut at 32 KB. AGENTS.md, CLAUDE.md and Hull instructions load in full up to 1 MB.
- An image a seat shows in its reply looks like one you sent, with the same border, and you can Tab to it and open it with Return or Space.

### Fixed

- Provider routes save only the settings you chose. Hull removes copied default timeouts and the old 8,192-token output cap from your saved routes, which could stop Claude seats partway through a long reply.

## v0.1.1-beta.16 (2026-12-17)

### New

- Images show in chat. A picture you send, or a local image a seat shows in its reply, appears in the message; click it to see it full size, and press Escape or click outside to go back to the same place.
- Ask Hull chat or a project's lead to rename a project. The folder on your Mac keeps its name.

### Fixed

- Long chats on ChatGPT sign-in models are summarized before they pass the account's limit, instead of failing with "Your input exceeds the context window".
- Claude seats signed in with a subscription no longer stop at 8,192 tokens partway through a long reply.
- A file link to something outside the seat's folder says where Hull looked, and seats now write such files as full paths so their links open. Seats can also read and edit files given as `~/` paths.
- Asking for a task's result before any seat has started it says so plainly, instead of that the result could not be read.
- Chats with long hidden stretches stay within their memory budget.

## v0.1.1-beta.15 (2026-12-17)

### Improved

- Long chats load their newest messages as you read to the end, without a Load next page bar.

### Fixed

- Hull's memory no longer climbs while many seats are busy. With 14 seats working in tiled chats it now stays around 250 MB instead of growing past 3 GB, and Hull goes quiet between turns.

## v0.1.1-beta.14 (2026-12-16)

### New

- Right-click a file in Project files, or the file you have open, to open it, open it with another app, duplicate it, move it to the Trash, show it in Finder or copy its path. Folders have the actions that fit them.
- A seat can start its next task without its old conversation. Seats can ask for this themselves, and Hull chat or the lead can ask for any seat. It waits until current work is finished, keeps the seat's instructions, and the chat shows who asked and why. Earlier messages stay visible and searchable.
- Seats and Hull chat can look at a PNG or JPEG on your Mac directly, without a screen capture.
- A seat can withdraw a question it no longer needs answered, so it leaves your Inbox with the reason.

### Improved

- Hull uses about 650 MB less memory once you have not dictated for three minutes. The next dictation loads the model again.
- Tiled chats use much less of your Mac while a seat is working.
- Long chats on OpenAI models are summarized as they near the model's limit. The summary keeps the task and what was already found, so the seat carries on instead of starting over.
- A seat whose model is missing now says Model unavailable. Its waiting messages start as soon as you choose a model, without a restart.
- A seat that finishes without answering is usually asked once for its answer before its work is marked as failed.
- Seats can tell each other something without the thank-you starting another turn.
- When a team is being set up, Hull points out every seat that has no lasting instructions, including the lead.
- Last active shows a seat's latest progress, not when its current turn started.
- Questions and Project home previews show plain text without Markdown marks, and previews end with an ellipsis when cut. Set aside sits next to Answer.

### Fixed

- A long chat with many tool calls no longer reloads forever and hides its newest messages.
- A tool that never returns no longer blocks a seat. The seat is told it timed out and then gets its waiting messages.
- Very large images no longer stop Claude or OpenAI models from replying.
- When the connection drops in the middle of a reply, Hull says so instead of reporting an unexpected response.
- `hull status`, `hull seats` and other commands that only read no longer create a project. Commands now use the project that contains the folder you run them in.

## v0.1.1-beta.13 (2026-12-16)

### Improved

- A message now reaches a seat that is in the middle of a long command. The command keeps running in the background and the seat gets its result when it finishes.
- Seats run builds, test suites and other long commands in the background from the start, so they stay free to read messages.
- When a seat answers several requests from the same sender in one turn, the sender gets one reply that names them all.
- Edits no longer fail because a seat gave the wrong position for text that appears only once in the file. When an edit does fail, the seat is told whether the text was missing or appeared more than once.

### Fixed

- Finished and stopped work no longer stays in a project's list of open work. Work left over from earlier versions is cleared when you update. Anything still waiting for an answer stays.
- Work that runs a long command in the background now reports back with the command's result, not an interim answer. Its entry under Delivered is named after the work you asked for.
- An answer to a question asked by a scheduled routine now reaches the seat, including answers given before this update that never arrived.
- The Inbox shows one confirmation that names who your answer went to, instead of two overlapping ones.
- A seat that was interrupted when Hull closed no longer shows the time Hull was closed as time spent working.

## v0.1.1-beta.12 (2026-12-16)

### Fixed

- Messages no longer sit in Queued until a busy seat finishes its whole turn. Your messages, requests from Hull and teammates, and results coming back all reach the seat at its next model call, after the current tool finishes. Hull chat works the same way.
- A message you steer just as a turn ends now joins the next turn instead of waiting behind it.
- Follow-ups and scheduled requests you send to a busy seat steer by default too.
- When several requests share one turn, everyone who sent one still gets an answer.
- The microphone button's tooltip sits above the button like the others, instead of covering the buttons beside it.

## v0.1.1-beta.11 (2026-12-16)

### New

- See the GitHub pull request for a seat's branch in its header, with its status and any failing checks. Click it to open it on GitHub.
- Press **Changes** in Project files to see every uncommitted change in one list, then step through the diffs. A clean checkout says so.
- Leads can give a seat lasting instructions, read them back and change them later. Creating a seat says when it has none.

### Improved

- Thinking and tool calls between messages share one line that says what is happening now. Open it to see every step.
- The context meter is always visible in the composer, even before the first reply, and now works for every seat.
- In tiled chats, each tile shows the messages waiting for its own seat.
- Messages between seats show the sender's project and pod.
- Seat icons use richer colours that are easier to tell apart.
- When a tool call is rejected, seats are told what to correct.
- Apple now notarizes every release, so macOS can check the download before you open it.

### Fixed

- A seat no longer gets stuck when a command finishes but leaves a process running behind it.
- A message stops showing as Queued once a busy seat has picked it up.
- A seat that has nothing to add to a teammate's result no longer shows a failed run.
- A team tile shows every finished reply, even when the message was sent from the command line.

## v0.1.0-beta.10 (2026-12-15)

### Improved

- Hull now signs the Mac app, command-line tool and computer-use helper with Developer ID.
- Teammates can look up how to send an urgent update and how to use project secrets without revealing their values.

### Fixed

- A reply to delegated work now reaches the original requester even when the lead is answering another question.
- If a file from an earlier message goes missing, you can keep chatting. Hull still asks you to reattach a missing file when you send it.

## v0.1.0-beta.9 (2026-12-15)

### Fixed

- Open **Secrets** in the project menu to save API keys and other named values in your Mac’s Keychain. Every seat in that project can use them as environment variables in new shell commands. You can replace or remove them without pasting values in chat or creating a `.env` file.
- Web search uses **Settings → Tools**. A project Exa key saved in beta.8 stays private and unused until you remove it from Secrets.
- Tile dividers now extend along the full edge beside an empty space.

## v0.1.0-beta.8 (2026-12-15)

### New

- Press ⌘⇧H for Hull chat, ⌘1–9 for a project or ⌥⌘1–9 for a seat in the current project. Use ⌘K to find them by name.
- Edit shared instructions from the project menu. Seats pick them up on their next turn.
- Save an Exa search key in your Mac’s Keychain for a single project. Teammates can use it without seeing its value.
- Clear one delivered result or the whole list without accepting the work. Undo a clear or restore earlier results later.

### Improved

- Scan short previews of delivered work and expand a result for its full report and links.
- Set aside optional Inbox questions and bring them back when you’re ready. Long questions use smaller text and leave more room for answers.
- Teammates have clearer guidance on when to wait for a command to finish, how to handle tool errors and when a reply ends an exchange.

### Fixed

- Underway stops counting old assignments as queued after their messages have been picked up.
- Updating one tiled chat does less work in neighbouring panes.
- Press ⌘\ to toggle the sidebar.

## v0.1.0-beta.7 (2026-12-15)

### New

- Teammates can explicitly interrupt a seat for a time-critical change. Hull saves the urgent message first, stops the current turn and handles the urgent message next. Your queued messages keep their order.

### Improved

- Send and Return now **steer** by default. A busy seat reads your message at its next model call, after the current response or group of tools finishes. To queue a separate turn by default, turn off **Steer messages to busy seats** in **Settings → Input**. Press **⌘Return** to switch just for one message.

### Fixed

- Project teammates’ updates could sit in the queue while a seat kept working on outdated instructions. They now reach the next model call even when you’ve chosen Queue for your own messages.

## v0.1.0-beta.6 (2026-12-14)

### New

- Choose the bent arrow (**Steer**) on a queued message to send a correction to a busy seat at its next model call. Leave it queued to start a separate turn.

### Improved

- Tool activity stays grouped when the agent thinks between calls. Expand the group to read the steps in order. Failures stay visible.
- Queued messages and seat reports use a chevron to expand long previews. Use the undo arrow to take a queued message back for editing.
- Incoming seat reports expand and collapse in place. The animation follows your Reduce Motion setting.

### Fixed

- Switching seats in tiled chats keeps your place in each conversation.

## v0.1.0-beta.5 (2026-12-14)

### Improved

- Hull releases oversized graphics buffers when you switch from a busy view to a simpler one.

## v0.1.0-beta.4 (2026-12-14)

### Improved

- Hull waits until you use a language in chat or a file preview to load its syntax highlighting and editing rules.

## v0.1.0-beta.3 (2026-12-14)

### Improved

- MCP tools have up to five minutes to reply. If time runs out, Hull says which deadline expired and warns that the tool may already have acted.
- Project files keeps room for File and Changes beside the tree. When chat no longer fits, the viewer takes the full pane until you close it or make more room.

### Fixed

- Switching chats just after queuing a message could leave a second copy in the draft. Take back now restores it once, above any newer text.
- Toasts keep their background wherever the native glass leaves the message uncovered.

## v0.1.0-beta.2 (2026-12-14)

### New

- Project files marks added, modified, deleted and untracked files. Open Changes to see what differs from the last Git commit, including staged and unstaged edits.

### Improved

- Messages from other seats now show the sender and a short preview. Expand a message to read the full handoff or copy it.
- When you sign in with ChatGPT, newly discovered OpenAI models appear under More models. Choose one to open its checkbox in Settings without changing your current model.

### Fixed

- The Dictate and Stop buttons in custom Inbox answers now sit the same distance from the bottom and right edges.

## v0.1.0-beta.1 (2026-12-14)

### Improved

- Hull’s first beta keeps your projects, seats and conversations when you update from alpha.47 or later. Hull saves older databases separately and starts fresh.
- If a newer version of Hull saved your data, this beta leaves it untouched and asks you to update.

## v0.1.0-alpha.61 (2026-12-14)

### Improved

- The Mac app used about 3 MiB less memory at idle in our tests. The signed development builds of the app and command-line tool are about 15 MB and 9 MB smaller, respectively.

## v0.1.0-alpha.60 (2026-12-14)

### Improved

- Hull reuses a project lookup when assigning work, even if you add instructions along the way.
- The Mac app is about 1.7 MB smaller and the command-line tool is about 1.6 MB smaller.

### Fixed

- After Hull receives several teammates’ replies together, a reply no longer lingers above the composer as Queued.

## v0.1.0-alpha.59 (2026-12-14)

### Improved

- The Mac app is about 4 MB smaller and the command-line tool is about 12 MB smaller. The app used about 0.7 MiB less memory at idle in paired tests.

## v0.1.0-alpha.58 (2026-12-14)

### Improved

- The Mac app is about 2.7 MB smaller and used about 2 MiB less memory at idle in our tests.

### Fixed

- When you revise a report while teammates are working, Hull waits for their replies together instead of checking each teammate’s progress.

## v0.1.0-alpha.57 (2026-12-14)

### Improved

- The Mac app is about 2.9 MB smaller.
- When a teammate asks for too many search results or directory levels, Hull names the setting and gives the allowed range so they can retry.

### Fixed

- When you revise a report while teammates are working, Hull keeps the requested format and uses their results for new calculations without asking them to read the files again.

## v0.1.0-alpha.56 (2026-12-14)

### Improved

- When you give a teammate an exact file path, Hull asks them to read it directly and save searches for missing or ambiguous paths.
- Hull reserves 240 KiB less memory for queued events at startup.

## v0.1.0-alpha.55 (2026-12-14)

### Improved

- Hull reserves less extra memory when a window needs a little more room to draw.

### Fixed

- When you revise a report while teammates are working, Hull can include their replies in the revised answer without repeating the report in a separate message.

## v0.1.0-alpha.54 (2026-12-14)

### Improved

- Hull reserves less memory for drawing small windows and handling events. It releases spare drawing buffers after a large view gives way to a smaller one.

### Fixed

- The Work Plan button shows its checklist icon again.
- If more Work Plan steps fail to load, Retry now requests the page again without closing the plan. Dismiss hides the notice and leaves your steps visible.

## v0.1.0-alpha.53 (2026-12-14)

### Improved

- When teammates reply together, Hull now has clearer guidance to use their answers directly and look up only missing or conflicting results.

### Fixed

- If a message contains a malformed project, seat or task ID, Hull now tells the sender which ID to correct. A message for a project lead no longer prompts for an unnecessary recipient.

## v0.1.0-alpha.52 (2026-12-14)

### Improved

- When several teammates reply together, Hull now sees each answer alongside its assignment. This helps it keep results tied to the right files.
- When you add a teammate mid-task, Hull has clearer guidance to keep reply instructions with the person you named and start separate file lookups at the path you supplied.

## v0.1.0-alpha.51 (2026-12-14)

### Improved

- Hull has clearer guidance for passing your requested progress updates and final replies to teammates.
- Hull has clearer instructions for combining teammates’ replies with its own findings when you add work mid-conversation.

### Fixed

- If Hull sends a message to a lead using an unknown project ID, it now gets instructions to check the ID instead of a warning that the lead is unavailable.

## v0.1.0-alpha.50 (2026-12-14)

### New

- Ask Hull which Git worktrees a project kept after removing seats. Hull shows their paths, which seats still use a checkout and what Git can tell about uncommitted files or unique commits.

### Improved

- Hull receives a team’s grouped replies together and checks them against your original request and follow-ups. File lookup errors now name the file even when reading a range of bytes.
- When a seat ID doesn’t belong to the selected project, Hull can look up the correct seat before sending the assignment.

### Fixed

- A seat’s progress updates to Hull now arrive with its final reply, avoiding a separate confirmation for each update. Questions can still reach Hull immediately.
- Web search keeps OpenAI links that have no accompanying text without presenting the citation itself as a summary.

## v0.1.0-alpha.49 (2026-12-14)

### Improved

- When you ask about files in a named project, Hull looks up the project first.
- Seats choosing a model can see which models already have a configured route and which appear only in the provider’s catalog.
- Web search marks links that came back without an excerpt so agents know when to fetch the page for evidence.
- Hull uses smaller graphics buffers for text and icons.

### Fixed

- A routine or assignment can finish successfully when a seat has delivered its final answer and the model’s next response is empty.
- Hull labels progress updates separately from final replies and can contact a project’s designated lead without guessing the seat name.
- When agents list or test MCP servers, they can see that a call needs sign-in even when the server still lists its tools.

## v0.1.0-alpha.48 (2026-12-13)

### New

- Ask a seat to run a one-off routine in a few minutes, for itself or a teammate. Hull counts the delay from the time it saves the schedule.

### Improved

- Your messages sit on the right in Hull chat, seat chats and tiles. Short messages fit their text and longer ones wrap. Team messages stay on the left.
- When a follow-up adds another seat to a handoff, Hull can link the new assignment to the outstanding work and collect both answers together.
- File lookups now distinguish missing files from access errors. If a file has shrunk since the last read, the file tool gives its current size and a byte offset to retry.

### Fixed

- Closing an image preview or switching files releases the decoded image once the last preview finishes displaying it.
- Queued replies keep the sender’s name and show when that seat has been removed, even if another seat takes the same name.
- Hull chat opens file links that start with the project’s name, even when the folder has a different name.
- The sidebar waits for a project’s roster to load before saying it has no seats.
- Open tool details and Thinking rows stay expanded when you scroll back or return to a chat.

## v0.1.0-alpha.47 (2026-12-13)

### New

- Ask a project lead to schedule a routine for a teammate by name and check whether it ran. The confirmation includes the saved target and next run time.
- Retire finished slices and missions from active lists while keeping their work history and decisions.

### Improved

- A busy seat can use replies to its assignments before answering. Your own queued messages stay separate and can still be taken back.
- Mixed tool groups show how many calls succeeded and failed. Failed edits identify the file, and rejected tool inputs point to the field that needs correcting.
- Hull keeps simple handoffs out of the work plan. The current step shows where the plan left off, even when the seat is idle.

### Fixed

- Live chat follows new transcript pages and keeps successive replies separate as they stream.
- Inbox continuations retain the selected answer and distinguish a manual response from an Away decision.
- File tools show when a read covers only part of a file. Hull has clearer instructions to preserve earlier report entries, verify saved changes and distinguish retries from the original results.

## v0.1.0-alpha.46 (2026-12-13)

### Improved

- Hull uses less memory with an idle window. In our one-seat test, median resident memory fell from 116.3 to 114.5 MiB.

## v0.1.0-alpha.42 (2026-12-13)

### Improved

- Hull can wait for several teammates in one handoff and answer once they’ve all replied. You can keep chatting while they work.
- Project leads receive a shorter brief, and Hull checks skill settings while connected tools start up.
- When an MCP server lists tools but a call fails, Hull now reports the failed call separately. The warning clears after a successful call.

### Fixed

- New project seats can read files and schedule routines on their first assignment, even if you haven’t opened the project.
- When Hull reads a teammate’s complete result and sends it to you verbatim, it no longer spends another turn repeating that result. Unseen replies still arrive.

## v0.1.0-alpha.41 (2026-12-13)

### Improved

- Clicking a row on Project Home (a question, "more in Inbox" or a mission) now selects it and opens it the same way the keyboard does, so selection and focus stay in step.

## v0.1.0-alpha.40 (2026-12-13)

### New

- Hull chat can read exactly what a seat did in one run: its messages, tool calls, failures and retries, page by page, so a report can be checked against what really happened.
- Exported team files now note which model and effort each seat's route resolved to.
- The optional seat model list puts models you can already run first and shows each one's default effort and context size.

### Improved

- Adjacent team tiles are separated by faint 1 px lines in light and dark.
- A seat's finished answer is delivered once, without reading back everything it did, and a plain answer to a direct request takes one model turn.
- A saved plan that cannot be read no longer stops an unrelated run, and a plain reply no longer rereads the plan every round.
- Code mode explains how to check whether a tool call succeeded, and says so when a script finishes after calls that failed.
- Clearer errors when Hull chat lists seats or work with a missing or invalid project, limit or cursor, and when a file edit offset is wrong inside a page you read.
- Hull chat gets accurate guidance on assigning work, scheduling routines and cleaning up what it creates.
- Lead replies state what was observed, untested, changed or blocked.

### Fixed

- Returning to a chat no longer replays the composer's glide; it is already at the bottom.
- A request that happens to begin with "Reply to your message" is no longer ignored.
- Connected HTTP tool servers whose session ended now reconnect on the next call instead of failing every call until restart.
- Code mode no longer reports tools that are not available as present, and browser tools that need a process id no longer look optional.

## v0.1.0-alpha.39 (2026-12-12)

### New

- Tile view glides: the chat you selected moves into its tile as the other chats fade in, and back out again when you leave, keeping your place in the conversation.
- The open file preview now refreshes by itself when a seat or another app saves the file. If a refresh fails, the last version stays visible with a Retry button.
- Settings now checks a provider as soon as you sign in and shows Connected only when it works, or tells you to sign in again or retry.

### Improved

- Widening or narrowing tiles with ⌘-scroll or ⌥⇧← / ⌥⇧→ eases smoothly instead of jumping.
- The terminal tab strip lines up its labels and buttons and marks the selected tab with an underline on the header rule.
- Project Home keeps your selected row and keyboard focus while missions update or a section retries.
- The README and website show fresh product shots, including a narrow layout for phones, with no missing controls in dark mode.

### Fixed

- Closing the last terminal tab with ⌘W no longer quits Hull.
- The transcript no longer shifts the line you are reading when a reply finishes streaming.

## v0.1.0-alpha.38 (2026-12-12)

### Improved

- The Briefing entry in the sidebar now also scales up gently as it appears, with Reduce Motion keeping it at full size.

## v0.1.0-alpha.37 (2026-12-12)

### Improved

- If seat instructions fail to load, you can retry without closing the dialog.
- When a Stop hook asks for a revision, the agent now receives its draft followed by the feedback. Only the revised answer appears in chat.
- If a code mode script times out or its worker stops, you can see which tool calls finished and which have an unknown outcome.
- Long tool-heavy runs reuse already loaded screenshots and avoid copying large tool results for post-tool hooks.

### Fixed

- An unattended run that reaches its turn limit now saves its closing summary in the transcript.

## v0.1.0-alpha.36 (2026-12-12)

### New

- Select terminal output with the mouse, across wrapped lines and scrollback, and copy it with Command-C. Control-C still interrupts the running process.
- The slash command list now shows which definition wins when a project command, user command or skill share a name, the same hint the command palette gives.

### Improved

- The selected terminal tab is marked with an underline instead of a filled pill.
- Terminal output redraws without copying the whole screen each time, which keeps fast output light.
- Project search shows the text around a match in a long line, with an ellipsis where the line was shortened, so matches in minified files and JSON are readable.
- When attaching several files, each one that fails is named with the reason, and the rest are still attached, in chat and in Quick Entry.
- Seat activity details use your local time and time zone.

### Fixed

- The MCP settings Copy button no longer keeps saying Copied after you switch the server.
- File and server names with hidden direction or control marks are cleaned the same way everywhere.

## v0.1.0-alpha.35 (2026-12-12)

### New

- The sidebar divider takes keyboard focus like the other pane dividers. Tab to it, resize with Left and Right, and double-click to reset the width.

### Improved

- The file tree scrolls smoothly through folders with thousands of files, and closing a folder and opening it again shows files an agent added or removed meanwhile. A slow folder no longer blocks the others.
- Quick Entry lists every active project, not only the first 500.
- The menu bar shows a renamed project right away and tells you when Keep Mac awake could not be saved.
- Settings uses the same sidebar material as the main sidebar in light and dark, with a solid surface in the compact overlay.
- The Inbox, file tree and work plan loading states match, and the Inbox no longer wakes the app on a timer once it has loaded.

### Fixed

- Starting Hull no longer rebuilds the Inbox or the Hull chat while the window repaints.

## v0.1.0-alpha.34 (2026-12-12)

### New

- Agents can remove a pod, mission or slice they created once nothing uses it. Hull explains what still refers to one that cannot go yet.
- A lead can look at a seat's recent runs without a search term, with the model used, who sent the task, tool outcomes and whether a run was a retry.
- Delegated work can name its existing mission or slice, so it shows up under the right mission.

### Improved

- Seat lists show the model and effort each seat actually uses, and the full model choices come only when requested.
- Slash commands and named skills now work when you attach files, in Hull chat and in projects. A built-in command sent with a file is refused before it is sent.
- Agents can page through every installed skill instead of seeing only the first 50.
- File tool errors say exactly what to fix: which patch marker is missing, what null and a 64-character hash mean in write_file, and how delete works.
- Plain messages skip the skill lookup, so they reach the model sooner.

### Fixed

- A message with only a file now runs your prompt hook once for that submission, never an earlier prompt, and a veto stops it.
- Saved messages to one seat are delivered one at a time, oldest first.

## v0.1.0-alpha.33 (2026-12-12)

### New

- Hold Command and scroll over the tiled chats to widen or narrow every column together. The three grips on each tile still resize that tile, and the extra column divider is gone.

### Improved

- Commands, skills and Thinking rows in the transcript sit closer together, so a busy turn takes less room.
- Hull avoids copying the full reply and open Markdown preview on each redraw. Taking back a queued message also reuses its attachment data.

### Fixed

- A group of commands no longer swallows the Thinking row between them. Commands before and after it open on their own.
- Settings stays sharp while the Briefing row appears or clears in the sidebar.

## v0.1.0-alpha.32 (2026-12-12)

### New

- Press Control+Return to interrupt a seat's current turn so it reads the message you queued next. Stop still clears a project seat's queue.
- Open Markdown, source and image previews refresh after Hull activity. If a file can no longer be read, you can retry.
- Other chats fade in behind the selected one as the team grid opens.

### Improved

- Take back on a queued message is now an icon, the same as the rewind button, and a hint shows the interrupt shortcut.
- The work plan popover uses the same menu surface as the other menus.
- A new seat holds its instructions until you give it work, instead of starting a run on its own. The first task it gets carries them.
- Hull chat only offers actions it can run, and points to the project lead for seat tasks.
- A failed delegated task reports why it failed and that it can be retried. Active work shows whether a seat is running it.
- Models listed only in your provider catalogue use their real context limits, and a prompt too large to compact reports that clearly.

### Fixed

- Manage providers in the model menu opens the Providers page.
- Two edits to one file in the same step no longer fail after a single read, and an edit outside the part you read shows the valid byte range.

## v0.1.0-alpha.31 (2026-12-12)

### New

- GPT-6.3 Astra, GPT-6.2 Astra, GPT-6.2 Sol and GPT-6.1 Terra are available for OpenAI routes.
- A project's folders can be added and removed from the sidebar project menu.
- The Briefing row has a Clear briefing button that dismisses just that briefing, including after a relaunch, and eases into the sidebar.

### Improved

- Project Home shows failed and interrupted seats, and delivered results have readable titles. File paths in delivered results open like they do in chat.
- Seat icons move with the sidebar as it opens and closes, and Thinking, tool details, provider model lists, the file viewer and the file tree open and close with the same smooth motion. The Try asking examples fade with the composer.
- The whole chat pane scrolls while the text stays centred, and the transcript ends with a clear edge above the composer.
- New seats use a Reasoning for new seats choice in Settings, shown like Default model.
- Typing no longer waits on saving drafts, and long tool-heavy sessions copy less: attachments, tool results and delegated replies are no longer copied or loaded in full.
- Escape closes rename, delete and import dialogs the way Cancel does, Return picks the effort level under the pointer, and the palette only offers actions that can run.
- Quick Entry keeps files and text from a second request, and shows dictation notices beside dictation errors.
- Focused controls activate on a plain key press only, and the project switcher's accessible name includes its configured shortcut.

## v0.1.0-alpha.30 (2026-12-12)

### Improved

- Seats finish more reliably. A reply that runs into the output limit now recovers with the model's full limit, and a later provider failure can fall back or compact and retry after earlier work instead of failing the run.
- Long chats keep more of what matters: older tool results are summarised from their start and end, and Hull no longer asks the provider to count tokens on every turn.
- A saved to-do plan is context only, so it no longer pulls a seat back to old work when you change direction.
- A prompt blocked by a hook or an empty reply no longer marks an assignment complete. The assignment stays open with the reason.
- Seats ask for your decisions through the Inbox and answer controls instead of listing them as text.
- Editing files is simpler: a failed patch no longer invalidates the read, and reading a whole small file is enough to edit it.
- Code mode keeps large output, with a note that the calls already ran, instead of failing after they changed things.
- Background shell commands report once, with the command each belongs to, when the run that started them ends.
- After a failed, stopped or interrupted run, your next message sees what that run confirmed and which outcomes are unknown.
- Failure reasons survive a restart for missing attachments, failed saves and failed hooks, without raw provider text or paths.
- Queued messages show who sent them. Take back works only on your own, and a file that cannot be restored is named instead of failing the action.
- The website's demo loop is smoother and sharper, and the README images match it.

### Fixed

- Queued messages and files, and a finished seat's reply, survive a crash and arrive once.
- A progress update from a seat no longer settles a request before its final answer or failure arrives.
- Completed runs and the tasks they finish are saved together.
- Relative file links in Hull chat open the right project's file, and a file that cannot be opened says why.
- A tool call that can no longer be running no longer shows as Running.

## v0.1.0-alpha.29 (2026-12-11)

### New

- Zoom the interface with View > Zoom In, Zoom Out and Actual Size (⌘+, ⌘-, ⌘0). Hull remembers the level. The Hull menu also offers Install Command Line Tool.

### Improved

- Local MCP tool servers shut down after five idle minutes and start again when a seat next needs them.
- Long team sessions use less memory and CPU.
- The website has larger headlines, full-height linework and numbered details.
- With Reduce Motion on, the Briefing row fades in place instead of appearing at once.

### Fixed

- Scrolling back through a long chat no longer jumps when a finished run refreshes.

## v0.1.0-alpha.28 (2026-12-11)

### New

- A Hull icon in the macOS menu bar shows how many seats are working. Its menu lists the working seats by project, has the Keep Mac awake toggle (kept in step with Settings) and brings Hull forward.

### Improved

- ⌘Q now asks you to press it again within a few seconds, so an accidental press no longer quits Hull. The warning for an active chat response is unchanged.
- The README and website show sharper captures and a smoother, seamlessly looping hero demo.

## v0.1.0-alpha.27 (2026-12-11)

### Improved

- The rewind button uses an icon beside Copy, with a tooltip explaining its action.

### Fixed

- ⇧⌘T now toggles tiled chats when the message composer has focus.

## v0.1.0-alpha.26 (2026-12-11)

### Fixed

- The selected chat tile now has its highlight on all four sides. The resize handle no longer covers the right and bottom edges.
- Dragging a tile divider now snaps the column width so a whole number of tiles fits the window, instead of leaving a tile cut off at the edge.

## v0.1.0-alpha.25 (2026-12-11)

### Improved

- Export setup and Import setup at the bottom of Settings now look like the pages above them, with icons, matching spacing and a divider.

## v0.1.0-alpha.24 (2026-12-11)

### New

- Rewind a chat to an earlier message. Hover a message in Hull chat or a seat chat and choose Rewind to here. On your message, its text returns to the composer so you can edit and resend. On a reply, the reply stays and you type the next message. Hull shows where the conversation will end first, and file edits and other actions already taken stay in effect.
- Settings, MCP servers has a Hull MCP server switch. Turn it on to let other apps on your Mac list projects and send work to your running Hull team, and copy the configuration to paste into that app. Turn it off and the next call from the app says access is disabled.

### Improved

- The docs and website headers show the Hull wordmark beside the logo.
- The website has numbered labels on each feature and faint edge lines under the hero.

## v0.1.0-alpha.23 (2026-12-11)

### New

- The terminal in a seat has tabs. Press ⌘T for a new terminal, ⌘W to close the current one and ⇧⌘[ or ⇧⌘] to move between them.
- Resize any tile in tiled chats: drag its right edge, bottom edge or corner to make it wider or taller, or press Shift with an arrow key while it has focus. Tiles snap to whole cells and the others move out of the way.
- Show or hide tiled chats from the keyboard with ⇧⌘T, or from the command palette ("Toggle tiled chats").
- The menu bar has more of Hull: New Chat, Open Folder, Switch Project, Stop Team, Inbox, Toggle Sidebar, Find in Chat, Hide, Minimize, Zoom and Enter Full Screen, each with its shortcut.

### Improved

- The Away notice eases in and out, and the composer glides back up when you clear a chat. Both follow Reduce Motion.
- Seat icons in the sidebar rail slide into place as the sidebar opens and closes.
- The work-plan icon matches the rest of the icon set.
- Settings rows for MCP servers and for setup export and import share one two-line layout.

### Fixed

- The terminal no longer draws a second line above it when a seat's chat is split with it.

## v0.1.0-alpha.22 (2026-12-11)

### New

- Settings > Providers has a "New seats" slider: Prefer speed, Balanced or Prefer deeper reasoning. It sets the reasoning effort Hull gives a new seat when its creator names none. Your own choice always wins, and existing seats keep theirs.
- Web Fetch lists the entries of an RSS or Atom feed (title, link and date, in the publisher's order) instead of raw XML, and returns long pages a section at a time so a seat can read on to the end.

### Improved

- Seats that work in their own worktree no longer get a branch made for them. The team decides when to branch, and removing a seat keeps its worktree if it has uncommitted work or commits the project lacks.
- The seat header shows the usage text first, then Show team chats, Seat actions and Show work plan together at the right.
- The file viewer uses the same round buttons as the seat header. While a file is open, the top-bar folder button stays hidden and the viewer's own button shows or hides the project files.
- A failed dictation in Quick Entry now appears below the composer, in full, with a Dismiss button, so your draft stays readable.

### Fixed

- When a page can't be fetched, the error includes the HTTP status, such as 403 or 503.
- When Claude or OpenAI fails partway through a reply, Hull shows the provider's own message, with credentials removed.

## v0.1.0-alpha.21 (2026-12-11)

### New

- Project Home shows what needs you first, then what is underway and what was delivered. Open a question to answer it in the Inbox, or a queued task to see its seat's conversation.
- Select text in any app and press the Quick Entry shortcut: Quick Entry opens with that text quoted. It never touches your clipboard.
- Ask Hull chat or any seat to add a folder as a project. Adding a folder you already have opens the existing project.
- Check for updates in About now lists the notes for every release the update installs, newest first, and warns about the data reset if any of them has one.
- Clear a Briefing from the × on its sidebar row. It stays cleared after you relaunch, and the next Away session gets its own.

### Improved

- The Briefing row eases into the sidebar, and the composer in a new Hull chat glides down when you send your first message. Both follow Reduce Motion.
- Tiled chats share the window width equally, never narrower than 360 px, and scroll sideways when the window is narrower.

### Fixed

- The Quick Entry shortcut you record in Settings is the one Hull registers, on any keyboard layout. If macOS refuses a new shortcut, the old one stays and Settings says so.
- Web search with Claude models that reject a forced search now works. When no search can run, Hull names each provider and why it failed.

## v0.1.0-alpha.20 (2026-12-11)

### New

- Expand "Thinking" in a chat to read the summary a model shares for that turn. It stays collapsed by default, fills in as the summary arrives and is still there when you reopen the chat. Claude 5 models and OpenAI models show it, with an API key or a subscription sign-in; OpenRouter and compatible endpoints show it when the model returns one.
- Hover a message to see the time it was sent beside the sender, with the date for older messages.
- The user guide is now a searchable site with pages for getting started, seats, Inbox and Away, skills, hooks, MCP, providers and the CLI. Use the new Docs link on the website.

### Improved

- Seats do short, straightforward tasks directly instead of saving a plan first. They still keep a plan for longer work, for work shared across seats, or when you ask for one.
- Hull uses less memory when many seats read files. With 20 seats working, peak memory in a long test fell from about 314 MB to 232 MB.
- The seat header's team chats, actions and work plan buttons are round glass buttons that match the composer's controls.
- The file viewer, terminal and tiled chats use the same divider as the sidebar, with the same hover and drag feedback.

### Fixed

- The model and effort pickers' shadows fade out under the rounded corners instead of ending in a hard edge.
- The chat keeps your reading position when saved runs refresh while you are reading earlier messages.

## v0.1.0-alpha.19 (2026-12-11)

### New

- Open Quick Entry from any app with ✦ H (Shift, Control, Option and Command with H), even with nothing selected. Turn the shortcut off or record a different one in Settings → Shortcuts. Hull says in that row if macOS can't register it. A shortcut needs Command, Control or Option so it can't take over a plain key.
- Shortcuts that use all four modifiers read as ✦ in Keyboard Shortcuts, the command palette and tooltips. VoiceOver still reads each modifier name.

### Improved

- Hull uses less memory with many seats at work. A run no longer keeps several copies of the conversation, a screenshot is read once per request, and a tool call no longer copies every configured tool. In a 20-seat test with long tool-heavy runs, peak memory while working fell from about 229 MB to 117 MB.
- Configured host stdio MCP servers start with the first run's tool preparation. Project and HTTP MCP servers still start when Hull opens. Until then, deferred servers show as not yet checked in Settings.
- Dictation loads its speech model once and shares it between chat, Quick Entry and decision replies.
- Reopening a long chat reads only what its latest summary leaves out, instead of every earlier run.
- Reading one very long run keeps only the pages near you in memory and reloads the others as you scroll or search. Find still reaches messages on pages that were unloaded.

### Fixed

- A new project has its lead as soon as it is created, so the sidebar, the roster and a handoff from Hull chat all agree on it.

## v0.1.0-alpha.18 (2026-12-10)

### New

- A run's back-to-back tool calls now share one row in the chat. While the seat works it shows what is running; when it finishes it sums up, such as "Ran 6 commands". Click it to see each call in order and click a call for its output. Failed calls and questions for you stay visible when the row is closed, and a reopened chat groups the same way.
- A running shell command shows a short summary of what it is running and how long it has taken. Open it while it runs to see its latest output. Credentials stay out of the summary.

### Improved

- When you ask Hull to wait for a result and the work passes through a lead to another seat, the answer comes back to your chat once, instead of a note that the work was handed on.
- When delegated work fails, the seat that asked is told why, so it can tell you what blocked it or carry on from what was done.
- When a model reaches its output limit after doing the work, it gets one short turn without tools to give you the answer or say what is still missing, instead of the run ending with no reply.
- Seats get clearer errors to fix their own mistakes: a seat created with a pod name instead of its ID is told which argument is wrong, an unreadable project file names the path and the reason, such as file not found, and a failed MCP tool call says why when the server gave a reason.
- Streaming a reply no longer copies the loaded transcript on every update. When you browse a long chat, Hull can unload distant runs and reopen them from saved history. Find can still reach messages in those runs.

## v0.1.0-alpha.17 (2026-12-10)

### Improved

- The README demo now also shows moving between Inbox questions with J and K, answering from the keyboard and the briefing waiting for you when you come back from Away.

### Fixed

- About Hull scrolls when release notes, the backup notice and download progress don't fit, so Install hull command is always within reach.

## v0.1.0-alpha.16 (2026-12-10)

### New

- Give a project several folders. Add an existing folder from the project's menu, and the file tree shows each one by name. Seats name the folder in a path, so `api/README.md` and `app/README.md` open the right file, and commands run in the folder they meant.
- Seats that work in parallel on one Git repository can each get their own worktree and branch, so they can edit the same file and run tests without stepping on each other. Your own checkout and edits stay as they were, and the handoff names each seat's branch and folder.
- Ask your Hull team for work from an editor or any local MCP client with `hull mcp`: list projects, submit work and fetch its status and answer. The work shows up in Hull too.
- Export your setup to a file and import it on another Mac: provider and model choices, shortcuts, skill sources, hooks and MCP servers. Before anything changes you see what is added or replaced, which folders to choose and which services to sign in to again. Credentials and chat history stay behind, and imported hooks and MCP commands stay off until you turn them on.
- Follow up on a delivered result from its card in Project Home. The seat that delivered it opens with the result attached to your next message, and the result keeps its acceptance state.
- Open a project file linked in an Inbox question beside the question. Closing it keeps the question and your draft answer.
- Skip next run in a recurring routine's menu skips one run and shows the following time straight away. The skip holds after Hull restarts.
- Install Hull with Homebrew: `brew install --cask drewling/tap/hull`.

### Improved

- Tiled seat chats line up with the design: text sits at the tile's edge and dividers show an accent line and grip when you hover or drag them. Every resize divider in Hull now looks the same.
- Project import results show in the usual toast instead of a separate notice.
- The README shows Hull at work, explains why Hull and what leaves your Mac, and lists every supported provider.

### Fixed

- The message box no longer turns black in the Dev build or with Reduce Transparency on.
- The project link in the Routines breadcrumb has room around its highlight.

## v0.1.0-alpha.15 (2026-12-10)

### New

- Type `@` in a project chat to mention a file by name or path. Suggestions show each file's folder so two files with the same name read apart, and the seat gets the path to read. Escape closes the list and keeps what you typed.
- Show the team's chats side by side: the lead fills the first column and the other seats sit two to a column, all in one sideways-scrolling grid. Drag a divider to resize every tile, and click a chat to reply to that seat from the one shared message box. Each seat keeps its own draft.
- Settings > Hooks lists the hooks Hull loaded for the current project, grouped by event, with each hook's matcher, command and file. Open goes straight to the file, and an invalid file or a skipped duplicate is explained there.
- A skill installed from GitHub shows its installed revision. Check for updates, review which files changed, and update. If you edited the installed files, Hull keeps your copy and says how to take the update.
- Open conversation in a routine's menu opens the seat's chat at that run, even after the seat has moved on.

### Improved

- Project Home lists missions under one Missions heading. The mission name is the link, and a count shows when something is waiting on you. The mission page puts the way back, what's waiting and its slices first, and keeps usage to one line.
- In text fields, Control-K deletes to the end of the line, as elsewhere on macOS.

### Fixed

- A team change is no longer lost when writing `.hull/team.toml` failed before Hull restarted. Hull rewrites the file the next time the project opens.
- Paths that start with a hidden folder, such as `.claude/skills/…`, open from a message like any other path.

## v0.1.0-alpha.14 (2026-12-10)

### New

- Open a terminal in the current seat's working folder. Each seat keeps its own shell running when you switch seats, at the height you left it, and archiving or deleting a project ends its seats' shells.
- PDFs open in the file viewer beside the chat. Page through them with the buttons or the arrow keys, or open one in your default app.
- Press ⌘F in a seat's chat to search its whole history, including earlier messages not yet loaded.
- If a project's folder moves, choose Locate Folder… from the project's menu to point Hull at its new place. The project, its seats and its history stay as they were.
- Send selected text or files from Finder to Hull from the Services menu.
- A file reference with a line number in an agent's message opens the file viewer at that line.

### Improved

- Hull chat, leads and seats act on your request first instead of surveying Hull, and a failed MCP call no longer ends the whole run.
- Hull chat can run shell commands without a project.
- Relative paths in file tools and the shell resolve from the seat's working folder in the same way.
- Attached text files reach the model as text, and PDFs go to OpenAI models as PDFs.
- MCP servers are set up the standard way: a command line such as `npx -y <package>`, or a URL with headers, with sign-in found automatically. The client ID and secret fields are gone, and the command or URL shows as plain text.
- Test on an MCP server that needs a sign-in shows Sign in.
- MCP server rows in the transcript say what happened, and shell output shows real line breaks with the exit code when a command fails.
- The Edit menu enables only the commands the focused field can perform.
- The file viewer shows the file's folder within the project under its title.
- The quick entry picker lines up with its field and names Hull chat apart from projects.
- A skill you invoke shows only the message you typed.
- The terminal starts with your login shell's environment, and Control-Tab moves focus from it back to the message box.
- MCP tools are named after their server, so two servers, or a server and Hull, can offer tools with the same name.
- Agents can add an MCP server and use its tools in the same request, and a passing Test brings a failed server back.
- Shells and MCP servers get the same PATH as your terminal, including tools set up in `.zshrc` such as nvm.
- MCP servers start together, so a slow server no longer holds up the others.

### Fixed

- Chats with Claude models no longer fail with HTTP 400 when a tool has no description.
- A failed model request shows the provider's own error message. When you hit a rate limit, Hull says when you can try again instead of asking you to check your connection.
- About Hull in the update notice opens the About window.
- Take back works after you switch to another seat and back while the message is still queued.
- The chat pane keeps a usable width when the window is narrow. When the chat and an open file no longer both fit, the file takes the pane until you widen the window.
- A `/skill-name` in the middle of a message loads that skill, as it already did at the start.
- Long shell output always says when more output was not shown.

## v0.1.0-alpha.13 (2026-12-09)

### New

- Press ⌘V in Hull chat or a seat's composer to attach a copied screenshot or files, just like Attach.
- Take back a message you sent to a busy seat while it is still queued and the chat remains open. The text returns to the composer ahead of any newer draft, and the seat carries on with its other messages.
- Delete a project from Hull from its menu. Its seats and history are removed from Hull; the project folder and its files stay on disk. Archive is still the reversible option.
- The About window shows download progress while Hull updates.
- Connect older HTTP+SSE MCP servers, and sign in to servers that need a pre-registered OAuth app by entering its client ID and secret in Add MCP server. Servers without one sign in with Hull's own client details or register themselves.
- The Hull website has a Changelog page.

### Improved

- Hull now instructs leads and seats to pass along your requested outcome when delegating and to verify the result after a tool returns.
- Completed results shows only work that delivered what you asked for, not runs that stopped to explain.
- A `/skill-name` anywhere in a message loads that skill, in Hull chat as well as in projects.
- Models see readable tool names with their descriptions.
- Web fetch returns the readable page, with headings, links and code, instead of site navigation and scripts.
- Code mode lists the tools a seat can call.
- The sidebar footer rows are evenly spaced.
- In Settings > MCP, each server row reads toggle, Test, then a trash button to remove it, with Sign in first when a server needs it.
- Replies and tool results arrive without the transcript jumping: open tool cards stay open, earlier messages stay put while you're scrolled up, and a reply stays on screen until its saved copy replaces it.
- OpenAI models signed in with your account keep their reasoning across tool calls in the same turn.

### Fixed

- Command output written in pieces no longer has stream labels inserted inside words, URLs or JSON.

## v0.1.0-alpha.12 (2026-12-09)

### New

- Attach several files to one message. Pick more than one in Attach or add them one at a time, remove any before sending, and each chat keeps its own set when you switch seats.
- Seats can start a shell command in the background and get woken when it finishes, and can set a timer the same way. Hull chat can do this in any open project's folder.

### Improved

- The composer's model picker, including its search, offers only the models you enabled in Settings > Providers.
- Turning Away on or off no longer moves the chat: the badge floats over the content.
- Hand edits to a project's `.hull/team.toml` are applied when the project opens. Changing a seat's model or the team saves at once instead of rereading the whole file first.
- Queued work and routine runs start from the exact instructions they were created with, even after Hull reopens or the routine is edited.
- After Hull has been closed, a routine runs once for its latest missed time within 24 hours and no longer records the times it skipped.
- Expanding a long task title in Project Home loads all of it in one step.
- `hull work wait` is gone; `hull work status` shows a task's result. Hull also dropped its unfinished import of a project's `.mcp.json`: it never reads or runs that file, so add servers in Settings.

## v0.1.0-alpha.11 (2026-12-09)

### New

- `hull work wait <id>` waits for a task to finish, prints its result including an automatic seat reply, and exits nonzero with the reason if the work failed or was cancelled. Ctrl-C stops waiting and leaves the team working.
- `hull -p` works while the Hull app is open: the prompt runs in the app on the CLI seat, with the same text and stream-json output. `/help` and `/init` stay local and need no provider or seat. Ctrl-C stops a prompt run without touching other seats.
- Settings > Appearance can keep a plugged-in Mac awake while seats are working. The display can still sleep, and the Mac sleeps normally once work ends, when you unplug, or when you choose Sleep or close the lid.
- Seats can mark a file as being edited. Other seats see who is editing it when they read the file and can't change it through Hull's file tools until it is saved or released. Claims and saves are coordinated so a claimed file cannot be overwritten by a queued Hull edit. After a save, the next read says which seat saved it and when.
- Every seat can look up how Hull works, from the model picker and the Inbox to Away and routines, and tells you which control to use when it can't do something itself.

### Improved

- Switching seats shows the new chat in one step. The previous chat stays on screen until the next seat's history is ready, and a seat that is still loading sits in the same centered column as its chat.
- The model picker highlights the row under the pointer, so the model you click is always the one shown.
- While a seat's history is loading, the previous chat stays visible but cannot receive input.

### Fixed

- After a seat asks you a question in the Inbox, its final answer goes back to the Hull chat or seat that asked for the work, once.
- Replies from other seats keep their paragraphs, lists and bold text, and file names in code show as one link without stray backticks.

## v0.1.0-alpha.10 (2026-12-08)

### Improved

- Seats cache their tools and instructions for an hour on Anthropic, so a seat that pauses or a conversation started a few minutes later no longer pays for the whole prefix again.
- ChatGPT sign-in requests identify their conversation, so each seat finds its cache far more often. In our runs gpt-6-luna read 92% of its input from cache, up from 55%, and gpt-6.1-terra 99%, up from 66%.
- The bundled computer and browser tools take less room at the start of every request.
- When an update fails, About says why. An app opened straight from Downloads is asked to move to Applications and open again, since macOS runs it from a read-only location that cannot update itself.

### Fixed

- Starting Hull no longer misses the cache on about half of launches. The bundled tool list came out in a different order each time Hull started, so a new launch could not reuse what the last one had cached.
- When Hull cannot start, Retry starting Hull sits in the first card of a new chat, where Connect a provider normally is, instead of a stray button at the bottom of the window. The Inbox offers the same Retry beside Open Settings.

## v0.1.0-alpha.9 (2026-12-08)

### Improved

- The effort menu in the composer lists the levels the selected model offers, including Extra High and Max when a model supports them, and hides the control when a model lists none. Switching to a model that lacks your previous level returns to Default. A seat created on a model can use any level that model offers.
- The marks beside a conversation ease to their new widths as the pointer moves between turns, and the preview glides between turns instead of jumping. A quick sweep settles on the turn under the pointer, clicking still jumps at once, and Reduce Motion turns the easing off.

### Fixed

- When you quit or close the last window, Hull now waits for a project response already in progress to finish. A due wake can run after relaunch even before you reopen its project.
- Handoff cards read their destination from the message Hull recorded, so Open takes you to the right seat and task. Older handoffs saved as plain text keep their message and lose the Open button. Handoffs with a recorded seat and task still open.

## v0.1.0-alpha.8 (2026-12-08)

### New

- A seat can start a shell command and end its turn. When the command finishes, the seat wakes once with its exit status and can read the output without polling or rerunning the build. Stopping the command cancels the wake.
- The Mac menu bar has Settings… in the Hull menu, Open Folder… in File, Undo, Redo, Cut, Copy, Paste and Select All in Edit, and Command Palette in View. The menus show your current shortcuts.

### Improved

- Install Command Line Tool in the command palette installs it right away instead of sending you to About to click again. Choosing an appearance from the palette gets the same Retry as the Settings control when saving fails.
- A seat's reply to its lead says which request it answers, so a lead with several delegations out can tell which one came back.
- Saving a seat's todo list no longer makes Hull rescan every project's Inbox, so busy seats stay lighter on the CPU.
- Hull identifies itself to OpenRouter as an app.

### Fixed

- Web Search tries the active model's own search first even when the model is newer than Hull's bundled list, then the configured search providers and keyless search. When every route fails, the result says which were tried and why they were skipped.
- A queued message to a project seat is delivered from what was saved when it was sent. If that saved copy is missing, Hull shows the failure and leaves the message in the queue.

## v0.1.0-alpha.7 (2026-12-07)

### New

- Stop team stops every seat in a project at once and drops the messages waiting for them, so nothing starts again. Use the button on Project home, the project menu or ⌘.
- The sidebar groups seats by pod, and a new seat slides in gently instead of appearing suddenly.
- Any seat can remove a seat the team no longer needs.
- Open a handoff from chat to jump to the recipient’s original prompt. Back returns you to the sender with your draft and scroll position intact.
- Check for updates in the Hull menu or About. Hull waits for active agents to finish, installs the update and restarts.
- Edit Hull’s shared instructions in Settings, or open a seat’s Instructions dialog to change its role.
- Install the `hull` command from About to list projects and seats or manage work from a terminal while the app is open.
- Test an MCP server from Settings to see which tools it offers or why the connection failed.

### Improved

- A seat created by an agent gets a model and effort chosen for its role, or its creator's own, instead of a small default model.
- Seat names are unique within a project, so messages always reach the right seat.
- Stopping a seat stops it: its next waiting message no longer starts straight away.
- Change appearance, add an MCP server, open Instructions, check for updates or install the CLI from the command palette.
- Tool details expand and collapse smoothly in long transcripts.

### Fixed

- Agents can make several edits to a file they have read without reading it again after each one.
- Web fetch reads JSON and other text pages, such as the Hacker News and GitHub APIs.
- The Inbox count no longer flashes "Unknown" while seats are working.
- A long seat name no longer shifts its row out of line in the sidebar.
- A seat chat keeps its history when the team is stopped, instead of showing "Transcript is busy".

## v0.1.0-alpha.6 (2026-12-07)

### Fixed

- In the model picker, the hover and keyboard highlight spans the whole row instead of stopping at the end of the model name.

## v0.1.0-alpha.5 (2026-12-07)

### New

- Computer use and browser use are built in. Agents can see and control Mac apps and drive an isolated Chrome, and macOS asks for permission in Hull's name.
- Agents call MCP tools through code mode, chaining several calls in one short script, so tool schemas and results cost fewer tokens.
- Hull chat and every seat can add, enable, disable and remove MCP servers themselves.
- Web search uses the model's own search first, then any key you save for Firecrawl, Exa, Parallel or Tavily, then Firecrawl's free tier. Add keys in Settings > Tools.
- File paths in any chat message are links that open in the file viewer, which now previews any text file and highlights 23 languages.
- Clear chat from the actions menu or with `/clear`. Agents can search past chat history, including what was cleared.
- The command palette lists every action, including Find in chat, the Away briefing, Stop work, Dictate and each Settings page.

### Improved

- Settings > Tools lists each built-in tool with a plain-language name and description, grouped by what it does, and manages web search keys row by row.
- When Hull hands work to a project lead, the lead's final answer comes back to Hull automatically.
- Markdown renders while a reply is still streaming.
- Message cards say who a message was sent to, and web search cards show how many results came back or that search was unavailable.

### Fixed

- An MCP server that never answers no longer freezes Settings > MCP or blocks MCP changes. It is skipped after 20 seconds.
- Screenshots and images from MCP tools now reach the model.
- Covered windows no longer slow agents down, and quitting Hull no longer leaves helper processes running.

## v0.1.0-alpha.4 (2026-12-06)

### New

- Hull chat runs as a lead on the same loop as every seat. It can list projects and their seats, read active work, message project leads and hand them work.
- More providers: Ollama, LM Studio, OpenRouter, Groq, DeepSeek, Together and Gemini work alongside OpenAI and Anthropic. Every model shows its real cost, or says it reports tokens only.
- Choose a default model, manage each provider's models in Settings and pick a saved reasoning effort from the composer.
- Attach PNG and JPEG images and named files to a message. Compatible models see the images.
- Browse a project's files beside the chat, preview local files and move through them with the arrow keys.
- MCP servers are managed app-wide in Settings, with explicit per-project imports and OAuth sign-in for Streamable HTTP servers.
- Skills: install them from trusted repositories, manage them in Settings and insert them as inline tokens from the slash menu.
- Routines can repeat monthly, start paused, and have one-off and recurring schedules edited in place.
- Away answers ordinary questions from your learned profile. The return briefing names the seat that asked each question.
- Seats share an ordered work plan that shows in the chat and on the project home.
- Settings has its own page for each area: Providers, Shortcuts, Learned and more. Learned shows how old each piece of evidence is.
- The sidebar collapses to a rail, and Hull reopens on the last screen you used.

### Improved

- Native glass on the sidebar, composer controls, dropdowns and provider buttons, with smoother motion for dialogs, disclosures and scrolling.
- Long lists (sidebar projects, Inbox, routines, work plans, the Away briefing) load more as you scroll.
- Transcripts number and highlight code blocks, show live tool activity with secrets redacted, and offer a button to jump back to the latest message.
- Provider credentials are kept in a private file in Hull's data folder instead of the Keychain, with clearer sign-in errors and a paste-the-code fallback.
- Every composer message, error or confirmation, appears as one toast, and its recovery action stays reachable from the keyboard.

### Fixed

- Hundreds of fixes across sign-in, scheduling, the Inbox, transcripts, accessibility and keyboard navigation.
