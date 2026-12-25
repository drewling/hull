# Settings layout

Job: find a setting and change it, with every page built the same way.

## Layout
- One content column, 700pt, centred beside the sidebar. In a narrower window it takes the space left with 24pt margins. Switching pages never moves the column, the title or the first row.
- **Page header:** the shared header, title and one line of subtitle.
- **Page actions:** top right, on the title line: [Add provider](../previews/settings-providers-new-seats-light.png), [Show keymap file in Finder](settings-shortcuts.md), [Manage skill folders and Discover skills](../previews/skills-list-update-available-light.png), [Edit in mcp.json and Add server](../previews/mcp-row-actions-light.png). Nowhere else.
- **Section:** a 15pt semibold heading with an optional line under it.
- **Row** (Molecules > Settings / Row): title 13pt semibold, help 12pt muted under it, control at the right, 8pt above and below, one bottom divider. Help belongs to its row, never between rows. Choices wider than a control (theme, app icon) sit under the title and help.
- Lists are rows with dividers. No cards or bordered groups anywhere in Settings. The voice model, provider, skill, shortcut and evidence rows follow the same rule. A row's hover and focus fill may extend 12pt past the column so its text stays on the column edge.
- One frame and one component for all of it: a page does not build its own header, section or row.

## General
Renamed from Input. [Frame](../previews/settings-voice-busy-light.png). Subtitle "Messages, dictation and this Mac." Rows in order: Steer messages to busy seats, Hold to talk, Keep Mac awake while seats work ("Only while plugged in. The display can still sleep."), then the Voice model section. The NVIDIA credit appears once, in the attribution line under the model row. Keep Mac awake stays in the menu bar too.

## Appearance
[Light](../previews/settings-appearance-light.png), [dark](../previews/settings-appearance-dark.png). Every choice applies and saves at once. A failed save shows one error toast with Retry.

| Row | Rule |
|---|---|
| Theme | Three previews, System, Light and Dark, each 128 by 80pt with its name below (Molecules > Settings / Theme choice). The preview colours are fixed: they show the theme, not the current one. The chosen one has a 2pt accent ring. One Tab stop; arrows move the choice and wrap. |
| App icon | Classic, Glass, Midnight, Matt black, Iridescent, Ember in one left-aligned row under the title: 40pt icon, name below, 2pt accent ring on the chosen one, no fill. Same keys as Theme. Wraps in a narrow window. |
| Increase contrast | Switch showing the effective value. Follows macOS until changed, then the choice is saved. |
| Reduce transparency | Same rule, following the macOS setting. When on, the sidebar and buttons are solid. |

Left out, because the theme code cannot support them cleanly: text size (Cmd +, - and 0 already zoom all text), accent colour (contrast pairs are checked for one accent), code font and size (the terminal measures fixed Menlo cells) and compact spacing (spacing is constant).

## Tools
[Frame](../previews/settings-tools-light.png). Web search keys only, one row per provider. The subtitle says the order: "Web search tries the model’s own search first, then each key below in order, then Firecrawl’s free tier." The built-in tool list is gone.

## Words
Say what the person can see or do. No "route", "last recorded", "registered" or "Enabled · Active" next to a switch that already says it. Keep licence credit, privacy notes and risk explanations.
