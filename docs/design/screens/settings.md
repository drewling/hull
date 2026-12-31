# Settings layout

Job: find a setting and change it, with every page built the same way.

## Layout
- One content column, 700pt, centred beside the sidebar. In a narrower window it takes the space left with 24pt margins. Switching pages never moves the column, the title or the first group.
- **Page header:** the shared header, title and one line of subtitle. A page behind a row has the shared back link above its title.
- **Page actions:** top right, on the title line: [Add provider](../previews/settings-providers-new-seats-light.png), [Show keymap file in Finder](settings-shortcuts.md), [Manage skill folders and Discover skills](../previews/skills-list-update-available-light.png), [Edit in mcp.json and Add server](../previews/mcp-row-actions-light.png), [the project menu on Hooks](../previews/settings-hooks-light.png). Nowhere else.
- **Section:** a 15pt semibold heading with an optional line under it, indented to the row text, 8pt above its group. 24pt between sections, on every page. Every group has a heading unless it is the only one on the page.
- **Group:** the rows of a section sit on one softly filled, rounded surface (10pt radius, 4pt inset; light `surface`, dark `raised`). No outline, except with Increase contrast. No lines between rows, and never a group inside a group.
- **Row** (Molecules > Settings / Row): title 13pt regular, help 12pt muted under it, control at the right, 8pt on every side, at least 40pt tall. Help belongs to its row and never repeats its title or heading. Hover and focus fill the row with its own 6pt corners, inside the group. Choices wider than a control (theme, app icon) sit on the group under the heading.
- **Icon tile:** a row that leads somewhere or stands for a thing (provider, search service, skill, server) starts with a 40pt tile. Plain switches and menus have none.
- **One control shape.** Buttons and menus in a row are 28pt pills. Switches and checkboxes keep their own shape. The same control has the same place on every row.
- Page-level actions that act on the whole page (Disconnect, Delete skill, Reset profile) are a normal-size button after the last group.
- Only page titles and section headings are bold.
- One frame and one component for all of it: a page does not build its own header, section, group, row or tile.

## Sidebar
"Settings", then General, Appearance, Shortcuts, Providers, Instructions, Skills, MCP servers, Hooks, Web search, Learned and Beta features, every row the same distance apart. The "Settings" heading starts on the same edge as the icons. Settings still opens on Providers.

## Providers
[Light](../previews/settings-providers-new-seats-light.png), [dark](../previews/settings-providers-new-seats-dark.png).
- **Connected:** one row per account, subscription or saved key, with its tile. The line under the name says the plan or key type. A status shows only when something is wrong. A row opens the account's page.
- **Account page** follows the [current Providers spec](settings-providers-current.md).
- **New seats:** Reasoning ("Used when you haven’t picked an effort for the model.") and Auto-compact at ("Shorten a long chat when it is this full."). Each menu is as wide as its value.

## General
[Frame](../previews/settings-voice-busy-light.png). Subtitle "Messages, dictation and this Mac."

| Group | Rows |
|---|---|
| Messages | Send messages while a seat is working: "It reads them at its next step. Turn this off to wait until it finishes." The composer keeps the ⌘↩ hint. |
| Dictation | Hold to talk, then Voice model with its name and "Downloaded" (or its state and action). The credit, "Audio stays on this Mac. Parakeet TDT 0.6B v3 int8 by NVIDIA · CC BY 4.0.", is 11pt muted at the end of the group. |
| This Mac | Keep Mac awake while seats work ("Only while plugged in. The display can still sleep."). It stays in the menu bar too. |

## Appearance
[Light](../previews/settings-appearance-light.png), [dark](../previews/settings-appearance-dark.png). Every choice applies and saves at once. A failed save shows one error toast with Retry.

| Group | Rule |
|---|---|
| Theme | "System follows macOS." Three previews, System, Light and Dark, each 128 by 80pt with its name below (Molecules > Settings / Theme choice). The preview colours are fixed: they show the theme, not the current one. The chosen one has a 2pt accent ring. One Tab stop; arrows move the choice and wrap. |
| App icon | "Shown in the Dock." Classic, Glass, Midnight, Matt black, Iridescent, Ember: 56pt icon, name below, 2pt accent ring on the chosen one, no fill. Same keys as Theme. Wraps in a narrow window. |
| Accessibility | "Follows macOS until you change it.", with two switches showing the effective value: Increase contrast ("Stronger borders and text.") and Reduce transparency ("Solid sidebar and buttons."). A Follow macOS button left of a switch the person has changed forgets the choice. |

