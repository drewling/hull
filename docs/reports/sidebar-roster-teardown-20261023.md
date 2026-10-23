# Sidebar and roster teardown, 2026-10-23

Read-only brief for the UI implementation seat. Sources: Zeron `c044870`, gpui-component `47ae1ef`, Zed `9e84b06`. These commits were not present on the machine that wrote this brief, so the file references below were not re-checked against them. Licences: Zeron MIT at root (its `crates/ui` subtree is not yet checked, so Zeron is look-only), gpui-component Apache-2.0, Zed GPL-3.0 app crates with Apache-2.0 GPUI. Zed is study only. Zeron and gpui-component may inform code once the Zeron subtree check is done.

## 1. Width and collapse (gpui-component)

- A sidebar has three collapse modes: icon, offcanvas and none. Icon mode collapses to a fixed icon width. Offcanvas slides out and releases its layout width. None ignores collapse.
- The default expanded width is a named constant, `DEFAULT_WIDTH`, and the collapsed icon width is `COLLAPSED_WIDTH`. The file sets the default expanded width to 255 px, and the collapsed width to 48 px. The slice 04 brief gives 248 px for the same default. The two values disagree and are not resolved here.
- The width is read from the element's style. A width that is not an absolute pixel value falls back to no fixed width. Hull should follow the same pattern: a single expanded width token, with the layout width separate from the animation state.
- Collapse animates over a 200 ms transition (not re-checked against the clone). The offcanvas path keeps the child rendered until the hide finishes, so a hidden sidebar does not leave an orphan layout.

Hull implication: the slice 04 brief already sets the 248 px default (not re-read here). Keep it as one token. Offcanvas hide should release layout width, not only slide the element.

## 2. Drag to a section (Zeron)

- Dragging a session onto a section uses an `on_drop` handler with a session drag payload.
- Section reorder computes a drop index from the lifted section's top edge against the midpoint of each sibling. A sibling's midpoint is crossed when the dragged top passes it. Siblings above the source use the top edge, siblings below use the bottom edge.
- Pin and section writes are serialised per attachment. Only one write is in flight. Later drops queue and apply in order. An optimistic overlay shows the queued result but is never authoritative. Stale replies are discarded when the profile or connection changes.

Hull implication: the single-writer queue and the overlay pattern fit Hull's queue and inbox model well. Hull should not adopt the drop geometry as is without a test that covers the 12 px section top pad.

## 3. Roster rows and status (Zed and Zeron)

- Zed's project panel takes its default width from a settings value (`default_width`), not a constant in code. It also reads `indent_size` and `item_height` from settings, and draws indent guides at a fixed left offset. Hull's roster should use the same split: tokens in one place, layout code reads them.
- Zeron's session lanes map subagent status to an indicator. `Done` and `Failed` both end a run, and `Failed` maps to an errored indicator, so the terminal states are distinct from in-progress.

Hull implication: the brief already limits roster status words to Waiting, Failed, Stale and the rest. Keep one indicator per state, and make the terminal states visibly different from running.

## What this brief does not establish

- Zed's actual default panel width value. The file reads it from settings, and the settings default was not read.
- Whether Zeron's `crates/ui` subtree is MIT. It is not checked yet, so no code is adapted from it until it is.
- Pixel-level spacing, colour and motion values. The UI implementation work should take those from the slice 04 workbench brief and the Mobbin references, not from this teardown.

## Writing checks

0 em dashes, 0 prose semicolons. No local paths, seat names or session identifiers.
