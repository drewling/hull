use super::{
    AnyElement, AppShell, FocusHandle, IntoElement, ParentElement, ScrollHandle, Styled, Window,
    div,
};
use gpui::InteractiveElement;
use std::{cell::RefCell, rc::Rc};

pub(super) fn is_plain_activation(event: &gpui::KeyDownEvent) -> bool {
    activation_key_is_plain(
        event.keystroke.key.as_str(),
        event.is_held,
        event.keystroke.modifiers,
    )
}

fn activation_key_is_plain(key: &str, is_held: bool, modifiers: gpui::Modifiers) -> bool {
    !is_held && !modifiers.modified() && matches!(key, "enter" | "return" | "space")
}

impl AppShell {
    pub(super) fn handle_project_flyout_dismissal(
        &mut self,
        key: &str,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        if !self.project_overlay_open || !matches!(key, "escape" | "tab") {
            return false;
        }
        self.project_overlay_open = false;
        if let Some(trigger_focus) = self.project_overlay_return_focus.take() {
            let reverse = event.keystroke.modifiers.shift;
            if key == "tab" {
                cx.on_next_frame(window, move |_, window, cx| {
                    trigger_focus.focus(window, cx);
                    if reverse {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                });
            } else {
                trigger_focus.focus(window, cx);
            }
        }
        window.prevent_default();
        cx.notify();
        true
    }
}

#[derive(Clone, Default)]
pub(super) struct SidebarKeyboardTraversal(
    Rc<RefCell<Vec<(FocusHandle, usize, String)>>>,
    Rc<RefCell<Vec<(usize, FocusHandle)>>>,
);

impl SidebarKeyboardTraversal {
    pub(super) fn set_parent(&self, position: usize, parent: FocusHandle) {
        self.1.borrow_mut().push((position, parent));
    }

    fn tree_target(&self, position: usize, key: &str) -> Option<usize> {
        let targets = self.0.borrow();
        let parents = self.1.borrow();
        match key {
            "home" => (!targets.is_empty()).then_some(0),
            "end" => targets.len().checked_sub(1),
            "right" => {
                let (focus, _, _) = targets.get(position)?;
                parents
                    .iter()
                    .find_map(|(child, parent)| (parent == focus).then_some(*child))
            }
            "left" => {
                let (_, parent) = parents.iter().find(|(child, _)| *child == position)?;
                targets.iter().position(|(focus, _, _)| focus == parent)
            }
            _ => None,
        }
    }

    fn focus_position(
        &self,
        position: usize,
        window: &mut Window,
        cx: &mut gpui::App,
        scroll_handle: &ScrollHandle,
    ) {
        if let Some((focus, scroll_index, _)) = self.0.borrow().get(position) {
            focus.focus(window, cx);
            scroll_handle.scroll_to_item(*scroll_index);
        }
    }

    pub(super) fn register(
        &self,
        focus: FocusHandle,
        scroll_index: usize,
        element_id: impl Into<String>,
    ) -> usize {
        let mut targets = self.0.borrow_mut();
        let position = targets.len();
        targets.push((focus, scroll_index, element_id.into()));
        position
    }

    pub(super) fn first(&self) -> Option<FocusHandle> {
        self.0.borrow().first().map(|(focus, _, _)| focus.clone())
    }

    pub(super) fn first_scroll_index(&self) -> Option<usize> {
        self.0
            .borrow()
            .first()
            .map(|(_, scroll_index, _)| *scroll_index)
    }

    pub(super) fn position_for_scroll_index(&self, scroll_index: usize) -> Option<usize> {
        self.0
            .borrow()
            .iter()
            .position(|(_, target_scroll_index, _)| *target_scroll_index == scroll_index)
    }

