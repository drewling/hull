use crate::{keymap::ActionId, list_nav::step_clamped};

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

#[cfg(test)]
mod tests {
    use super::select_visible_action;
    use crate::keymap::ActionId;

    #[test]
    fn visible_shortcut_navigation_clamps_and_handles_filtered_selection() {
        let visible = [ActionId::ToggleSidebar, ActionId::OpenSettings];

        assert_eq!(
            select_visible_action(None, &visible, "down"),
            Some(ActionId::ToggleSidebar)
        );
        assert_eq!(
            select_visible_action(None, &visible, "up"),
            Some(ActionId::OpenSettings)
        );
        assert_eq!(
            select_visible_action(Some(ActionId::ToggleSidebar), &visible, "up"),
            Some(ActionId::ToggleSidebar)
        );
        assert_eq!(
            select_visible_action(Some(ActionId::OpenSettings), &visible, "down"),
            Some(ActionId::OpenSettings)
        );
        assert_eq!(
            select_visible_action(Some(ActionId::OpenSettings), &visible, "home"),
            Some(ActionId::ToggleSidebar)
        );
        assert_eq!(
            select_visible_action(Some(ActionId::ToggleSidebar), &visible, "end"),
            Some(ActionId::OpenSettings)
        );
        assert_eq!(
            select_visible_action(Some(ActionId::OpenCommandPalette), &visible, "down"),
            Some(ActionId::ToggleSidebar)
        );
        assert_eq!(select_visible_action(None, &[], "down"), None);
    }
}
