use gpui::{
    Anchor, AnyElement, Context, DismissEvent, Entity, FocusHandle, Focusable, FontWeight,
    HighlightStyle, InteractiveElement, Keystroke, MouseButton, PathPromptOptions, Render,
    ScrollHandle, StyledText, Subscription, Task, Window, WindowAppearance, div, prelude::*, px,
    svg, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::kbd::Kbd;
use gpui_component::{
    Disableable, Icon, IconName, Sizable, h_flex, menu::PopupMenu, menu::PopupMenuItem,
    popover::Popover, tooltip::Tooltip,
};
use std::cell::RefCell;
use std::time::Duration;
use std::{rc::Rc, sync::Arc};

#[cfg(target_os = "macos")]
use objc2_app_kit::NSWorkspace;

use hull_core::{CommandId, ProjectId};
use hull_runtime::RuntimeCommand;

use crate::{
    fixtures::{AppScreen, AppSeat, AppSeatStatus, AppSnapshot},
    hull_row::HullRow,
    launch::AppLaunch,
    palette::{
        Availability, PaletteCommandId, PaletteEffect, PaletteKey, PaletteResultId, PaletteState,
        app_palette_results, app_palette_results_with_control, append_prompt_commands,
        apply_keymap_shortcuts, label_match_ranges,
    },
    theme::{
        BODY_SIZE, CONTROL_HEIGHT, CONTROL_HEIGHT_SM, CONTROL_RADIUS, DIALOG_WIDTH, ICON_SIZE,
        LABEL_SIZE, LIST_ROW_HEIGHT, META_SIZE, PAGE_TITLE_LINE, PAGE_TITLE_SIZE,
        PALETTE_SEARCH_HEIGHT, PROJECT_HOME_DECISION_ROW_HEIGHT, PROJECT_HOME_MAX_WIDTH,
        PROJECT_HOME_ROW_HEIGHT, PROJECT_HOME_SECTION_GAP, SEAT_ROW_HEIGHT, SIDEBAR_RAIL_WIDTH,
        SIDEBAR_WIDTH, SURFACE_RADIUS, TITLE_SIZE, TITLEBAR_CONTENT_LEADING_INSET,
        TITLEBAR_FULLSCREEN_LEADING_INSET, TITLEBAR_HEIGHT, TITLEBAR_TOP_PAD,
        TITLEBAR_WINDOWED_LEADING_INSET, Theme, spacing,
    },
};

#[path = "runtime_data/mod.rs"]
pub(crate) mod runtime_data;
use crate::keymap::{self, ActionId, KeymapState};
use crate::project_home::{ProjectCostCoverage, ProjectHomeModel, ProjectHomeSection};
use palette_rendering::app_shell_palette_overlay;
use project_home_rendering::project_home_view;
use sidebar_rendering::project_list_rows;

mod destination_navigation;
mod palette_interactions;
mod palette_rendering;
mod palette_rows;
mod project_home_age;
mod project_home_rendering;
mod sidebar_rendering;
mod sidebar_rows;
use crate::routines_view::RoutinesView;
use crate::seat_view::{SeatView as SeatViewEntity, SeatViewTarget};
use crate::user_model_view::UserModelView;
pub(in crate::shell) use destination_navigation::AppDestination;
use destination_navigation::initial_destination;
use runtime_data::new_work::{
    NewWorkComposer, ScheduleTargetError, available_seat_ids, resolve_schedule_target,
};
use runtime_data::{
    ProjectListLoadOutcome, ProjectLoadError, ProjectLoadOutcome, ProjectSelection,
    ProjectSelectionEpoch, RuntimeHost, RuntimeProjectData, StartedRun, valid_project_event_page,
};
#[allow(clippy::wildcard_imports)]
use sidebar_rows::*;

fn schedule_composer_on_next_frame(composer: Entity<NewWorkComposer>, window: &mut Window) {
    window.on_next_frame(move |window, cx| {
        composer.update(cx, |composer, cx| {
            composer.schedule_from_shortcut(window, cx);
        });
    });
}

fn selected_seat_position(
    seats: &[AppSeat],
    started_seat: &mut Option<String>,
    previously_selected: Option<&str>,
) -> Option<usize> {
    if let Some(started_seat_id) = started_seat.as_deref() {
        return seats.iter().position(|seat| seat.id == started_seat_id);
    }
    previously_selected.and_then(|id| seats.iter().position(|seat| seat.id == id))
}

fn project_creation_from_root(root: std::path::PathBuf) -> (RuntimeCommand, (ProjectId, String)) {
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
            root: Some(root),
        },
        (project, name),
    )
}

#[allow(clippy::struct_excessive_bools)]
pub struct AppShell {
    inbox: Option<gpui::Entity<crate::decisions_view::DecisionsView>>,
    inbox_subscription: Option<Subscription>,
    capture_decision: Option<hull_core::DecisionId>,
    capture_answered: bool,
    capture_retry_proposal: bool,
    routines_view: Option<gpui::Entity<RoutinesView>>,
    user_model_view: Option<gpui::Entity<UserModelView>>,
    shortcuts_view: Option<gpui::Entity<crate::shortcuts_view::ShortcutsView>>,
    new_work: Option<gpui::Entity<NewWorkComposer>>,
    new_work_subscription: Option<Subscription>,
    new_work_notice: Option<String>,
    destination: AppDestination,
    snapshot: AppSnapshot,
    capture_mode: bool,
    runtime_data_dir: Option<std::path::PathBuf>,
    runtime_host: Option<Arc<RuntimeHost>>,
    runtime_data: Option<RuntimeProjectData>,
    provider_usage: Vec<crate::provider_usage::ProviderUsage>,
    provider_usage_task: Option<Task<()>>,
    project_items: Vec<hull_runtime::ProjectListItem>,
    project_list_next_offset: Option<usize>,
    project_list_loading: bool,
    project_list_error: bool,
    project_list_task: Option<Task<()>>,
    project_picker_task: Option<Task<()>>,
    inbox_count: crate::decisions::InboxCountState,
    inbox_count_task: Option<Task<()>>,
    inbox_count_epoch: u64,
    project_command_task: Option<Task<()>>,
    project_menu: Option<ProjectId>,
    switcher_menu: Rc<RefCell<Option<Entity<PopupMenu>>>>,
    rename_project: Option<ProjectId>,
    rename_input: Entity<InputState>,
    _rename_subscription: Subscription,
    project_notice: Option<String>,
    runtime_seats: Vec<hull_core::SeatView>,
    pending_run_stream: Option<StartedRun>,
    started_seat_to_select: Option<String>,
    seat_view: Option<gpui::Entity<SeatViewEntity>>,
    seat_view_target: Option<SeatViewTarget>,
    seat_view_dto: Option<hull_core::SeatView>,
    seat_view_theme_key: Option<(bool, bool)>,
    seat_view_epoch: u64,
    runtime_bootstrap_task: Option<Task<()>>,
    selection_epochs: ProjectSelectionEpoch,
    load_in_flight: bool,
    load_pending: bool,
    project_load_task: Option<Task<()>>,
    project_home: Option<ProjectHomeModel>,
    project_home_task: Option<Task<()>>,
    project_event_task: Option<Task<()>>,
    project_event_generation: u64,
    project_event_cursor: Option<hull_core::EventCursor>,
    capacity_wait_task: Option<Task<()>>,
    _appearance_subscription: Subscription,
    _contrast_task: Task<()>,
    ui: ShellUiState,
    focus_handle: FocusHandle,
    window_handle: gpui::AnyWindowHandle,
    main_content_focus: FocusHandle,
    overlay_focus_handle: FocusHandle,
    palette_return_focus: Option<FocusHandle>,
    palette_scroll_handle: ScrollHandle,
    rail_index: usize,
    selected_index: Option<usize>,
    palette: PaletteState,
    palette_notice: Option<String>,
    palette_command_epoch: u64,
}

#[derive(Default)]
struct ShellUiState {
    increase_contrast: bool,
    appearance_override: Option<WindowAppearance>,
    switcher_open: bool,
    roster: RosterUiState,
    palette_enter_latched: bool,
}

#[derive(Default)]
struct RosterUiState {
    keyboard_navigation_active: bool,
    narrow_detail_focus_active: bool,
    sidebar_overlay: bool,
    wide_sidebar_visibility: WideSidebarVisibility,
    wide_focus_target: Option<WideFocusTarget>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum WideSidebarVisibility {
    #[default]
    Visible,
    Hidden,
}

fn set_keyboard_navigation_active(roster: &mut RosterUiState, active: bool) {
    roster.keyboard_navigation_active = active;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WideFocusTarget {
    ProjectSwitcher,
    Roster,
    Detail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaletteFocusTarget {
    Shell,
    SidebarOverlay,
}

#[derive(Clone, Copy)]
struct DetailLayout {
    name_limit: usize,
    rail_mode: bool,
    sidebar_visible: bool,
}

#[derive(Clone, Copy)]
struct ShellLayout {
    narrow: bool,
    sidebar_visible: bool,
    sidebar_width: f32,
    fullscreen: bool,
}

#[derive(Clone, Copy)]
struct FocusVisibility {
    project_switcher: bool,
    roster: bool,
}

fn toggle_sidebar_state(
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

fn sidebar_is_visible(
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

fn focus_roster_seat(roster: &mut RosterUiState, rail_index: &mut usize, seat_index: usize) {
    *rail_index = seat_index;
    set_keyboard_navigation_active(roster, true);
    roster.narrow_detail_focus_active = false;
    roster.wide_focus_target = Some(WideFocusTarget::Roster);
}

fn focus_narrow_detail(roster: &mut RosterUiState) {
    set_keyboard_navigation_active(roster, true);
    roster.narrow_detail_focus_active = true;
    roster.wide_focus_target = Some(WideFocusTarget::Detail);
}

fn focus_narrow_roster(roster: &mut RosterUiState) {
    set_keyboard_navigation_active(roster, true);
    roster.narrow_detail_focus_active = false;
    roster.wide_focus_target = Some(WideFocusTarget::Roster);
}

fn move_narrow_focus_for_tab(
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

fn step_wide_focus_target(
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
    targets[next_index].expect("focus target exists within the active target list")
}

fn wide_focus_target_is_visible(
    narrow: bool,
    target: Option<WideFocusTarget>,
    expected: WideFocusTarget,
) -> bool {
    !narrow && target == Some(expected)
}

fn detail_focus_is_visible(
    narrow: bool,
    narrow_detail_focus_active: bool,
    wide_focus_target: Option<WideFocusTarget>,
) -> bool {
    if narrow {
        narrow_detail_focus_active
    } else {
        wide_focus_target_is_visible(false, wide_focus_target, WideFocusTarget::Detail)
    }
}

fn focus_ring_visibility(roster: &RosterUiState, narrow: bool) -> (bool, bool, bool) {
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
    let detail = keyboard_navigation_active
        && narrow
        && detail_focus_is_visible(
            narrow,
            roster.narrow_detail_focus_active,
            roster.wide_focus_target,
        );
    (project_switcher, roster_focused, detail)
}

fn roster_handles_vertical_navigation(
    wide_mode: bool,
    sidebar_visibility: WideSidebarVisibility,
    focus_target: Option<WideFocusTarget>,
) -> bool {
    !wide_mode
        || (sidebar_visibility == WideSidebarVisibility::Visible
            && focus_target != Some(WideFocusTarget::Detail))
}

fn watch_contrast_preference(cx: &mut Context<AppShell>) -> Task<()> {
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
                    cx.notify();
                })
                .is_err()
            {
                break;
            }
        }
    })
}

impl AppShell {
    pub(crate) fn restore_focus_after_new_work(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
    }

