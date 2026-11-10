use super::*;

pub(super) fn schedule_composer_on_next_frame(
    composer: Entity<NewWorkComposer>,
    window: &mut Window,
) {
    window.on_next_frame(move |window, cx| {
        composer.update(cx, |composer, cx| {
            composer.schedule_from_shortcut(window, cx);
        });
    });
}

pub(super) fn selected_seat_position(
    seats: &[AppSeat],
    started_seat: &mut Option<String>,
    previously_selected: Option<&str>,
) -> Option<usize> {
    if let Some(started_seat_id) = started_seat.as_deref() {
        return seats.iter().position(|seat| seat.id == started_seat_id);
    }
    previously_selected.and_then(|id| seats.iter().position(|seat| seat.id == id))
}

pub(super) fn project_creation_from_root(
    root: std::path::PathBuf,
) -> (RuntimeCommand, (ProjectId, String)) {
    let name = root
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("Project")
        .to_owned();
    let project = ProjectId::new();
    (
        RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: name.clone(),
            root,
        },
        (project, name),
    )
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PaletteFocusTarget {
    Shell,
    SidebarOverlay,
}

#[derive(Clone, Copy)]
pub(super) struct DetailLayout {
    pub(super) name_limit: usize,
    pub(super) rail_mode: bool,
    pub(super) sidebar_visible: bool,
}

#[derive(Clone, Copy)]
pub(super) struct ShellLayout {
    pub(super) narrow: bool,
    pub(super) sidebar_visible: bool,
    pub(super) sidebar_width: f32,
    pub(super) fullscreen: bool,
}

#[derive(Clone, Copy)]
pub(super) struct FocusVisibility {
    pub(super) project_switcher: bool,
    pub(super) roster: bool,
}

pub(super) fn toggle_sidebar_state(
    roster: &mut RosterUiState,
    keyboard_navigation: bool,
    narrow: bool,
) -> PaletteFocusTarget {
    if narrow {
        roster.sidebar_overlay = !roster.sidebar_overlay;
        if keyboard_navigation {
            set_keyboard_navigation_active(roster, true);
            roster.narrow_detail_focus_active = false;
            roster.wide_focus_target = Some(WideFocusTarget::Roster);
        }
    } else {
        roster.wide_sidebar_visibility = match roster.wide_sidebar_visibility {
            WideSidebarVisibility::Visible => WideSidebarVisibility::Hidden,
            WideSidebarVisibility::Hidden => WideSidebarVisibility::Visible,
        };
        roster.sidebar_overlay = false;
        roster.narrow_detail_focus_active = false;
        roster.wide_focus_target = Some(
            if roster.wide_sidebar_visibility == WideSidebarVisibility::Hidden {
                WideFocusTarget::Detail
            } else {
                WideFocusTarget::Roster
            },
        );
        if keyboard_navigation {
            set_keyboard_navigation_active(roster, true);
        }
    }
    if narrow && roster.sidebar_overlay {
        PaletteFocusTarget::SidebarOverlay
    } else {
        PaletteFocusTarget::Shell
    }
}

pub(super) fn sidebar_is_visible(
    narrow: bool,
    sidebar_overlay: bool,
    wide_sidebar_visibility: WideSidebarVisibility,
) -> bool {
    if narrow {
        !sidebar_overlay
    } else {
        wide_sidebar_visibility == WideSidebarVisibility::Visible
    }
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

pub(super) fn wide_focus_target_is_visible(
    narrow: bool,
    target: Option<WideFocusTarget>,
    expected: WideFocusTarget,
) -> bool {
    !narrow && target == Some(expected)
}

pub(super) fn focus_ring_visibility(roster: &RosterUiState, narrow: bool) -> (bool, bool, bool) {
    let keyboard_navigation_active = roster.keyboard_navigation_active;
    let project_switcher = keyboard_navigation_active
        && wide_focus_target_is_visible(
            narrow,
            roster.wide_focus_target,
            WideFocusTarget::ProjectSwitcher,
        );
    let roster_focused = keyboard_navigation_active
        && if narrow {
            !roster.narrow_detail_focus_active
        } else {
            roster.sidebar_overlay || roster.wide_focus_target == Some(WideFocusTarget::Roster)
        };
    let detail = keyboard_navigation_active && narrow && roster.narrow_detail_focus_active;
    (project_switcher, roster_focused, detail)
}

pub(super) fn roster_handles_vertical_navigation(
    wide_mode: bool,
    sidebar_visibility: WideSidebarVisibility,
    focus_target: Option<WideFocusTarget>,
) -> bool {
    !wide_mode
        || (sidebar_visibility == WideSidebarVisibility::Visible
            && focus_target != Some(WideFocusTarget::Detail))
}

pub(super) fn watch_contrast_preference(cx: &mut Context<AppShell>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let next = fixture_increase_contrast(system_increase_contrast_enabled());
            if this
                .read_with(cx, |shell, _| shell.ui.increase_contrast)
                .ok()
                == Some(next)
            {
                continue;
            }
            if this
                .update(cx, |shell, cx| {
                    shell.ui.increase_contrast = next;
                    shell.apply_theme(cx);
                })
                .is_err()
            {
                break;
            }
        }
    })
}

/// Takes the Return key-up that matches the Return key-down which ran a palette command, so it
/// cannot click the row that took focus when the palette closed (#130).
pub(super) fn consume_palette_enter_key_up(is_enter: bool, pending: &mut bool) -> bool {
    is_enter && std::mem::take(pending)
}

#[cfg(test)]
mod palette_enter_key_up_tests {
    use super::consume_palette_enter_key_up;

    #[test]
    fn return_key_up_after_a_palette_command_does_not_reach_the_focused_row() {
        let mut pending = true;

        assert!(!consume_palette_enter_key_up(false, &mut pending));
        assert!(consume_palette_enter_key_up(true, &mut pending));
        assert!(!consume_palette_enter_key_up(true, &mut pending));
    }
}
