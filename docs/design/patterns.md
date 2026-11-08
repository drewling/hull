# Shared patterns

Every screen builds from these. Each is one function in `crates/app/src/components/` (or `theme.rs` for tokens), used everywhere it applies. A PR that changes one names every screen that uses it (AGENTS.md). Visual bar: [plane-agent-chat](references/plane-agent-chat.jpg) and [snowflake-agent-edits](references/snowflake-agent-edits.jpg). Built with gpui-component `Button`, `Tag` and `Icon` (may adapt).

| Pattern | Shape | Where |
|---|---|---|
| **Screen header** | Row 1: title at `TITLE_SIZE` (page screens use `PAGE_TITLE_SIZE`; plain page titles using the shared size, line height and weight use `components::page_title`), then on the right an optional status chip, one primary button and an optional `...` overflow. Row 2: meta line at `META_SIZE` muted, " · " joined, unknown values left out. Padding `spacing::MD` x, `spacing::SM` y. Optional underline tabs on its bottom edge. | Seat view, project home, Inbox, Routines, What Hull has learned |
| **Status chip** | Pill (`rounded_full`), `CHIP_HEIGHT`, `META_SIZE`. A `STATUS_DOT_SIZE` dot in `status_mark_color`, then one or two words. Pending states swap the dot for `LoaderCircle`. Tooltip gives the sentence. Not clickable, so no hover. | Seat view header, Inbox detail |
| **Plan item** | One row, 28 px, `BODY_SIZE`. State icon at 14 px: `Circle` muted (next), `LoaderCircle` accent (in progress), `CircleCheck` muted (done, text muted), `TriangleAlert` waiting colour (blocked, reason on a second line in `META_SIZE` waiting colour). No state words. Row hover is full width and square. | Seat view plan strip, project home seat plans |
| **Message block** | You: a `raised` card, `SURFACE_RADIUS`, 1 px `border`, `spacing::SM` padding, no label. Assistant: plain body text on `bg`, no label, no card. Tool and system: one compact line, `LABEL_SIZE` role in `text_faint`, then a mono summary, which expands on click. `spacing::LG` between turns, no rules. | Seat view chat, Inbox context excerpt |
| **Button tiers** | Primary: gpui-component `primary()`, a high-contrast fill (near black in light, white in dark), one per screen. Accent is for state, not buttons. Secondary: 1 px `border`, `text`. Ghost: no border, `text_muted`, used for icon buttons with a tooltip. Danger: `status_error` text and border, filled only inside its confirm step. All `CONTROL_HEIGHT`, `CONTROL_RADIUS`, `META_SIZE`, with hover, pressed, focus and disabled tokens from `theme.rs`. A label is one or two words, never a sentence. | Every screen |

Before adding a sixth style of anything, use one of these or change this page in the same PR.

## Token scale

UI code never writes a raw size or colour. Every padding, gap, height, width, text size, radius and colour comes from `crates/app/src/theme.rs`. A value used by one component only (a chip's max width) may be a named `const` at the top of that file. `px(0.)`, `px(1.)` borders and computed sizes (`lines * LINE_HEIGHT`) stay as they are.

| Kind | Tokens |
|---|---|
| Spacing | `spacing::XXXS` 2, `XXS` 4, `ICON_GAP` 6 (icon to its label only), `XS` 8, `SM` 12, `MD` 16, `LG` 24, `XL` 32 |
| Text | `LABEL_SIZE` 11, `META_SIZE` 12, `BODY_SIZE` 13, `COMPOSER_INPUT_SIZE` 14, `TITLE_SIZE` 15, `PAGE_TITLE_SIZE` 22 |
| Heights | `CHIP_HEIGHT` 20, `CONTROL_HEIGHT_SM` 24, `CONTROL_HEIGHT` 28, `LIST_ROW_HEIGHT` 32, `PROJECT_HOME_ROW_HEIGHT` 36, `PALETTE_SEARCH_HEIGHT` 44 |
| Icons | `ICON_SIZE_SM` 12, `ICON_SIZE` 16, `STATUS_DOT_SIZE` 6 |
| Widths | `DIALOG_WIDTH` 420, `COMPOSER_MAX_WIDTH` 640, `CHAT_COLUMN_MAX_WIDTH` 720, `PROJECT_HOME_MAX_WIDTH` 880 |
| Radius | `CONTROL_RADIUS` 6 (controls), `SURFACE_RADIUS` 8 (cards, dialogs, popovers), `rounded_full` (pills). Rows are square. |
| Colour | `Theme` fields only. Modal scrim is `theme.overlay_scrim`. Clear fill is `gpui::transparent_black()`. No `rgba(0x...)` or `black().opacity()` outside `theme.rs`. |

Snap off-scale values to the nearest token, never add a token for one stray number:

| Found | Use |
|---|---|
| gap or padding 3, 5 | `XXS` 4 or `ICON_GAP` 6 (6 next to an icon) |
| 7, 9, 10, 11 | `XS` 8 |
| 14, 18, 20 | `SM` 12 inside a control, `MD` 16 for a screen edge, `LG` 24 for a dialog |
| text 9, 10 | `LABEL_SIZE` |
| text 14 outside the composer | `BODY_SIZE` |
| text 16, 17 | `TITLE_SIZE` |
| control height 26, 30 | `CONTROL_HEIGHT` |
| row height 30, 34 | `LIST_ROW_HEIGHT` |
| dialog width 400 to 460 | `DIALOG_WIDTH` |
| a dialog with `CONTROL_RADIUS` | `SURFACE_RADIUS` |

Worked example: `composer_pill.rs`, `components/status_chip.rs`, `shell/palette_rows.rs`, and the rename dialog, detail actions and disconnected banner in `shell.rs`. Remaining files, in order: `routines_view.rs`, `shell.rs`, `decisions_view.rs`, `shell/sidebar_rendering.rs`, `shell/project_home_rendering.rs`, `shell/sidebar_rows.rs`, `proposal.rs`, `seat_view.rs`, `transcript.rs`, then the rest by `rg -c 'px\([0-9]'`.

## Portable import notice

Shown above the main content of any screen after a portable project folder import succeeds or fails. Wording and actions are unchanged: the message, "Choose another folder" (primary, only when the import can be retried with another folder) and "Dismiss".

If a selected folder is rejected while another project change is still running, use this notice with the message "A project change is still in progress. Try opening this folder again when it finishes." and show only "Dismiss".

- **Alignment.** One notice at a time. It sits in the same centred content column as the screen below it, at `CHAT_COLUMN_MAX_WIDTH` (720 px) at most, with the same side padding, so its edges line up with the page title and sections. It is not inset by a separate margin that differs from the page.
- **Surface.** Bordered `raised` group with `SURFACE_RADIUS`, `spacing::MD` padding, body text in `text`. No status colour for a success.
- **Actions.** One row under the message, right-aligned. "Dismiss" is a compact ghost small button. When "Choose another folder" is shown it is the primary button, left of Dismiss, and also compact. Both are Tab stops with the normal focus ring, and Esc dismisses the notice when focus is inside it.
- **Layout check.** Light and dark, at 900 and 1600 wide, with a one-line and a three-line message.

## Wording

UI copy uses the user's words: what is happening to their work and what they can do. Scheduler, store and runtime terms (wake, admission, recovery, lease, obligation, hash, id) stay in logs and tooltips for support, never in labels or notices. A screen that needs a new status phrase adds it to its own spec table.