    #[allow(clippy::too_many_lines)]
    pub fn new(window: &mut Window, cx: &mut Context<Self>, launch: AppLaunch) -> Self {
        if cx.try_global::<KeymapState>().is_none() {
            cx.set_global(KeymapState::load());
        }
        let snapshot = launch
            .fixture
            .clone()
            .unwrap_or_else(|| AppSnapshot::loading("Hull".to_owned()));
        let appearance_subscription =
            cx.observe_window_appearance(window, |_this, _window, cx| cx.notify());
        let increase_contrast = fixture_increase_contrast(system_increase_contrast_enabled());
        let contrast_task = watch_contrast_preference(cx);
        let focus_handle = cx.focus_handle();
        let window_handle = window.window_handle();
        let main_content_focus = cx.focus_handle();
        let overlay_focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let palette = PaletteState::new(app_palette_results(
            &snapshot,
            None,
            Some("Open New work first"),
        ));
        let provider_usage = launch
            .provider_usage_fixture
            .map(crate::launch::ProviderUsageFixture::providers)
            .unwrap_or_default();
        let rename_input = cx.new(|cx| InputState::new(window, cx).placeholder("Project name"));
        let rename_subscription = cx.subscribe(&rename_input, |_shell, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                let _ = input.read(cx).value();
                cx.notify();
            }
        });
        let mut shell = Self {
            inbox: None,
            inbox_subscription: None,
            capture_decision: launch.capture_decision,
            capture_answered: launch.capture_answered,
            capture_retry_proposal: launch.capture_retry_proposal,
            routines_view: None,
            user_model_view: None,
            shortcuts_view: None,
            new_work: None,
            new_work_subscription: None,
            new_work_notice: None,
            destination: initial_destination(&launch),
            snapshot,
            capture_mode: launch.fixture.is_some(),
            runtime_data_dir: launch.data_dir,
            runtime_host: None,
            runtime_data: None,
            provider_usage,
            provider_usage_task: None,
            project_items: Vec::new(),
            project_list_next_offset: None,
            project_list_loading: false,
            project_list_error: false,
            project_list_task: None,
            project_picker_task: None,
            inbox_count: crate::decisions::InboxCountState::Loading,
            inbox_count_task: None,
            inbox_count_epoch: 0,
            project_command_task: None,
            project_menu: None,
            switcher_menu: Rc::new(RefCell::new(None)),
            rename_project: None,
            rename_input,
            _rename_subscription: rename_subscription,
            project_notice: None,
            runtime_seats: Vec::new(),
            pending_run_stream: None,
            started_seat_to_select: None,
            seat_view: None,
            seat_view_target: None,
            seat_view_dto: None,
            seat_view_theme_key: None,
            seat_view_epoch: 0,
            runtime_bootstrap_task: None,
            selection_epochs: ProjectSelectionEpoch::default(),
            load_in_flight: false,
            load_pending: false,
            project_load_task: None,
            project_home: None,
            project_home_task: None,
            project_event_task: None,
            project_event_generation: 0,
            project_event_cursor: None,
            capacity_wait_task: None,
            _appearance_subscription: appearance_subscription,
            _contrast_task: contrast_task,
            ui: ShellUiState {
                increase_contrast,
                ..Default::default()
            },
            focus_handle,
            window_handle,
            main_content_focus,
            overlay_focus_handle,
            palette_return_focus: None,
            palette_scroll_handle: ScrollHandle::new(),
            rail_index: 0,
            selected_index: None,
            palette,
            palette_notice: None,
            palette_command_epoch: 0,
        };
        if !shell.capture_mode {
            shell.start_runtime_host(cx);
        }
        shell
    }

    fn start_runtime_host(&mut self, cx: &mut Context<Self>) {
        if self.capture_mode || self.runtime_bootstrap_task.is_some() || self.runtime_host.is_some()
        {
            return;
        }
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let data_dir = self.runtime_data_dir.clone();
        let worker = std::thread::Builder::new()
            .name("hull-runtime-bootstrap".to_owned())
            .spawn(move || {
                let host = data_dir.map_or_else(RuntimeHost::shared, RuntimeHost::shared_at);
                let _ = ready_tx.send(host);
            });
        if worker.is_err() {
            self.snapshot = AppSnapshot::load_error("Hull".to_owned());
            cx.notify();
            return;
        }
        self.runtime_bootstrap_task = Some(cx.spawn(async move |this, cx| {
            let result = ready_rx
                .await
                .unwrap_or_else(|_| Err("Runtime bootstrap worker stopped".to_owned()));
            let _ = this.update(cx, |shell, cx| {
                shell.runtime_bootstrap_task = None;
                if let Ok(host) = result {
                    shell.runtime_data = Some(host.data());
                    shell.runtime_host = Some(host);
                    shell.request_project_list(cx);
                    shell.request_project_home_load(cx);
                    shell.request_provider_usage_snapshot(cx);
                } else {
                    shell.snapshot = AppSnapshot::load_error("Hull".to_owned());
                    cx.notify();
                }
            });
        }));
    }

    fn request_provider_usage_snapshot(&mut self, cx: &mut Context<Self>) {
        if self.provider_usage_task.is_some() {
            return;
        }
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        self.provider_usage_task = Some(cx.spawn(async move |this, cx| {
            let snapshot = data.provider_usage_snapshot().await;
            let _ = this.update(cx, |shell, cx| {
                shell.provider_usage_task = None;
                if let Ok(snapshot) = snapshot {
                    shell.provider_usage = crate::provider_usage::from_snapshots(&snapshot);
                    cx.notify();
                }
            });
        }));
    }

    fn request_project_list(&mut self, cx: &mut Context<Self>) {
        self.request_project_page(0, cx);
    }

    fn request_more_projects(&mut self, cx: &mut Context<Self>) {
        if let Some(offset) = self.project_list_next_offset {
            self.request_project_page(offset, cx);
        }
    }

    fn retry_project_list(&mut self, cx: &mut Context<Self>) {
        if self.project_list_next_offset.is_some() && !self.project_items.is_empty() {
            self.request_more_projects(cx);
        } else {
            self.request_project_list(cx);
        }
    }

    fn request_project_page(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.project_list_task.is_some() {
            return;
        }
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        self.inbox_count_epoch = self.inbox_count_epoch.wrapping_add(1);
        self.inbox_count = crate::decisions::InboxCountState::Loading;
        self.project_list_loading = true;
        self.project_list_error = false;
        let task = cx.spawn(async move |this, cx| {
            let outcome = data.load_projects(offset, 500).await;
            let _ = this.update(cx, |shell, cx| shell.finish_project_list_load(outcome, cx));
        });
        self.project_list_task = Some(task);
        cx.notify();
    }

    fn create_project_from_picker(&mut self, cx: &mut Context<Self>) {
        if self.project_picker_task.is_some() {
            return;
        }
        self.project_notice = None;
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add project".into()),
        });
        self.project_picker_task = Some(cx.spawn(async move |this, cx| {
            let response = response.await;
            let _ = this.update(cx, |shell, cx| {
                shell.project_picker_task = None;
                match response {
                    Ok(Ok(Some(paths))) => {
                        if let Some(root) = paths.into_iter().next() {
                            shell.create_project_from_root(root, cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        shell.project_notice =
                            Some(format!("Could not open folder picker: {error}"));
                    }
                    Err(_) => {
                        shell.project_notice =
                            Some("Folder picker stopped before returning a selection".to_owned());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn create_project_from_root(&mut self, root: std::path::PathBuf, cx: &mut Context<Self>) {
        let (command, selection) = project_creation_from_root(root);
        self.submit_project_command(command, Some(selection), cx);
    }

    fn switch_project(&mut self, project: ProjectId, name: String, cx: &mut Context<Self>) {
        if self
            .runtime_data
            .as_ref()
            .is_some_and(|data| data.project() == project)
        {
            self.destination = AppDestination::ProjectHome;
            self.selected_index = None;
            self.started_seat_to_select = None;
            self.seat_view_target = None;
            self.request_project_home_load(cx);
            cx.notify();
            return;
        }
        if let Some(data) = self.runtime_data.clone() {
            self.reset_project_event_consumer();
            self.runtime_data = Some(data.for_project(project, name));
            self.destination = AppDestination::ProjectHome;
            self.selected_index = None;
            self.started_seat_to_select = None;
            self.seat_view_target = None;
            self.request_project_home_load(cx);
            cx.notify();
        }
    }

    fn set_appearance_override(
        &mut self,
        appearance: Option<WindowAppearance>,
        cx: &mut Context<Self>,
    ) {
        self.ui.appearance_override = appearance;
        cx.notify();
    }

    fn reset_project_event_consumer(&mut self) {
        self.project_event_generation = self.project_event_generation.wrapping_add(1);
        drop(self.project_event_task.take());
        self.project_event_cursor = None;
    }

    fn rename_project(&mut self, project: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.project_items.iter().find(|item| item.id == project) else {
            return;
        };
        let name = item.name.clone();
        self.rename_input.update(cx, |input, cx| {
            input.set_value(name, window, cx);
        });
        self.rename_project = Some(project);
        self.project_menu = None;
        cx.notify();
    }

    fn commit_project_rename(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.rename_project else {
            return;
        };
        let name = self.rename_input.read(cx).value().to_string();
        if name.trim().is_empty() {
            self.project_notice = Some("Project name cannot be empty".to_owned());
            cx.notify();
            return;
        }
        self.rename_project = None;
        self.submit_project_command(
            RuntimeCommand::RenameProject {
                command_id: CommandId::new(),
                project,
                name: name.trim().to_owned(),
            },
            None,
            cx,
        );
    }

    fn submit_project_command(
        &mut self,
        command: RuntimeCommand,
        select_created: Option<(ProjectId, String)>,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.runtime_data.clone() else {
            self.project_notice = Some("Runtime is not connected".to_owned());
            cx.notify();
            return;
        };
        if self.project_command_task.is_some() {
            return;
        }
        self.project_notice = None;
        let task = cx.spawn(async move |this, cx| {
            let result = data.submit_project_command(command).await;
            let _ = this.update(cx, |shell, cx| {
                shell.project_command_task = None;
                match result {
                    Ok(_) => {
                        if let Some((project, name)) = select_created {
                            shell.reset_project_event_consumer();
                            if let Some(data) = shell.runtime_data.as_ref() {
                                shell.runtime_data = Some(data.for_project(project, name));
                            }
                            shell.destination = AppDestination::ProjectHome;
                            shell.selected_index = None;
                            shell.seat_view_target = None;
                            shell.request_project_home_load(cx);
                        }
                        shell.request_project_list(cx);
                    }
                    Err(_) => {
                        shell.project_notice =
                            Some("Could not save project changes. Try again.".to_owned());
                    }
                }
                cx.notify();
            });
        });
        self.project_command_task = Some(task);
        cx.notify();
    }

    fn finish_project_list_load(
        &mut self,
        outcome: ProjectListLoadOutcome,
        cx: &mut Context<Self>,
    ) {
        self.project_list_loading = false;
        let mut count_is_complete = false;
        if let Ok(page) = outcome.result {
            if outcome.offset == 0 {
                self.project_items = page.projects;
            } else if outcome.offset == self.project_items.len() {
                self.project_items.extend(page.projects);
            }
            self.project_list_next_offset = page.next_offset;
            self.project_list_error = false;
            count_is_complete = self.project_list_next_offset.is_none();
        } else {
            self.project_list_error = true;
            self.inbox_count = crate::decisions::InboxCountState::Failed;
        }
        drop(self.project_list_task.take());
        if count_is_complete {
            self.refresh_inbox_count(cx);
        }
        cx.notify();
    }

    fn refresh_inbox_count(&mut self, cx: &mut Context<Self>) {
        self.inbox_count_epoch = self.inbox_count_epoch.wrapping_add(1);
        self.inbox_count = crate::decisions::InboxCountState::Loading;
        if self.project_list_next_offset.is_some() {
            cx.notify();
            return;
        }
        let Some(data) = self.runtime_data.clone() else {
            self.inbox_count = crate::decisions::InboxCountState::Failed;
            cx.notify();
            return;
        };
        let projects = self
            .project_items
            .iter()
            .filter(|project| project.archived_at.is_none())
            .map(|project| project.id)
            .collect::<Vec<_>>();
        let epoch = self.inbox_count_epoch;
        let task = cx.spawn(async move |this, cx| {
            let outcome = data.load_inbox_count(projects).await;
            let _ = this.update(cx, |shell, cx| {
                if shell.inbox_count_epoch != epoch {
                    return;
                }
                drop(shell.inbox_count_task.take());
                shell.inbox_count = match outcome.result {
                    Ok(count) => crate::decisions::InboxCountState::Ready(count),
                    Err(_) => crate::decisions::InboxCountState::Failed,
                };
                cx.notify();
            });
        });
        self.inbox_count_task = Some(task);
        cx.notify();
    }

    fn request_project_load(&mut self, cx: &mut Context<Self>) {
        if self.capture_mode {
            return;
        }
        let Some(data) = self.runtime_data.clone() else {
            self.snapshot = AppSnapshot::loading("Hull".to_owned());
            self.start_runtime_host(cx);
            return;
        };
        let selection = self.selection_epochs.select(data.project());
        drop(self.capacity_wait_task.take());
        if self.load_in_flight {
            self.load_pending = true;
            return;
        }
        self.start_project_load(selection, cx);
    }

    fn request_project_home_load(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let selection = ProjectSelection::new(data.project(), CommandId::new());
        let snoozed = self
            .project_home
            .as_ref()
            .map(|home| home.snoozed.clone())
            .unwrap_or_default();
        let mut home = ProjectHomeModel::new(selection, data.project_name().to_owned());
        home.snoozed = snoozed;
        self.project_home = Some(home);
        let project_name = data.project_name().to_owned();
        let event_generation = self.project_event_generation;
        let task = cx.spawn(async move |this, cx| {
            let outcome = data.load_project_home(selection).await;
            let _ = this.update(cx, |shell, cx| {
                let seat_snapshot = outcome.seat_view.as_ref().ok().cloned();
                let snapshot_cursor = seat_snapshot
                    .as_ref()
                    .filter(|snapshot| snapshot.project == selection.project())
                    .map(|snapshot| snapshot.cursor);
                if let Some(model) = shell.project_home.as_mut()
                    && model.apply(outcome)
                {
                    let selected_seat = shell
                        .selected_index
                        .and_then(|index| shell.snapshot.seats.get(index))
                        .map(|seat| seat.id.clone());
                    shell.snapshot = if let Some(snapshot) = seat_snapshot {
                        shell.runtime_seats.clone_from(&snapshot.seats);
                        AppSnapshot::from_runtime(project_name, snapshot)
                    } else {
                        shell.runtime_seats.clear();
                        AppSnapshot::load_error(project_name)
                    };
                    shell.selected_index = selected_seat
                        .and_then(|id| shell.snapshot.seats.iter().position(|seat| seat.id == id));
                    shell.rail_index = shell
                        .selected_index
                        .unwrap_or(0)
                        .min(shell.snapshot.seats.len().saturating_sub(1));
                    drop(shell.project_home_task.take());
                    cx.notify();
                }
                if let (Some(cursor), Some(data)) = (snapshot_cursor, shell.runtime_data.clone())
                    && data.project() == selection.project()
                    && shell.project_event_generation == event_generation
                    && shell.project_event_task.is_none()
                {
                    let cursor = shell.project_event_cursor.unwrap_or(cursor);
                    shell.start_project_event_consumer(data, cursor, event_generation, cx);
                }
            });
        });
        self.project_home_task = Some(task);
        cx.notify();
    }

    fn start_project_event_consumer(
        &mut self,
        data: RuntimeProjectData,
        cursor: hull_core::EventCursor,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let project = data.project();
        let window_handle = self.window_handle;
        self.project_event_cursor = Some(cursor);
        self.project_event_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(mut subscription) = data.subscribe_project_events(cursor) {
                'feed: loop {
                    let page = match subscription.next_page().await {
                        Ok(page) => page,
                        Err(_) => break,
                    };
                    let after = subscription.cursor();
                    if !valid_project_event_page(&page, project, after) {
                        break;
                    }

                    loop {
                        let selection = ProjectSelection::new(project, CommandId::new());
                        let outcome = data.load_project(selection).await;
                        let snapshot = match outcome.result {
                            Ok(snapshot)
                                if snapshot.project == project
                                    && snapshot.availability
                                        == hull_core::ViewAvailability::Available(())
                                    && snapshot.cursor >= page.next_cursor =>
                            {
                                snapshot
                            }
                            Err(ProjectLoadError::Busy) => {
                                tokio::time::sleep(Duration::from_millis(100)).await;
                                continue;
                            }
                            _ => break 'feed,
                        };
                        let applied = cx.update_window(window_handle, |_, window, app| {
                            this.update(app, |shell, cx| {
                                shell.apply_project_event_snapshot(
                                    project,
                                    generation,
                                    snapshot,
                                    page.next_cursor,
                                    &page,
                                    window,
                                    cx,
                                )
                            })
                        });
                        if !matches!(applied, Ok(Ok(true))) {
                            break 'feed;
                        }
                        if !subscription.acknowledge(page.next_cursor) {
                            break 'feed;
                        }
                        break;
                    }
                }
            }
            let _ = this.update(cx, |shell, cx| {
                if shell.project_event_generation == generation {
                    shell.project_event_task = None;
                    cx.notify();
                }
            });
        }));
    }

    fn apply_project_event_snapshot(
        &mut self,
        project: ProjectId,
        generation: u64,
        snapshot: hull_core::SeatViewSnapshot,
        cursor: hull_core::EventCursor,
        page: &hull_runtime::EventPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.project_event_generation != generation
            || self
                .runtime_data
                .as_ref()
                .is_none_or(|data| data.project() != project)
            || snapshot.project != project
            || snapshot.cursor < cursor
            || snapshot.seats.iter().any(|seat| seat.project != project)
        {
            return false;
        }

        let previously_selected = self
            .selected_index
            .and_then(|index| self.snapshot.seats.get(index))
            .map(|seat| seat.id.clone());
        let project_name = self
            .runtime_data
            .as_ref()
            .map_or_else(|| "Hull".to_owned(), |data| data.project_name().to_owned());
        self.runtime_seats.clone_from(&snapshot.seats);
        self.snapshot = AppSnapshot::from_runtime(project_name, snapshot.clone());
        self.selected_index = selected_seat_position(
            &self.snapshot.seats,
            &mut self.started_seat_to_select,
            previously_selected.as_deref(),
        );
        self.rail_index = self
            .selected_index
            .unwrap_or(0)
            .min(self.snapshot.seats.len().saturating_sub(1));
        self.project_event_cursor = Some(cursor);

        if let Some(home) = self.project_home.as_mut() {
            home.apply_seat_snapshot(&snapshot);
        }

        let selected_seat = self.selected_index.and_then(|index| {
            let selected_id = self.snapshot.seats.get(index)?.id.as_str();
            self.runtime_seats
                .iter()
                .find(|seat| seat.seat.to_string() == selected_id)
                .cloned()
        });
        if let (Some(data), Some(seat)) = (self.runtime_data.clone(), selected_seat) {
            let target_changed = self.seat_view_target.is_none_or(|target| {
                target.project != seat.project
                    || target.seat != seat.seat
                    || self
                        .seat_view_dto
                        .as_ref()
                        .is_none_or(|previous| previous.generation != seat.generation)
            });
            if target_changed {
                self.seat_view_epoch = self.seat_view_epoch.wrapping_add(1);
            }
            let target = SeatViewTarget {
                project: seat.project,
                seat: seat.seat,
                epoch: self.seat_view_epoch,
            };
            if let Some(view) = &self.seat_view {
                view.update(cx, |view, cx| {
                    view.set_target(data, target, seat.clone(), window, cx);
                });
            }
            self.seat_view_target = Some(target);
            self.seat_view_dto = Some(seat);
        }

        let selected_run = self.selected_index.and_then(|index| {
            let selected_id = self.snapshot.seats.get(index)?.id.as_str();
            self.runtime_seats
                .iter()
                .find(|seat| seat.seat.to_string() == selected_id)
                .and_then(|seat| match seat.current_run {
                    hull_core::ViewAvailability::Available(Some(run)) => Some(run),
                    _ => None,
                })
        });
        let selected_transcript_changed = selected_run.is_some_and(|run| {
            page.events.iter().any(|envelope| {
                matches!(
                    &envelope.event,
                    hull_core::DomainEvent::TranscriptCommitted { run: committed, .. }
                        if *committed == run
                )
            })
        });
        if selected_transcript_changed
            && let (Some(target), Some(view)) = (self.seat_view_target, self.seat_view.as_ref())
            && target.project == project
        {
            view.update(cx, |view, cx| view.refresh_transcript_for(target, cx));
        }
        cx.notify();
        true
    }

    fn start_project_load(&mut self, selection: ProjectSelection, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        self.load_in_flight = true;
        self.snapshot = AppSnapshot::loading(data.project_name().to_owned());
        let task = cx.spawn(async move |this, cx| {
            let outcome = data.load_project(selection).await;
            let _ = this.update(cx, |shell, cx| shell.finish_project_load(outcome, cx));
        });
        self.project_load_task = Some(task);
        cx.notify();
    }

    fn finish_project_load(&mut self, outcome: ProjectLoadOutcome, cx: &mut Context<Self>) {
        self.load_in_flight = false;
        if self.selection_epochs.is_current(outcome.selection) {
            if matches!(outcome.result, Err(ProjectLoadError::Busy)) {
                self.wait_for_read_capacity(outcome.selection, cx);
            } else {
                let previously_selected = self
                    .selected_index
                    .and_then(|index| self.snapshot.seats.get(index))
                    .map(|seat| seat.id.clone());
                self.snapshot =
                    if let Ok(snapshot) = outcome.result {
                        self.runtime_seats.clone_from(&snapshot.seats);
                        AppSnapshot::from_runtime(
                            self.runtime_data.as_ref().map_or_else(
                                || "Hull".to_owned(),
                                |data| data.project_name().to_owned(),
                            ),
                            snapshot,
                        )
                    } else {
                        self.runtime_seats.clear();
                        AppSnapshot::load_error(self.runtime_data.as_ref().map_or_else(
                            || "Hull".to_owned(),
                            |data| data.project_name().to_owned(),
                        ))
                    };
                self.selected_index = selected_seat_position(
                    &self.snapshot.seats,
                    &mut self.started_seat_to_select,
                    previously_selected.as_deref(),
                );
                self.rail_index = self
                    .selected_index
                    .unwrap_or(0)
                    .min(self.snapshot.seats.len().saturating_sub(1));
            }
        }
        drop(self.project_load_task.take());
        cx.notify();
        if self.load_pending {
            self.load_pending = false;
            self.request_project_load(cx);
        }
    }

    fn wait_for_read_capacity(&mut self, selection: ProjectSelection, cx: &mut Context<Self>) {
        if self.capacity_wait_task.is_some() {
            return;
        }
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        self.capacity_wait_task = Some(cx.spawn(async move |this, cx| {
            let available = data.wait_for_read_capacity().await;
            let _ = this.update(cx, |shell, cx| {
                drop(shell.capacity_wait_task.take());
                if !shell.selection_epochs.is_current(selection) {
                    return;
                }
                if available {
                    shell.start_project_load(selection, cx);
                } else {
                    shell.snapshot = AppSnapshot::load_error("Hull".to_owned());
                    cx.notify();
                }
            });
        }));
    }

    fn remember_palette_focus(&mut self) {
        self.palette_return_focus = Some(if self.ui.roster.sidebar_overlay {
            self.overlay_focus_handle.clone()
        } else {
            self.focus_handle.clone()
        });
    }

    fn restore_palette_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(composer) = &self.new_work
            && composer.read(cx).is_open()
        {
            composer.update(cx, |composer, cx| composer.focus_editor(window, cx));
            self.palette_return_focus = None;
        } else if let Some(focus_handle) = self.palette_return_focus.take() {
            focus_handle.focus(window, cx);
        } else {
            self.focus_handle.focus(window, cx);
        }
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_command_epoch = self.palette_command_epoch.wrapping_add(1);
        self.palette.close();
        self.restore_palette_focus(window, cx);
    }

    fn refresh_palette_commands(&mut self, cx: &mut Context<Self>) {
        self.palette_command_epoch = self.palette_command_epoch.wrapping_add(1);
        let epoch = self.palette_command_epoch;
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let snapshot = self.snapshot.clone();
        let selected_id = self
            .selected_index
            .and_then(|index| self.snapshot.seats.get(index))
            .map(|seat| seat.id.clone());
        let start_work_reason = self
            .new_work
            .as_ref()
            .map_or(Some("Open New work first"), |composer| {
                composer.read(cx).palette_start_reason()
            });
        let control_state = self.selected_control_action_state(cx);
        cx.spawn(async move |this, cx| {
            let registry = data.discover_commands().await;
            let _ = this.update(cx, |shell, cx| {
                if shell.palette_command_epoch != epoch || !shell.palette.is_open() {
                    return;
                }
                let mut items = app_palette_results_with_control(
                    &snapshot,
                    selected_id.as_deref(),
                    start_work_reason,
                    control_state,
                );
                if let Some(keymap) = cx.try_global::<KeymapState>() {
                    apply_keymap_shortcuts(&mut items, keymap);
                }
                match registry {
                    Ok(registry) => append_prompt_commands(&mut items, registry.entries()),
                    Err(error) => shell.palette_notice = Some(error),
                }
                shell.palette.replace_items(items);
                shell.palette.prioritize_running_seats(&snapshot.seats);
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_sidebar_overlay(
        &mut self,
        window: &mut Window,
        keyboard_navigation: bool,
        cx: &mut Context<Self>,
    ) {
        let narrow = window.bounds().size.width < px(960.);
        let focus_target = toggle_sidebar_state(&mut self.ui.roster, keyboard_navigation, narrow);
        self.palette.close();
        self.palette_return_focus = None;
        match focus_target {
            PaletteFocusTarget::Shell => self.focus_handle.focus(window, cx),
            PaletteFocusTarget::SidebarOverlay => self.overlay_focus_handle.focus(window, cx),
        }
    }

    fn select_next_seat_needing_you(&mut self, keyboard_navigation: bool) {
        let count = self.snapshot.seats.len();
        if let Some(offset) = (1..=count).find(|offset| {
            let index = (self.rail_index + *offset) % count;
            matches!(
                self.snapshot.seats[index].status,
                crate::fixtures::AppSeatStatus::Waiting | crate::fixtures::AppSeatStatus::Failed
            )
        }) {
            let index = (self.rail_index + offset) % count;
            self.rail_index = index;
            self.selected_index = Some(index);
            self.started_seat_to_select = None;
            if keyboard_navigation {
                focus_roster_seat(&mut self.ui.roster, &mut self.rail_index, index);
            }
        }
    }

    fn clear_keyboard_navigation(&mut self, cx: &mut Context<Self>) {
        if self.ui.roster.keyboard_navigation_active || self.ui.roster.narrow_detail_focus_active {
            set_keyboard_navigation_active(&mut self.ui.roster, false);
            cx.notify();
        }
    }

    fn handle_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let normalized_key = key.to_ascii_lowercase();
        if matches!(
            normalized_key.as_str(),
            "tab" | "up" | "down" | "left" | "right" | "enter"
        ) || (event.keystroke.modifiers.platform
            && matches!(normalized_key.as_str(), "1" | "2" | "\\"))
        {
            set_keyboard_navigation_active(&mut self.ui.roster, true);
        }
        if self.swallow_palette_enter_repeat(event, window) {
            return;
        }
        if self.handle_seat_control_shortcut(event, window, cx) {
            return;
        }
        if self.handle_named_shortcut(event, window, cx) {
            return;
        }
        if self.palette.is_open() {
            self.handle_palette_key_down(event, window, cx);
            return;
        }
        if self.handle_user_model_tab(&normalized_key, event, window, cx) {
            return;
        }
        if self.destination == AppDestination::Inbox {
            return;
        }
        self.handle_roster_key_down(event, window, cx);
    }

    fn handle_named_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::OpenCommandPalette, state))
        {
            if self.palette.is_open() {
                self.close_palette(window, cx);
            } else {
                self.palette_notice = None;
                self.remember_palette_focus();
                let selected_id = self
                    .selected_index
                    .and_then(|index| self.snapshot.seats.get(index))
                    .map(|seat| seat.id.as_str());
                let start_work_reason = self
                    .new_work
                    .as_ref()
                    .map_or(Some("Open New work first"), |composer| {
                        composer.read(cx).palette_start_reason()
                    });
                let mut items = app_palette_results_with_control(
                    &self.snapshot,
                    selected_id,
                    start_work_reason,
                    self.selected_control_action_state(cx),
                );
                if let Some(keymap) = cx.try_global::<KeymapState>() {
                    apply_keymap_shortcuts(&mut items, keymap);
                }
                self.palette.replace_items(items);
                self.palette.prioritize_running_seats(&self.snapshot.seats);
                self.palette.open();
                self.refresh_palette_commands(cx);
                self.focus_handle.focus(window, cx);
            }
            cx.notify();
            return true;
        }
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::SwitchProject, state))
            && !event.is_held
            && !self.palette.is_open()
            && self.new_work.is_none()
        {
            self.ui.switcher_open = !self.ui.switcher_open;
            window.prevent_default();
            cx.notify();
            return true;
        }
        if !self.palette.is_open()
            && cx
                .try_global::<KeymapState>()
                .is_some_and(|state| keymap::matches_state(event, ActionId::ToggleSidebar, state))
            && !event.is_held
        {
            self.toggle_roster_sidebar(window, cx);
            window.prevent_default();
            return true;
        }
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::NewWork, state))
            && !event.is_held
        {
            self.open_new_work(window, cx);
            window.prevent_default();
            return true;
        }
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::OpenSettings, state))
            && !event.is_held
        {
            self.open_settings(window, cx);
            window.prevent_default();
            return true;
        }
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::OpenInbox, state))
            && !event.is_held
        {
            self.destination = AppDestination::Inbox;
            self.initialize_inbox(window, cx);
            if let Some(inbox) = &self.inbox {
                inbox.update(cx, |inbox, cx| inbox.focus(window, cx));
            }
            window.prevent_default();
            cx.notify();
            return true;
        }
        if self.schedule_shortcut_requested(event, window, cx) {
            window.prevent_default();
            return true;
        }
        false
    }

    fn swallow_palette_enter_repeat(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
    ) -> bool {
        if !event.keystroke.key.eq_ignore_ascii_case("enter") {
            return false;
        }
        let palette_open = self.palette.is_open();
        let swallow_repeat = swallow_held_palette_enter(
            event.is_held,
            palette_open,
            &mut self.ui.palette_enter_latched,
        );
        if palette_open || swallow_repeat {
            window.prevent_default();
        }
        swallow_repeat
    }

    fn handle_user_model_tab(
        &self,
        normalized_key: &str,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.destination != AppDestination::UserModel {
            return false;
        }
        if normalized_key == "tab" {
            let mut boundary_focused = false;
            if let Some(view) = &self.user_model_view {
                view.update(cx, |view, cx| {
                    boundary_focused =
                        view.focus_tab_stop(event.keystroke.modifiers.shift, window, cx);
                });
            }
            if !boundary_focused {
                if event.keystroke.modifiers.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
            }
            window.prevent_default();
        }
        true
    }

    fn schedule_shortcut_requested(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::ScheduleWork, state))
            || event.is_held
            || !self
                .new_work
                .as_ref()
                .is_some_and(|composer| composer.read(cx).is_open())
        {
            return false;
        }

        if self.palette.is_open() {
            self.close_palette(window, cx);
        }
        if let Some(composer) = self.new_work.clone() {
            schedule_composer_on_next_frame(composer, window);
        }
        true
    }

    fn handle_key_up(&mut self, event: &gpui::KeyUpEvent, window: &mut Window) {
        if consume_palette_enter_key_up(
            event.keystroke.key.eq_ignore_ascii_case("enter"),
            &mut self.ui.palette_enter_latched,
        ) {
            window.prevent_default();
        }
    }

    fn handle_palette_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::ToggleSidebar, state))
        {
            if !event.is_held {
                self.toggle_sidebar_overlay(window, true, cx);
                cx.notify();
            }
            return;
        }
        if event.keystroke.modifiers.control && key.eq_ignore_ascii_case("p") {
            self.palette.handle_key(PaletteKey::Up);
            self.palette_notice = None;
            cx.notify();
            return;
        }
        if event.keystroke.modifiers.control && key.eq_ignore_ascii_case("n") {
            self.palette.handle_key(PaletteKey::Down);
            self.palette_notice = None;
            cx.notify();
            return;
        }
        if !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.platform
            && let Some(character) = event.keystroke.key_char.as_deref()
            && !character.chars().any(char::is_control)
        {
            self.palette.insert_text(character);
            self.palette_notice = None;
            cx.notify();
            return;
        }
        self.handle_palette_named_key(key, event.is_held, window, cx);
    }

    fn handle_palette_named_key(
        &mut self,
        key: &str,
        is_held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match key.to_ascii_lowercase().as_str() {
            "up" => self.move_palette_selection(PaletteKey::Up, cx),
            "down" => self.move_palette_selection(PaletteKey::Down, cx),
            "pageup" => self.move_palette_selection(PaletteKey::PageUp, cx),
            "pagedown" => self.move_palette_selection(PaletteKey::PageDown, cx),
            "left" => {
                self.palette.move_cursor(-1);
                cx.notify();
            }
            "right" => {
                self.palette.move_cursor(1);
                cx.notify();
            }
            "home" => {
                self.palette.move_cursor_to_start();
                cx.notify();
            }
            "end" => {
                self.palette.move_cursor_to_end();
                cx.notify();
            }
            "backspace" => {
                self.palette.backspace();
                self.palette_notice = None;
                cx.notify();
            }
            "delete" => {
                self.palette.delete_forward();
                self.palette_notice = None;
                cx.notify();
            }
            "enter" if !is_held => self.activate_palette_selection(window, cx, true),
            "escape" => {
                if matches!(
                    self.palette.handle_key(PaletteKey::Escape),
                    Some(PaletteEffect::Close)
                ) {
                    self.restore_palette_focus(window, cx);
                    self.palette_notice = None;
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn move_palette_selection(&mut self, key: PaletteKey, cx: &mut Context<Self>) {
        self.palette.handle_key(key);
        self.palette_notice = None;
        cx.notify();
    }

    fn toggle_roster_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let narrow = window.bounds().size.width < px(960.);
        let focus_target = toggle_sidebar_state(&mut self.ui.roster, true, narrow);
        match focus_target {
            PaletteFocusTarget::Shell => self.focus_handle.focus(window, cx),
            PaletteFocusTarget::SidebarOverlay => self.overlay_focus_handle.focus(window, cx),
        }
        cx.notify();
    }

    fn move_roster_selection(
        &mut self,
        down: bool,
        wide_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rail_index = step_roster_index(self.rail_index, self.snapshot.seats.len(), down);
        set_keyboard_navigation_active(&mut self.ui.roster, true);
        self.ui.roster.narrow_detail_focus_active = false;
        if !self.ui.roster.sidebar_overlay || !wide_mode {
            self.ui.roster.wide_focus_target = Some(WideFocusTarget::Roster);
        }
        if self.ui.roster.sidebar_overlay || wide_mode {
            self.overlay_focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    fn focus_wide_target(
        &self,
        target: WideFocusTarget,
        reverse: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            WideFocusTarget::ProjectSwitcher => self.focus_handle.focus(window, cx),
            WideFocusTarget::Roster => self.overlay_focus_handle.focus(window, cx),
            WideFocusTarget::Detail if reverse => window.focus_prev(cx),
            WideFocusTarget::Detail => window.focus_next(cx),
        }
    }

    fn handle_detail_tab(
        &mut self,
        reverse: bool,
        wide_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.destination == AppDestination::ProjectHome {
            if !self.main_content_focus.contains_focused(window, cx) {
                self.main_content_focus.focus(window, cx);
            }
            if reverse {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            window.prevent_default();
            cx.notify();
            return;
        }

        if !wide_mode
            && move_narrow_focus_for_tab(
                &mut self.ui.roster,
                reverse,
                self.selected_index.is_some(),
            )
        {
            self.focus_handle.focus(window, cx);
            window.prevent_default();
            cx.notify();
            return;
        }

        if wide_mode && self.ui.roster.wide_focus_target != Some(WideFocusTarget::Detail) {
            let target = step_wide_focus_target(
                self.ui.roster.wide_focus_target,
                reverse,
                sidebar_is_visible(
                    false,
                    self.ui.roster.sidebar_overlay,
                    self.ui.roster.wide_sidebar_visibility,
                ),
                !self.snapshot.seats.is_empty()
                    && self.ui.roster.wide_sidebar_visibility == WideSidebarVisibility::Visible,
            );
            self.ui.roster.wide_focus_target = Some(target);
            set_keyboard_navigation_active(&mut self.ui.roster, true);
            self.focus_wide_target(target, reverse, window, cx);
        } else if reverse {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        window.prevent_default();
        cx.notify();
    }

    fn handle_roster_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let wide_mode = window.bounds().size.width >= px(960.);
        match key {
            "up" | "down"
                if !self.snapshot.seats.is_empty()
                    && roster_handles_vertical_navigation(
                        wide_mode,
                        self.ui.roster.wide_sidebar_visibility,
                        self.ui.roster.wide_focus_target,
                    ) =>
            {
                self.move_roster_selection(key == "down", wide_mode, window, cx);
            }
            "tab" if self.ui.roster.sidebar_overlay => {
                if !self.snapshot.seats.is_empty() {
                    self.rail_index = step_roster_index(
                        self.rail_index,
                        self.snapshot.seats.len(),
                        !event.keystroke.modifiers.shift,
                    );
                    set_keyboard_navigation_active(&mut self.ui.roster, true);
                    self.overlay_focus_handle.focus(window, cx);
                    cx.notify();
                }
            }
            "tab" if !wide_mode => {
                self.handle_detail_tab(event.keystroke.modifiers.shift, false, window, cx);
            }
            "tab" if wide_mode => {
                self.ui.roster.narrow_detail_focus_active = false;
                self.handle_detail_tab(event.keystroke.modifiers.shift, true, window, cx);
            }
            "enter" if !self.snapshot.seats.is_empty() => {
                if wide_mode
                    && self
                        .ui
                        .roster
                        .wide_focus_target
                        .is_some_and(|target| target != WideFocusTarget::Roster)
                {
                    return;
                }
                self.selected_index = Some(self.rail_index);
                self.started_seat_to_select = None;
                self.destination = AppDestination::Seats;
                if !wide_mode {
                    focus_narrow_detail(&mut self.ui.roster);
                }
                if self.ui.roster.sidebar_overlay {
                    self.ui.roster.sidebar_overlay = false;
                    self.focus_handle.focus(window, cx);
                } else if !wide_mode {
                    self.focus_handle.focus(window, cx);
                }
                cx.notify();
            }
            "escape" if self.ui.roster.sidebar_overlay => {
                self.ui.roster.sidebar_overlay = false;
                self.focus_handle.focus(window, cx);
                cx.notify();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
fn is_schedule_shortcut(platform_modifier: bool, shift: bool, key: &str, is_held: bool) -> bool {
    platform_modifier && shift && key.eq_ignore_ascii_case("s") && !is_held
}

#[cfg(test)]
fn is_seat_control_shortcut(
    platform_modifier: bool,
    shift: bool,
    key: &str,
    is_held: bool,
) -> bool {
    platform_modifier && shift && key.eq_ignore_ascii_case("t") && !is_held
}

fn selected_seat_unavailability(snapshot: &AppSnapshot, seat_id: &str) -> Option<&'static str> {
    (!snapshot.seats.iter().any(|seat| seat.id == seat_id)).then_some("Seat was removed")
}

#[cfg(target_os = "macos")]
fn system_increase_contrast_enabled() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast()
}

#[cfg(not(target_os = "macos"))]
fn system_increase_contrast_enabled() -> bool {
    false
}

fn fixture_increase_contrast(system_setting: bool) -> bool {
    if !crate::theme::overrides_enabled() {
        return system_setting;
    }
    increase_contrast_override(
        std::env::var("HULL_INCREASE_CONTRAST").ok().as_deref(),
        system_setting,
    )
}

fn increase_contrast_override(value: Option<&str>, fallback: bool) -> bool {
    match value {
        Some("1") => true,
        Some("0") => false,
        _ => fallback,
    }
}

#[derive(Clone)]
enum SidebarEntry {
    Seat { fixture_index: usize, seat: AppSeat },
}

#[derive(Clone, Copy)]
struct RowState {
    selected: bool,
    keyboard_focused: bool,
}

#[derive(Clone)]
struct SidebarSelection {
    rail_index: usize,
    keyboard_navigation_active: bool,
    selected_index: Option<usize>,
    overlay_focus: Option<(usize, FocusHandle)>,
    destination: AppDestination,
}

fn render_titlebar(
    layout: ShellLayout,
    selected_seat: Option<&AppSeat>,
    detail_layout: DetailLayout,
    theme: &Theme,
) -> gpui::AnyElement {
    let mut titlebar = div()
        .h(px(TITLEBAR_HEIGHT))
        .w_full()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .border_b_1()
        .border_color(theme.border)
        .text_color(theme.text)
        .text_size(px(BODY_SIZE))
        .font_family(".AppleSystemUIFont");
    if layout.narrow {
        titlebar = titlebar.child(
            div()
                .w(px(SIDEBAR_RAIL_WIDTH))
                .h_full()
                .flex_shrink_0()
                .bg(theme.surface)
                .border_r_1()
                .border_color(theme.border),
        );
    } else if layout.sidebar_visible {
        titlebar = titlebar.child(
            div()
                .w(px(layout.sidebar_width))
                .h_full()
                .flex_shrink_0()
                .bg(theme.surface)
                .border_r_1()
                .border_color(theme.border),
        );
    }

    if let Some(seat) = selected_seat {
        titlebar = titlebar.child(detail_header(seat, detail_layout, theme, layout.fullscreen));
    } else {
        titlebar = titlebar.child(div().flex_1().h_full().bg(theme.bg));
    }
    titlebar.into_any_element()
}

impl Render for AppShell {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let appearance = self
            .ui
            .appearance_override
            .unwrap_or_else(|| fixture_appearance(window.appearance()));
        let theme = Theme::for_appearance(appearance, self.ui.increase_contrast);
        theme.apply_to_kit(cx);
        let narrow = window.bounds().size.width < px(960.);
        let (project_switcher, roster, _detail) = focus_ring_visibility(&self.ui.roster, narrow);
        let sidebar_width = if narrow {
            SIDEBAR_RAIL_WIDTH
        } else {
            SIDEBAR_WIDTH
        };

        let sidebar_visible = sidebar_is_visible(
            narrow,
            self.ui.roster.sidebar_overlay,
            self.ui.roster.wide_sidebar_visibility,
        );

        let detail_layout = DetailLayout {
            name_limit: if window.bounds().size.width < px(1_100.) {
                18
            } else {
                32
            },
            rail_mode: narrow,
            sidebar_visible,
        };
        let fullscreen = window.is_fullscreen();
        let layout = ShellLayout {
            narrow,
            sidebar_visible,
            sidebar_width,
            fullscreen,
        };
        let focus = FocusVisibility {
            project_switcher,
            roster,
        };

        let titlebar = render_titlebar(
            layout,
            self.selected_index
                .filter(|_| self.destination == AppDestination::Seats)
                .and_then(|index| self.snapshot.seats.get(index))
                .filter(|seat| {
                    self.destination != AppDestination::Seats
                        || !self
                            .runtime_seats
                            .iter()
                            .any(|runtime_seat| runtime_seat.seat.to_string() == seat.id)
                }),
            detail_layout,
            &theme,
        );

        self.initialize_inbox(window, cx);
        self.initialize_new_work(window, cx);
        let body = self.render_body(layout, focus, &theme, window, cx);

        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .child(titlebar)
            .child(body);
        if let Some(composer) = &self.new_work {
            root = root.child(composer.clone());
        }
        if self.palette.is_open() {
            root = root.child(app_shell_palette_overlay(
                &self.palette,
                self.palette_notice.as_deref(),
                window,
                &theme,
                cx.entity().downgrade(),
                &self.palette_scroll_handle,
            ));
        }
        if let Some(notice) = &self.new_work_notice {
            root = root.child(new_work_started_notice(notice, &theme));
        }
        if self.rename_project.is_some() {
            root = root.child(project_rename_overlay(
                &self.rename_input,
                &theme,
                cx.entity().downgrade(),
            ));
        }
        root.on_action(
            cx.listener(|this, _: &crate::decisions_view::ShowInbox, window, cx| {
                this.destination = AppDestination::Inbox;
                this.initialize_inbox(window, cx);
                if let Some(inbox) = &this.inbox {
                    inbox.update(cx, |inbox, cx| inbox.focus(window, cx));
                }
                cx.notify();
            }),
        )
        .track_focus(&self.focus_handle)
        .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
            this.clear_keyboard_navigation(cx);
        }))
        .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
            if this.destination == AppDestination::Settings
                && let Some(shortcuts) = this.shortcuts_view.as_ref()
                && shortcuts.read(cx).is_recording()
            {
                shortcuts.update(cx, |view, cx| {
                    view.intercept_recording_key(event, window, cx);
                });
                cx.stop_propagation();
                return;
            }
            let palette_shortcut = cx.try_global::<KeymapState>().is_some_and(|state| {
                keymap::matches_state(event, ActionId::OpenCommandPalette, state)
            });
            let seat_control_shortcut = !event.is_held
                && cx.try_global::<KeymapState>().is_some_and(|state| {
                    keymap::matches_state(event, ActionId::SeatControl, state)
                });
            if this.palette.is_open() || palette_shortcut || seat_control_shortcut {
                this.handle_key_down(event, window, cx);
                cx.stop_propagation();
            }
        }))
        .capture_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, window, _cx| {
            this.handle_key_up(event, window);
        }))
        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
            this.handle_key_down(event, window, cx);
        }))
    }
}

