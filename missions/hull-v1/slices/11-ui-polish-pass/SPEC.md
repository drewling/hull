---
id: OPR.99.0.17.11
slice: 11-ui-polish-pass
mission: hull-v1
status: active
stage: wip
created: 2026-10-25
intent: "Apply one radius rule and finish the sidebar so every screen looks consistent and first-time polished."
depends_on: ["OPR.99.0.17.10"]
---

# Slice 11: UI polish pass

Runs after slice 10 and before slice 12 in numeric order. Slices 01 to 10 keep their order. Tayo asked for this on 2026-10-25 after seeing rounded corners where there should be none (hover and selected fills) and a sidebar that still looks off.

Source of truth for scope: the designer's running list at https://github.com/tayoonabule/hull/pull/459#issuecomment-6392727093 (17 where, now, should-be lines, edited in place). Sidebar items 1 to 7 are slice 04 acceptance. Anything on that list already fixed under slice 04 drops out of this slice. This slice covers the rest, plus anything the designer finds later.

## Mini-requirements

1. **One radius rule, written down** in `docs/design/ia.md`: full-width rows and their hover, selected and focus fills are square. Controls use `CONTROL_RADIUS` (6). Floating or grouping surfaces use `SURFACE_RADIUS` (8, renamed from `POPOVER_RADIUS`, folding in `PROJECT_HOME_CARD_RADIUS` and `RAIL_RADIUS`). Pills use `rounded_full`. No raw pixel radii in app code.
2. **Every screen follows it.** Command palette and its result rows, project rename overlay, project home cards and skeletons, the new-work toast, composer card and chips, Routines rows, editor and delete confirmation, seat-view tabs, terminal, provider usage.
3. **Sidebar is finished.** Square full-width fills, one selected row (the open page), a clear selected versus hover step in light and dark, a square focus ring on seat rows, and the collapsed rail matches the expanded sidebar (fill plus accent bar, no outline box).
4. **Whole-app click-through.** The designer walks every screen in light and dark at 900 and 1280 wide once, and the result is a short list of anything left. Captures are window-only, never full-screen.

## Proof contract

- [ ] The radius rule is in `docs/design/ia.md` and a search of `crates/app` finds no raw pixel radii.
- [ ] Designer click-through of every screen in light and dark at both widths finds nothing left on the running list.
- [ ] Review approved, merged to main.
