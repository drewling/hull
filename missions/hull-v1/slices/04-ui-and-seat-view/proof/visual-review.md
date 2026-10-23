# Slice 04 visual review

Graded by design.designer against [the U2a brief](../../../../../docs/design/slice-04-workbench.md#8-visual-acceptance-checklist), 2026-10-21.

Grading scale from 2026-10-22: Pass, Fail or Not graded ([UI merge gate](../PLAN.md#ui-merge-gate-added-2026-10-22)). "Partial" rows in the older sections below predate that rule. Read each one as a Fail on the part marked "Not met" or "Still open", and treat it as an open finding until a later section closes it.

## U3 open items for ui.impl, 2026-10-22

These are the U3 findings that are still open after #130. Each one closes only with a native re-grade (2 valid runs) recorded in a section below. Owner: ui.impl. Status here is updated by the designer when a fix PR is graded.

| ID | Item | Brief rule | Evidence | Status |
| --- | --- | --- | --- | --- |
| U3-1 | Wide palette seat pick: the ring stays on the old row. It should move to the picked seat's row or to the detail | Palette 2, focus return: going to a seat focuses that target | [pick-wide.png](pr130/pick-wide.png) | Closed by R10 at 9259ba0 ([grade](#r10-static-seat-detail-at-9259ba0-branch-head-3fe17c9-native-grade-2026-10-22)). Still fixed at cb5d33b ([R10-1 grade](#r10-1-rail-keyboard-path-pr-192-at-cb5d33b-native-grade-2026-10-22)) |
| U3-2 | C29 disconnected: seat rows in the palette are unavailable. Seats stay pickable read-only, only Seat and Run actions are blocked. A single Stale seat stays pickable too | Palette 6.5 | [c29-disconnected.png](u3-followup/c29-disconnected.png) | Closed by #209 at 2899365 ([grade](#c29-disconnected-palette-pr-209-at-2899365-native-grade-2026-10-22)), merged |
| U3-3 | C8 Increase Contrast cannot be graded without changing the owner's system setting. Add a `HULL_INCREASE_CONTRAST=1` override like `HULL_APPEARANCE` | Workbench 3.1, C8 | Not graded in [U3 follow-up](#u3-follow-up-102-104-113-121-on-main-native-grade-2026-10-22) | Closed by #211 (merged 02d8077). C8 Pass at 759c9b6 and re-graded Pass at merge head d0787c7 ([grade](#c8-increase-contrast-pr-211-native-grade-2026-10-22)) |
| U3-4 | C17 palette seat row: status glyph in the icon slot, context "{pod} · {status label}" and a right-aligned tabular age slot. Today the age sits inside the context string | Palette 3, workbench 7 | `palette.rs` `palette_seat_result` builds "{status} · {pod} · {age}" (read from code, Not graded) | Open, glyph slot in the Lucide PR |
| U3-5 | Wide Toggle sidebar (Cmd-\ and palette) switches the sidebar to overlay mode instead of hiding it | Workbench 2, C6 (wide rule from #132) | [focus-wide.png](pr130/focus-wide.png) frame 3 | Fixed in #246, Pass at 2a597a1 ([grade](#u3-9-re-grade-pr-246-at-2a597a1-native-grade-2026-10-23)) |
| U3-6 | Runtime disconnected: opening any seat removes the "Lost connection to the Hull runtime" banner, so last-known state shows with no stale signal. Already on main d4a764a from the sidebar, not caused by #209. Fix: render the banner above the main region whenever the runtime is disconnected | Workbench 6, runtime disconnected | [main-sidebar-open-light-1280x800.png](c29/main-sidebar-open-light-1280x800.png) | Closed by #221 (merged 77b1bc6). Pass at b779eda, re-graded Pass at merge head ee50109 ([grade](#u3-6-disconnected-banner-pr-221-at-b779eda-native-grade-2026-10-22)) |
| U3-7 | At 760 x 480 the disconnected banner text starts under the third traffic light. Already on main 686c4f8. Fix: in rail mode, start the banner after the traffic-light inset (about 72 px) | Workbench 6, C6 | [u36-rail-overlap-dark-760x480.png](u36/u36-rail-overlap-dark-760x480.png) | Fixed in #243, Pass at 4361fb3 ([grade](#u3-7-rail-banner-inset-pr-243-at-4361fb3-native-grade-2026-10-23)) |
| U3-8 | Mouse clicks draw the 2 px focus ring around the whole detail pane and the Terminal tab. The ring should be focus-visible: none on launch, none after a click, shown after arrow keys, hidden again by the next click | Workbench C4, focus ring is keyboard-only | Owner report on signed 7d41edd, populated, wide. Posted clicks cannot reach the parked capture window, so the grade uses one on-screen session on the fix head | Fixed in #229, Pass at 2bb9d2d ([grade](#u3-8-focus-visible-ring-pr-229-at-2bb9d2d-native-grade-2026-10-23)) |
| U3-11 | Stale seat detail header has the "Stale" pill but no "Last updated {age} ago" line. Seen on main 7d41edd in light and dark at 1280 x 800 and 760 x 480, 2 runs each with identical hashes: open `seat-010` (Stale, 1h) with `stale.scn`. Fix: add the line under the header title for Stale seats, using the seat's age | Workbench 6, seat stale | [u311-stale-header-4configs.png](u7b/u311-stale-header-4configs.png) | Open |
| U3-12 | About window has no app icon. Dock icon and bundle pass | macOS About convention | [u312b-about-before-after.png](u312/u312b-about-before-after.png) | Fixed in #258, About light and dark Pass, Dock in all six icon styles Pass at a346406, merged 449f7de ([grade](#u3-12-dark-about-and-dock-icon-styles-pr-258-at-a346406-native-grade-2026-10-23)) |
| R10-1 | Rail mode (below 960 px): no keyboard path to the detail, so the Transcript and Terminal tabs and Cmd-1/2 are unreachable. Return on a rail glyph should move focus to the detail | Workbench C4 rail path, C6 | [rail-detail.png](r10/rail-detail.png), frames hash-identical | Closed by #192 at cb5d33b ([grade](#r10-1-rail-keyboard-path-pr-192-at-cb5d33b-native-grade-2026-10-22)), merged as acb3e78 |

## U3-12 dark About and Dock icon styles, PR #258 at a346406, native grade, 2026-10-23

Same signed a346406 bundle as the re-grade below. #258 merged as 449f7de with no change under `crates`, `assets` or `scripts`, so no new build was made. The advisor asked for the rest of the icon to be graded, and the lead gave a GO to change system settings and restore them. Original values, recorded before the session: dark mode off, `AppleIconAppearanceTheme` `RegularDark`, Dock autohide on. 09:21 to 09:30Z, with the user idle. Dark About was captured with the system in dark mode. The Dock was captured per icon style with the system in light mode and autohide turned off, because a hidden Dock does not render. Each style was set with `AppleIconAppearanceTheme` and a Dock restart. Captures were taken by window id (About) and by the Dock item's own frame (Dock). Hull was quit after every run. All three settings were restored at 09:30Z and read back as dark mode off, `RegularDark`, autohide on.

Runs: About dark 2 runs, hash-identical. Dock 2 runs per style, hash-identical for five styles. TintedLight run 1 differed from run 2 by at most 1 level out of 255. Two extra runs matched run 2, so TintedLight is graded on runs 2 to 4.

**Verdict: Pass.**

| Check | Result | Grade |
|---|---|---|
| About, dark | dark window, icon at the top, "Hull", description and version all legible. Same layout as light | Pass |
| About icon in dark | About shows the default rendition in both appearances, because it is a fixed PNG. The ictool Dark rendition of this icon is nearly identical to Default, so this reads correctly. The light and dark Dock captures are close too | Pass |
| Dock, Default (RegularLight) and Dark (RegularDark) | matches the ictool Default and Dark renditions | Pass |
| Dock, tinted light and dark | the system tints the icon, H and bands stay readable. It uses the owner's blue accent, so the hue is different from ictool's default purple tint. That is expected | Pass |
| Dock, clear light and dark | matches the ictool ClearLight and ClearDark renditions, H readable | Pass |

Boards: [Dock in six styles vs ictool](u312/u312c-dock-styles.png) (top row: Dock capture cropped square around the whole tile, above the running dot, and upscaled from 2x, so softer than on screen. Bottom row: ictool. The first board cut the tile's bottom edge in the crop, the raw captures were whole), [About light and dark](u312/u312c-about-light-dark.png).

## U3-12 re-grade, About, PR #258 at a346406, native grade, 2026-10-23

Exact head a346406, Rust 1.99.1 release build under `cargo-gate` (09:10:24 to 09:11:36Z, raw binary sha256 `898518c3...ea4c`), packaged with the PR's `scripts/macos/package-app.sh` and signed with `docs/scripts/sign-dev app` (codesign valid, meets its designated requirement, `com.hull.desktop`, team `WD745N3YA9`). Launched in the background under the lead's standing GO, 09:14:52 to 09:15:10Z. About was opened with an Accessibility press on "About Hull", so Hull never took focus. Captured by window id, 2 runs with identical hashes (`6e51505e`). The app was quit after each run. No provider, Keychain or live-proof path was touched. Two earlier attempts in the same session are discarded: the first matched "About This Mac" in the Apple menu and opened System Information, which was quit at once, and the second captured nothing because of a script parse error. The system appearance was light.

**Verdict: Pass for About in light.** The finding from 171c8d3 is fixed.

| Check | Result | Grade |
|---|---|---|
| About, light | app icon at the top, then name, description and "Version 0.1.0". Icon ink is 146 x 146 px at 2x inside the 88 pt frame, centered within 0.5 px. Sharp, no scaling blur | Pass |
| Icon is the shipped artwork | `assets/icon/about.png` (256 px) is pixel-identical to the reference `actool` compile's `icon_128x128@2x.png`, so About shows the same compiled icon as the Dock, not a separate export | Pass |
| Bundle unchanged since 171c8d3 | bundled `Hull.icon` identical to the 171c8d3 bundle, `Hull.icns` byte-identical to the reference compile, `Assets.car` has the same asset count, plist keys `Hull` and `Hull`. The Dock, source, assets and plist Pass from 171c8d3 carries over on this evidence | Pass |
| About, dark | release builds ignore `HULL_APPEARANCE`, and the designer does not change the system appearance | Not graded |
| Dock in dark, tinted and clear | needs a system icon-style change | Not graded natively |

About is an app-drawn GPUI window, not the system About panel. That is fine for this row. Dark About will be graded in mission-close row 13 with the system set to Dark under a lead GO. Board: [before 171c8d3 and after a346406](u312/u312b-about-before-after.png), [About light at a346406](u312/u312b-about-light.png).

## U3-12 app icon and About, PR #258 at 171c8d3, native grade, 2026-10-23

Exact head 171c8d3, Rust 1.99.1 release build, packaged with the PR's `scripts/macos/package-app.sh` and signed with `docs/scripts/sign-dev app` (codesign valid, meets its designated requirement). Launched in the background with the lead's GO, 08:24 to 08:26Z. About was opened with an Accessibility menu press, so Hull never took focus. Both windows were captured by window id, 2 runs each with identical hashes. The app was then quit from its menu. No provider, Keychain or live-proof path was touched. The system appearance was light during the session.

**Verdict: Fail.** The About window shows no app icon.

| Check | Result | Grade |
|---|---|---|
| Source fidelity | bundled `Hull.icon` is byte-identical to the Hull-Icon source | Pass |
| Build outputs | `Assets.car` has the same 27 assets and appearances as a reference `actool` compile (light, dark and tintable stacks, 7 icon images). Only the flattened PNG names and digests differ. `Hull.icns` is byte-identical to the reference. `CFBundleIconName` and `CFBundleIconFile` are both `Hull` | Pass |
| Dock, native | Liquid Glass icon in the Dock, same shape, H, chevron bands and orange to dark gradient as the ictool render. The board upscales the 2x Dock crop, so it looks softer than on screen | Pass |
| About, light | window opens from the Hull menu with name, one-line description and "Version 0.1.0", all legible. No app icon. The standard macOS About panel leads with the icon | Fail |
| About, dark | release builds ignore `HULL_APPEARANCE`, a relaunch with `-AppleInterfaceStyle Dark` gave frames hash-identical to light, and the system appearance was not changed | Not graded |
| Dock in dark, tinted and clear | needs a system icon-style change, which the designer does not make | Not graded natively |
| Tinted and clear renders | ictool renders of the identical source, all six renditions read correctly | Pass (render only) |

Fix: show the app icon at the top of About. The simplest route is the system About panel (`orderFrontStandardAboutPanel:`), which pulls the icon, name and version from the bundle and follows light and dark on its own. Boards: [Dock vs ictool](u312/u312-dock.png), [About light](u312/u312-about-light.png), [ictool renditions](u312/u312-renditions.png) (Default, Dark, ClearLight, ClearDark, TintedLight, TintedDark).

## U3-9 re-grade, PR #246 at 2a597a1, native grade, 2026-10-23

Exact head 2a597a1, `crates/app` tree 34c5c1c, debug build. Before is main tree 76074f0 (4361fb3 binary). Two capture sets:

- On-screen session with the lead's GO, 04:57 to 05:14Z, populated fixture, 3 head runs and 1 main run per config. Same path as the 9ec3d48 grade, plus Cmd-2 and Cmd-1 with the detail focused by Tab, and a sidebar-hidden pass (Cmd-\, Tab, Cmd-2, Cmd-1, Cmd-\).
- Parked off-screen captures, 2 runs per config: the disconnected banner with the sidebar shown and hidden (`u39-disc.scn`), and the Stale seat-010 title shown and hidden (`u39-stale.scn`). All 24 head frames are hash-identical across the 2 runs.

Run identity: light 1280 and light 760 are hash-identical across all 3 head runs. In dark 1280, run t1 differs from t2 and t3 on 6 frames (grey traffic lights, so the window lost key status during t1), and in dark 760 run t3 differs on 3 frames for the same reason. Those configs are graded on the 2 identical runs.

**Verdict: Pass.**

| Check | Before main | After 2a597a1 | Grade |
|---|---|---|---|
| Wide, sidebar hidden: seat title clears the traffic lights | overlay mode, title not reachable | title starts at 82.5 pt, 14 pt right of the third light, which ends at 68.5 pt. Light and dark, Transcript and Terminal tab | Pass |
| Wide, sidebar shown: header unchanged | title at 264.5 pt | same pixel position, frames match main | Pass |
| Rail 760: seat title clears the traffic lights | title at 96.5 pt | title at 128.5 pt (80 pt inset after the 48 pt rail). Clear in light and dark. The gap is larger than needed, not a defect | Pass |
| Disconnected banner, wide hidden | banner hidden under the overlay sidebar | text starts at 83 pt, after the third light (69.5 pt), one line | Pass |
| Disconnected banner, wide shown and rail | wide 12 pt inset, rail as U3-7 | unchanged | Pass |
| Stale seat-010 title, wide hidden | not reachable | clears the lights, Stale pill in place | Pass |
| Cmd-2 and Cmd-1 with the detail focused by Tab | switches tabs | switches tabs in wide and rail, light and dark | Pass |
| Wide Cmd-\ hide and show, narrow overlay, Tab and Shift-Tab ring then click-clear, palette close | as graded at 9ec3d48 | unchanged from 9ec3d48 | Pass |

Cmd-1 and Cmd-2 do nothing after a mouse click on the detail. Main does the same. This is tracked as U3-13, a separate row, not a #246 blocker. Boards: [title bars](u39/u39b-titlebars.png), [banner and stale title](u39/u39b-banner-stale.png), Cmd-1/2 and hidden paths [light wide](u39/u39b-keys-light-1280x800.png), [dark wide](u39/u39b-keys-dark-1280x800.png), [light rail](u39/u39b-keys-light-760x480.png), [dark rail](u39/u39b-keys-dark-760x480.png).

## U3-9 sidebar toggle and focus-visible paths, PR #246 at 9ec3d48, native grade, 2026-10-23

Exact head 9ec3d48, `crates/app` tree 31076fe, debug build. Before is main tree 76074f0 (4361fb3 binary). One on-screen session with the lead's GO, 03:39 to 03:50Z. Light and dark at 1280 x 800 and 760 x 480, 3 head runs and 1 main run per config. All 240 head frames are hash-identical across the 3 runs. Path per config: click a row, then Tab, Tab x2, Shift-Tab, Cmd-2, Cmd-1, palette open, Esc, palette open then click, Cmd-\ hide, Cmd-\ show, each followed by a click on the detail.

**Verdict: Fail.** One defect, the rest passes.

| Check | Before main | After 9ec3d48 | Grade |
|---|---|---|---|
| Wide Cmd-\ hides the sidebar (U3-5) | sidebar becomes an overlay over the detail | sidebar hidden, detail fills the full width, no overlay. Cmd-\ again restores it with the ring on the selected row | Pass |
| Wide, sidebar hidden: title clears the traffic lights | not reachable (overlay mode) | the three traffic lights sit on top of the "qa" seat title in light and dark. The detail header keeps its 12 pt inset when the sidebar is gone | **Fail** |
| Narrow Cmd-\ overlay opens and closes | overlay over the rail, ring on the selected row | hash-identical to main | Pass |
| Tab, Tab x2, Shift-Tab show the ring, the next click clears it | ring shown, click clears | hash-identical to main in all 4 configs | Pass |
| Palette open, Esc, open then click: no stray ring after close | no ring | no ring. Only change is the new search glyph in the palette field (U3-9 second half) | Pass |
| Palette search icon | small magnifier | larger unicode "⌕" glyph at 16 px (not Lucide), aligned with the placeholder | Pass |
| Cmd-2, Cmd-1 | frame identical to the start frame on main and head | same | Not graded. The capture pressed them after a click on the detail, and the shortcut only fires when the detail has keyboard focus (`detail_tab_shortcut`, shell.rs). A dry run on 9ec3d48 with the detail focused by Tab switches tabs in wide and rail. Graded with the fix head |

Fix for the Fail: when the sidebar is hidden in wide, start the detail header after the traffic-light inset (about 72 pt), the same rule U3-7 used for the rail banner. Boards: [traffic-light overlap](u39/u39-defect-trafficlights.png), [palette icon](u39/u39-palette-icon.png), full paths [light wide](u39/u39-fv-light-1280x800.png), [dark wide](u39/u39-fv-dark-1280x800.png), [light narrow](u39/u39-fv-light-760x480.png), [dark narrow](u39/u39-fv-dark-760x480.png). The main dark 760 run is noisy (hover tooltip, a different seat picked by a click) and was not used for comparison. Its other 3 configs match head on every path frame.

## U3-7 rail banner inset, PR #243 at 4361fb3, native grade, 2026-10-23

Exact head 4361fb3, `crates/app` tree 76074f0, debug build. Before is main tree a69bc64 (2bb9d2d binary, same tree as main). Disconnected fixture (`HULL_FIXTURE_STATE=disconnected`), parked off-screen capture, no focus change. Light and dark at 1280 x 800 and 760 x 480, 2 runs each. All 40 head frames are hash-identical across the 2 runs. Scenarios: launch, open a seat with the keyboard, and the C29 sidebar path (launch, ring, opened).

| Check | Before main | After 4361fb3 | Grade |
|---|---|---|---|
| Rail 760 x 480: banner text clears the traffic lights | text starts at x 138 (2x px), touching the third light, which ends at x 137. The "L" sits under the light | text starts at x 262 (2x px), 125 px (62 pt) right of the third light, in light and dark | Pass |
| Rail: banner still reads as one line with a seat open | single line, no truncation | single line, ends at x 1154 of 1520, no truncation | Pass |
| Wide 1280 x 800 unchanged | banner at the 12 pt inset | every frame hash-identical to main in light and dark (launch, opened, C29 sidebar) | Pass |

The only pixels that changed at 760 x 480 are the banner text row (diff box x 126 to 1156, y 19 to 43). Measures, all from the window's left edge in points (2x px / 2): the third traffic light ends at 68.5 pt, so the brief's "about 72 pt" is that inset plus a few points. The banner starts after the 48 pt rail and its 2 pt left border, and the code adds an 80 pt leading pad from there. The first text pixel lands at 131 pt, past the 72 pt inset and 62 pt past the third light. Boards: [rail before and after](u37/u37-rail-760x480.png), [wide unchanged](u37/u37-wide-unchanged.png).

## U3-8 focus-visible ring, PR #229 at 2bb9d2d, native grade, 2026-10-23

Exact head 2bb9d2d, `crates/app` tree a69bc64, debug build. Before is main with tree ec0e310 (ee50109 binary, same tree as main 2b3e0fd). One on-screen session, cleared by the lead: real HID mouse clicks and moves on a frontmost window, arrow keys sent to the app. Populated fixture, wide 1280 x 800 and rail 760 x 480, light and dark. Each config ran the head twice: all 10 steps are hash-identical across the 2 runs in all 4 configs (40 of 40). Steps in order: launch, click row 2 (`qa`), click the detail pane, click the Terminal tab, Down arrow, cursor moved into the detail pane, Down arrow with the cursor still, cursor nudged 6 px with no button, click the detail pane.

| Check | Before main | After 2bb9d2d | Grade |
|---|---|---|---|
| Launch shows no ring | no ring | no ring | Pass |
| Mouse click shows no ring (row, detail pane, Terminal tab) | rail: clicking a row draws a ring on the rail glyph. All 4 configs: the Terminal tab click draws a ring on the tab, and in wide also on the whole detail pane. A detail pane click alone showed no ring in this session | no ring after any click in any config | Pass |
| Arrow shows the ring | ring on the roster row, Terminal tab ring also stays | ring on the roster row only | Pass |
| Arrow with the cursor resting in the detail pane | ring shown | ring shown, frame identical to the arrow frame | Pass |
| Cursor nudged with no button press keeps the ring | ring kept | ring kept, frame identical to arrow-still | Pass |
| Arrow then click hides the ring | ring stays on the row | ring gone | Pass |

Boards (before rows on top, after rows below, top third of the window per step): [light 1280](u38/u38-light-1280x800.png), [dark 1280](u38/u38-dark-1280x800.png), [light 760](u38/u38-light-760x480.png), [dark 760](u38/u38-dark-760x480.png).

Not graded: Tab and Cmd-1/2 paths, the palette, and the sidebar overlay. The session drove only Down arrow and the mouse. An earlier run on 5425ae0 showed a cursor move cleared the ring. That is what 2bb9d2d removed, and this run confirms it.

## U3-6 disconnected banner, PR #221 at b779eda, native grade, 2026-10-22

**Build:** `hull-app` debug at b779eda (`crates/app` tree `6ce0a00`, SHA-256 `408f6b67…`). **Before:** main 686c4f8 (tree `4d48664`, the #221 base). **Method:** `HULL_FIXTURE_STATE=disconnected`, scenarios `c29` (Cmd-K, `impl`, Return) and `c29-sidebar` (Down, Down, Return). Light and dark, 1280 x 800 and 760 x 480, runs t1 and t2 hash-identical. Two runs that did not match their pair were discarded and recaptured.

**Verdict: Pass.** Posted on #221.

**Re-grade: Pass at merge head ee50109** (tree `ec0e310`, SHA-256 `55952939…`) against main 02d8077 (tree `73f8676`). All 16 frame sets (2 runs x 4 configs x 2 paths) are hash-identical to the b779eda frames, and main still has no banner on an open seat.

Sidebar open, light 1280 x 800, before (top) and after (bottom):

![U3-6 sidebar](u36/u36-c29-sidebar-light-1280x800.png)

Palette open, dark 760 x 480, before (top) and after (bottom):

![U3-6 rail](u36/u36-c29-dark-760x480.png)

| Row | Result | Evidence |
| --- | --- | --- |
| Workbench 6: banner above main whenever disconnected | Pass | Shown above the selected seat detail for both open paths, both themes, both sizes and both runs. Missing in all of those frames on main |
| Empty disconnected state unchanged | Pass | Launch and palette frames are byte-identical to main |
| Detail below the banner | Pass | Same content shifted down by the banner height, nothing clipped at 760 x 480 |
| Banner under the traffic lights at 760 x 480 | Not graded for #221 | Pre-existing on main, logged as U3-7 |

## G4 attention-only roster labels, PR #212 at 3c9acab, native grade, 2026-10-22

**Build:** `hull-app` debug at 3c9acab (`crates/app` tree `75d4bcc`, SHA-256 `9af314c4…`). **Before:** main 686c4f8 (tree `4d48664`, the #212 base). **Scenario:** roster, Down, Return. Light and dark, 1280 x 800 and 760 x 480, runs t1 and t2 hash-identical. One before run came back at the wrong window size and was recaptured.

**Verdict: Pass.** Posted on #212, merged as 391f802.

Before (left) and after (right), light and dark 1280 x 800:

![G4 light](g4/g4-roster-light.png)

![G4 dark](g4/g4-roster-dark.png)

| Row | Result | Evidence |
| --- | --- | --- |
| Status word only for Waiting, Failed, Stale, You | Pass | All 12 visible rows, both themes |
| Running and Idle readable from the glyph alone (C10) | Pass | Filled dot and hollow ring, pixel-identical glyphs before and after |
| Other row content unchanged | Pass | "2 held", age column and truncation unchanged |
| Rail 760 x 480 | Pass | Byte-identical before and after |
| Tooltip, accessibility label, palette row | Not graded | Not reached. Code only |

## C8 Increase Contrast, PR #211, native grade, 2026-10-22

**Build:** `hull-app` debug at 759c9b6 (`crates/app` tree `0384b1f`, SHA-256 `79d7c63b…`). **Before:** `HULL_INCREASE_CONTRAST=0` on the same build, byte-identical to main d4a764a (the #211 base) in all four configs. **Scenario:** roster, Down Down, Return, Cmd-K. Light and dark, 1280 x 800 and 760 x 480, runs t1 and t2 hash-identical. One run came back at the wrong window size and was recaptured.

**Verdict: Pass at 759c9b6.** Posted on #211, merged as 02d8077 after the re-grade below. ui-impl merged main into the branch first, which changed the `crates/app` tree.

**Re-grade: Pass at d0787c7** (tree `73f8676`, SHA-256 `dfad3235…`) against main 391f802 (tree `75d4bcc`). Off is byte-identical to main in all four configs, and on is hash-identical across t1 and t2. Roster on/off diffs match the 759c9b6 run pixel for pixel. The palette diff is larger only because main now has more bordered controls in the seat detail, and those switch correctly ([dark](c8b/c8-palette-dark-1280x800.png), [light](c8b/c8-palette-light-1280x800.png)).

Off (top) and on (bottom), palette, light and dark 1280 x 800:

![C8 light](c8/c8-palette-light-1280x800.png)

![C8 dark](c8/c8-palette-dark-1280x800.png)

| Row | Result | Evidence |
| --- | --- | --- |
| `border` becomes `border_strong` | Pass | Palette outline, dividers, keycap, sidebar edge, both themes and sizes. Pixel diff is borders and faint text only |
| `text_faint` becomes `text_muted` | Pass | Age column measured: light min 95 to 82, dark max 154 to 161 |
| Status stays understandable | Pass | Status glyphs and labels pixel-identical. Focus ring unchanged |
| Debug-only override, release follows the system setting | Not graded | Code only |

## R10-1 rail keyboard path, PR #192 at cb5d33b, native grade, 2026-10-22

**Build:** `hull-app` debug at cb5d33b (`crates/app` tree `fbbef814`), built by design.designer under the shared lock (SHA-256 `a9491cc2…`). **Before:** 9259ba0, the R10 grade build. **Method:** [`docs/scripts/ui-capture`](../../../../../docs/scripts/ui-capture/README.md) with real posted keys, no focus stealing. New scenario `rail-kbd` at 760 x 480: launch, Down to `qa` (ring), Return, Cmd-2, Cmd-1, Shift-Tab, Tab, Cmd-2. Runs t1 and t2, light and dark, 19:16Z to 19:32Z. Every after frame has the same pixels in t1 and t2 (light frames differ only in PNG color-profile bytes, AE 0). One t1 light try dropped all keys under load and was retried. Before runs are also identical across t1 and t2. **Regression:** the full R10 set (detail, stale, palette, pick-wide) rerun at 1280 x 800 and 760 x 480, both themes, 2 runs, and compared with the R10 grade frames.

**Verdict: Pass.** R10-1 is fixed. In rail mode Return on a glyph moves focus to the detail, and Cmd-1/2, Tab and Shift-Tab all work from there. No regression in the R10 rows. U3-1 is still fixed.

Before (9259ba0): after Return, every frame is the same. Cmd-2 does nothing and focus never leaves the rail.

![Rail keyboard before light](r10-1/rail-kbd-before-light.png)

After (cb5d33b), light then dark:

![Rail keyboard after light](r10-1/rail-kbd-after-light.png)
![Rail keyboard after dark](r10-1/rail-kbd-after-dark.png)

| Row | Result | Evidence |
| --- | --- | --- |
| C4 rail path: Return on a glyph moves focus to the detail | Pass | `ret` frame: the detail opens for `qa` with the focus ring on the detail pane, and the rail glyph keeps the `selected` fill without the ring. Both themes, both runs |
| 5.3 Cmd-1/2 at 760 x 480 (C6) | Pass | `cmd2` shows Terminal active with "No terminal output". `cmd1` returns to Transcript and is the same pixels as `ret` |
| Focus moves both ways (C4) | Pass | `shtab` puts the ring back on the `qa` glyph in the rail. `tab` returns it to the detail (same as `ret`). `tab-cmd2` shows Cmd-2 works again after the round trip (same as `cmd2`) |
| Regression: R10 rows at 1280 x 800 and 760 x 480 | Pass | Header, tabs, Observing bar, stale open and palette look the same as the R10 grade frames ([detail focus 1280](r10-1/regress-light-1280x800-detail-focus.png), [palette 1280 dark](r10-1/regress-dark-1280x800-palette-empty.png)). The 1280 window captured 8 pt shorter this session (1584 px), so pixels shift and frames were compared by eye. At 760 x 480 the stale seat open now lands focus on the detail instead of the rail glyph ([stale open](r10-1/regress-dark-760x480-stale-open.png)), which is the R10-1 rule working |
| U3-1 wide pick still fixed | Pass | `pick-wide` frames: the ring moves to the picked seat in both runs and themes |

Not graded here: VoiceOver announcements on the focus move, Lucide icons, G4 labels and the 12-seat fixture.

## C29 disconnected palette, PR #209 at 2899365, native grade, 2026-10-22

**Build:** `hull-app` debug at 2899365 (`crates/app` tree `45ca8ed0`), built by design.designer under the shared lock (SHA-256 `7624f3f6…`). **Before:** d4a764a, whose `crates/app` tree `fdeed3f0` is the #209 base. **Method:** `ui-capture` with `HULL_FIXTURE_STATE=disconnected`: Cmd-K, type `impl`, Return. Light and dark, 1280 x 800 and 760 x 480, runs t1 and t2 (19:33Z to 19:38Z), every frame the same hash across runs.

**Verdict: Pass.** U3-2 is fixed. A banner defect found during this grade is already on main and is tracked as U3-6, not charged to #209.

Before (top) and after (bottom), light 1280 x 800:

![C29 before and after](c29/c29-light-1280x800.png)

After, dark 760 x 480 (palette, then opened):

![C29 after dark rail](c29/c29-after-dark-760x480.png)

| Row | Result | Evidence |
| --- | --- | --- |
| Palette 6.5: stale seats stay pickable while disconnected | Pass | Before: the `impl` row carries "Runtime disconnected" and the footer says "Unavailable: Runtime disconnected". Return does nothing (pal-impl and opened frames are the same hash). After: the row reads "Stale · core · 12s" with no reason, the footer says "↵ Open", and Return opens `impl` with the sidebar row selected. All four configs, both runs |
| Banner stays when a seat is open (workbench 6) | Not graded for #209 | The banner disappears after Return in every config, but main d4a764a does the same when a stale seat is opened from the sidebar (Down, Down, Return, 2 runs, light 1280). Main and 2899365 give the same frame hashes on that path ([main sidebar open](c29/main-sidebar-open-light-1280x800.png)). `disconnected_banner` is drawn only in the `FixtureScreen::Disconnected` empty state, which #209 does not touch. Pre-existing, logged as U3-6. Thanks to design.researcher for the catch |
| Control actions disabled with reason while disconnected | Not graded | Not reached by this scenario. The PR keeps `control_actions(.., disconnected)` unchanged (read from code) |

The opened detail shows main's placeholder ("Seat details are coming in the next UI increment") because R10 is not in #209's base. That is not graded here.

## R10 static seat detail at 9259ba0 (branch head 3fe17c9), native grade, 2026-10-22

**Build:** `hull-app` debug at 9259ba0, built by ui.impl under the shared lock (SHA-256 `988f3ad5…`). Branch head 3fe17c9 is a rebase with a byte-identical `crates/app` tree, so this grade covers it. **Before:** main d4a764a. `crates/app` on main has not changed since then, so the before set is still current. **Method:** [`docs/scripts/ui-capture`](../../../../../docs/scripts/ui-capture/README.md) with real posted keys, light and dark, 1280 x 800 and 760 x 480. Run t1 (16:55Z) and run t3 (17:18Z) are valid and hash-identical on every frame in every config. Run t2 dropped keys during a load spike (all frames identical) and was discarded. **Scope agreed with ui.impl:** workbench 5.1, 5.3 tabs and Cmd-1/2, 5.4 Observing bar, and U3-1. Icons (Lucide), G4 labels and the 12-seat fixture are graded in their own PRs.

**Verdict: Fail on one row.** Wide mode passes every row, and U3-1 is fixed. In rail mode (below 960 px) the new tabs cannot be reached by keyboard, which fails C4 and C6. The rail title overlap from the 4f8e2ab preview is fixed.

Boards: before (top row), then run t1 and run t3.

![Detail light 1280](r10/detail-light-1280x800.png)
![Detail dark 1280](r10/detail-dark-1280x800.png)
![Pick wide light](r10/pick-light-1280x800.png)
![Pick wide dark](r10/pick-dark-1280x800.png)
![Rail detail](r10/rail-detail.png)

| Row | Result | Evidence |
| --- | --- | --- |
| 5.1 header, 48 px | Pass | 48 pt plus a 1 px divider at 1280 x 800, light and dark. Name in title type, then "· core · model unavailable" muted. On the right: the Waiting pill (glyph and label on `surface`), "cost unavailable" (never "$0.00") and Control ([header-control-crops.png](r10/header-control-crops.png)) |
| 5.3 tabs, 32 px, tokens | Pass | 32 pt strip on `surface` (`#f4f4f5` light, `#161618` dark). Active tab fill is `selected` (`#e2e2e6` light, `#2a2a30` dark) with `text` (`#18181b`, `#ececef`), inactive tab in `text_muted` |
| 5.3 Cmd-1/2 with detail focus, 1280 x 800 | Pass | Tab moves the ring to the detail. Cmd-2 shows Terminal with "No terminal output", Cmd-1 returns to Transcript, hash-identical to the focus frame. Same in both runs and both themes |
| 5.3 Cmd-1/2 and tab reach, 760 x 480 (C4, C6) | **Fail** | open, Tab, Cmd-2 and Cmd-1 frames are hash-identical in both runs and both themes: Cmd-2 does nothing. `shell.rs` gates detail focus and the tab shortcut on width of at least 960 px, so in rail mode no keyboard path reaches the tabs. C4's rail path says Return "moves focus to the detail", and C6 says every control is reachable at 760 x 480. The gate predates R10, but R10 adds the tabs that it locks out. Fix: in rail mode, Return on a glyph (and Tab from the rail) sets the detail as the focus target, and Cmd-1/2 work there |
| 5.4 Observing control bar, 40 px | Pass | 40 pt on `surface` with a top divider. Left "Observing · read-only", right Take control and Pause delivery, same in light and dark |
| 5.4 Take control as primary, ⌘⇧T | Not graded | Both buttons are disabled in this static increment and render the same. The bold primary treatment and the shortcut are graded when control is wired |
| Rail title clear of the traffic lights (760 x 480) | Pass | Zoom button ends at x 68.5 pt and the title starts at x 96.5 pt, light and dark. At 4f8e2ab it started at x 65 pt, under the button ([rail-title-clearance.png](r10/rail-title-clearance.png), 4f8e2ab top, 9259ba0 bottom) |
| No placeholder copy (merge gate 5) | Pass | "Seat details are coming in the next UI increment" is gone. The detail now shows "No transcript entries" and "No terminal output" with a fixture explanation |
| U3-1 wide palette pick focus | Pass | Ring on row 3, Cmd-K, "seat-005", Return: seat-005 opens and the ring moves to its row. Down moves the ring to seat-006. Before, the ring stayed on row 3 |
| Nothing else moves | Pass | Launch, palette and roster frames are hash-identical to main in all 4 configs |

**Taste pass:** at 1280 x 800 the header, tabs and control bar look finished next to the Zeron reference, quiet and on-token. The rail mode looks finished but does not behave finished from the keyboard.

## PR #130 (palette Return keyup guard) at c375e5c, native grade, 2026-10-22

**Build:** `hull-app` debug at c375e5c. **Method:** [`docs/scripts/ui-capture`](../../../../../docs/scripts/ui-capture/README.md) with real posted keys, light 1280 x 800 and rail 760 x 480, each scenario starting with a 3 s settle. Each scenario was run twice (run 1 at 02:26Z, run 2 at 02:41Z). A run counts only if its frames change where the keys say they should. Runs with all frames identical (keys dropped at load about 76) or 0 frames (owner in a full-screen Space, capture exit 5) were discarded, not graded. The discarded runs: 9 at no settle, 3 identical and 3 empty at 3 s settle, and 24 empty while the owner was in full-screen Aside.

**Verdict: Pass. #121 and the overlay pick P1 are fixed, and plain roster Return still works. Both valid runs agree on every path.**

| Path | Result | Evidence (run 1 top, run 2 bottom) |
| --- | --- | --- |
| #121 wide: Cmd-K, "toggle", Return | Pass | No seat opens. The detail stays "Select a seat", and the ring stays on provider-agent (row 3). Cmd-\ then brings back the ring-before frame, hash-identical, and Down moves the ring to seat-003. Before the fix, provider-agent opened here and the ring disappeared ([focus-wide.png](pr130/focus-wide.png)) |
| #121 rail: Cmd-K, "toggle", Return | Pass | Frames 1 to 3 are the keyboard control (Cmd-\ overlay, Down, Esc). Then Cmd-K, "toggle", Return: the overlay opens with the ring on qa and the main region stays "Select a seat". Down moves the ring to provider-agent, and Cmd-\ closes the overlay with that rail glyph ringed. On main ba81e85 this path opened qa in 4 of 4 runs ([focus-rail.png](pr130/focus-rail.png)) |
| P1 rail overlay pick: ring on qa, Cmd-K, "seat-005", Return | Pass | seat-005 opens and its row is selected. qa no longer opens ([pick-rail.png](pr130/pick-rail.png)) |
| Wide palette pick opens the picked seat | Pass | Ring on row 3, Cmd-K, "seat-005", Return: seat-005 opens ([pick-wide.png](pr130/pick-wide.png)) |
| Wide palette pick focus target | Fail (open, not in #130) | The ring stays on row 3 instead of following seat-005. Unchanged from main. PR #130 declares it out of scope, so it does not block #130. It stays an open fix item for ui.impl |
| Plain roster Return, wide | Pass | Ring on provider-agent, Return: provider-agent opens and the ring stays. Same as the main baseline ([row-wide.png](pr130/row-wide.png)) |
| Plain roster Return, rail overlay | Pass | Ring on qa, Return: qa opens, the overlay closes and the rail glyph keeps the ring. Same as the main baseline ([row-rail.png](pr130/row-rail.png)) |
| No layout change, light and dark | Pass | Light: ring-before, palette-open and palette-toggle are 0 px different from main ba81e85 at 1280 x 800. Dark: the palette panel region is 0 px different from the audit capture of main. The only diffs are the sidebar selection and detail text, because that baseline had a seat open ([palette-light-dark.png](pr130/palette-light-dark.png)) |

**Still open, not in #130:** wide palette pick focus target (above), C29 disconnected seat picks (P2), and C8 needs `HULL_INCREASE_CONTRAST`.

**New finding (P3, not caused by #130):** at 1280 x 800, "Toggle sidebar" does not hide the sidebar. It switches it to overlay mode: the divider darkens and the detail text re-centers under the sidebar (frame 3 of [focus-wide.png](pr130/focus-wide.png)). The palette row says "Show or hide the seat sidebar". The keyboard Cmd-\ path calls the same toggle (`shell.rs` 439), so this predates #130. Either wide mode hides the sidebar and gives the detail the full width, or the description changes. The brief only defines Cmd-\ below 960 px, so the designer owes the wide rule.

## U3 follow-up: #102, #104, #113, #121 on main, native grade, 2026-10-22

**Build:** `hull-app` debug at ba81e85, which includes #121. **Method:** [`docs/scripts/ui-capture`](../../../../../docs/scripts/ui-capture/README.md), run while the owner was using the machine. The frontmost app was sampled every 100 ms during 4 runs (93, 114, 65 and 71 samples): it was always the owner's app, never Hull. One earlier unsampled rail run is excluded. Its keys arrived late and the window ended up key, most likely while the owner was switching Spaces. Scenarios: `tab.scn`, `focus.scn`, `rail-focus.scn`, `palette-pick-overlay.scn`, `reasons.scn`. Rows are graded from captures only. A code citation explains a cause and does not grade a row.

**Verdict: one P1 and the #121 check both fail on the same cause. C29 disconnected fails (P2): seats cannot be opened from the palette. Everything else from #102, #104 and #113 holds, and so does the seat cap.**

| Item | Result | Evidence |
| --- | --- | --- |
| #102 wide Tab order (C4) | Pass | Tab: project switcher ring, then roster row ring, then detail region ring. Shift-Tab returns to the roster row. One ring at a time ([tab-wide.png](u3-followup/tab-wide.png)) |
| #104 no stale ring in rail | Pass | At 760 x 480 the rail shows no wide ring at launch or after Esc closes the overlay ([focus-rail.png](u3-followup/focus-rail.png), frames 1 and 3) |
| C23 focus return after Esc | Pass | Ring on row 3, Cmd-K, Esc: the ring is back on row 3 ([focus-wide.png](u3-followup/focus-wide.png), frames 1 to 3). Rail: Cmd-\ overlay, Down, Esc returns the ring to the rail |
| #121 palette Toggle sidebar | **Fail** | 4 of 4 runs (rail 3, wide 1). Return on "Toggle sidebar" opens the overlay, then **also opens the focused seat** and drops the ring. Rail: qa opens in the main region. Wide: provider-agent opens and the roster ring disappears ([focus-wide.png](u3-followup/focus-wide.png) frame 4, [focus-rail.png](u3-followup/focus-rail.png) frames 4 to 6). Cmd-\ from the keyboard works (frame 5, ring back, no seat opened) |
| **P1** palette pick with overlay open | **Fail** | Rail, overlay open with the ring on qa, Cmd-K, "seat-005", Return: **qa opens, not seat-005** ([pick-bug-rail.png](u3-followup/pick-bug-rail.png)). Captured once. A repeat is pending a desktop Space (see Not graded) |
| C29 no project | Pass | "take": "No seat selected". "open": "Open selected seat" unavailable with "No seat selected", and "Open project…" unavailable with "Project opening is not available…" ([c29-reasons.png](u3-followup/c29-reasons.png)) |
| C29 no seats | Pass | "Take control" and "Open selected seat" unavailable with "No seats in this project", as brief 6.5 asks |
| C29 disconnected | **Fail (P2)** | Banner and Stale rows match workbench 9. But every seat row in the palette is unavailable with "Runtime disconnected" (footer "↵ Unavailable: Runtime disconnected"). Brief 6.5 says seats stay searchable and **going to a seat still works** (read-only). Only Seat and Run actions should be blocked. The same rule makes a single Stale seat unpickable with "Seat is offline", which 6.5 also does not ask for. Cause: `palette_seat_result` marks every Stale seat Unavailable (`palette.rs` 346). "Take control" and "Open selected seat" show "No seat selected" because nothing is selected, and that is acceptable ([c29-disconnected.png](u3-followup/c29-disconnected.png)) |
| Seat cap at 1,000 seats (6.2, C21) | Pass | `HULL_FIXTURE_SEAT_COUNT=1000`, query "seat", end of list: 50 seat rows (seat-062 last), then the Info row "947 more seats. Keep typing to narrow." Count "1004 results" = 997 matching seats + 7 actions, so the overflow still counts, as the footer rule asks ([cap-1000.png](u3-followup/cap-1000.png)) |
| Wide palette seat pick | Fail (focus target) | Ring on row 3, Cmd-K, "seat-005", Return: seat-005 opens, which is correct. The part that fails: the ring stays on row 3 while seat-005 is selected. Brief 2 says going to a seat moves focus to that target, so the ring should follow to seat-005 or to the detail ([pick-wide.png](u3-followup/pick-wide.png)). This was first written as "Pass, minor". The UI merge gate allows no partial grades, so it is a Fail. |
| #113 bar and alignment (C16, C18) | Pass | Light "qa", measured at 2x: the accent bar is 4 px wide (2 pt) and 32 px tall (16 pt) at row top + 16 px (8 pt). Magnifier, section header and row label all start at x 745 to 746 against the border at 720, so the inset is 12.5 pt. That is within ±1 px at 2x of the 12 pt target, which passes |
| Palette edge (C30, earlier "Not met") | Pass | Light: a 2 px (1 pt) edge of #e4e4e7 (`border`) with no shadow under the panel. Dark: a 1 pt edge of #2a2a2e (`border`) with a faint shadow below (13 to 14 against bg 14 to 15). This matches brief 3.2 and closes the earlier finding |
| C8 Increase Contrast on screen | Not graded | Wiring is in place: `NSWorkspace` is polled every 1 s, and a theme test proves `border` becomes `border_strong` and `text_faint` becomes `text_muted`. A capture would need the owner's system setting changed. Request for ui.impl, low priority: a `HULL_INCREASE_CONTRAST=1` override like `HULL_APPEARANCE`, so this can be graded without touching the owner's settings |

**Cause of both failures** (from source, explains the captures): GPUI 0.2.2 fires a keyboard `ClickEvent` on the focused element when Return is released (`gpui/src/elements/div.rs` line 2179). The palette acts on Return keydown, closes, and hands focus back to the overlay row. The keyup then lands as a click on that row, and `seat_row`'s `on_click` (`shell.rs` 1199) selects the row and clears `keyboard_navigation_active`. Fix for ui.impl: ignore `event.is_keyboard()` clicks in the seat row and rail glyph handlers (keyboard Return is already handled in `handle_roster_key_down`), or swallow the Return keyup that belongs to the palette. Add a test that runs palette Return with the overlay focused and checks `selected_index` and the ring. Sent to ui.impl at 01:36Z.

**Frame check:** every graded run was hashed for dropped keys. The only identical frames are the expected ones: Shift-Tab back to the Tab 2 state, Esc back to the ring-before state, and "closed" matching "base". The one exception is the no-seats run. Every key after the "o" of "open" was lost, including the backspaces, "seat" and Esc. That left three identical frames that all show the query "o", where "Open selected seat" is unavailable with "No seats in this project". The no-seats reasons are graded from the "take" and "o" frames, and both are correct.

**Not graded:** a second run of the overlay pick bug. From 01:24Z to 01:41Z the owner was in a full-screen app, so the capture tool stopped with exit 5. A retry loop got the cap and disconnected rows at 01:42Z. Three later runs (rail twice, wide once) captured but received no keys at all, so they show nothing about Hull and are discarded. The repeat goes with the native re-grade of ui.impl's fix PR.

**Also seen:** the earlier "Seat details are coming in the next UI increment" placeholder and the other first-sight gaps are in the [UI quality audit](../../../../../docs/reports/ui-quality-audit.md). They are not repeated here.

## U3 command palette (PR #94), native grade

**Build:** the PR #94 head at 9e95895, merged as 9d3beb0. Graded against C15 to C30 in [the U3 brief](../../../../../docs/design/slice-04-palette.md). The earlier head 106eba6 differs only by lint fixes: its 10 light captures are pixel-identical to 9e95895, so the dark and scroll captures from 106eba6 stand for the merged code.

**Method:** a debug build with `HULL_APPEARANCE=light|dark`, a 1280x800 window, and keys posted with `CGEvent.postToPid`. Captures are native at 2x and were only taken while the owner was idle, so the owner's settings and focus were not touched. Measurements are in 2x pixels, converted to pt.

| Row | Result | Evidence |
| --- | --- | --- |
| C15 Placement | Pass | Width 560 pt, centered (center x 639.75 pt in a 1280 pt window). Top at 144 pt, which is 18.0% of the 801 pt window |
| C16 Alignment | Partial | The magnifier, section header, row labels and footer hint share one left edge (x 747 to 748 px). The 1 px border is at x 720 px, so the inset is 14 pt, not 12 |
| C17 Rows | Partial | Rows measure 32 pt. Headers 24, field 44 and footer 32 (from code). Right slots (reasons, `⌘\`) end at one x, with the reason capped at 180 pt plus an ellipsis. Still open: no 16 pt icon slot or status glyph on seat rows, seat context reads "Waiting · core · 2m" instead of "{pod} · {status}" with the age in the right slot, and the label is cut at 30 characters instead of the context truncating first |
| C18 Selection | Partial | Exactly one selected row, with the `selected` fill and the accent bar. The bar is 18 pt at top 7 with no radius, but the brief asks for 16 pt at top 8 with radius 1. The resting-pointer rule was not graded (it needs a real pointer) |
| C19 Match highlight | Pass | Matched characters are `accent` at semibold ("**qa**", "**Take** control", "**seat-004**"), and the "waiting" query, which only matches status keywords, shows none |
| C20 Shortcut hints | Pass | Only "Toggle sidebar" shows a keycap (`⌘\`), and it matches the registered binding |
| C21 Unavailable | Pass | "take" with no seat selected shows the reason "No seat selected", the footer reads "↵ Unavailable: No seat selected", and the palette stays open. Stale seats sort after runnable ones (seat-064, 070 and 076 come last for "qa"). The empty query only suggests runnable actions |
| C22 No results | Pass | "istanbul" and "zzq" show the query, the hint line and a selected "Clear search" row, and the footer stays. The list area is 152 pt tall between the header and footer borders (120 pt above the "Clear search" row) |
| C23 Keyboard path | Partial | Cmd-K opens with the first row selected. Down wraps after the last row (Down 21 times on 21 results returns to "qa"). PgUp works, and retyping resets the selection to the first match. Escape closes. **Not met:** focus is not returned to the element that had it. Cmd-K always focuses the shell handle (`shell.rs` 207 at 9e95895), and close does not restore the prior focus |
| C24 Terminal isolation | Deferred | Graded at U6a, as the brief says |
| C25 Stale result | Partial | Test `selected_seat_becoming_stale_cannot_execute_on_enter` covers it. The capture shows only the static case: on Stale seat-004, Enter runs nothing (the before and after captures are identical). A live change cannot be captured yet, because the fixture snapshot does not change while the palette is open |
| C26 Enter once | Pass | Test `held_enter_repeat_after_palette_close_is_swallowed` |
| C27 IME | Accepted v1 limit | Lead decision |
| C28 Project scope | Accepted v1 limit | Lead decision. "Switch project" shows as unavailable |
| C29 States | Pending capture | The no-project, no-seats and disconnected captures are scripted and run when the owner is next idle. From the code at 9e95895: disconnected seats say "Seat is offline", not "Runtime disconnected". "Open project…" is unavailable with no project. There is no "No seats in this project" reason |
| C30 Contrast | Partial | Ratios match section 9: `text` 17.72 light and 14.42 dark, `text_muted` 7.74 and 6.63, `text_faint` 6.33 on `raised` (light), and on `selected` 4.90 light and 5.11 dark. **Not met:** the palette edge is `border_strong` plus a shadow in both themes all the time (`shell.rs` 477 and 538), while the brief wants a 1 px `border` in light, a shadow only in dark, and `border_strong` only with Increase Contrast. Increase Contrast could not be checked natively, because the app has no override and the owner's setting stays unchanged |

**Scroll (section 8):** the selection follows the list as it scrolls (Down 12, Down 20, Down 21 wrapping, PgUp, then retype), so the earlier blocker with an offscreen selection is fixed.

**Code-read only:** there is no 50-seat cap or "{n} more seats" row (section 6.2). The palette list is a plain scroll div, not a `uniform_list`. The section headers use `text_faint`, not `text_muted`. The magnifier is the glyph "⌕" with a 10 pt gap.

**Blockers:** none. The palette is usable and correct in both themes. The open rows above go to ui-impl as one polish item: the bar size, the palette edge, header color, focus return (C23), the C29 reason wording, the seat cap, and the row slots (C17).

Light, left to right and top to bottom: empty query, "qa", "take", "seat-004" (Stale), "istanbul", "waiting".

![](u3/light.png)

Dark, the same states:

![](u3/dark.png)

Scroll (light): "qa", then Down 12, Down 20, Down 21 (wrapped), PgUp, and retyping "qa".

![](u3/scroll.png)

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
