# UI references

The 30 Mobbin screenshots are Hull's primary UI reference set. Two Tayo-provided screenshots are included as supplementary polish inspiration below. The Mobbin screenshots come from Tayo's collection [AI Agents](https://mobbin.com/collections/d8a95451-3354-4c01-a63b-f72a38eab52c) (curated by Mobbin). `docs/design/ia.md` names which references apply to each screen.

They are not perfect and they are not mockups. Use them for the bar: density, hierarchy, how an agent's work, questions and progress are shown, what is left out. Where a reference does something better than Hull, match it or write down in the screen spec why not. Do not copy branding or features Hull does not need.

Code references are separate (`~/.openrig/workspace/reference`, gpui-component). They show how to build, not how screens look.

## Agent chat
- [plane-agent-chat.jpg](plane-agent-chat.jpg): Plane AI. Chat with thinking collapsed, a query block and a results table inline, composer at the bottom.
- [gumloop-agent-asks-input.jpg](gumloop-agent-asks-input.jpg): Gumloop. The agent stops and asks a multiple-choice question inside the chat, with Reject and Submit. A details rail shows source, model, participants and credits.
- [hilos-team-chat.jpg](hilos-team-chat.jpg): Hilos. People and agents in one channel, Slack-style.
- [browserbase-agent-run-steps.jpg](browserbase-agent-run-steps.jpg): Browserbase. One agent run as a timeline of reasons and tool calls, each with time, next to the result and a proposed prompt change.
- [snowflake-agent-edits.jpg](snowflake-agent-edits.jpg): Snowflake. Agent panel beside the editor: inline diffs with Undo and Keep, a "Changed 1 file" bar with Keep all, composer with Plan toggle and model.
- [gumloop-new-chat-started.jpg](gumloop-new-chat-started.jpg): Gumloop. A new chat right after sending, with a quiet "Getting started" state.

## Start screens and composers
- [searchable-agent-home.jpg](searchable-agent-home.jpg): Searchable. One big composer, a + menu (files, Plan mode, connectors) and suggested asks.
- [unify-agent-home.jpg](unify-agent-home.jpg): Unify. Composer with model picker, suggestions, recents in a slim left rail.
- [replit-home-composer.jpg](replit-home-composer.jpg): Replit. Composer first, output types under it.

## Project overview and progress
- [plane-project-overview.jpg](plane-project-overview.jpg): Plane. Initiative overview: progress by state, scope breakdown, a properties rail, composer at the bottom.
- [searchable-getting-started.jpg](searchable-getting-started.jpg): Searchable. Getting-started checklist with progress.
- [mercury-setup-checklist.jpg](mercury-setup-checklist.jpg), [mercury-account-setup.jpg](mercury-account-setup.jpg): Mercury. Step list with a timeline.

## Scheduling
- [attio-create-task.jpg](attio-create-task.jpg): Attio. Create a task with a date picker and quick dates, plus the empty task list.

## Settings
- [replit-settings-02.jpg](replit-settings-02.jpg) to [replit-settings-15.jpg](replit-settings-15.jpg): Replit. One settings sheet with grouped left navigation (Workspace, Account, User), integrations, skills, usage and empty states.
- [gumloop-settings.jpg](gumloop-settings.jpg), [plane-settings.jpg](plane-settings.jpg): settings pages with switches and grouped rows.

## Added by Tayo (2026-11-07), polish inspiration only
- [tayo-chat-tool-calls-composer.png](tayo-chat-tool-calls-composer.png): chat with collapsed tool rows (status icon, muted label, chevron, Stop pill), nested rows under a left rule, code result with line numbers, right-aligned user bubble, one-container composer.
- [tayo-agents-page-grid.png](tayo-agents-page-grid.png): Agents page. Sidebar with muted section labels, tab-style title row, sort and filter toolbar, three-column card grid.
