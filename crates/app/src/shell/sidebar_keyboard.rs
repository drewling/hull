use super::{
    AnyElement, AppShell, FocusHandle, IntoElement, ParentElement, ScrollHandle, Styled, Window,
    div,
};
use gpui::{InteractiveElement, WeakEntity};
use std::{cell::RefCell, rc::Rc};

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
        let Some((focus, scroll_index, element_id)) =
            target_position.and_then(|next| targets.get(next))
        else {
            return false;
        };
        if std::env::var_os("HULL_SIDEBAR_FOCUS_TRACE").is_some() {
            let focused = window.focused(cx);
            let focused_target = focused.as_ref().and_then(|focused| {
                targets
                    .iter()
                    .position(|(candidate, _, _)| candidate == focused)
            });
            let focused_element = focused_target
                .and_then(|position| targets.get(position))
                .map_or("outside-sidebar-traversal", |(_, _, element_id)| {
                    element_id.as_str()
                });
            eprintln!(
                "sidebar-focus current={focused_target:?}:{focused_element} target={} element={element_id} scroll_index={scroll_index}",
                target_position.unwrap_or_default()
            );
        }
        focus.focus(window, cx);
        scroll_handle.scroll_to_item(*scroll_index);
        true
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_key(
    event: &gpui::KeyDownEvent,
    window: &mut Window,
    cx: &mut gpui::App,
    traversal: &SidebarKeyboardTraversal,
    position: usize,
    scroll_handle: &ScrollHandle,
    parent_focus: &FocusHandle,
    parent_scroll_index: usize,
    _shell: &WeakEntity<AppShell>,
) {
    if event.is_held {
        return;
    }
    if std::env::var_os("HULL_SIDEBAR_FOCUS_TRACE").is_some() {
        let focused = window.focused(cx);
        let focused_target = focused.as_ref().and_then(|focused| {
            traversal
                .0
                .borrow()
                .iter()
                .position(|(candidate, _, _)| candidate == focused)
        });
        let focused_element = focused_target
            .and_then(|position| traversal.0.borrow().get(position).cloned())
            .map_or("outside-sidebar-traversal".to_owned(), |(_, _, id)| id);
        eprintln!(
            "sidebar-key key={} handler_position={position} current={focused_target:?}:{focused_element}",
            event.keystroke.key
        );
    }
    let handled = match event.keystroke.key.as_str() {
        "up" => {
            if !traversal.move_to(position, false, window, cx, scroll_handle) {
                parent_focus.focus(window, cx);
                scroll_handle.scroll_to_item(parent_scroll_index);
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
                parent_focus.focus(window, cx);
                scroll_handle.scroll_to_item(parent_scroll_index);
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
    parent_focus: &FocusHandle,
    parent_scroll_index: usize,
    shell: &WeakEntity<AppShell>,
) -> AnyElement {
    let traversal = traversal.clone();
    let scroll_handle = scroll_handle.clone();
    let parent_focus = parent_focus.clone();
    let shell = shell.clone();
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
                &parent_focus,
                parent_scroll_index,
                &shell,
            );
        })
        .child(row)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::SidebarKeyboardTraversal;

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
}
