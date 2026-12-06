# Hull app map

Live FigCraft is the visual specification. This file records the durable interaction
constraints that are not obvious from a frame. `GOAL.md` defines product behavior and
`theme.rs` owns visual tokens. The [motion guide](motion.md) covers animation and Reduce Motion.

## Navigation

The sidebar runs from Hull chat, through Inbox, to projects and the selected project's
seats. Its footer holds Away and Settings. It may collapse to the 48 px icon rail, but
does not disappear. The main area holds the selected destination.

- The selected project has the one rolled-up needs-you count. Project Home repeats it
  once as “N waiting in Inbox”. Seats do not carry waiting badges.
- A seat row has its role, then its current task when there is one. Only a confirmed
  working seat has a status dot.
- Agents manage teams. The manual team control is the provider and model for a seat.
- Unknown cost, count, and status remain unknown or loading. They never display as zero.

## Shared patterns

Use shared components, the spacing scale in `theme.rs` and gpui-component widgets.

- Page destinations use `PAGE_TITLE_SIZE`. Hull and seat chat use `TITLE_SIZE` in the
  centred conversation column.
- A header has a title, optional status, one primary action, and overflow. Metadata is
  muted and omitted when unavailable.
- User turns are raised bordered cards. Assistant text sits on the page surface. Tool
  and system details are compact and expandable.
- Use `CONTROL_RADIUS` for controls, `SURFACE_RADIUS` for cards and dialogs, and
  `COMPOSER_RADIUS` for composers. Do not introduce one-off radii or raw colours.
- Glass uses the shared primitive only where FigCraft shows glass. Other surfaces are
  solid.
- Labels describe the user's work and next action. Prefer project, seat, work, question,
  and model over implementation terms.

## Destinations

| Destination | Purpose |
| --- | --- |
| Hull | Coordinate work across projects in one conversation. |
| Inbox | Answer questions that block the team. |
| Project Home | Review active work, waiting questions, and completed results. |
| Seat and lead chat | Follow work and communicate with a specific agent. |
| Away briefing | Review recorded activity after returning. |
| Routines | Create, run, pause, and edit recurring work. |
| Settings | Manage providers, MCP, skills, learned profile, voice, and shortcuts. |
| Command palette | Find destinations and actions from the keyboard. |
| Empty project state | Add a project folder. |

## Interaction baseline

Every control has hover, pressed, focus, keyboard, and icon-tooltip behavior. Keep the
keyboard paths direct. Preserve the user's draft and loaded data through recoverable
failures, distinguish errors from empty states, and make retry actions repeat reads only
unless the user explicitly retries a safe write.
