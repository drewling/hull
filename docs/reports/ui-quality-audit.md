# Hull UI quality audit

design.designer, 2026-10-22. Requested by main.lead after Tayo said Hull "looks really bad". He is right.

## Verdict

At 1280 x 800, Hull is a fixture sidebar beside a mostly blank window. The only text in the main region is a centered developer note: "Seat details are coming in the next UI increment." It has no seat header, tabs, transcript, control bar or icons, and it is not connected to the runtime. The parts that do exist (sidebar, palette) are measured and keyboard-correct, but next to Zeron they look like a test pattern: 100 synthetic seats rotating through all six status colors, text characters standing in for icons, and a palette laid out like a two-column table.

There are two causes, and both are real:

- **UNBUILT.** Most of what makes Zeron look finished is planned for U4 to U6 (header, transcript, terminal, control bar, runtime data) and has not been built yet.
- **PROCESS.** Nine UI PRs merged with zero formal reviews, and only one of them had a screenshot in its body. Grading, mine included, checked measurable checklist rows on a stress fixture and never asked whether the screen looks like a finished app next to the reference. Known visual findings stayed open while PRs merged, and native grades came in after merge, sometimes hours later.

The UNBUILT gaps will close as the slice proceeds. The PROCESS gaps are the reason the app looks bad at every point along the way. Without fixing them, U4 to U6 will land the same way. The fixes are in [What this PR changes](#what-this-pr-changes).

## Method

- **Build:** `hull-app` debug at 6988ee0 (#113). Current `main` is ba81e85. Its only app change since then is #121, which touches focus handling in `shell.rs` and does not change pixels.
- **Capture:** the native app at 1280 x 800 and 760 x 480, light and dark, at 2x. The states were: populated, seat selected, palette with empty query, palette with "qa", palette with no matches, rail, no project, and disconnected. I took them with the new [`docs/scripts/ui-capture`](../scripts/ui-capture/README.md) while the owner was using the machine: no focus change and no wait for idle time.
- **References:** Zeron at `911ec56e412786f706f58b7d0bda5729c9d5d488` (MIT): `docs/screenshots/sidebar-layout/compact.png`, `detailed.png`, `docs/screenshots/command-palette/action-search.png`, `light.png`, `tabs-empty-state.png`. Zed is cited by source only, as in the brief.
- **Grading:** against [the workbench brief](../design/slice-04-workbench.md) and [the palette brief](../design/slice-04-palette.md), with a taste pass using the /impeccable critique and /hallmark audit methods. Every gap below was seen in a capture, not read from code. Where code is cited, it only explains the cause.

## Side by side

| | |
| --- | --- |
| Workbench, dark, seat selected, vs Zeron compact sidebar | ![](ui-quality-audit/01-workbench-dark.png) |
| Palette, dark, "qa", vs Zeron action search | ![](ui-quality-audit/02-palette-dark.png) |
| Palette, light, "qa", vs Zeron light | ![](ui-quality-audit/03-palette-light.png) |
| Workbench, light, vs Zeron detailed sidebar (dark only) | ![](ui-quality-audit/04-workbench-light.png) |
| Rail, dark, 760 x 480 | ![](ui-quality-audit/05-rail-dark.png) |
| Disconnected, dark | ![](ui-quality-audit/06-disconnected-dark.png) |
| No project, light | ![](ui-quality-audit/07-no-project-light.png) |

## Gaps

Severity reflects how much the gap drives "looks bad" at first sight: P1 is what anyone notices in the first second, P2 is what a designer notices, P3 is polish.

| # | Sev | What the capture shows | What the brief or reference has | Cause |
| --- | --- | --- | --- | --- |
| G1 | P1 | The main region is about 80% of the window and holds only the seat name and "Seat details are coming in the next UI increment." The area above it at title-bar height is blank. | A 48 px header (name, pod, model, status pill, cost, Control), a 32 px tab strip, transcript, and a 40 px control bar (brief 2, 5). Zeron shows a title row aligned with the traffic lights and content that fills the region. | **UNBUILT** (U4 to U6). **PROCESS:** developer copy shipped as visible product, and no rule stops placeholder text. |
| G2 | P1 | The app shows fixture data only. The default fixture is 100 seats named seat-003 to seat-099, and their statuses cycle Running, Waiting, Idle, Failed, Stale, You in strict rotation. The roster reads as a color test pattern. | Real seats from the runtime. A real roster is mostly Idle and Running, with the occasional Waiting. | **UNBUILT:** the runtime projection is U4, and `crates/app` does not call `hull-runtime` yet. **PROCESS:** the stress fixture was the only state anyone captured or graded, so nobody looked at a realistic roster. |
| G3 | P1 | No icons anywhere. The palette magnifier is the text glyph "⌕" at about 6 pt, the project chevron "⌄" is a text glyph that sits below the baseline, status glyphs are font characters (thin "×" for Failed), and palette rows have no icon slot. | Zeron uses one consistent line icon set (sidebar toggle, nav arrows, folder, filter, row icons, search). The palette brief asks for 16 px line icons and an 8 px status glyph in a 16 px slot. Workbench 4 asks for a disclosure chevron on group headers. | **UNBUILT:** `crates/app` has no icon assets or SVG path. **PROCESS:** P2-4 (glyphs) and the chevron finding have been in `proof/visual-review.md` since U2b, and four UI PRs merged after that without addressing them. |
| G4 | P1 | Every roster row has three text columns: name, status label and age, plus "2 held" on some. 100 rows of colored glyph plus label plus age read as a spreadsheet. | Zeron's rows are a title plus one muted right-aligned age, with status carried by a small mark. | **PROCESS:** my brief (workbench 4) chose an always-on status label for C10. That choice was never mocked and compared in pixels before it was built. Proposed brief change: show the label only for states that need attention (Waiting, Failed, Stale, You) and let the glyph carry Idle and Running. Glyph shapes already satisfy C10. REVISIT for lead. |
| G5 | P2 | The palette lays out as two fixed columns: the label on the left, and the context starting at the panel's midpoint ("Waiting · core · 2m"). Seat rows have no status glyph, and the age sits inside the context. | Palette brief row anatomy: `[16 icon][8][label][8][context][8][right slot]`. The seat context is "{pod} · {status}" and the age goes in the right slot. Zeron rows are icon, label, then right-aligned hints. | **PROCESS:** graded C17 Partial at #94 and merged anyway. Still open at #113. |
| G6 | P2 | The palette footer hints "↑↓ Navigate ↵ Open esc Close" are plain text. Only the field's `esc` is a keycap. | Workbench 7 and palette brief: keycaps in the footer, as in Zeron (boxed ↑ ↓, ↵, esc). | **PROCESS:** not graded. C23 covers behavior, not this look. |
| G7 | P2 | The palette with an empty query shows two actions and nothing else. It looks unfinished. | Empty query: "Actions" (the 5 most useful), then "Seats" (up to 5 recently selected). Zeron's light reference shows actions plus recent sessions. | **UNBUILT:** runtime actions come with U4 to U6. Recent seats is buildable now on the fixture. |
| G8 | P2 | The sidebar header is a bold "Hull ⌄" text label under the traffic lights, followed by a full-width hairline. There is no button affordance and no icon. | The project switcher is a button (workbench 2). Zeron: a toolbar row on the traffic-light line, then "All projects" with a folder icon, chevron and filter. | **UNBUILT** (C28 is an accepted v1 limit), plus the icons from G3. |
| G9 | P2 | Group headers ("core · 20") cannot collapse and have no chevron. The sidebar cannot be resized. | Collapsible groups with an attention dot when collapsed. Resizing between 200 and 360 px, persisted (workbench 2, 4). | **UNBUILT.** No PR or ticket claims them. |
| G10 | P2 | The palette panel always has a strong border and a large shadow in both themes. | C30: quiet surfaces, as in Zeron. | **PROCESS:** graded C30 Partial at #94 and merged. |
| G11 | P3 | After Return opens a seat, the selected row keeps the 2 px accent ring plus the `selected` fill. In light mode the saturated blue box is the loudest thing in the window. | The brief asks for a ring on keyboard focus. Zeron shows only a soft fill after activation. | **PROCESS** (brief taste call, mine): never compared in pixels. Consider a ring that fades once focus moves to the detail view, which needs G1. |
| G12 | P3 | The disconnected state turns all 100 rows into amber dotted "Stale" rows under the banner. It works but is heavy. | As the brief specifies. | Brief choice, and acceptable. Revisit after G4. |
| G13 | P3 | The no-project screen is plain: recent projects are text rows with no folder icon or path. | Zeron's empty states use an icon and a path line. | **UNBUILT** (icons, G3). |

The following are not gaps. These held up in today's captures: token colors match the brief in both themes (sampled `selected` #2a2a30 and #e2e2e6, sidebar #161618 and #f4f4f5, main #0f0f10 and #ffffff). The sidebar is 248 pt and rows are 28 pt. Palette placement (C15), the no-results state (C22), and rail mode at 760 x 480 also hold. Increase Contrast is now read from the system (`shell.rs:122`). That is from code, not a capture, because turning it on would change the owner's settings.

## Process causes

| # | Cause | Evidence |
| --- | --- | --- |
| R1 | **No pixel gate before merge.** | UI PRs #65, #70, #80, #82, #94, #102, #104, #113 and #121 all have 0 formal reviews. Only #65's body has an image. The PR template's "screenshots attached and reviewed against references" box is not enforced. |
| R2 | **Grades landed after merge.** | #94 merged at 18:44Z and its native grade came at 20:34Z. #113 merged at 21:45Z and has no native grade. By the time a finding is written, the next PR is already building on top of it. |
| R3 | **Grading the wrong thing.** | The checklist measures conformance (px, ratios, key paths). It never asks whether the screen looks finished next to the reference. `visual-review.md` records "Verdict: pass. Every U2c target is met." for a screen that is mostly blank. |
| R4 | **Partial treated as pass.** | C16, C17, C18, C23 and C30 were Partial at #94. P2-4 and the chevron finding have been open since U2b. All of these merged. |
| R5 | **Fixture-only, stress-only proofs.** | Every capture uses the 100-seat rotating fixture. No realistic roster was ever graded (G2). |
| R6 | **Specs graded by code read.** | C17 says "(from code)" for header, field and footer heights, and C29 was graded "From the code at 9e95895" while its captures waited. |
| R7 | **Capture waited for owner idle.** | The designer capture chain waited for 5 minutes of owner idle. One run (`states.sh`) waited 2 h 43 min. This was the main reason grades came after merges. It is fixed in this PR by `docs/scripts/ui-capture`, which captures at any time without focus. |
| R8 | **Slow per-PR local gate.** | Every seat runs the full-workspace fmt, Clippy and test locally. The build-load rules (one heavy cargo at a time, none above load 60) then queue a small UI PR behind other seats' store and runtime builds. Today a rebuild for this audit was deferred at load about 90. A slow gate pushes native checks out of the loop. |
| R9 | **The brief was never tested in pixels.** | My U2a brief set values and rules from references but never compared a mock to Zeron before ui.impl built it (G4, G11). |
| R10 | **The visible product comes last.** | The plan orders shell polish and keyboard paths (U2 to U3) before the header, transcript and control bar (U4 to U6). Every screenshot until then is a sidebar beside an empty canvas. This is a recommendation to the lead and is not changed here: give the next app PR a static seat header, tab strip and control bar on the fixture, so the main region stops being empty while the runtime work lands. |

## What this PR changes

- **[`docs/scripts/ui-capture/`](../scripts/ui-capture/README.md):** native capture at any time. The window is parked off screen, keys are posted to the process, and `screencapture -l` reads the window. No focus is taken and no idle wait is needed. Scenarios cover the workbench, states and the Tab order. The only hard requirement is an unlocked screen.
- **Slice-04 [PLAN.md](../../missions/hull-v1/slices/04-ui-and-seat-view/PLAN.md) "UI merge gate"** (R1 to R7, R9):
  - before merge, side-by-side captures against the pinned reference go in the PR body
  - designer sign-off as a GitHub review, based on pixels
  - an /impeccable and /hallmark taste pass
  - Partial counts as request-changes unless the lead logs an accepted limit
  - realistic plus stress fixtures
  - no developer placeholder copy
  - code-read rows are recorded as "Not graded"
- **[test plan](../qa/test-plan.md):** the screenshot gate and the per-PR local gate (R8). Seats check only the crates they touch on the pinned Rust 1.99.1 toolchain, and leave the full workspace to CI and the lead's pre-merge check.
- **[PR template](../../.github/pull_request_template.md):** a UI section that makes the gate concrete.

## Fix items for ui.impl

Ordered by how much each one helps first sight. Each comes back through the new gate.

1. Static seat header, tab strip and control bar on the fixture, with copy from brief 5 (G1, R10). Remove the "coming in the next UI increment" text.
2. A realistic default fixture: about 12 seats in 3 pods, mostly Idle and Running, with one Waiting and one Failed. Keep 100 and 1,000-seat capture rosters behind explicit `--capture-fixture populated --seat-count N --data-dir <scratch-dir>` flags (G2).
3. An icon set, drawn or SVG, with a license recorded in `docs/PROVENANCE.md`: magnifier, chevron, folder, sidebar toggle, and status glyphs at 8 px in a 16 px slot (G3, P2-4).
4. Palette row anatomy per the palette brief: icon or glyph slot, inline context, age in the right slot, and keycaps in the footer (G5, G6). Quiet panel edge (G10).
5. Recent seats in the empty-query palette (G7). Group disclosure chevrons and sidebar resizing (G9).

Brief changes for design.designer (me), in a separate PR after lead input: G4 status-label rule, and G11 ring after activation.

## Not verified

- Hover states, which need a real pointer. The capture tool cannot move it without taking the owner's cursor.
- The Tab order and focus-return captures (`tab.scn`) for #102 and #121. They are scripted and run in the U3 follow-up grade.
- Release build visuals. Captures are from a debug build, which renders the same pixels.
