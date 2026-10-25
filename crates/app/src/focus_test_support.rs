use gpui::{FocusHandle, VisualTestContext};

/// Assert which named stop owns focus after a screen-specific keyboard action.
///
/// Keeping traversal in each screen test exercises that screen's real key handling while this
/// helper makes focus-state checks consistent and produces useful failure messages.
pub(crate) fn assert_tab_cycle(
    window: &mut VisualTestContext,
    stops: &[(&str, FocusHandle)],
    start: usize,
) {
    assert!(!stops.is_empty(), "focus cycle must have at least one stop");
    assert!(
        start < stops.len(),
        "starting focus stop index is out of bounds"
    );
    assert_focused(window, stops, start);

    for step in 1..=stops.len() {
        window.simulate_keystrokes("tab");
        assert_focused(window, stops, (start + step) % stops.len());
    }

    for step in 1..=stops.len() {
        window.simulate_keystrokes("shift-tab");
        assert_focused(window, stops, (start + stops.len() - step) % stops.len());
    }
}

fn assert_focused(window: &mut VisualTestContext, stops: &[(&str, FocusHandle)], expected: usize) {
    window.update(|window, _| {
        for (index, (name, handle)) in stops.iter().enumerate() {
            assert_eq!(
                handle.is_focused(window),
                index == expected,
                "focus should be on {:?} (stop {expected}), not {:?} (stop {index})",
                stops[expected].0,
                name,
            );
        }
    });
}