impl AppShell {
    fn initialize_new_work(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_work.is_some() {
            return;
        }
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let shell = cx.entity().downgrade();
        let composer = cx.new(|cx| NewWorkComposer::new(data, shell, window, cx));
        self.new_work_subscription = Some(cx.observe(&composer, |shell, composer, cx| {
            let started = composer.update(cx, |composer, _| composer.take_started_work());
            if let Some(started) = started {
                let project = started.run.project;
                let owner = started.run.owner;
                let notice = format!("Run started in {}", started.project_name);
                shell.new_work_notice = Some(notice.clone());
                if shell
                    .runtime_data
                    .as_ref()
                    .is_none_or(|data| data.project() != project)
                {
                    shell.reset_project_event_consumer();
                    if let Some(host) = shell.runtime_host.as_ref() {
                        shell.runtime_data = Some(
                            host.data()
                                .for_project(project, started.project_name.clone()),
                        );
                        shell.request_project_home_load(cx);
                    }
                }
                shell.destination = AppDestination::Seats;
                shell.pending_run_stream = Some(started.run);
                shell.started_seat_to_select = Some(owner.to_string());
                shell.selected_index = shell
                    .snapshot
                    .seats
                    .iter()
                    .position(|seat| seat.id == owner.to_string());
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(4)).await;
                    let _ = this.update(cx, |shell, cx| {
                        if shell.new_work_notice.as_deref() == Some(notice.as_str()) {
                            shell.new_work_notice = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
                cx.notify();
            }
        }));
        self.new_work = Some(composer);
    }

    fn open_new_work(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.initialize_new_work(window, cx);
        if let (Some(data), Some(composer)) = (&self.runtime_data, &self.new_work) {
            let project = data.project();
            let project_name = data.project_name().to_owned();
            composer.update(cx, |composer, cx| {
                composer.open_for_project(project, project_name, window, cx);
            });
        } else {
            self.new_work_notice = Some("Connect to Runtime before starting work".to_owned());
            cx.notify();
        }
    }

    pub(crate) fn open_new_routine_for_project(
        &mut self,
        project: ProjectId,
        target: Option<hull_core::SeatId>,
        instruction: String,
        schedule_focus: &gpui::FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(data) = self.runtime_data.as_ref() else {
            self.new_work_notice = Some("Connect to Runtime before scheduling work".to_owned());
            cx.notify();
            return false;
        };
        if data.project() != project {
            self.new_work_notice =
                Some("Open this project's workspace before creating its routine".to_owned());
            cx.notify();
            return false;
        }

        let eligible = available_seat_ids(project, &self.runtime_seats);
        let target = match resolve_schedule_target(target, &eligible) {
            Ok(target) => target,
            Err(ScheduleTargetError::Unavailable) => {
                self.new_work_notice = Some(
                    "That seat is no longer available. Choose an idle seat and try again"
                        .to_owned(),
                );
                cx.notify();
                return false;
            }
            Err(ScheduleTargetError::NoAvailableSeat) => {
                self.new_work_notice =
                    Some("No available seat. Add an idle seat before scheduling work".to_owned());
                cx.notify();
                return false;
            }
        };

        self.open_routines(window, cx);
        if let Some(view) = &self.routines_view {
            view.update(cx, |view, cx| {
                view.open_new_routine(target, instruction, Some(schedule_focus), window, cx);
            });
            true
        } else {
            self.new_work_notice =
                Some("Couldn't open routines. Try again from the project".to_owned());
            cx.notify();
            false
        }
    }

    pub(crate) fn restore_schedule_composer_focus(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(composer) = &self.new_work {
            composer.update(cx, |composer, cx| {
                composer.restore_schedule_focus(window, cx);
            });
        }
    }

    fn open_new_work_for_seat(
        &mut self,
        seat: hull_core::SeatId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.initialize_new_work(window, cx);
        if let (Some(data), Some(composer)) = (&self.runtime_data, &self.new_work) {
            let project = data.project();
            let project_name = data.project_name().to_owned();
            composer.update(cx, |composer, cx| {
                composer.open_for_seat(project, project_name, seat, window, cx);
            });
        } else {
            self.new_work_notice = Some("Connect to Runtime before starting work".to_owned());
            cx.notify();
        }
    }

    #[allow(clippy::too_many_lines)]
    fn render_body(
        &mut self,
        layout: ShellLayout,
        focus: FocusVisibility,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut body = div()
            .flex_1()
            .w_full()
            .flex()
            .flex_row()
            .bg(theme.bg)
            .text_color(theme.text)
            .text_size(px(BODY_SIZE))
            .font_family(".AppleSystemUIFont");

        if self.snapshot.screen == AppScreen::NoProject {
            if layout.sidebar_visible {
                body = body.child(project_switcher_only(
                    layout.sidebar_width,
                    &self.snapshot,
                    theme,
                    project_switcher_header(
                        self.snapshot.project_name.as_deref().unwrap_or("Hull"),
                        &self.project_items,
                        self.runtime_data.as_ref().map(RuntimeProjectData::project),
                        layout.sidebar_width,
                        self.project_command_task.is_some(),
                        self.ui.switcher_open,
                        focus.project_switcher,
                        self.ui.appearance_override,
                        self.ui.increase_contrast,
                        theme,
                        &cx.entity().downgrade(),
                        self.switcher_menu.clone(),
                    ),
                    &self.provider_usage,
                ));
            }
        } else if layout.sidebar_visible {
            body = body.child(sidebar(
                layout.sidebar_width,
                layout.narrow,
                &self.snapshot,
                &self.project_items,
                self.runtime_data.as_ref().map(RuntimeProjectData::project),
                self.project_list_loading,
                self.project_list_error,
                self.project_list_next_offset,
                self.project_command_task.is_some(),
                self.project_menu,
                self.project_notice.as_deref(),
                self.inbox_count,
                theme,
                &SidebarSelection {
                    rail_index: self.rail_index,
                    keyboard_navigation_active: focus.roster,
                    selected_index: self.selected_index,
                    overlay_focus: focus
                        .roster
                        .then(|| (self.rail_index, self.overlay_focus_handle.clone())),
                    destination: self.destination,
                },
                cx.entity().downgrade(),
                &self.provider_usage,
                project_switcher_header(
                    self.snapshot.project_name.as_deref().unwrap_or("Hull"),
                    &self.project_items,
                    self.runtime_data.as_ref().map(RuntimeProjectData::project),
                    layout.sidebar_width,
                    self.project_command_task.is_some(),
                    self.ui.switcher_open,
                    focus.project_switcher,
                    self.ui.appearance_override,
                    self.ui.increase_contrast,
                    theme,
                    &cx.entity().downgrade(),
                    self.switcher_menu.clone(),
                ),
            ));
        }

        let content = self.render_main_content(theme, window, cx);
        body = body.child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .track_focus(&self.main_content_focus)
                .tab_group()
                .tab_stop(false)
                .child(content),
        );
        if layout.narrow && self.ui.roster.sidebar_overlay {
            body = body.child(sidebar_overlay(
                &self.snapshot,
                &self.project_items,
                self.runtime_data.as_ref().map(RuntimeProjectData::project),
                self.project_list_loading,
                self.project_list_error,
                self.project_list_next_offset,
                self.project_command_task.is_some(),
                self.project_menu,
                self.project_notice.as_deref(),
                self.inbox_count,
                theme,
                &SidebarSelection {
                    rail_index: self.rail_index,
                    keyboard_navigation_active: self.ui.roster.keyboard_navigation_active,
                    selected_index: self.selected_index,
                    overlay_focus: Some((self.rail_index, self.overlay_focus_handle.clone())),
                    destination: self.destination,
                },
                cx.entity().downgrade(),
                project_switcher_header(
                    self.snapshot.project_name.as_deref().unwrap_or("Hull"),
                    &self.project_items,
                    self.runtime_data.as_ref().map(RuntimeProjectData::project),
                    SIDEBAR_WIDTH,
                    self.project_command_task.is_some(),
                    self.ui.switcher_open,
                    focus.project_switcher,
                    self.ui.appearance_override,
                    self.ui.increase_contrast,
                    theme,
                    &cx.entity().downgrade(),
                    self.switcher_menu.clone(),
                ),
                &self.provider_usage,
            ));
        }
        body
    }

    fn render_routines_content(&self, theme: &Theme) -> gpui::AnyElement {
        if let Some(routines) = &self.routines_view {
            return div()
                .flex_1()
                .h_full()
                .child(routines.clone())
                .into_any_element();
        }
        empty_state(
            "Routines unavailable",
            "Connect to Runtime to view project routines.",
            theme,
        )
        .into_any_element()
    }

    fn render_project_home_content(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        project_home_view(
            self.project_home.as_ref(),
            theme,
            &cx.entity().downgrade(),
            window,
            cx,
        )
    }

    fn render_main_content(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        if self.destination == AppDestination::Inbox {
            if let Some(inbox) = &self.inbox {
                return div()
                    .flex_1()
                    .h_full()
                    .child(inbox.clone())
                    .into_any_element();
            }
            return div()
                .flex_1()
                .p_6()
                .child("Connecting to Runtime…")
                .into_any_element();
        }
        if self.destination == AppDestination::ProjectHome {
            return self.render_project_home_content(theme, window, cx);
        }
        if self.destination == AppDestination::Routines {
            return self.render_routines_content(theme);
        }
        if self.destination == AppDestination::UserModel {
            return render_user_model_content(self.user_model_view.as_ref(), theme);
        }
        if self.destination == AppDestination::Settings {
            return self.shortcuts_view.as_ref().map_or_else(
                || {
                    empty_state(
                        "Shortcuts unavailable",
                        "Settings could not be opened.",
                        theme,
                    )
                    .into_any_element()
                },
                |view| {
                    div()
                        .flex_1()
                        .h_full()
                        .child(view.clone())
                        .into_any_element()
                },
            );
        }
        let content = if self.selected_index.is_some() {
            self.render_selected_seat_content(theme, window, cx)
        } else {
            main_region(&self.snapshot, theme, cx).into_any_element()
        };

        if disconnected_banner_visible(&self.snapshot) {
            div()
                .flex_1()
                .h_full()
                .flex()
                .flex_col()
                .bg(theme.bg)
                .child(disconnected_banner(theme))
                .child(content)
                .into_any_element()
        } else {
            content
        }
    }

    fn render_selected_seat_content(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        if let Some(index) = self.selected_index {
            let seat_id = self.snapshot.seats.get(index).map(|seat| seat.id.as_str());
            let runtime_seat = seat_id.and_then(|seat_id| {
                self.runtime_seats
                    .iter()
                    .find(|seat| seat.seat.to_string() == seat_id)
                    .cloned()
            });
            if let (Some(data), Some(runtime_seat)) = (self.runtime_data.clone(), runtime_seat) {
                let target_changed = self.seat_view_target.is_none_or(|target| {
                    target.project != runtime_seat.project
                        || target.seat != runtime_seat.seat
                        || self
                            .seat_view_dto
                            .as_ref()
                            .is_none_or(|previous| previous.generation != runtime_seat.generation)
                });
                if target_changed {
                    self.seat_view_epoch = self.seat_view_epoch.wrapping_add(1);
                }
                let target = SeatViewTarget {
                    project: runtime_seat.project,
                    seat: runtime_seat.seat,
                    epoch: self.seat_view_epoch,
                };
                self.seat_view_target = Some(target);
                let dto_changed = self.seat_view_dto.as_ref() != Some(&runtime_seat);
                let theme_key = (theme.dark, theme.increase_contrast);
                let theme_changed = self.seat_view_theme_key != Some(theme_key);
                if let Some(view) = &self.seat_view {
                    if target_changed || dto_changed {
                        view.update(cx, |view, cx| {
                            view.set_target(data, target, runtime_seat.clone(), window, cx);
                        });
                    }
                    if theme_changed {
                        view.update(cx, |view, cx| view.set_theme(theme, cx));
                    }
                } else {
                    self.seat_view = Some(cx.new(|cx| {
                        SeatViewEntity::new(data, target, runtime_seat.clone(), theme, window, cx)
                    }));
                }
                if self
                    .pending_run_stream
                    .as_ref()
                    .is_some_and(|run| run.project == target.project && run.owner == target.seat)
                {
                    let started = self.pending_run_stream.take().expect("matching run exists");
                    if let Some(view) = &self.seat_view {
                        view.update(cx, |view, cx| view.attach_started_run(started, cx));
                    }
                }
                self.seat_view_theme_key = Some(theme_key);
                self.seat_view_dto = Some(runtime_seat);
                div()
                    .flex_1()
                    .h_full()
                    .child(self.seat_view.clone().expect("seat view initialized"))
                    .into_any_element()
            } else {
                empty_state("Seat unavailable", "Select a seat from the sidebar.", theme)
                    .into_any_element()
            }
        } else {
            main_region(&self.snapshot, theme, cx).into_any_element()
        }
    }
}

fn render_user_model_content(
    view: Option<&gpui::Entity<UserModelView>>,
    theme: &Theme,
) -> gpui::AnyElement {
    view.map_or_else(
        || {
            empty_state(
                "What Hull has learned unavailable",
                "Connect to Runtime to inspect the user model.",
                theme,
            )
            .into_any_element()
        },
        |view| {
            div()
                .flex_1()
                .h_full()
                .child(view.clone())
                .into_any_element()
        },
    )
}

fn disconnected_banner_visible(snapshot: &AppSnapshot) -> bool {
    matches!(snapshot.screen, AppScreen::Disconnected)
}

fn titlebar_leading_inset(pane_start: f32, fullscreen: bool) -> f32 {
    if fullscreen {
        if pane_start > 0.0 {
            TITLEBAR_CONTENT_LEADING_INSET
        } else {
            TITLEBAR_FULLSCREEN_LEADING_INSET
        }
    } else {
        (TITLEBAR_WINDOWED_LEADING_INSET - pane_start).max(TITLEBAR_CONTENT_LEADING_INSET)
    }
}

fn new_work_started_notice(notice: &str, theme: &Theme) -> impl IntoElement {
    div()
        .absolute()
        .bottom(px(20.0))
        .right(px(20.0))
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(SURFACE_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.raised)
        .text_color(theme.text)
        .text_size(px(LABEL_SIZE))
        .shadow_md()
        .child(notice.to_owned())
}

#[allow(clippy::too_many_arguments)]
fn sidebar_overlay(
    snapshot: &AppSnapshot,
    projects: &[hull_runtime::ProjectListItem],
    selected_project: Option<hull_core::ProjectId>,
    project_list_loading: bool,
    project_list_error: bool,
    project_list_next_offset: Option<usize>,
    project_command_busy: bool,
    project_menu: Option<ProjectId>,
    project_notice: Option<&str>,
    inbox_count: crate::decisions::InboxCountState,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: gpui::WeakEntity<AppShell>,
    switcher: AnyElement,
    provider_usage: &[crate::provider_usage::ProviderUsage],
) -> impl IntoElement {
    div()
        .absolute()
        .top(px(0.))
        .left(px(0.))
        .h_full()
        .border_r_1()
        .border_color(theme.border_strong)
        .child(sidebar(
            SIDEBAR_WIDTH,
            false,
            snapshot,
            projects,
            selected_project,
            project_list_loading,
            project_list_error,
            project_list_next_offset,
            project_command_busy,
            project_menu,
            project_notice,
            inbox_count,
            theme,
            selection,
            shell,
            provider_usage,
            switcher,
        ))
}

fn fixture_appearance(system_appearance: WindowAppearance) -> WindowAppearance {
    crate::theme::effective_appearance(system_appearance)
}

fn palette_footer(palette: &PaletteState, notice: Option<&str>, theme: &Theme) -> impl IntoElement {
    let footer_status = notice.map_or_else(
        || match palette.selected_result() {
            Some(result) => match &result.availability {
                Availability::Unavailable(_) => "Unavailable".to_owned(),
                Availability::Available => match &result.id {
                    PaletteResultId::Seat(_) => "Open".to_owned(),
                    PaletteResultId::PromptCommand(_) => "Use".to_owned(),
                    PaletteResultId::Command(PaletteCommandId::ClearSearch) => "Clear".to_owned(),
                    PaletteResultId::Command(_) => "Run".to_owned(),
                },
            },
            None => "Run".to_owned(),
        },
        str::to_owned,
    );
    let result_count = palette.result_count();
    let count_label = if result_count == 1 {
        "1 result".to_owned()
    } else {
        format!("{result_count} results")
    };
    div()
        .h(px(32.0))
        .w_full()
        .px(px(11.0))
        .flex()
        .items_center()
        .justify_between()
        .border_t_1()
        .border_color(theme.border)
        .text_size(px(LABEL_SIZE))
        .text_color(theme.text_faint)
        .child(
            h_flex()
                .items_center()
                .gap(px(12.0))
                .child(Kbd::new(Keystroke::parse("up").expect("valid up key")))
                .child(Kbd::new(Keystroke::parse("down").expect("valid down key")))
                .child("Navigate")
                .child(Kbd::new(
                    Keystroke::parse("enter").expect("valid enter key"),
                ))
                .child(footer_status)
                .child(Kbd::new(Keystroke::parse("esc").expect("valid escape key")))
                .child("Close"),
        )
        .child(count_label)
}

fn truncate_palette_query(query: &str, max_chars: usize) -> String {
    let chars = query.chars().collect::<Vec<_>>();
    if chars.len() <= max_chars {
        return query.to_owned();
    }
    let prefix = chars[..max_chars.saturating_sub(1)]
        .iter()
        .collect::<String>();
    format!("{prefix}…")
}

fn swallow_held_palette_enter(is_held: bool, palette_open: bool, latched: &mut bool) -> bool {
    if is_held {
        *latched
    } else {
        *latched = palette_open;
        false
    }
}

fn consume_palette_enter_key_up(is_enter: bool, latched: &mut bool) -> bool {
    if is_enter && *latched {
        *latched = false;
        true
    } else {
        false
    }
}

#[allow(
    clippy::fn_params_excessive_bools,
    clippy::too_many_arguments,
    clippy::too_many_lines
)]
fn sidebar(
    width: f32,
    narrow: bool,
    snapshot: &AppSnapshot,
    projects: &[hull_runtime::ProjectListItem],
    selected_project: Option<hull_core::ProjectId>,
    project_list_loading: bool,
    project_list_error: bool,
    project_list_next_offset: Option<usize>,
    project_command_busy: bool,
    project_menu: Option<ProjectId>,
    project_notice: Option<&str>,
    inbox_count: crate::decisions::InboxCountState,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: gpui::WeakEntity<AppShell>,
    provider_usage: &[crate::provider_usage::ProviderUsage],
    switcher: AnyElement,
) -> impl IntoElement {
    let mut sidebar = div()
        .w(px(width))
        .h_full()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .bg(theme.surface)
        .border_r_1()
        .border_color(theme.border);

    if narrow {
        return narrow_sidebar(snapshot, theme, selection, shell, switcher);
    }

    sidebar = sidebar.child(switcher);

    if snapshot.screen == AppScreen::Loading {
        sidebar = sidebar
            .child(inbox_row(
                theme,
                selection.destination == AppDestination::Inbox,
                inbox_count,
            ))
            .child(project_list_rows(
                projects,
                selected_project,
                project_list_loading,
                project_list_error,
                project_list_next_offset,
                project_command_busy,
                project_menu,
                project_notice,
                theme,
                &shell,
                &[],
                width,
                selection,
            ))
            .child(loading_sidebar(theme));
    } else if snapshot.screen == AppScreen::NoSeats {
        sidebar = sidebar
            .child(inbox_row(
                theme,
                selection.destination == AppDestination::Inbox,
                inbox_count,
            ))
            .child(project_list_rows(
                projects,
                selected_project,
                project_list_loading,
                project_list_error,
                project_list_next_offset,
                project_command_busy,
                project_menu,
                project_notice,
                theme,
                &shell,
                &[],
                width,
                selection,
            ))
            .child(
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("No seats yet"),
            );
    } else {
        let theme = *theme;
        sidebar = sidebar
            .child(inbox_row(
                &theme,
                selection.destination == AppDestination::Inbox,
                inbox_count,
            ))
            .child(project_list_rows(
                projects,
                selected_project,
                project_list_loading,
                project_list_error,
                project_list_next_offset,
                project_command_busy,
                project_menu,
                project_notice,
                &theme,
                &shell,
                &snapshot.seats,
                width,
                selection,
            ));
    }
    sidebar = sidebar.child(settings_sidebar_row(
        theme,
        selection.destination == AppDestination::Settings,
        shell.clone(),
    ));
    sidebar.child(provider_usage_footer(provider_usage, theme))
}

