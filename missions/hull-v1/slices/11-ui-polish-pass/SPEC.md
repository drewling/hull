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

## Day-one basics check (design, 2026-11-02)

Initial source-search items were inferred gaps, not live-validated. Confirm each remaining item against the running app before building. Checked in source and left off: Hull chat already has a Stop flow ("Stopping response…") and a Copy button on each completed reply. Reference column names the app Tayo compares against, not a copied design. Slash and skill autocomplete is tracked in slice 01. Provider sign-in is tracked in the Settings > Providers request.

- [x] Stop a running turn from the seat view. Implemented with a Stop button and Escape targeting the active RunId; the focused integration test exercises Escape. Native visual and mouse acceptance remains open. Zed agent panel, Claude Code, ChatGPT.
- [ ] Copy from seat view messages and copy a code block. Acceptance: in the signed app, copy a seat message and an individual code block by mouse and keyboard, then paste each exact text; show failure honestly and preserve the transcript. Transcript source contains copy controls, but native acceptance is unproven. ChatGPT, Claude Code, Zed agent panel.
- [ ] Attach a file or image by drop or picker in the composer. Acceptance: a supported file or image can be attached by picker or drop, is visibly identified before send, and remains in the draft or is explicitly rejected on failure; never claim unsupported provider delivery. Codex, ChatGPT, Cursor.
- [ ] Find in the chat (Cmd-F). Acceptance: Cmd-F opens chat search, shows match count, moves between matches by keyboard, and Escape returns focus without changing the conversation; no-match and unloaded history are explicit. Zed, Claude Code transcript.
- [ ] OS notification when a decision needs you while Hull is in the background. No notification path found. Slack, Linear, Conductor.
- [ ] Project menu "Open in Finder" (ia.md lists it). The #1003 menu has Rename, Move and Archive only. Zed, Conductor.
- [ ] Retry or edit-and-resend a failed or last user message. No resend path found. ChatGPT, Claude Code.
- [ ] Update check and version in About. About exists, no update check found. Zed, Linear.
- [ ] Per-row context menu on right click in sidebar and lists, matching the "..." menu. Not found. Linear, Zed.
- [ ] Quit with work running warns once and says what stops. Not found. Conductor, Zed.

## Proposed simpler first view

- **Project Home:** Lead with one Active work list for what is happening and needs attention. Remove the separate Seats and Seat plans lists from the first view; keep access to seats in the sidebar and seat plans from their relevant seat or work detail. Preserve existing information and actions, including loading, empty and error states, rather than deleting the underlying capabilities.
- **Mission usage:** Before: separate `Cost est. $0.012` and `Tokens est. 2,760` lines. After: one muted line, `Cost est. $0.012 · Tokens est. 2,760`. Keep currencies distinct and retain estimate, partial and unknown labels, for example `Cost unknown · Tokens est. 2,760` or `Cost at least $0.012 · Tokens unknown`. Never replace unknown with zero. Mission cost remains available as required by GOAL.md.
- **Palette no match:** Remove the redundant Clear search row. Keep one concise no-match message and the existing footer's keyboard guidance; the user can edit or clear the query normally. Do not hide errors or recovery actions in other palette states.

## Settings > Providers (App gap, design 2026-11-02)

Tayo: sign in to OpenAI/ChatGPT and Anthropic from Settings. This reuses the existing `hull auth login` flow and the `hull auth status` data (`NoSavedSession`, `SavedSession` with access-token expiry, `LookupUnavailable`, `Uninspectable`). No new auth machinery. Page pattern is Settings > Shortcuts: main-area page, 720 max column, section label, full-width rows at `ROW_HEIGHT`, shared hover, selected and focus states. Add Providers as a section only when it is built.

```
Providers
Sign in to use your subscription.
 OpenAI / ChatGPT    ● Signed in · renews automatically            [Sign out]
 Anthropic           Not signed in                                  [Sign in]
```

- [ ] Group rows by provider. Show one row for each configured OAuth route/profile. When multiple exist for one provider, label them distinctly with safe display labels such as "Default route" and "Route 2" in configuration order. Never render route IDs, provider IDs, account identifiers or secrets. Each row's sign-in, status retry and sign-out operation must target only that row's explicit route. Do not infer a route from provider name or silently act on every profile.
- [ ] Each route row shows a muted status line and one right-aligned action. `SavedSession`: success dot, "Signed in", and "Access token expires in 3 h" only when expiry is known and in the future (relative time via `format.rs`, absolute time in a tooltip). An already-expired access token still means the saved session is present: show "Signed in · renews automatically" and keep the Sign out action. `NoSavedSession`: "Not signed in" and primary "Sign in". Never infer "Needs sign in again" from local expiry; no durable real-refresh-failure signal exists in the current Runtime contract.
- [ ] Signing in uses the existing flow and shows "Waiting for browser" with a spinner and disabled action. Do not show Cancel because the existing operation cannot be cancelled safely. Failure is an inline "Sign in failed. <short reason>" with "Try again". Signing out shows "Signing out…", needs no confirm, and the tooltip says "Removes saved credentials for this route from this Mac".
- [ ] Loading shows a skeleton status line with the action disabled, never "Not signed in" as a default. `LookupUnavailable` or `Uninspectable` shows "Couldn't check sign-in status" with ghost "Retry". A failed status lookup must not be presented as a signed-out session. No tokens, route IDs, provider IDs, account identifiers or secrets appear.
- [ ] Keyboard: Tab reaches each route action, Enter activates it, focus returns to the same row action after sign in or out. Both themes, 900 and 1280 wide, status line truncates and the action stays right-aligned. Multiple routes remain distinguishable without exposing their configured identifiers.
- [ ] Evidence: running-app light and dark frames of the empty (both not signed in) and signed-in states, plus multiple-route, loading and error states if a fixture exists. Unshown states stay ungraded.
