use super::*;

#[cfg(target_os = "macos")]
pub(super) struct ContrastObserver(
    objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>,
);

#[cfg(target_os = "macos")]
impl Drop for ContrastObserver {
    fn drop(&mut self) {
        use objc2_app_kit::NSWorkspace;

        // SAFETY: this token came from this notification center and has not been removed.
        unsafe {
            let observer: &objc2::runtime::AnyObject = (*self.0).as_ref();
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .removeObserver(observer);
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) struct ContrastObserver;

pub(super) fn selected_seat_position(
    seats: &[SeatView],
    started_seat: &mut Option<hull_core::SeatId>,
    previously_selected: Option<hull_core::SeatId>,
) -> Option<usize> {
    if let Some(started_seat_id) = *started_seat {
        return seats.iter().position(|seat| seat.seat == started_seat_id);
    }
    previously_selected.and_then(|id| seats.iter().position(|seat| seat.seat == id))
}

pub(super) fn set_keyboard_navigation_active(roster: &mut RosterUiState, active: bool) {
    roster.keyboard_navigation_active = active;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WideFocusTarget {
    ProjectSwitcher,
    Roster,
    Detail,
}

#[derive(Clone, Copy)]
pub(super) struct ShellLayout {
    pub(super) narrow: bool,
    pub(super) sidebar_visible: bool,
    pub(super) sidebar_collapsed: bool,
    pub(super) fullscreen: bool,
}

pub(super) fn toggle_sidebar_state(roster: &mut RosterUiState, narrow: bool) {
    if narrow {
        roster.sidebar_overlay = !roster.sidebar_overlay;
    } else {
        roster.wide_sidebar_visibility = match roster.wide_sidebar_visibility {
            WideSidebarVisibility::Visible => WideSidebarVisibility::Hidden,
            WideSidebarVisibility::Hidden => WideSidebarVisibility::Visible,
        };
        roster.sidebar_overlay = false;
    }
}

pub(super) fn sidebar_is_visible(narrow: bool, sidebar_overlay: bool) -> bool {
    !narrow || !sidebar_overlay
}

pub(super) fn focus_roster_seat(
    roster: &mut RosterUiState,
    rail_index: &mut usize,
    seat_index: usize,
) {
    *rail_index = seat_index;
    set_keyboard_navigation_active(roster, true);
    roster.narrow_detail_focus_active = false;
    roster.wide_focus_target = Some(WideFocusTarget::Roster);
}

pub(super) fn focus_narrow_detail(roster: &mut RosterUiState) {
    set_keyboard_navigation_active(roster, true);
    roster.narrow_detail_focus_active = true;
    roster.wide_focus_target = Some(WideFocusTarget::Detail);
}

pub(super) fn focus_narrow_roster(roster: &mut RosterUiState) {
    set_keyboard_navigation_active(roster, true);
    roster.narrow_detail_focus_active = false;
    roster.wide_focus_target = Some(WideFocusTarget::Roster);
}

pub(super) fn move_narrow_focus_for_tab(
    roster: &mut RosterUiState,
    reverse: bool,
    has_selected_seat: bool,
) -> bool {
    if reverse && roster.narrow_detail_focus_active {
        focus_narrow_roster(roster);
        true
    } else if !reverse
        && roster.keyboard_navigation_active
        && !roster.narrow_detail_focus_active
        && has_selected_seat
    {
        focus_narrow_detail(roster);
        true
    } else {
        false
    }
}

pub(super) fn step_wide_focus_target(
    current: Option<WideFocusTarget>,
    reverse: bool,
    has_project_switcher: bool,
    has_roster: bool,
) -> WideFocusTarget {
    let mut targets = [None; 3];
    let mut length = 0;
    if has_project_switcher {
        targets[length] = Some(WideFocusTarget::ProjectSwitcher);
        length += 1;
    }
    if has_roster {
        targets[length] = Some(WideFocusTarget::Roster);
        length += 1;
    }
    targets[length] = Some(WideFocusTarget::Detail);
    length += 1;
    let current_index = targets[..length]
        .iter()
        .position(|target| *target == current)
        .unwrap_or(if reverse { 0 } else { length - 1 });
    let next_index = if reverse {
        (current_index + length - 1) % length
    } else {
        (current_index + 1) % length
    };
    targets
        .get(next_index)
        .copied()
        .flatten()
        .unwrap_or(WideFocusTarget::Detail)
}

pub(super) fn roster_handles_vertical_navigation(
    wide_mode: bool,
    focus_target: Option<WideFocusTarget>,
) -> bool {
    !wide_mode || focus_target != Some(WideFocusTarget::Detail)
}

#[cfg(target_os = "macos")]
pub(super) fn watch_contrast_preference(
    cx: &mut Context<AppShell>,
) -> (ContrastObserver, Task<()>) {
    use block2::RcBlock;
    use objc2_app_kit::{NSWorkspace, NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification};
    use objc2_foundation::NSOperationQueue;

    let (changed, mut changes) = tokio::sync::mpsc::unbounded_channel();
    // SAFETY: the block only sends on a channel, runs on the main queue, and the returned token is
    // removed from this notification center when `ContrastObserver` drops.
    let observer = unsafe {
        NSWorkspace::sharedWorkspace()
            .notificationCenter()
            .addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
                None,
                Some(&NSOperationQueue::mainQueue()),
                &RcBlock::new(move |_| {
                    // The receiver is closed when the window stops observing.
                    let _receiver_closed = changed.send(()).is_err();
                }),
            )
    };
    let task = cx.spawn(async move |this, cx| {
        while changes.recv().await.is_some() {
            if this
                .update(cx, |_, cx| super::apply_theme(cx.window_appearance(), cx))
                .is_err()
            {
                break;
            }
        }
    });
    (ContrastObserver(observer), task)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn watch_contrast_preference(
    cx: &mut Context<AppShell>,
) -> (ContrastObserver, Task<()>) {
    (ContrastObserver, cx.spawn(async |_, _| {}))
}

/// Takes the Return key-up that matches the Return key-down which ran a palette command, so it
/// cannot click the row that took focus when the palette closed (#130).
pub(super) fn consume_palette_enter_key_up(is_enter: bool, pending: &mut bool) -> bool {
    is_enter && std::mem::take(pending)
}

pub(super) fn step_roster_index(index: usize, count: usize, forward: bool) -> usize {
    crate::list_nav::step_clamped(Some(index), count, if forward { 1 } else { -1 }).unwrap_or(0)
}