fn provider_usage_footer(
    providers: &[crate::provider_usage::ProviderUsage],
    theme: &Theme,
) -> impl IntoElement {
    div().when(!providers.is_empty(), |this| {
        this.w_full()
            .h(px(36.0))
            .mt_auto()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.0))
            .px(px(8.0))
            .border_t_1()
            .border_color(theme.border)
            .children(providers.iter().map(|provider| {
                crate::provider_usage::provider_chip(provider, theme).into_any_element()
            }))
    })
}

fn settings_sidebar_row(
    theme: &Theme,
    active: bool,
    shell: gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    HullRow::new("sidebar-settings", theme)
        .selected(active)
        .h(px(36.))
        .w_full()
        .items_center()
        .px(px(crate::sidebar::ROW_PAD_X))
        .text_size(px(BODY_SIZE))
        .accessibility_label("Settings and shortcuts")
        .on_click(move |_, window, cx| {
            let _ = shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        })
        .child(
            h_flex()
                .h(px(28.))
                .gap(px(crate::sidebar::STATUS_GAP))
                .child(
                    div()
                        .w(px(crate::sidebar::STATUS_SLOT))
                        .flex()
                        .justify_center()
                        .child("⚙"),
                )
                .child("Settings"),
        )
}

fn sidebar_seat_roster(
    seats: &[AppSeat],
    sidebar_width: f32,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let entries = seats
        .iter()
        .enumerate()
        .map(|(fixture_index, seat)| SidebarEntry::Seat {
            fixture_index,
            seat: seat.clone(),
        })
        .collect::<Vec<_>>();
    let theme = *theme;
    let selection = SidebarSelection {
        rail_index: selection.rail_index,
        keyboard_navigation_active: selection.keyboard_navigation_active,
        selected_index: selection.selected_index,
        overlay_focus: selection.overlay_focus.clone(),
        destination: selection.destination,
    };
    let weak_shell = shell.clone();
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .children(entries.iter().map(move |entry| match entry {
            SidebarEntry::Seat {
                fixture_index,
                seat,
            } => {
                let seat_index = *fixture_index;
                let weak_shell = weak_shell.clone();
                let focus_handle = selection
                    .overlay_focus
                    .as_ref()
                    .filter(|(focused_index, _)| *focused_index == seat_index)
                    .map(|(_, handle)| handle);
                seat_row(
                    seat_index,
                    seat.clone(),
                    sidebar_width,
                    &theme,
                    RowState {
                        selected: selection.destination != AppDestination::Inbox
                            && selection.selected_index == Some(seat_index),
                        keyboard_focused: keyboard_row_is_focused(
                            selection.keyboard_navigation_active,
                            selection.rail_index,
                            seat_index,
                        ),
                    },
                    focus_handle,
                    move |_, _, cx| {
                        let _ = weak_shell.update(cx, |shell, cx| {
                            shell.selected_index = Some(seat_index);
                            shell.started_seat_to_select = None;
                            shell.rail_index = seat_index;
                            shell.destination = AppDestination::Seats;
                            cx.notify();
                        });
                    },
                )
                .into_any_element()
            }
        }))
}

