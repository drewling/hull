# Slice 11 progress

## Current state

Shared row, focus and theme components and several Inbox, Learned, Settings and sidebar improvements are in place. Slice 11 is not accepted. Earlier captures and simulated states do not prove the whole running app.

## Next and acceptance gaps

- **Learned:** fix and verify scrolling, off-screen focus, Show fewer and failure states. Designer reviews the result.
- **Inbox:** verify Answered, empty, loading, error, narrow and larger-text states, and keyboard access to Refresh.
- **Sidebar:** ui-impl-2 is aligning compact-rail controls and moving the divider below the macOS titlebar. Clipped Needs you titles remain open on the existing carrier after #932; QA and designer recheck narrow states.
- **Hull chat:** review populated and running states, including Stop, retry, persistence, scrolling and Copy. User-bubble and code-block Copy were not implemented at the last recorded checkpoint. Do not claim confirmed cancellation without Runtime confirmation.
- **Settings:** verify compact-rail selection, shortcut awkward/error states and keyboard behavior. Voice and microphone need real-device verification.
- **Whole app:** refresh README screenshots. Designer compares each screen to its closest reference and walks the app by mouse and keyboard in light and dark at 900 and 1280 widths. Cover empty, error, long text and focus states. Record and fix remaining noticeable gaps. Main-lead owns acceptance.
