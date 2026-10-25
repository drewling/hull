use gpui::{FocusHandle, Window};

/// Keep Tab and Shift-Tab inside a rendered focus group.
///
/// The group must already be marked as a GPUI `tab_group`, and `first_stop`
/// must be its first tabbable child. Normal focus movement is preserved while
/// it stays inside the group. When it escapes, forward movement wraps to the
/// first child and reverse movement wraps to the last child.
pub(crate) fn cycle_focus_within(
    group: &FocusHandle,
    first_stop: &FocusHandle,
    previous: bool,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    if previous {
        window.focus_prev(cx);
    } else {
        window.focus_next(cx);
    }
    if group.contains_focused(window, cx) {
        return;
    }

    if previous {
        group.focus(window, cx);
        window.focus_next(cx);
        let mut last_stop = None;
        while let Some(focused) = window.focused(cx) {
            if !group.contains(&focused, window) {
                break;
            }
            last_stop = Some(focused);
            window.focus_next(cx);
        }
        if let Some(last_stop) = last_stop {
            last_stop.focus(window, cx);
        }
    } else {
        first_stop.focus(window, cx);
    }
}