fn projects_status(text: &str, theme: &Theme) -> impl IntoElement {
    div()
        .px(px(16.))
        .py(px(8.))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(text.to_owned())
}

fn project_rename_overlay(
    input: &Entity<InputState>,
    theme: &Theme,
    shell: gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let weak = shell.clone();
    let cancel_shell = shell;
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.overlay_scrim)
        .child(
            div()
                .w(px(DIALOG_WIDTH))
                .p(px(spacing::LG))
                .flex()
                .flex_col()
                .gap(px(spacing::SM))
                .rounded(px(SURFACE_RADIUS))
                .border_1()
                .border_color(theme.border)
                .bg(theme.raised)
                .text_color(theme.text)
                .child(div().text_size(px(TITLE_SIZE)).child("Rename project"))
                .child(Input::new(input).w_full())
                .child(
                    h_flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            Button::new("cancel-project-rename")
                                .label("Cancel")
                                .ghost()
                                .on_click(move |_, _, cx| {
                                    let _ = cancel_shell.update(cx, |shell, cx| {
                                        shell.rename_project = None;
                                        shell.project_notice = None;
                                        cx.notify();
                                    });
                                }),
                        )
                        .child(
                            Button::new("save-project-rename")
                                .label("Save")
                                .primary()
                                .on_click(move |_, _, cx| {
                                    let _ = weak.update(cx, AppShell::commit_project_rename);
                                }),
                        ),
                ),
        )
}

