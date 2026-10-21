# UI shell and command palette

Research checked 2026-10-21 UTC. Slice 01 recommendation, no product code. Implements GOAL.md requirement 4 and supports seat view requirement 5. This is interaction architecture for the later UI slice, not a final visual spec or claim that an app prototype exists.

## Decision and design read

Reading this as: a native desktop **Operate** surface for a technically fluent project owner coordinating live work, with keyboard-first workbench language, leaning toward Zed's explicit action-and-focus model and Zeron's live session hierarchy. Visual expression should be quiet and dense only where live state needs it; evidence does not justify a novel visual theme yet.

Put the project and seat context in a persistent shell, keep one primary work surface, and make the command palette an action/search switchboard rather than the only way to operate the app. Start with these top-level destinations: **Seats**, **Inbox**, **Work** and **Activity**. Current project is persistent and switchable. Missions and slices are filters/context, not mandatory navigation roots. A detail view opens for the selected seat, decision, or work item. Preserve selection when rows update. Provide a direct navigation path to current priority work for both keyboard and pointer users.

The palette opens from a global shortcut, captures keyboard focus, fuzzy searches actions and relevant project objects, shows shortcuts and contextual descriptions, supports arrow selection, Enter to act, Escape to close and restore previous focus. It should not become a launcher that hides core status and seat controls. This recommendation follows the inspected Zed/Zeron implementations rather than choosing an architecture by aesthetic taste.

## Current OSS examples inspected

Source revisions and license metadata were read from GitHub's primary API on 2026-10-21. Links are immutable checked revisions. “Current” here means the checked upstream revision, not a universal claim of best implementation.

