use crate::{keymap::ActionId, list_nav::step_clamped};

pub(super) fn keyboard_action_target(
    selected: Option<ActionId>,
    visible: &[ActionId],
    list_focused: bool,
) -> Option<ActionId> {
    let selected = selected.filter(|selected| visible.contains(selected));
    if list_focused {
        selected.or_else(|| visible.first().copied())
    } else {
        None
    }
}

pub(super) fn select_visible_action(
    selected: Option<ActionId>,
    visible: &[ActionId],
    key: &str,
) -> Option<ActionId> {
    let current = selected.and_then(|id| visible.iter().position(|item| *item == id));
    let index = match key {
        "home" => 0,
        "end" => visible.len().checked_sub(1)?,
        "up" => step_clamped(current, visible.len(), -1)?,
        "down" => step_clamped(current, visible.len(), 1)?,
        _ => return None,
    };
    visible.get(index).copied()
}