/// Fixed Inbox entry above the seat list. Dispatches the same action as the
/// palette so every path into the Inbox shares one handler.
fn inbox_row(
    theme: &Theme,
    active: bool,
    count: crate::decisions::InboxCountState,
) -> impl IntoElement {
    let muted = theme.text_muted;
    let trailing = match visible_inbox_count(count) {
        Some(count) => div()
            .text_size(px(META_SIZE))
            .text_color(muted)
            .child(count.to_string())
            .into_any_element(),
        None => div().into_any_element(),
    };
    HullRow::new("sidebar-inbox", theme)
        .selected(active)
        .h(px(28.))
        .w_full()
        .items_center()
        .px(px(crate::sidebar::ROW_PAD_X))
        .py_0()
        .text_size(px(BODY_SIZE))
        .accessibility_label("Inbox")
        .on_click(|_, window, cx| {
            window.dispatch_action(Box::new(crate::decisions_view::ShowInbox), cx);
        })
        .child(
            h_flex()
                .h(px(28.))
                .gap(px(crate::sidebar::STATUS_GAP))
                .child(
                    div()
                        .w(px(crate::sidebar::STATUS_SLOT))
                        .flex()
                        .justify_center()
                        .child(Icon::new(IconName::Inbox).size(px(14.)).text_color(muted)),
                )
                .child("Inbox")
                .child(div().flex_1())
                .child(trailing),
        )
}