| Source | Checked revision and licence | Take | Leave |
| --- | --- | --- | --- |
| Zed command palette and workspace | `92447a17cc008225c73619f1c3f0cdefc8ababf3`, upstream commit 2026-10-21. App code GPL-3.0-or-later; GPUI crate separately Apache-2.0. [Command palette](https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/command_palette/src/command_palette.rs), [workspace](https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/workspace/src/workspace.rs), [palette documentation](https://zed.dev/docs/command-palette), [GPUI manifest](https://github.com/zed-industries/zed/blob/92447a17cc008225c73619f1c3f0cdefc8ababf3/crates/gpui/Cargo.toml) | Return focus to prior context; user preference for command history; fuzzy matching; explicit command actions; workspace composed around central panes and optional docks/panels. Study GPUI under its own Apache license if architecturally selected. | Do not copy Zed application code, GPL UI patterns as implementation, or make command history the default unreviewed data policy. Zed's palette docs themselves describe fuzzy command discovery and Return to run. |
| Zeron shell | `911ec56e412786f706f58b7d0bda5729c9d5d488`, commit 2026-10-19. MIT. [Command palette implementation](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/crates/ui/src/shell/command_palette.rs), [fixture notes and screenshot descriptions](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/docs/screenshots/command-palette/README.md), [session lanes](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/crates/ui/src/shell/session_lanes.rs) | Search actions, current/recent sessions and scoped files; context tabs; stable selected result identity as async results arrive; empty-state and no-results coverage; Cmd/Ctrl+K and Escape. Lanes reveal running and completed agents progressively. | Chat-centric lanes and a palette as substitute for a persistent global inbox/seat list. Zeron's repository is MIT-licensed. Its separate GPUI fork and components retain their own licenses. Verify each module's package/license metadata before any port. This task studies, does not copy. |
| Zellij input modes | `bfcdf7ac21314f9d0225ca732030a13771c89ed9`, commit 2026-10-20. MIT. [Keybinding presets](https://github.com/zellij-org/zellij/blob/bfcdf7ac21314f9d0225ca732030a13771c89ed9/zellij-utils/src/input/keybind_presets.rs), [unlock-first preset](https://github.com/zellij-org/zellij/blob/bfcdf7ac21314f9d0225ca732030a13771c89ed9/zellij-utils/assets/keybinds/unlock-first.kdl) | Explicit separation of locked/normal and pane modes, discoverable bindings in context; useful precedent for not stealing terminal keystrokes. | A modal chord-first navigation scheme for a native app whose audience expects standard macOS focus and menu behavior. |

Repository licenses were verified via GitHub metadata, and the checked source pages were read. Zed's app code and GPUI have different licenses: Hull may study Zed, but must not copy Zed app implementation. No source code is ported in this report.

## Mobbin evidence, inspected images

- [Replit command palette](https://mobbin.com/screens/9bfad190-392c-4ad0-ba1b-6475cd1bd0d8): tall centered overlay with search, scoped project breadcrumb, command rows, descriptions, shortcut hints, and named action categories, while the workbench remains visible but de-emphasized underneath. Take searchable verbs with context and shortcuts. Avoid letting a long category list push likely actions below the fold; cap height and scroll results.
- [Gumloop command palette](https://mobbin.com/screens/e9e0911a-09a4-4c72-bb98-6ac9357fa590): a second palette result returned by the same Mobbin search; use only as a comparison candidate, not an uninspected factual screen description. Primary recommendation above rests on Replit, whose returned and downloaded screenshot was inspected.
- [Browserbase agent run](https://mobbin.com/screens/38e3e1bc-2a5c-4f7b-aa64-00ab6f736224): the selected run keeps project navigation, run status, a chronological event list and detail in view. Take event-to-detail structure for Activity, not its web-agent-specific timeline as Hull's whole shell.

Mobbin native MCP results and downloaded high-resolution Replit/Browserbase images were inspected 2026-10-21. The Gumloop image was returned inline but not independently downloaded/inspected, so no design claim relies on it. Citations point to Mobbin canonical URLs, not expiring image URLs. These are visual references, not evidence of accessibility or runtime behavior.

## Structure and behavior

```text
Hull  [Project ▾]                    Search / command      ⌘K
Seats       Inbox 3       Work       Activity              Preferences

Project / seats list               Selected item / work surface
Pod                         ...    Seat, decision or work details
  Seat A       Working             Transcript, editor or decision form
  Seat B       Waiting             Status, provenance, actions
  Seat C       Dormant
```

- Keep project identity and selected project clear in every destination. Project switch does not silently switch the active work item's ownership or send a message.
- Persistent navigation exposes **Seats** and **Inbox** because they serve distinct questions: “what is my team doing?” and “what needs my decision?” Avoid mixing transient activity with required decisions.
- Main content uses a list/detail layout where useful. On narrower windows, selecting a row transitions to its detail with a visible Back route; never squeeze three fixed columns until text is unreadable.
- Status uses label plus icon/shape; timestamps state whether they are live, last observed or stale. Clicking a seat never wakes it. Detailed takeover semantics live in [seat view](seat-view-takeover.md).
- The palette is available from anywhere except when a modal/secure text input owns focus. It queries actions and permitted in-project entities without sending input. Results reflect permissions and active context; actions that are destructive or externally consequential are separately confirmed in their own detail flow.
- Empty palette shows the few most useful global actions plus recent safe destinations. A query groups matched actions and entities by type. Shortcut hints are aligned and standardized. No results provides recovery (clear query or search all projects) rather than an empty black hole.
- Opening/closing returns focus to the prior control. Selection remains keyed to item identity while async results refresh. Never allow a stale row index to launch a different action.

## Interaction states and accessibility

| State | Required behavior |
| --- | --- |
| Initial shell | Project and destination are visible; no item selected has a purposeful empty state with the next task links. |
| Loading / stale | Keep last known content with explicit stale timestamp and retry; do not render disconnected data as live. |
| Empty list | Explain what is empty and offer a relevant create/assign action if allowed. No fabricated seat activity. |
| Palette open | Focus query input; announce result count and selected row; support arrows, Enter, Escape and Tab; preserve previous focus on dismissal. |
| No matches | Plain “No results” with clear query and broaden search affordance. |
| Action unavailable | Explain why in row/detail and offer a safe route to the relevant project/seat; do not show a dead command. |
| Window narrow | Keep one primary hierarchy, scroll or transition between list/detail, never hide ownership or decision state. |

Use native platform conventions and provide visible focus and screen-reader names. Respect reduced motion. Do not require color, hover, precise dragging or a pointer-only route. Cmd+K is the macOS default suggestion, with platform-appropriate alternative and menu exposure. No command shortcut should intercept keystrokes while the terminal has focus unless the palette has explicitly taken focus.

## Acceptance scenarios for slice 04

1. User switches among Seats, Inbox, Work and Activity without losing project context or being forced into a mission/slice.
2. Global palette opens, searches and acts using keyboard alone; Escape restores exact previous focus; stale async results cannot move identity under the selection.
3. Palette actions and direct UI actions enforce identical authorization and safety. A shortcut does not bypass a confirmation or typing guard.
4. Project switch, empty state, disconnected/stale state, zero results and a narrow window remain understandable.
5. User can reach seat observation/takeover and decision inbox directly without remembering a command name.
6. No screen copies Zed app code; any future port records exact files, license and attribution in `docs/PROVENANCE.md`.

Unverified: no Hull UI or native screenshots exist in this slice; Mobbin visual inspection does not replace implementation screenshots. macOS focus/VoiceOver behavior and Zed-inspired patterns must be checked against the built app in slice 04.
