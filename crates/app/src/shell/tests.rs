use super::helpers::{detail_focus_is_visible, wide_focus_target_is_visible};
use super::sidebar_rendering::sidebar_seats_for_unconfirmed_status;
use super::widgets::{disconnected_banner_visible, inbox_count_is_unknown, visible_inbox_count};
use super::{
    AppDestination, AppShell, PaletteFocusTarget, PortableImportNotice, RosterUiState,
    WideFocusTarget, WideSidebarVisibility, consume_palette_enter_key_up, focus_narrow_detail,
    focus_ring_visibility, focus_roster_seat, inbox_count_project_ids, increase_contrast_override,
    is_schedule_shortcut, is_seat_control_shortcut, keyboard_row_is_focused,
    move_narrow_focus_for_tab, project_creation_from_root, project_root_recovery,
    roster_handles_vertical_navigation, seat_accessibility_label, seat_task_label,
    selected_seat_position, selected_seat_unavailability, set_keyboard_navigation_active,
    sidebar_is_visible, step_roster_index, step_wide_focus_target, swallow_held_palette_enter,
    toggle_sidebar_state, truncate_seat_name,
};
use crate::fixtures::{AppScreen, AppSeat, AppSeatStatus, fixture_snapshot};
use crate::palette::app_palette_results;
use crate::seat_view::{ControlActionState, ControlPresentation};
use crate::theme::appearance_override;
use gpui::{
    AppContext as _, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    px, size,
};

#[path = "tests/focus_navigation.rs"]
mod focus_navigation;

#[path = "tests/keymap_dispatch.rs"]
mod keymap_dispatch;

#[path = "tests/away_focus.rs"]
mod away_focus;

#[path = "tests/hull_navigation.rs"]
mod hull_navigation;

#[path = "tests/root_recovery.rs"]
mod root_recovery;

#[path = "tests/navigation_and_escape.rs"]
mod navigation_and_escape;

#[path = "tests/project_selection.rs"]
mod project_selection;

#[path = "tests/keyboard_shortcuts.rs"]
mod keyboard_shortcuts;

#[path = "tests/project_sidebar.rs"]
mod project_sidebar;

#[path = "tests/project_home_navigation.rs"]
mod project_home_navigation;

#[path = "tests/shell_state.rs"]
mod shell_state;

struct PaletteActivationHarness {
    shell: gpui::Entity<super::AppShell>,
}

fn new_shortcuts_shell(
    window: &mut gpui::Window,
    cx: &mut gpui::Context<PaletteActivationHarness>,
) -> gpui::Entity<super::AppShell> {
    cx.new(|cx| {
        super::AppShell::new(
            window,
            cx,
            crate::launch::AppLaunch {
                data_dir: None,
                fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
            },
        )
    })
}

impl Render for PaletteActivationHarness {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        gpui::div().size_full().child(self.shell.clone())
    }
}

struct NewWorkFocusHarness {
    shell: gpui::Entity<super::AppShell>,
    opener: FocusHandle,
}

impl Render for NewWorkFocusHarness {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        gpui::div()
            .size_full()
            .child(
                gpui::div()
                    .track_focus(&self.opener)
                    .tab_stop(true)
                    .child("Open New Work"),
            )
            .child(self.shell.clone())
    }
}

fn seat_detail_focus_fixture() -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    crate::shell::runtime_data::RuntimeProjectData,
    hull_core::SeatView,
    crate::fixtures::AppSnapshot,
) {
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime executor");
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let runtime = hull_runtime::Runtime::new(
        hull_runtime::Store::open(root.path().join("hull.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    executor
        .block_on(runtime.submit(hull_runtime::RuntimeCommand::CreateProject {
            command_id: hull_core::CommandId::new(),
            project,
            name: "Focus test".to_owned(),
            root: Some(root.path().to_owned()),
        }))
        .expect("create test project");
    executor
        .block_on(runtime.submit(hull_runtime::RuntimeCommand::CreateSeat {
            command_id: hull_core::CommandId::new(),
            project,
            seat: seat_id,
            name: "Builder".to_owned(),
            role: "implementer".to_owned(),
        }))
        .expect("create test seat");
    let runtime_seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .expect("load test seat")
        .seats
        .into_iter()
        .next()
        .expect("test seat exists");
    let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Focus test",
    );
    let mut fixture = fixture_snapshot(AppScreen::NoSeats);
    fixture.screen = AppScreen::Populated;
    fixture.project_name = Some("Focus test".to_owned());
    fixture.seats.push(AppSeat {
        id: seat_id.to_string(),
        name: "Builder".to_owned(),
        current_task: None,
        pod: None,
        status: AppSeatStatus::Idle,
        age: String::new(),
        activity_detail: String::new(),
        held: None,
    });
    (root, executor, data, runtime_seat, fixture)
}