fn visible_inbox_count(count: crate::decisions::InboxCountState) -> Option<usize> {
    match count {
        crate::decisions::InboxCountState::Ready(count) if count > 0 => Some(count),
        crate::decisions::InboxCountState::Loading
        | crate::decisions::InboxCountState::Ready(_)
        | crate::decisions::InboxCountState::Failed => None,
    }
}

fn narrow_sidebar(
    snapshot: &AppSnapshot,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: gpui::WeakEntity<AppShell>,
    switcher: AnyElement,
) -> gpui::Div {
    let SidebarSelection {
        rail_index,
        keyboard_navigation_active,
        selected_index,
        destination,
        ..
    } = *selection;
    let theme = *theme;
    let statuses = snapshot
        .seats
        .iter()
        .map(|seat| (seat.status, seat.name.clone()))
        .collect::<Vec<_>>();
    let settings_shell = shell.clone();
    div()
        .w(px(SIDEBAR_RAIL_WIDTH))
        .h_full()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .bg(theme.surface)
        .border_r_1()
        .border_color(theme.border)
        .child(switcher)
        .child(rail_inbox_button(
            &theme,
            destination == AppDestination::Inbox,
        ))
        .child(rail_destination_button(
            &theme,
            destination == AppDestination::Routines,
            IconName::Calendar,
            "Routines",
            shell.clone(),
            AppDestination::Routines,
        ))
        .child(rail_destination_button(
            &theme,
            destination == AppDestination::UserModel,
            IconName::CircleUser,
            "What Hull has learned",
            shell.clone(),
            AppDestination::UserModel,
        ))
        .child(
            uniform_list("seat-rail", statuses.len(), move |range, _window, _cx| {
                range
                    .map(|index| {
                        let (status, name) = statuses[index].clone();
                        let selected =
                            destination != AppDestination::Inbox && selected_index == Some(index);
                        let rail_focus = keyboard_row_is_focused(
                            keyboard_navigation_active && destination == AppDestination::Seats,
                            rail_index,
                            index,
                        );
                        rail_seat_row(
                            index,
                            status,
                            name,
                            selected,
                            rail_focus,
                            shell.clone(),
                            &theme,
                        )
                        .into_any_element()
                    })
                    .collect::<Vec<_>>()
            })
            .flex_1()
            .w_full(),
        )
        .child(
            HullRow::new("rail-settings", &theme)
                .focusable()
                .size(px(crate::sidebar::RAIL_BUTTON))
                .flex()
                .items_center()
                .justify_center()
                .accessibility_label("Settings and shortcuts")
                .tooltip("Settings and shortcuts")
                .child("⚙")
                .on_click(move |_, window, cx| {
                    let _ = settings_shell.update(cx, |shell, cx| shell.open_settings(window, cx));
                }),
        )
}

