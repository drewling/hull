# U2b accessibility status

## C5 status: AX label blocked

The roster now middle-truncates long seat names and exposes the full name with the seat's primary status, held-work count, and last-active age in a tooltip. A tested helper builds the same complete descriptive label for a future accessibility bridge.

This does **not** provide a VoiceOver accessibility label. The app is pinned to GPUI 0.2.2, whose available element API has no accessibility tree or label setter. A local inspection of the pinned crate source found no `accesskit`, `accessibility`, or `a11y` API. Do not treat the tooltip or helper as an accessibility-tree implementation. C5 AX remains blocked and is not claimed as accepted.

## Follow-up

Revisit when either GPUI exposes an accessibility API or Hull deliberately adds a native macOS NSAccessibility bridge. Until then, this is a documented v1 limitation. The full label helper is retained as a small seam for that future integration.

## Verification boundary

Unit tests cover middle truncation, full descriptive label construction, and roster navigation boundaries. They verify helper behavior only, not VoiceOver announcements or an accessibility tree.
