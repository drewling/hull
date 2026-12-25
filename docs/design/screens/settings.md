# Settings layout

Job: find a setting and change it, with every page built the same way.

## Layout
- One content column, 700pt, centred beside the sidebar. In a narrower window it takes the space left with 24pt margins. Switching pages never moves the column, the title or the first row.
- **Page header:** the shared header, title and one line of subtitle.
- **Page actions:** top right, on the title line: [Add provider](../previews/settings-providers-new-seats-light.png), [Show keymap file in Finder](settings-shortcuts.md), [Manage skill folders and Discover skills](../previews/skills-list-update-available-light.png), [Edit in mcp.json and Add server](../previews/mcp-row-actions-light.png). Nowhere else.
- **Section:** a 15pt semibold heading with an optional line under it. 24pt between sections, 12pt from a heading to its first row, on every page.
- **Row** (Molecules > Settings / Row): title 13pt regular, help 12pt muted under it, control at the right, 8pt above and below. Help belongs to its row, never between rows. Choices wider than a control (theme, app icon) sit under the title and help.
- **No lines.** Space and a heading separate groups. Nothing is drawn after the last row, under a single row, beside a heading or between rows. No cards or bordered groups anywhere in Settings.
- **One right edge.** Controls end on the column's right edge, and the same control has the same width and place on every row.
- Long lists guide the eye with the shared hover and focus fill, which may extend 12pt past the column so the text stays on the column edge.
- Only page titles and section headings are bold.
- One frame and one component for all of it: a page does not build its own header, section, row or divider.

## Sidebar
"Settings", then General, Appearance and Shortcuts, then 12pt of space and what agents use: Providers, Instructions, Skills, MCP servers, Hooks, Web search, Learned. The "Settings" heading starts on the same edge as the icons. Settings still opens on Providers.

## Providers
[Light](../previews/settings-providers-new-seats-light.png), [dark](../previews/settings-providers-new-seats-dark.png).
- **Connected:** one row per account, subscription or saved key. A row opens the account's page, which lists its models. A subscription's Disconnect is on that page, not on the row.
- **New seats:** Default model ("New seats start with this model.", or why it is unavailable), Reasoning, and Auto-compact at. Each menu is as wide as its value.

## General
[Frame](../previews/settings-voice-busy-light.png). Subtitle "Messages, dictation and this Mac."

| Group | Rows |
|---|---|
| Messages | Steer messages to busy seats: "A busy seat gets your message at its next step. Off, it waits until the seat finishes. ⌘↩ does the opposite for one message." |
| Dictation | Hold to talk, then the voice model: "Audio stays on this Mac. Parakeet TDT 0.6B v3 int8 by NVIDIA · CC BY 4.0." is part of the model row, which appears once. |
| This Mac | Keep Mac awake while seats work ("Only while plugged in. The display can still sleep."). It stays in the menu bar too. |

## Appearance
[Light](../previews/settings-appearance-light.png), [dark](../previews/settings-appearance-dark.png). Every choice applies and saves at once. A failed save shows one error toast with Retry.

| Row | Rule |
|---|---|
| Theme | Three previews, System, Light and Dark, each 128 by 80pt with its name below (Molecules > Settings / Theme choice). The preview colours are fixed: they show the theme, not the current one. The chosen one has a 2pt accent ring. One Tab stop; arrows move the choice and wrap. |
| App icon | Classic, Glass, Midnight, Matt black, Iridescent, Ember in one left-aligned row under the title: 40pt icon, name below, 2pt accent ring on the chosen one, no fill. Same keys as Theme. Wraps in a narrow window. |
| Accessibility | A section, "Follows macOS until you change it.", with two switches showing the effective value: Increase contrast ("Stronger borders and text.") and Reduce transparency ("Solid sidebar and buttons."). |
| Follow macOS | A quiet button left of a switch the person has changed. It forgets the choice, and the switch follows macOS again. |

Left out, because the theme code cannot support them cleanly: text size (Cmd +, - and 0 already zoom all text), accent colour (contrast pairs are checked for one accent), code font and size (the terminal measures fixed Menlo cells) and compact spacing (spacing is constant).

## Instructions
[Frame](../previews/settings-instructions-light.png). The editor, then one muted sentence: "Also included: AGENTS.md and CLAUDE.md in each project folder." Below it, a quiet Use default at the left and Save at the right. Save appears only when there are changes.

## Web search
[Frame](../previews/settings-tools-light.png). One row per search service. The subtitle says the order: "Web search tries the model’s own search first, then each key below in order, then Firecrawl’s free tier." A saved key reads "Key saved" with Remove. Otherwise the row has Add key, which puts the field and Save in its place; Save is disabled until something is typed, and Escape closes the field.

## Words
Say what the person can see or do. No "route", "last recorded", "registered" or "Enabled · Active" next to a switch that already says it. Keep licence credit, privacy notes and risk explanations.
