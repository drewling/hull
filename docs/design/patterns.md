# Shared patterns

Every screen builds from these. Each is one function in `crates/app/src/components/` (or `theme.rs` for tokens), used everywhere it applies. A PR that changes one names every screen that uses it (AGENTS.md). Learned from Zed's `agent_ui` thread view and title bar (learn only) and gpui-component `Button`, `Tag` and `Icon` (may adapt).

| Pattern | Shape | Where |
|---|---|---|
| **Screen header** | Row 1: title at `TITLE_SIZE` (page screens use `PAGE_TITLE_SIZE`), then on the right an optional status chip, one primary button and an optional `...` overflow. Row 2: meta line at `META_SIZE` muted, " · " joined, unknown values left out. Padding `spacing::MD` x, `spacing::SM` y. Optional underline tabs on its bottom edge. | Seat view, project home, Inbox, Routines, What Hull has learned |
| **Status chip** | Pill (`rounded_full`), 20 px high, `META_SIZE`. A 6 px dot in `status_mark_color`, then one or two words. Pending states swap the dot for `LoaderCircle`. Tooltip gives the sentence. Not clickable, so no hover. | Seat view header, project home seat strip, Inbox detail |
| **Plan item** | One row, 28 px, `BODY_SIZE`. State icon at 14 px: `Circle` muted (next), `LoaderCircle` accent (in progress), `CircleCheck` muted (done, text muted), `TriangleAlert` waiting colour (blocked, reason on a second line in `META_SIZE` waiting colour). No state words. Row hover is full width and square. | Seat view plan strip, project home seat plans |
| **Message block** | You: a `raised` card, `SURFACE_RADIUS`, 1 px `border`, `spacing::SM` padding, no label. Assistant: plain body text on `bg`, no label, no card. Tool and system: one compact line, `LABEL_SIZE` role in `text_faint`, then a mono summary, which expands on click. `spacing::LG` between turns, no rules. | Seat view chat, Inbox context excerpt |
| **Button tiers** | Primary: gpui-component `primary()`, a high-contrast fill (near black in light, white in dark), one per screen. Accent is for state, not buttons. Secondary: 1 px `border`, `text`. Ghost: no border, `text_muted`, used for icon buttons with a tooltip. Danger: `status_error` text and border, filled only inside its confirm step. All 28 px high, `CONTROL_RADIUS`, `META_SIZE`, with hover, pressed, focus and disabled tokens from `theme.rs`. A label is one or two words, never a sentence. | Every screen |

Before adding a sixth style of anything, use one of these or change this page in the same PR.