Left out, because the theme code cannot support them cleanly: text size (Cmd +, - and 0 already zoom all text), accent colour (contrast pairs are checked for one accent), code font and size (the terminal measures fixed Menlo cells) and compact spacing (spacing is constant).

## Instructions
[Frame](../previews/settings-instructions-light.png). The editor grows with its text and fills the height left on the page. Below it, Reset to default and Save at the right, then one muted sentence: "Also included: AGENTS.md and CLAUDE.md in each project folder. Add another file with @ and its path, such as @~/.claude/CLAUDE.md." Save appears only when there are changes. Reset to default puts the default back and turns into Undo reset until the text changes, so the previous text can be recovered.

## Skills
[List](../previews/skills-list-update-available-light.png), [skill page](../previews/skill-update-up-to-date-light.png). Search, then groups "Yours", "This project" and, when there are any, "Built in", then Installing with the permission to install. A row is a tile, the name, one line of description and the switch; the whole row opens the skill. The skill page has the shared back link above its title, Source as a shared row and Delete skill… after the last row.

## MCP servers
[Frame](../previews/mcp-row-actions-light.png). Subtitle "Connect tools and services your agents can use." **Your servers** first, each with a tile. A server says nothing until there is something to say: no "Not checked yet". **Use Hull from other apps** is the last group, with [Hull MCP server](../previews/mcp-hull-server-on-light.png) and its setup.

## Hooks
[Frame](../previews/settings-hooks-light.png), [invalid file](../previews/settings-hooks-invalid-file-light.png), [empty](../previews/settings-hooks-empty-light.png). Subtitle "Run your own commands when a seat starts, uses a tool or finishes." The project menu is the page action. Needs attention lists broken files. Each hook row says when it runs in words, then its command, then its matcher, file and timeout. A matcher nothing can match is a warning-colour line on that hook. Add a hook opens the project's `hooks.json`, creating it if missing.

## Web search
[Frame](../previews/settings-tools-light.png). One group, one row per service with its icon and what a key adds. Subtitle "Works without a key. Add one to use that service when the model can’t search itself." A saved key reads "Key saved" with Remove. Otherwise the row has Add key, which puts the field and Save in its place; Save is disabled until something is typed, and Escape or leaving the page closes the field.

## Learned
[Frame](../previews/settings-learned-light.png). Subtitle "Learned from your answers and corrections." **Learning** holds the switch. **Profile** is a few short points, "To fix a point, forget what it’s based on." Hull updates it by itself, so there is no Update button. **What this is based on** leads each row with what the person said, then the question and date. Forget shows on hover and keyboard focus. Reset profile is after the last group.

## Beta features
Subtitle "Early features. None can be turned on yet." One group, no heading, two rows that open independently. Both start collapsed and off. Nothing here is saved, opens a port or stores a credential.

**Row:** a disclosure chevron (the shared one, in a 28pt quiet button) before the title, then title and two help lines, then a switch at the right. The chevron and the text open and close the row; the switch never does. Both switches are off and disabled until the feature can connect.

| Row | Help | Open |
|---|---|---|
| Connected computers | "Control Hull across your computers." / "Not available yet: Hull can’t pair computers." | "Nothing is connected, and no other computer can reach this Mac." "Still needed:" An encrypted connection between computers · Pairing with a short code that expires · Your approval on this Mac, for the projects you choose · Separate view and control access that you can revoke · One Inbox that reconnects across computers. Then "Computers and phones will share one pairing and access setup." |
| Android companion | "Control Hull from a phone." / "Not available yet: the app can’t connect to this Mac." | "The Android app is a private sample with a simulated computer. It can’t reach this Mac." "Still needed:" A secure connection from the phone to this Mac · Pairing and your approval on this Mac · Push notifications. Then "It will use the same pairing and access as Connected computers." |

Open content sits in the same group under its row, starting on the row's text edge, with no inner group or lines. It has no controls of its own.

**Pointer:** hovering the disclosure area fills the row with its 6pt corners. The disabled switch has no hover and clicking it does nothing.

**Keyboard and VoiceOver:** each row is one Tab stop, on its disclosure; Space or Return toggles it, Right opens and Left closes, and focus stays on the row with the shared focus ring. Disabled switches are skipped by Tab. The disclosure is a button named for the row with its expanded or collapsed state; the switch is named for the row, reads off and unavailable, and carries the reason line. Open text follows its row in reading order. Reduce Motion opens and closes at once.

## Words
Say what the person can see or do. No "route", "last recorded", "registered" or "Enabled · Active" next to a switch that already says it. Keep licence credit, privacy notes and risk explanations.
