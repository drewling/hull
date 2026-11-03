# Slice 11 progress

## Current state

Shared row, focus and theme components and several Inbox, Learned, Settings and sidebar improvements are in place. Project Home mission usage now puts cost and tokens on one muted line, with explicit unknown, partial and estimated labels; focused formatter tests pass. This scoped implementation does not close the Project Home comparison or whole-app acceptance below. Slice 11 is not accepted. Earlier captures and simulated states do not prove the whole running app.

Project Home Active work now shows a current persisted cancellation declaration and its reason on a separate metadata line. Pending obligations and observed or recorded execution facts remain unchanged. Store integration coverage confirms cancelled work with an outstanding obligation stays in Active work. Native visual proof for this row is pending QA release of the live normal Store.

The project menu offers Open in Finder for a persisted project root and disables it for legacy projects without one. Opening the correct folder, keyboard access and visual states still need a signed running-app check.

The quit warning is scoped to the active Hull chat response state. It guards Cmd-Q/menu Quit and platform close requests on both the main and About windows, without claiming partial-output persistence or resumption. A two-window GPUI regression covers main and About close requests; native prompt behavior remains unobserved, so Slice 11 acceptance stays open.

Background decision alerts now use GPUI system notifications when a decision is routed to the user while its window is inactive. The generic message avoids exposing the question, and the per-decision notification is dismissed when answered, cancelled or routed away. Focused tests and platform delivery verification remain pending; this does not close Slice 11 acceptance.

The About window now includes a manual, report-only update check against the approved GitHub Releases configuration. Version comparison is semantic and the check does not download or install anything. The configured latest-release endpoint currently returns 404, so that outcome remains unavailable rather than up to date. A live comparison and native visual, keyboard and VoiceOver proof are still pending.

## Next and acceptance gaps

- **About update check:** The approved release endpoint currently returns 404, so live current/newer-version results are unverified. Keep failures unavailable, not up to date. Native visual, keyboard and VoiceOver proof remain pending.
- **Learned:** fix and verify scrolling, off-screen focus, Show fewer and failure states. Designer reviews the result.
- **Inbox:** verify Answered, empty, loading, error, narrow and larger-text states, and keyboard access to Refresh.
- **Sidebar:** The Needs-you title-row sizing fix is in PR #1008. This successor centers compact-rail controls and moves the divider below the macOS titlebar. QA and the designer must recheck narrow states on a matching artifact; native acceptance remains open until then.
- **Decision notifications:** run the focused event tests and verify native delivery while Hull is inactive, plus dismissal on answer, cancellation and route change.
- **Seat transcript Copy:** an isolated GPUI regression clicks message and code Copy, checks exact test-clipboard contents, and verifies the latest copy feedback survives the previous timer and then clears. This does not establish native visual, keyboard or VoiceOver acceptance.
- **Hull chat:** review populated and running states, including Stop, retry, persistence, scrolling and Copy. User-bubble and code-block Copy were not implemented at the last recorded checkpoint. Seat view now offers Stop and Escape for the active turn. Integrated GPUI/Runtime automation verifies Escape drops the provider stream for the exact active RunId, the Runtime snapshot has no current run or task afterward, and the durable task row still exists. This fixture has no durable transcript record, so transcript preservation is unverified. Runtime Stop waits for provider-stream drop, and App pending/failure tests pass at `8cb6c4c8` (478 passed, 3 ignored). Edit and retry is now offered only for a failed turn with the authoritative `This message was not sent.` marker. It loads the original text into the existing composer; the user must choose Send. A GPUI regression test is added, but has not run yet. Native mouse/keyboard acceptance and exact-head light/dark screenshots remain open.
- **Settings:** verify compact-rail selection, shortcut awkward/error states and keyboard behavior. Voice and microphone need real-device verification.
- **Settings > Providers:** section and per-route sign-in/status actions are implemented, with a dedicated sign-in “Try again” separate from status-check “Retry”. Focused profile-action tests pass. Running-app light/dark and empty, signed-in, multiple-route, loading and error states remain unverified. Owner: ui-impl-2.
- **Routines:** The empty state now provides an inline `New routine` action, with the duplicate header action hidden only in that state. Shared-dev visual confirmation is pending while core-qa retains the shared app and normal Store. This does not close the all-screen comparison or click-through.
- **Whole app:** refresh README screenshots. Designer compares each screen to its closest reference and walks the app by mouse and keyboard in light and dark at 900 and 1280 widths. Cover empty, error, long text and focus states. Record and fix remaining noticeable gaps. Main-lead owns acceptance.
