# Hull app map

The UX authority. References are the screenshots in [`references/mobbin/`](references/mobbin/README.md): they set the bar, they are not mockups to copy. A new or restructured screen gets a spec in `screens/` first (one page, at most 40 lines: job, primary action, layout, states, keys). Every UI PR names the job below that it serves.

## Structure

Sidebar, top to bottom: **Hull** conversation, **Inbox** (global count), then **projects**; the open project lists its seats. Footer: away switch and settings. The main area shows whatever is selected.

- One rolled-up needs-you count sits on the open project row; seats carry no waiting badges. Missions show as Active work rows on Project Home.
- Seat rows are one line: the seat role, then the current task in muted text when there is one. A status dot only for a seat confirmed working.
- Seat headers use five labels: task (or seat name), role, model, cost and cache hit. Omit the role when it repeats a taskless seat name; show model and cost only when known. The operator role is named Operator.
- Agents manage the team, so the tree only displays it. The one manual team control is a seat's provider and model.
- Unknown values (cost, count, status) show as unknown or loading, never as zero.

## Shared patterns

Build with `crates/app/src/components/` and `theme.rs` tokens. Use the gpui-component widget when one exists.

- **Header:** title, optional status pill, one primary action, overflow. Muted metadata below; omit unknowns.
- **Status:** non-clickable pill with dot or spinner, short label, tooltip.
- **Messages:** user turns in bordered raised cards, assistant text on the background, tool and system detail compact and expandable.
- **Buttons:** one high-contrast primary per screen, bordered secondary, ghost icons with tooltips, danger style for destructive.
- **Radius:** `CONTROL_RADIUS` for controls, `SURFACE_RADIUS` for cards and dialogs, square full-width interactive rows, full round pills. No one-off radii or raw colours.
- **Portable import notice:** one bordered raised notice in the screen's centred column with the result, "Choose another folder" when available and "Dismiss" (Esc); only Dismiss while another project change runs.
- **Wording:** the user's work and next action. No scheduler, store or runtime internals in labels.

## Screens

| Screen | Job | Spec | Keys | References |
|---|---|---|---|---|
| Launch | Pick up where I left off | Hull chat on first launch; restore the last available screen | Cmd-K, Cmd-N | Gemini home, Perplexity home |
| Sidebar | Go anywhere, see what needs me | [sidebar](screens/sidebar.md) | arrows, Enter | Writer agents, Gorgias overview |
| Project home | What is stuck here | [project-home](screens/project-home.md) | Cmd-N | Braintrust, Plain overview |
| Seat view | Watch a seat and talk to it | [seat-view](screens/seat-view.md) | Enter sends | Cursor chat, Devin chat, Manus asks |
| Hull | Get things done across projects | [hull](screens/hull.md) | Enter sends | Cursor chat, Langdock chat, Gemini home |
| Inbox | Answer what blocks the team | [inbox](screens/inbox.md) | Enter, R, H, J/K, Cmd-I | Asana Inbox, ClickUp asks |
| New work | Give work without ceremony | [new-work](screens/new-work.md) | Cmd-N, Cmd-Enter | Gemini home, Perplexity home |
| Away briefing | What happened while I was gone | [away](screens/away.md) | review, undo, open | Plane Inbox, Plain overview |
| Routines | Run this every morning | [routines](screens/routines.md) | Run now, Pause, Edit | ClickUp Inbox, Writer agents |
| Learned | What does Hull think I want | [learned](screens/learned.md) | load more, retry | Braintrust overview |
| Settings | Providers, shortcuts | [settings-shortcuts](screens/settings-shortcuts.md) | edit in place | Gorgias overview |
| Palette | Find a command from the keyboard | [palette](screens/palette.md) | Cmd-K, arrows, Esc | Perplexity home |
| No project | Open a folder | [no-project](screens/no-project.md) | Cmd-O | Gemini home |

Desktop captures from 2026-11-10: [Claude Code home](references/desktop/01-claude-code-home.webp) shows composer placement and empty-state hierarchy behind a sign-in gate; [t3code conversation](references/desktop/02-t3code-conversation.webp) shows thread hierarchy, activity, delegation and composer controls. Other references are `references/mobbin/NN-name.webp`, indexed by their README.

## Cut

- Pods or missions in the sidebar, bare ages ("3h"), "held" (say "2 messages waiting"), fixture seats in a real build, Inbox without a count, duplicate Needs-you lists or badges below the project row.
- Conversational voice is not designed yet. It will be a mode of the Hull conversation and needs its own spec first.