    pub(super) fn move_to(
        &self,
        position: usize,
        down: bool,
        window: &mut Window,
        cx: &mut gpui::App,
        scroll_handle: &ScrollHandle,
    ) -> bool {
        let targets = self.0.borrow();
        let target_position = if down {
            position.checked_add(1).filter(|next| *next < targets.len())
        } else {
            position.checked_sub(1)
        };
        let Some((focus, scroll_index, _)) = target_position.and_then(|next| targets.get(next))
        else {
            return false;
        };
        focus.focus(window, cx);
        scroll_handle.scroll_to_item(*scroll_index);
        true
    }
}

pub(super) fn handle_key(
    event: &gpui::KeyDownEvent,
    window: &mut Window,
    cx: &mut gpui::App,
    traversal: &SidebarKeyboardTraversal,
    position: usize,
    scroll_handle: &ScrollHandle,
    parent: (&FocusHandle, usize),
) {
    if event.is_held {
        return;
    }
    let handled = match event.keystroke.key.as_str() {
        "up" => {
            if !traversal.move_to(position, false, window, cx, scroll_handle) {
                parent.0.focus(window, cx);
                scroll_handle.scroll_to_item(parent.1);
            }
            true
        }
        "down" => {
            traversal.move_to(position, true, window, cx, scroll_handle);
            true
        }
        "left" | "right" | "home" | "end" => {
            if let Some(target) = traversal.tree_target(position, &event.keystroke.key) {
                traversal.focus_position(target, window, cx, scroll_handle);
            } else if event.keystroke.key == "left" {
                parent.0.focus(window, cx);
                scroll_handle.scroll_to_item(parent.1);
            }
            true
        }
        _ => false,
    };
    if !handled {
        return;
    }
    window.prevent_default();
    cx.stop_propagation();
}

#[allow(clippy::too_many_arguments)]
pub(super) fn traversal_wrapper(
    row: impl IntoElement,
    position: usize,
    scroll_handle: &ScrollHandle,
    traversal: &SidebarKeyboardTraversal,
    parent: (&FocusHandle, usize),
) -> AnyElement {
    let traversal = traversal.clone();
    let scroll_handle = scroll_handle.clone();
    let parent_focus = parent.0.clone();
    let parent_scroll_index = parent.1;
    div()
        .w_full()
        .on_key_down(move |event, window, cx| {
            handle_key(
                event,
                window,
                cx,
                &traversal,
                position,
                &scroll_handle,
                (&parent_focus, parent_scroll_index),
            );
        })
        .child(row)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{SidebarKeyboardTraversal, activation_key_is_plain};

    #[test]
    fn activation_requires_an_unmodified_press_of_enter_or_space() {
        let no_modifiers = gpui::Modifiers::default();
        assert!(activation_key_is_plain("enter", false, no_modifiers));
        assert!(activation_key_is_plain("return", false, no_modifiers));
        assert!(activation_key_is_plain("space", false, no_modifiers));
        assert!(!activation_key_is_plain("tab", false, no_modifiers));
        assert!(!activation_key_is_plain("space", true, no_modifiers));

        for modifiers in [
            gpui::Modifiers {
                shift: true,
                ..Default::default()
            },
            gpui::Modifiers {
                platform: true,
                ..Default::default()
            },
            gpui::Modifiers {
                control: true,
                ..Default::default()
            },
            gpui::Modifiers {
                alt: true,
                ..Default::default()
            },
            gpui::Modifiers {
                function: true,
                ..Default::default()
            },
        ] {
            assert!(!activation_key_is_plain("space", false, modifiers));
            assert!(!activation_key_is_plain("enter", false, modifiers));
        }
    }

    #[gpui::test]
    fn tree_arrows_follow_parents_without_entering_a_sibling(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let traversal = SidebarKeyboardTraversal::default();
            let seats = cx.focus_handle();
            let pod = cx.focus_handle();
            let seat = cx.focus_handle();
            let sibling = cx.focus_handle();
            let seats_index = traversal.register(seats.clone(), 3, "seats");
            let pod_index = traversal.register(pod.clone(), 4, "pod");
            let seat_position = traversal.register(seat, 5, "seat");
            let sibling_index = traversal.register(sibling, 6, "sibling");
            traversal.set_parent(pod_index, seats.clone());
            traversal.set_parent(seat_position, pod);
            traversal.set_parent(sibling_index, seats);

            assert_eq!(traversal.tree_target(seats_index, "right"), Some(pod_index));
            assert_eq!(
                traversal.tree_target(pod_index, "right"),
                Some(seat_position)
            );
            assert_eq!(
                traversal.tree_target(seat_position, "left"),
                Some(pod_index)
            );
            assert_eq!(traversal.tree_target(seat_position, "right"), None);
            assert_eq!(traversal.tree_target(sibling_index, "right"), None);
            assert_eq!(
                traversal.tree_target(seat_position, "home"),
                Some(seats_index)
            );
            assert_eq!(
                traversal.tree_target(seat_position, "end"),
                Some(sibling_index)
            );
        });
    }

    #[gpui::test]
    fn collapsed_group_does_not_expose_hidden_children_to_right_arrow(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            let traversal = SidebarKeyboardTraversal::default();
            let collapsed_group = cx.focus_handle();
            let next_group = cx.focus_handle();
            let collapsed_position = traversal.register(collapsed_group.clone(), 4, "build-team");
            let next_position = traversal.register(next_group, 5, "review-team");

            // A collapsed group renders no child targets, so right-arrow is a leaf operation.
            assert_eq!(traversal.tree_target(collapsed_position, "right"), None);
            assert_eq!(
                traversal.tree_target(collapsed_position, "end"),
                Some(next_position)
            );
        });
    }
}
