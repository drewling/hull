# Slice 04 visual review

Graded by design.designer against [the U2a brief](../../../../../docs/design/slice-04-workbench.md#8-visual-acceptance-checklist), 2026-10-21.

## U2 keyboard re-grade (P2-1, P2-7), 17:46Z

**Build:** the PR #94 head at 1f26e1c. origin/main has no `crates/app` commits that this build lacks, so the roster code is the same as main.

**Method:** keys are posted with `CGEvent.postToPid`, so the app never takes focus and the owner's session is untouched. Light theme native captures at 2x, shown at 1x.

| Item | Result | Evidence |
| --- | --- | --- |
| P2-7 overlay ring | **Pass** | At 760x480, Cmd-\ opens the overlay with focus and the ring on the selected row. Down moves the ring to seat-003. Escape closes the overlay and the ring returns to the matching rail glyph |
| P2-1 wide mode, Up/Down and Return | Pass | At 1280x800, Down draws the 2 px ring on the selected row. Return opens that seat in the detail pane |
| P2-1 wide mode, Tab traversal (C4) | **Not met** | The capture after Tab (`wide-tab.png`) is pixel-identical to the launch capture (`wide-launch.png`). PIL difference bbox is None. `crates/app/src/shell.rs` (line 121 on main, 317 at 1f26e1c) handles `tab` only while `sidebar_overlay` is true, so in wide mode the project switcher, roster and detail are never reached by Tab |

Wide captures in order: launch, Tab, Down twice, Return.

![](u2-kbd/wide-launch.png) ![](u2-kbd/wide-tab.png) ![](u2-kbd/wide-down.png) ![](u2-kbd/wide-return.png)

![](u2-kbd/rail-overlay.png)

Rail sheet, left to right and top to bottom: launch, Cmd-\, Down, Escape.

**Follow-up (queued to ui-impl after PR #94):** in both modes, Tab and Shift-Tab cycle through the project switcher, then the roster (ring on the selected row), then the detail. The ring appears only after keyboard input (P2-2).

**Still not verified:** dark mode (C7) and Increase Contrast on screen (C8). Both need an app-local appearance override, because the owner's system settings stay unchanged.

## PR #82 (U2d) at 3b88fe7

**Verdict: pass. Every U2c target is met.** Native light captures at 1280x800 (2x), 11:51Z, populated and disconnected, measured with PIL at 1x:

| Target | Result |
| --- | --- |
| Age edge | Every age ends at x 233.5 to 234, in both states. They align. |
| Long-row age | "provider-agent-20…" keeps "Idle 1h" |
| Glyph ink 8 px ±1 | 8.0 to 8.5 px for ●, ◐, ○, ×, ◌ and ■, centered at x 19.25 (× at 19.75) |
| Idle vs Stale in grayscale (C10) | Pass. ○ is solid and ◌ is dotted, and the disconnected roster now reads clearly as Stale |

![](pr82/roster.png) ![](pr82/roster-gray.png) ![](pr82/disconnected.png)

**Still not verified:** the keyboard path and the overlay ring (P2-1, P2-7), because the screen is locked. Dark mode (C7) and Increase Contrast on screen are also unverified, because checking them changes the owner's system settings.

## PR #80 (U2c) at 599bdd8, merged as a16bdbc

Native light captures at 1280x800 (2x), taken 11:35Z. The static window captures work while the screen is locked. Keys and resizes do not.

**Verdict: no P1s, but two U2c targets are not met.** The columns and the Increase Contrast wiring are in. The age edge and the glyph ink are still off. Both are fixed by the measured patch below.

![](pr80/roster-599bdd8.png) ![](pr80/roster-599bdd8-gray.png)

| Item | Result | Measured |
| --- | --- | --- |
| Separate label, held and age columns | Done | Label, then "2 held", then age, in that order, with no ⏸ glyph |
| Age edge at x 236 | **Not met** | Each row is only as wide as its content, so the ages end at different x: 189.5, 131, 163.5, 159.5, 150 (1x). Cause: the row has `mx(4)` and no `w_full`, so `flex_1` on the name has no width to fill |
| Long name keeps its age (P2-5) | **Not met** | "provider-agent-20261021…" pushes out its age column. The 1h is missing from the row |
| Glyph ink 8 px ±1 | **Not met** | Ink at 1x: ● 6.5, ◐ 6.5, ○ 6.5, × 4.0, ◌ 5.0, ■ 6.0. Font size 8 is not 8 px of ink |
| Idle vs Stale in grayscale (C10) | Weak pass | ○ and ◌ differ in grayscale, but ◌ at 5 px of ink in amber reads as a faint dot |
| Increase Contrast (P2-3) | Wired, not visually verified | Reads `NSWorkspace` and has palette tests. Not toggled, because that changes the owner's system setting |
| Keyboard path, overlay ring (P2-1, P2-7), dark mode (C7) | Not verified | Screen locked, and dark mode would change the owner's system setting |

**Proposed fix, measured natively on the same head.** The patch is in `~/.openrig/reports/hull/u2c-fix-proposal.patch` and has three parts:
- Move the 4 px inset to the list container and give the row `w_full`.
- Truncate names at 18 characters so the name, label and age fit in 248 px.
- Set the glyph font sizes to `× 16, ■ 11, ◌ 19, others 10`.

Result: every age ends at x 233.5 to 234 (1x), every glyph measures 8.0 to 8.5 px of ink centered at x 19.25, and the long row shows "1h". The name keeps 18 characters, not 24. That trades the brief's 24 for keeping the age on the row. I am recording the change in the brief. REVISIT if wider sidebars should allow more characters.

![](pr80/proposed-fix.png) ![](pr80/proposed-fix-gray.png)

## PR #70 (U2b) at b4cb604

**Re-grade at dc68d1b (10:46Z): P2-2 fixed.** In native launch captures, no row shows a focus ring at launch, in either the populated or the disconnected state. ![](pr70/launch-no-ring.png) The code adds a `keyboard_navigation_active` flag. Key navigation sets it, a mouse click clears it, and a unit test covers it. That the ring appears after a key press is **not verified natively**: the screen is still locked. The other open items are unchanged at this head.

**Verdict: no new P1s.** Of the 23748c5 findings, U2b closes P2-0, P2-6 and the banner P3. Four P2s are still open (P2-2, P2-3, P2-4, P2-5). The keyboard items (P2-1, P2-7) are **not verified**: the owner's screen locked at 10:35Z, and synthetic keys and window resizes do not reach a locked session. The wide-mode capture after Tab, Down and Return is identical to the launch capture, so that run proves nothing either way. I will re-run the keyboard path when the screen is unlocked.

**Method.** I built b4cb604 natively and launched it in my own worktree. I captured the window with `screencapture -l` at 1280x800, light mode, for the populated, no-project, error, no-seats and disconnected states.

| Item | Result | Evidence |
| --- | --- | --- |
| P2-0 long names (C5 visual) | Fixed | "provider-age…y-long-name" middle-truncates at 24 characters. The status and age stay on the row. ![](pr70/roster-crop.png) |
| Glyph slot | Fixed | Every name starts at the same x. The glyph sits in a fixed 16 px slot |
| P2-6 error buttons | Fixed | Retry is the primary button and "Choose another project" is secondary. ![](pr70/states.png) |
| Banner P3 | Fixed | The disconnected banner has the amber left rule |
| C5 accessibility label | Blocked, documented | GPUI 0.2.2 has no accessibility API (`docs/reports/u2b-accessibility.md`). The tooltip text is built, but hovering could not be verified on a locked screen. Accept as a documented v1 limitation with REVISIT, which the lead is recording |
| P2-2 ring at launch | Open at b4cb604, fixed at dc68d1b | The first row ("impl") shows the focus ring at launch with no key pressed. This happens in both populated and disconnected states. The ring should appear only after keyboard input |
| P2-3 Increase Contrast | Open | `shell.rs:135` still passes `false` |
| P2-4 glyph shapes | Open, worse when disconnected | Stale `◌` is still about 5 px. In the disconnected state every row is Stale, so the roster shows almost no visible glyphs |
| P2-5 row columns | Open | The status and age still follow the name inline. In the long-name row the age ("1h") ends at x 246 of the 248 px sidebar. "idle" still appears as an age |
| P2-1, P2-7 keyboard and overlay ring | Not verified | Screen locked. The code adds a focus handle for overlay rows and a `keyboard_focused` ring |
| C7 dark / live switch | Not verified | Needs dark captures |

## PR #65

**Re-grade at 159b31c (2026-10-21 09:51Z): both blockers fixed, no merge blockers remain.** I built and launched the fix head natively and captured it with the same method.
- **P1-1 fixed.** Measured row pitch is 28.0 px for every seat row. The selected row's background stays inside its own row. ![](pr65/regrade-rows-28.png)
- **P1-3 fixed.** In rail mode at 760x480, Cmd-\ opens the 248 px overlay at full window height with the grouped roster, and the selected row is highlighted. Escape closes it and leaves the ring on the rail glyph. Frames: rail, Cmd-\, Down, Escape. ![](pr65/regrade-overlay-strip.png)
- **New U2b item, P2-7.** Inside the overlay, Down moves the rail index (the ring is on the next glyph after Escape), but no focus ring is drawn on overlay rows while it is open. This belongs with P2-1, the wide-mode focus path.

All other findings below are unchanged and stay U2b proof items.

### Original grade at 23748c5

**Verdict: two merge blockers (P1-1, P1-3).** Both are small rendering bugs that ship broken behavior. Everything else, including C5 truncation (P2-0), moves to U2b as proof items, per the lead's 09:23Z rule. The theme tokens, sizes and state copy already match the brief.

**Method.** I built the PR head in my own worktree and launched the native window. I captured it with `screencapture -l <window>` at 1280x800, at 800x600 (rail) and at 760x480 (minimum). I also captured all five `HULL_FIXTURE_STATE` states and the rail keyboard path (Down, Down, Return, Cmd-\, Escape, Tab). I measured pixels in the Retina captures with PIL. The key captures are in `pr65/`. All captures are in light mode. I did not switch the system appearance on the owner's machine.

### Findings

**P1-1 Seat rows render 24 px, not 28, and overlap.** `uniform_list` sizes every item from item 0, and item 0 is a 24 px group header. Measured row pitch is 24.0 px. The selected row's background spills onto the next row (`crop-top.png`). Fix: give group headers the same 28 px height, or render the groups outside the uniform list. For example, use one `uniform_list` per group, or `list` with variable heights.

**P2-0 (U2b, not a blocker) Long names clip and push the status off the row (C5).** `provider-agent-20261021-very-long-name` is cut at the sidebar edge with no ellipsis, and its "Idle" label and age disappear. Wide rows have no tooltip. The brief (section 4) asks for:
- end truncation with an ellipsis (middle truncation only for names that end in an index or ID)
- the full name in a tooltip and in the accessibility label
- a status column and age that never get pushed out

**P1-3 Cmd-\ overlay is empty (C4).** In rail mode Cmd-\ opens a 248 px panel that shows only the "Hull" header strip, with no roster, because the absolute container has no height. It needs `h_full()` (or top plus bottom 0) and focus on the selected row. Escape does close it.

**P2-1 No keyboard path in wide mode (C4).** Seat rows are not focusable, Tab shows nothing, and Up and Down move `rail_index` with no visible ring at 1280 wide. C4 needs a full Tab traversal at 1280x800. In rail mode, Up, Down and Return work and the ring follows the glyph, which is good.

**P2-2 Focus ring always shows on rail glyph 0 at launch.** It should appear only after keyboard focus. The ring is also drawn as an inside border, while the brief asks for a 2 px ring with a 1 px offset (P3 part).

**P2-3 Increase Contrast is hard-wired off (C8).** `shell.rs:66` passes `false`. Read `NSWorkspace.accessibilityDisplayShouldIncreaseContrast` and re-render on change. The `Theme` already supports it.

**P2-4 Status glyphs are font characters of uneven size (C2, C10).** Stale `◌` renders about 5 px and does not read as dashed. In grayscale it reads as a smaller Idle circle. Failed `×` is a thin text glyph. Draw 8 px shapes (filled circle, half circle, hollow circle, dashed circle, square, cross) so they share one size and stay at least 3:1.

**P2-5 Row layout does not follow section 4.**
- Secondary indicators and age should be right-aligned in fixed columns. They currently follow the name inline.
- The held count should read "⏸ 2 held".
- Age shows "idle" for some seats ("Waiting idle", "You idle"), which uses a status word as an age (C13). Show a time, or nothing.

**P2-6 Error state has two primary buttons.** "Retry" should be the primary (accent) button and "Choose another project" a secondary one (`hover` fill, `text`).

**P3s**
- The selected row name is not weight 600.
- There is no hover state on rows.
- Group headers have no disclosure chevron.
- The disconnected banner lacks the amber left rule.
- The "⌄" after the project name sits below the baseline. Use a 16 px chevron icon.
- The tooltip uses radius 6 with no border or shadow. The brief says floating layers get radius 10, a shadow, and in light mode a 1 px `border`.
- "Seat details are coming in the next UI increment." is internal wording. Use "Select a seat to see its activity" until the detail view lands.

### Screenshots

- 1280x800 light: ![](pr65/light-1280.png)
- Row overlap and clipped name (P1-1, P2-0): ![](pr65/crop-top.png)
- Rail at 760x480 (C6): ![](pr65/light-rail-760x480.png)
- Rail keys: Down Down Return, then Cmd-\ (empty overlay, P1-3), Escape, Tab: ![](pr65/rail-kbd-strip.png)
- Section 6 states (no project, loading, error, no seats, disconnected): ![](pr65/states.png)
- Grayscale roster (C10): ![](pr65/gray-roster.png)

### U2b proof items

P2-0, P2-1 through P2-6, and the P3s above. Also attach dark captures and a live appearance-switch recording for C7.

### Checklist

| # | Result | Evidence |
| --- | --- | --- |
| C1 Text contrast | Pass (light, rendered) | `text_muted` renders #52525a on #f4f4f5. Token values were already computed |
| C2 Non-text contrast | Partial | Stale glyph too small (P2-4). Focus ring #3651d4 is visible |
| C3 Tokens only | Partial | Colors and sizes are tokens. Row 24 px (P1-1) and tooltip radius are off |
| C4 Focus visible | Fail | P1-3, P2-1, P2-2. The rail Up, Down and Return path works |
| C5 Truncation | Fail | P2-0 |
| C6 Minimum size | Pass | `light-rail-760x480.png`: the rail appears below 960 and nothing clips |
| C7 Appearance | Not verified | Code subscribes to appearance changes. I did not toggle the system setting. Please attach a dark capture and a live-switch recording |
| C8 Increase Contrast | Fail | P2-3 |
| C9 Reduce Motion | Pass | Nothing animates |
| C10 Not color-only | Partial | Grayscale capture: glyph plus label works, except Stale vs Idle (P2-4) |
| C11 Human control | N/A | There is no detail view yet. Rows show the violet "You" square |
| C12 One primary signal | Pass | One glyph and at most two secondaries per row |
| C13 Copy | Partial | No em dashes, and the state copy matches section 6. "idle" age and the placeholder line need fixing (P2-5, P3) |
| C14 Density | Pass | About 30 rows visible at 1280x800. That still passes at 28 px rows (about 26) |

After a fix push, I will re-run the same captures and re-grade.
