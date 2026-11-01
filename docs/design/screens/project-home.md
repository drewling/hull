# Project home

User job: "What is this project doing and what's stuck?" Layout, section order and data sources are in [ia.md, Project home layout](../ia.md). This file is the build target for the Slice 11 fixes: row anatomy, the repeated-text rule, states and keyboard.

References: Linear project overview (single column, quiet rows, no right rail), Conductor workspace list (one row per unit of work, status first), Zed agent panel (muted meta line under a title). Learn only from Zed.

## Active work row

Two lines, `SPACING::MD` side padding, `SPACING::SM` vertical, 1 px `border` between rows, full-row hover and selected fill from `theme.rs`.

1. **Line 1.** Status dot (8 px, `status_*` token) in a fixed 16 px slot, title at `BODY_SIZE` truncating, then the status word right-aligned at `META_SIZE` in a fixed-width column (width of the longest status label, "Waiting on you", so the right edges line up down the page). Status color only on the dot, the word stays `text_muted`, except Failed in `status_error`.
2. **Line 2.** Meta at `META_SIZE`, `text_muted`, `·` separated: scope, pending obligations, running seats. Align line 2 with the title, not the dot.

### One fact, said once

- A row never repeats a phrase. If scope is unavailable, unknown or unsupported, drop the scope segment and show nothing in its place. Only show "Scope unavailable" once, in the Active work section header as a muted note ("Some scopes unavailable"), when at least one row lacks it.
- Drop a segment with nothing to say: no "No pending questions", no "No running seats". Show "1 question", "2 questions" and the seat names only when present.
- Seat names in line 2 are de-duplicated by seat. One chip per seat, never "Builder, Builder". Two seats with the same role show the task or a number: "Builder 1, Builder 2".
- A row with no meta segments is a single-line row. No empty line 2.

## Seats strip

Wrapping chips, 28 px high, `CONTROL_RADIUS`. Chip anatomy left to right: 8 px status dot, current task truncating to 200 px, role in `text_muted`. Chips share one fixed grid: equal width (minimum 180 px, grow to fill the row evenly), so columns line up across wrapped rows instead of ragged edges. Same seat appears once. Click opens the seat, hover and focus ring as other rows. "No current task" when unknown.

## Header, sections, rest

As in ia.md. Section headers are small-caps muted with a count, 32 px between sections. The page is one scroll, max width 880.

## States

- **Loading.** Real header name, skeleton rows per section with skeleton counts.
- **Error.** "Couldn't load this project" with a ghost small Retry in place of the sections, header stays. Per-section failure shows the same line inside that section only.
- **Empty.** "Nothing running here yet" with New work, no other sections.
- **Partial or unknown.** Render what is known. Unknown cost reads "Cost unknown", never $0. Unknown is a muted note once per section, not per row.
- **Long and many.** Long titles truncate with a tooltip of the full text. Active work shows 8 rows then "Show all N".

## Keyboard

J and K move through every row in page order, Enter opens, Cmd-N New work, Esc returns to the sidebar. Chips are in the same order, Tab reaches the first chip, arrows move across them.

## Evidence

Window-only light and dark frames from the shared dev build: populated with mixed statuses (running, waiting, failed), a row with unavailable scope, two seats sharing a role, long titles, and the loading, error and empty states. Stills do not show hover or keyboard focus, so include one frame with focus on a row.

Code: `crates/app/src/shell/project_home_rendering.rs`, `project_active_work_rendering.rs`.
