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

1. **Make every screen feel finished.** Check the sidebar, Hull chat, project home, seat view, New Work, Inbox, What Hull has learned, Routines, Settings, palette, onboarding and model picker against the closest reference where useful. Fix visible gaps in spacing, type, density, motion, empty and error states, and keyboard feel.
2. **Fix the biggest gaps first.** Prioritize what hurts first use. Small consistency fixes ride along with the affected screen.
3. **Keep interaction usable.** Check light and dark, compact and wide windows, mouse and keyboard as relevant to the change. Captures are window-only, never full-screen.

## How to judge

1. Judge each screen side by side against the reference apps (`~/.openrig/workspace/reference`, Claude Code, ChatGPT), not against our old version.
2. Each polish PR attaches an annotated before and after image: arrows and one-line labels.
3. Score 1 to 10 for hierarchy, type, color and contrast, spacing, consistency and radius. Use a cheap model first and a stronger one only after it passes. Stop at about 9.
4. Do not tell the judge the target. Rerun a disagreement once.
5. Watch for inconsistent radius, fonts or labels, weak text hierarchy, washed-out light contrast, an over-grey palette, and buttons that do not look like buttons.

## Proof contract

- [ ] OPEN: the polish bar. Every screen is usable and polished in light and dark, at compact and wide window sizes, by mouse and keyboard. Fix remaining user-visible gaps.

Dropped: separate proof boxes for a comparison inventory, a prescribed click-through matrix and review/merge bookkeeping. Use the existing design and review workflow without making those artifacts product work.

## Day-one basics check (design, 2026-11-02)

Initial source-search items were inferred gaps, not live-validated. Confirm each remaining item against the running app before building. Checked in source and left off: Hull chat already has a Stop flow ("Stopping response…") and a Copy button on each completed reply. Reference column names the app Tayo compares against, not a copied design. Slash and skill autocomplete is tracked in slice 01. Provider sign-in is tracked in the Settings > Providers request.

