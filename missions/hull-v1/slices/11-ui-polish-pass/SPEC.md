---
id: OPR.99.0.17.11
slice: 11-ui-polish-pass
mission: hull-v1
status: active
stage: wip
created: 2026-10-25
intent: "Make every screen feel as good as the best agent apps: ChatGPT, Claude Code and the apps in the reference folder."
depends_on: ["OPR.99.0.17.10"]
---

# Slice 11: UI polish pass

Runs after slice 10 and before slice 12 in numeric order. Slices 01 to 10 keep their order. Tayo asked for this on 2026-10-25 after seeing rounded corners where there should be none (hover and selected fills) and a sidebar that still looks off.

Tayo, 2026-10-30: the bar is whether Hull is on the level of ChatGPT, Claude Code and the apps in `~/.openrig/workspace/reference` (Zeron, Zed, gpui-component, Hummingbird and the rest). The corner-radius rule is one small item, not the focus.

## Mini-requirements

1. **Screen by screen, side by side.** For each screen (sidebar, Hull chat, project home, seat view, New Work, Inbox, What Hull has learned, Routines, Settings, palette, onboarding), the designer puts a window-only capture next to the closest reference and names the biggest gaps: spacing, type, density, motion, empty and error states, keyboard feel.
2. **Fix the biggest gaps first.** The running list in PROGRESS is ordered by how much each gap hurts first use, with an owner per item. Small consistency items (corner radii, icon glyphs, alignment) ride along with the screen they belong to.
3. **Whole-app click-through.** The designer walks every screen in light and dark at 900 and 1280 wide once, by mouse and keyboard, and the result is a short list of anything left. Captures are window-only, never full-screen.

## Proof contract

- [ ] Every screen has a side-by-side comparison with its closest reference, and the gaps are on the PROGRESS running list with owners.
- [ ] Designer click-through of every screen in light and dark at both widths finds nothing left on the running list that a user of those apps would notice.
- [ ] Review approved, merged to main.