fn rail_seat_row(
    index: usize,
    status: AppSeatStatus,
    name: String,
    selected: bool,
    keyboard_focused: bool,
    shell: gpui::WeakEntity<AppShell>,
    theme: &Theme,
) -> impl IntoElement + 'static {
    let theme = *theme;
    HullRow::new(("seat-rail", index), &theme)
        .selected(selected || keyboard_focused)
        .focusable()
        .size(px(crate::sidebar::RAIL_BUTTON))
        .flex()
        .items_center()
        .justify_center()
        .accessibility_label(format!("{name} status"))
        .tooltip(name)
        .child(
            div()
                .size_full()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .child(status_dot(status, &theme))
                .when(selected || keyboard_focused, |tile| {
                    tile.child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .top(px(12.))
                            .w(px(2.))
                            .h(px(16.))
                            .bg(theme.accent),
                    )
                }),
        )
        .on_click(move |_, _, cx| {
            let _ = shell.update(cx, |shell, cx| {
                shell.selected_index = Some(index);
                shell.rail_index = index;
                shell.destination = AppDestination::Seats;
                cx.notify();
            });
        })
}

fn rail_destination_button(
    theme: &Theme,
    active: bool,
    icon: IconName,
    label: &'static str,
    shell: gpui::WeakEntity<AppShell>,
    destination: AppDestination,
) -> impl IntoElement {
    let theme = *theme;
    div()
        .h(px(SEAT_ROW_HEIGHT))
        .w(px(SIDEBAR_RAIL_WIDTH))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(
            HullRow::new(
                match destination {
                    AppDestination::Routines => "rail-routines",
                    AppDestination::UserModel => "rail-user-model",
                    _ => "rail-destination",
                },
                &theme,
            )
            .selected(active)
            .focusable()
            .size(px(crate::sidebar::RAIL_BUTTON))
            .flex()
            .items_center()
            .justify_center()
            .accessibility_label(label)
            .tooltip(label)
            .child(Icon::new(icon).size(px(16.)).text_color(theme.text_muted))
            .on_click(move |_, window, cx| {
                let _ = shell.update(cx, |shell, cx| match destination {
                    AppDestination::Routines => shell.open_routines(window, cx),
                    AppDestination::UserModel => shell.open_user_model(window, cx),
                    _ => {}
                });
            }),
        )
}

fn rail_inbox_button(theme: &Theme, active: bool) -> impl IntoElement {
    let theme = *theme;
    div()
        .h(px(SEAT_ROW_HEIGHT))
        .w(px(SIDEBAR_RAIL_WIDTH))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(
            HullRow::new("rail-inbox", &theme)
                .selected(active)
                .focusable()
                .size(px(crate::sidebar::RAIL_BUTTON))
                .flex()
                .items_center()
                .justify_center()
                .accessibility_label("Inbox")
                .tooltip("Inbox")
                .child(
                    Icon::new(IconName::Inbox)
                        .size(px(16.))
                        .text_color(theme.text_muted),
                )
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(crate::decisions_view::ShowInbox), cx);
                }),
        )
}

fn loading_sidebar(theme: &Theme) -> impl IntoElement {
    div()
        .px(px(12.))
        .pt(px(16.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(skeleton(theme, 120.))
        .child(skeleton(theme, 176.))
        .child(skeleton(theme, 148.))
}

fn skeleton(theme: &Theme, width: f32) -> impl IntoElement {
    div()
        .h(px(SEAT_ROW_HEIGHT))
        .w(px(width))
        .rounded(px(CONTROL_RADIUS))
        .bg(theme.hover)
}

fn main_region(snapshot: &AppSnapshot, theme: &Theme, cx: &mut Context<AppShell>) -> gpui::Div {
    let content = match snapshot.screen {
        AppScreen::NoProject => {
            empty_state("No project open", "Open a folder to see its seats.", theme)
        }
        AppScreen::Loading => div().size_full(),
        AppScreen::LoadError => div()
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(TITLE_SIZE))
                    .text_color(theme.status_error)
                    .child(
                        Icon::new(IconName::CircleX)
                            .size(px(TITLE_SIZE))
                            .text_color(theme.status_error),
                    ),
            )
            .child(
                div()
                    .text_size(px(TITLE_SIZE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Couldn't load Hull"),
            )
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("Hull couldn't read the local workspace."),
            )
            .child(div().flex().flex_row().gap(px(8.)).child(action_button(
                "Retry",
                theme,
                cx.listener(|this, _, _, cx| this.request_project_load(cx)),
            ))),
        AppScreen::NoSeats => empty_state(
            "No seats yet",
            "Seats appear here after they join this project.",
            theme,
        ),
        AppScreen::Disconnected => div().size_full().flex().flex_col().child(empty_state(
            "Select a seat",
            "Choose a seat from the sidebar.",
            theme,
        )),
        AppScreen::Populated => empty_state(
            "Select a seat",
            "Choose a seat from the sidebar to view its activity.",
            theme,
        ),
    };
    div()
        .flex_1()
        .h_full()
        .flex()
        .flex_col()
        .bg(theme.bg)
        .child(content)
}

fn detail_header(
    seat: &AppSeat,
    layout: DetailLayout,
    theme: &Theme,
    fullscreen: bool,
) -> impl IntoElement {
    let pod = seat.pod.as_deref().unwrap_or("Ungrouped");
    let name = truncate_seat_name(&seat.name, layout.name_limit);
    let pane_start = if layout.rail_mode {
        SIDEBAR_RAIL_WIDTH
    } else if layout.sidebar_visible {
        SIDEBAR_WIDTH
    } else {
        0.0
    };
    div()
        .flex_1()
        .h(px(TITLEBAR_HEIGHT))
        .pl(px(titlebar_leading_inset(pane_start, fullscreen)))
        .pr(px(16.))
        .pt(px(TITLEBAR_TOP_PAD))
        .flex()
        .items_center()
        .gap(px(12.))
        .bg(theme.bg)
        .child(
            div()
                .flex_1()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(TITLE_SIZE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(format!("· {pod} · model unavailable")),
                ),
        )
        .child(detail_status_pill(seat, theme))
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .flex_shrink_0()
                .child("cost unavailable"),
        )
        .child(disabled_detail_action("Control", theme))
}

fn detail_status_pill(seat: &AppSeat, theme: &Theme) -> impl IntoElement {
    div()
        .h(px(24.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(CONTROL_RADIUS))
        .bg(theme.surface)
        .text_size(px(META_SIZE))
        .text_color(theme.status_mark_color(seat.status, true))
        .flex_shrink_0()
        .child(status_mark(
            seat.status,
            theme.status_mark_color(seat.status, true),
        ))
        .child(seat.status.label())
}

fn status_mark(status: AppSeatStatus, color: gpui::Rgba) -> impl IntoElement {
    svg()
        .path(status_mark_path(status))
        .size(px(16.))
        .text_color(color)
}

fn status_dot(status: AppSeatStatus, theme: &Theme) -> impl IntoElement {
    div()
        .size(px(crate::sidebar::STATUS_DOT_SIZE))
        .flex_shrink_0()
        .rounded_full()
        .bg(theme.status_mark_color(status, theme.increase_contrast))
}

fn status_mark_path(status: AppSeatStatus) -> &'static str {
    match status {
        AppSeatStatus::Running => "status/running.svg",
        AppSeatStatus::Waiting => "status/waiting.svg",
        AppSeatStatus::Idle | AppSeatStatus::Unknown => "status/idle.svg",
        AppSeatStatus::Failed => "status/failed.svg",
        AppSeatStatus::Stale => "status/stale.svg",
        AppSeatStatus::Human => "status/you.svg",
    }
}

fn disabled_detail_action(label: &'static str, theme: &Theme) -> impl IntoElement {
    div()
        .h(px(CONTROL_HEIGHT))
        .px(px(spacing::XS))
        .flex()
        .items_center()
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(theme.border)
        .text_size(px(META_SIZE))
        .text_color(theme.text_faint)
        .flex_shrink_0()
        .child(label)
}

fn empty_state(title: &'static str, body: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .flex_1()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(spacing::XS))
        .child(
            div()
                .text_size(px(TITLE_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .child(body),
        )
}

fn action_button(
    label: &'static str,
    theme: &Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(label)
        .focusable()
        .on_click(on_click)
        .h(px(CONTROL_HEIGHT))
        .px(px(spacing::SM))
        .flex()
        .items_center()
        .rounded(px(CONTROL_RADIUS))
        .bg(theme.accent)
        .text_color(theme.on_accent)
        .child(label)
}

fn disconnected_banner(theme: &Theme) -> impl IntoElement {
    div()
        .h(px(CONTROL_HEIGHT))
        .w_full()
        .pl(px(10.))
        .pr(px(spacing::SM))
        .border_l_2()
        .border_color(theme.status_waiting)
        .flex()
        .items_center()
        .bg(theme.surface)
        .text_size(px(META_SIZE))
        .text_color(theme.status_waiting)
        .child("Lost connection to the Hull runtime · showing last known state · Reconnecting…")
}

#[cfg(test)]
#[path = "shell/tests.rs"]
mod tests;