- [x] Stop a running turn from the seat view. Implemented with a Stop button and Escape targeting the active RunId; the focused integration test exercises Escape. Native visual and mouse acceptance remains open. Zed agent panel, Claude Code, ChatGPT.
- [x] DONE: users expect copy on every chat. Seat view messages and code blocks have Copy with a Copied status (`transcript.rs`, `transcript_copy_button`). Copy from seat view messages and copy a code block (inferred: Hull chat copies a completed reply, seat view and code blocks show no copy in source). ChatGPT, Claude Code, Zed agent panel.
- [x] DONE: paste text into any composer (native paste in the shared textarea, no new code). CUT: file and image attach. GOAL item 8 now says "No import or seeding from outside sources", so no attach path is required.
- [x] BUILT: Hull chat Find is built and graded passing. Find stays Hull-chat only, no seat-view Find. Find in the chat (Cmd-F). Acceptance: Cmd-F opens chat search, shows match count, moves between matches by keyboard, and Escape returns focus without changing the conversation; no-match and unloaded history are explicit. Zed, Claude Code transcript.
- [x] DONE: the Inbox needs you when Hull is backgrounded (`shell/project_events.rs`, `show_system_notification`). One native notification, no queue. OS notification when a decision needs you while Hull is in the background. No notification path found. Slack, Linear, Conductor.
- [x] DONE: one menu item, built in `shell/sidebar_project_menu.rs`. Project menu "Open in Finder" (ia.md lists it). The #1003 menu has Rename, Move and Archive only. Zed, Conductor.
- [x] DONE: a failed Hull chat send keeps its text and offers Edit, which loads it into the composer; the user presses Send (`hull_conversation.rs`, `edit_unadmitted_turn`). Retry or edit-and-resend a failed or last user message. No resend path found. ChatGPT, Claude Code.
- [x] DONE: the project right-click menu is built and stays (`shell/sidebar_rendering.rs`, #1202). CUT only the unbuilt seat and list row menus, which duplicate the "..." menu. Per-row context menu on right click in sidebar and lists, matching the "..." menu. Not found. Linear, Zed.
- [x] When quitting would interrupt an active Hull chat response, show one warning that says the response will be interrupted. Warn for explicit app Quit and a last-window close only. Auxiliary or other non-final window closes do not warn, cancellation leaves the response running, and idle quit stays direct. GPUI regressions cover non-final, last-window and idle close behavior. Native prompt acceptance remains unobserved. Conductor, Zed.

## Proposed simpler first view

- **Project Home:** Lead with one Active work list for what is happening and needs attention. Keep access to seats in the sidebar and seat plans from their relevant seat or work detail. Preserve existing information and actions, including loading, empty and error states, rather than deleting the underlying capabilities.
- **Mission usage:** Before: separate `Cost est. $0.012` and `Tokens est. 2,760` lines. After: one muted line, `Cost est. $0.012 · Tokens est. 2,760`. Keep currencies distinct and retain estimate, partial and unknown labels, for example `Cost unknown · Tokens est. 2,760` or `Cost at least $0.012 · Tokens unknown`. Never replace unknown with zero. Mission cost remains available as required by GOAL.md.
- **Palette no match:** Remove the redundant Clear search row. Keep one concise no-match message and the existing footer's keyboard guidance; the user can edit or clear the query normally. Do not hide errors or recovery actions in other palette states.

## Settings > Providers (App gap, design 2026-11-02)

Tayo: sign in to OpenAI/ChatGPT and Anthropic from Settings. This reuses the existing `hull auth login` flow and `hull auth status` data (`NoSavedSession`, `SavedSession` with optional access-token expiry, `LookupUnavailable`, `Uninspectable`). No new auth machinery. Page pattern is Settings > Shortcuts: main-area page, 720 max column, section label, full-width rows at `ROW_HEIGHT`, shared hover, selected and focus states. Add Providers as a section only when it is built.

```
Providers
Sign in to use your subscription.
 OpenAI / ChatGPT    ● Signed in                                    [Sign out]
 Anthropic           Not signed in                                  [Sign in]
```

- [x] OPEN: one row per provider (OpenAI, Anthropic) with a plain status and one primary action. Hide route labels. Group rows by provider. Show one row for each configured OAuth route/profile. When multiple exist for one provider, label them distinctly with safe display labels such as "Default route" and "Route 2" in configuration order. Never render route IDs, provider IDs, account identifiers or secrets. Each row's sign-in, status retry and sign-out operation must target only that row's explicit route. Do not infer a route from provider name or silently act on every profile. The saved-session partial-success state may show a secondary route-refresh retry action.
- [x] DONE: part of the one row per provider. Each route row shows a muted status line and one right-aligned primary action. `SavedSession`: success dot and exactly "Signed in", with the Sign out action, regardless of local access-token expiry. Do not display token expiry in Settings or infer "Needs sign in again" from it; no durable real-refresh-failure signal exists in the current Runtime contract. `NoSavedSession`: "Not signed in" and primary "Sign in". Only a saved-session partial success with failed route refresh adds a separate `Retry routes` action beside the primary action.
- [x] DONE: sign-in state and failure text. Signing in uses the existing flow and shows "Waiting for browser" with a spinner and disabled action. Do not show Cancel because the browser authorization itself cannot be cancelled by Hull. Failure is an inline "Sign in failed. <short reason>" with "Try again". Signing out shows "Signing out…", needs no confirm, and the tooltip says "Removes saved credentials for this route from this Mac".
- [ ] Explicit provider `access_denied` callback is a silent user cancellation: keep Settings open and leave the observed status unchanged. Other failures remain inline errors.
- [x] DONE: never show Not signed in as a default. Loading shows a skeleton status line with the action disabled, never "Not signed in" as a default. `LookupUnavailable` or `Uninspectable` shows "Couldn't check sign-in status" with outlined "Retry". A failed status lookup must not be presented as a signed-out session. No tokens, route IDs, provider IDs, account identifiers or secrets appear.
- [x] standard focus order only. Keyboard: Tab reaches each route action, Enter activates it, focus returns to the same row action after sign in or out. Both themes, 900 and 1280 wide, status line truncates and the action stays right-aligned. Multiple routes remain distinguishable without exposing their configured identifiers. Tab ring and two routes shown in walk6 frames; Enter focus-return and long-status truncation are source-graded (`provider_profiles.rs`), since offscreen capture cannot run a real sign-in.
- [ ] Provider recovery returns to its origin only after successful sign-in or route refresh. Settings keeps the originating destination, selected seat and New Work draft/model choices; a New Work overlay is hidden while Settings is open and restored after success. A saved session with failed route refresh offers `Retry routes`, never another sign-in retry. Seat pre-send sign-in actions open the matching provider in Settings; route selection remains in the seat. Cancellation leaves Settings status untouched.
- [x] one light and one dark frame. Evidence: running-app light and dark frames of the empty (both not signed in) and signed-in states, plus multiple-route, loading and error states if a fixture exists. Unshown states stay ungraded. Graded PASS 2026-11-03 from product-partner offscreen frames on staging 129136baf: signed out, signed in and status-error (Retry) in light and dark at 1280 and 900, plus Tab focus ring on Retry. These frames predate the current no-expiry copy and do not prove the updated signed-in rendering. Not shown: loading, multiple routes, long-status truncation, Enter and focus return (line above stays open).
