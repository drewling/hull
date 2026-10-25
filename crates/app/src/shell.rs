use gpui::{
    Anchor, AnyElement, Context, DismissEvent, Entity, FocusHandle, Focusable, FontWeight,
    HighlightStyle, InteractiveElement, Keystroke, MouseButton, Render, ScrollHandle, StyledText,
    Subscription, Task, Window, WindowAppearance, div, prelude::*, px, svg, uniform_list,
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
use objc2_app_kit::{NSModalResponseOK, NSOpenPanel, NSWorkspace};

use hull_core::{CommandId, ProjectId};
use hull_runtime::RuntimeCommand;

use crate::{
    fixtures::{AppScreen, AppSeat, AppSeatStatus, AppSnapshot},
    launch::AppLaunch,
    palette::{
        Availability, PaletteCommandId, PaletteEffect, PaletteKey, PaletteResultId, PaletteState,
        TOGGLE_SIDEBAR_SHORTCUT, app_palette_results, label_match_ranges,
    },
    theme::{
        BODY_SIZE, CONTROL_RADIUS, LABEL_SIZE, META_SIZE, PAGE_TITLE_LINE, PAGE_TITLE_SIZE,
        PROJECT_HOME_CARD_RADIUS, PROJECT_HOME_DECISION_ROW_HEIGHT, PROJECT_HOME_MAX_WIDTH,
        PROJECT_HOME_ROW_HEIGHT, PROJECT_HOME_SECTION_GAP, SEAT_ROW_HEIGHT, SIDEBAR_RAIL_WIDTH,
        SIDEBAR_WIDTH, TITLE_SIZE, TITLEBAR_CONTENT_LEADING_INSET,
        TITLEBAR_FULLSCREEN_LEADING_INSET, TITLEBAR_HEIGHT, TITLEBAR_TOP_PAD,
        TITLEBAR_WINDOWED_LEADING_INSET, Theme, spacing,
    },
};

#[path = "runtime_data/mod.rs"]
pub(crate) mod runtime_data;
use crate::project_home::{ProjectCostCoverage, ProjectHomeModel, ProjectHomeSection};
use crate::routines_view::RoutinesView;
use crate::seat_view::{SeatView as SeatViewEntity, SeatViewTab, SeatViewTarget};
use crate::user_model_view::UserModelView;
use runtime_data::new_work::{
    NewWorkComposer, ScheduleTargetError, available_seat_ids, resolve_schedule_target,
};
use runtime_data::{
    ProjectListLoadOutcome, ProjectLoadError, ProjectLoadOutcome, ProjectSelection,
    ProjectSelectionEpoch, RuntimeHost, RuntimeProjectData, StartedRun,
};

fn schedule_composer_on_next_frame(composer: Entity<NewWorkComposer>, window: &mut Window) {
    window.on_next_frame(move |window, cx| {
        composer.update(cx, |composer, cx| {
            composer.schedule_from_shortcut(window, cx);
        });
    });
}

fn initial_destination(launch: &AppLaunch) -> AppDestination {
    if launch.fixture.is_some() {
        AppDestination::Seats
    } else {
        AppDestination::ProjectHome
    }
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

#[derive(Clone, Copy, PartialEq)]
enum AppDestination {
    Seats,
    Inbox,
    ProjectHome,
    Routines,
    UserModel,
}

#[allow(clippy::struct_excessive_bools)]
pub struct AppShell {
    inbox: Option<gpui::Entity<crate::decisions_view::DecisionsView>>,
    routines_view: Option<gpui::Entity<RoutinesView>>,
    user_model_view: Option<gpui::Entity<UserModelView>>,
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
    capacity_wait_task: Option<Task<()>>,
    _appearance_subscription: Subscription,
    _contrast_task: Task<()>,
    ui: ShellUiState,
    focus_handle: FocusHandle,
    overlay_focus_handle: FocusHandle,
    palette_return_focus: Option<FocusHandle>,
    palette_scroll_handle: ScrollHandle,
    rail_index: usize,
    selected_index: Option<usize>,
    palette: PaletteState,
    palette_notice: Option<String>,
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
        && detail_focus_is_visible(
            narrow,
            roster.narrow_detail_focus_active,
            roster.wide_focus_target,
        );
    (project_switcher, roster_focused, detail)
}

fn detail_tab_shortcut(
    key: &str,
    platform_modifier: bool,
    has_selected_seat: bool,
    detail_has_focus: bool,
) -> Option<SeatViewTab> {
    if !platform_modifier || !has_selected_seat || !detail_has_focus {
        return None;
    }
    match key {
        "1" => Some(SeatViewTab::Transcript),
        "2" => Some(SeatViewTab::Terminal),
        _ => None,
    }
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
    #[allow(clippy::too_many_lines)]
    pub fn new(window: &mut Window, cx: &mut Context<Self>, launch: AppLaunch) -> Self {
        let snapshot = launch
            .fixture
            .clone()
            .unwrap_or_else(|| AppSnapshot::loading("Hull".to_owned()));
        let appearance_subscription =
            cx.observe_window_appearance(window, |_this, _window, cx| cx.notify());
        let increase_contrast = fixture_increase_contrast(system_increase_contrast_enabled());
        let contrast_task = watch_contrast_preference(cx);
        let focus_handle = cx.focus_handle();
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
            routines_view: None,
            user_model_view: None,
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
            capacity_wait_task: None,
            _appearance_subscription: appearance_subscription,
            _contrast_task: contrast_task,
            ui: ShellUiState {
                increase_contrast,
                ..Default::default()
            },
            focus_handle,
            overlay_focus_handle,
            palette_return_focus: None,
            palette_scroll_handle: ScrollHandle::new(),
            rail_index: 0,
            selected_index: None,
            palette,
            palette_notice: None,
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
        self.project_notice = None;
        let root = match pick_workspace_root() {
            Ok(Some(root)) => root,
            Ok(None) => return,
            Err(error) => {
                self.project_notice = Some(error);
                cx.notify();
                return;
            }
        };
        let name = root
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or("Project")
            .to_owned();
        let project = ProjectId::new();
        self.submit_project_command(
            RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: name.clone(),
                root: Some(root),
            },
            Some((project, name)),
            cx,
        );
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
        if let Some(data) = self.runtime_data.as_ref() {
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
        let task = cx.spawn(async move |this, cx| {
            let outcome = data.load_project_home(selection).await;
            let _ = this.update(cx, |shell, cx| {
                let seat_snapshot = outcome.seat_view.as_ref().ok().cloned();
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
            });
        });
        self.project_home_task = Some(task);
        cx.notify();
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
        self.palette.close();
        self.restore_palette_focus(window, cx);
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

    fn activate_palette_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        keyboard_navigation: bool,
    ) {
        if let Some(PaletteResultId::Seat(seat_id)) = self.palette.selected_id()
            && let Some(reason) = selected_seat_unavailability(&self.snapshot, seat_id)
        {
            self.palette_notice = Some(reason.to_owned());
            cx.notify();
            return;
        }
        let Some(effect) = self.palette.handle_key(PaletteKey::Enter) else {
            return;
        };
        match effect {
            PaletteEffect::Close => self.close_palette(window, cx),
            PaletteEffect::Unavailable(reason) => self.palette_notice = Some(reason),
            PaletteEffect::Execute(id) => {
                self.execute_palette_result(id, window, cx, keyboard_navigation);
            }
        }
        cx.notify();
    }

    fn execute_palette_result(
        &mut self,
        id: PaletteResultId,
        window: &mut Window,
        cx: &mut Context<Self>,
        keyboard_navigation: bool,
    ) {
        match id {
            PaletteResultId::Seat(seat_id) => {
                self.palette.remember_seat(&seat_id);
                self.started_seat_to_select = None;
                self.selected_index = self
                    .snapshot
                    .seats
                    .iter()
                    .position(|seat| seat.id == seat_id);
                if keyboard_navigation && let Some(index) = self.selected_index {
                    focus_roster_seat(&mut self.ui.roster, &mut self.rail_index, index);
                } else if let Some(index) = self.selected_index {
                    self.rail_index = index;
                }
                self.close_palette(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::FocusSeatList) => {
                self.close_palette(window, cx);
                if keyboard_navigation {
                    set_keyboard_navigation_active(&mut self.ui.roster, true);
                    self.ui.roster.wide_focus_target = Some(WideFocusTarget::Roster);
                }
                self.focus_handle.focus(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::ToggleSidebar) => {
                self.toggle_sidebar_overlay(window, keyboard_navigation, cx);
            }
            PaletteResultId::Command(PaletteCommandId::OpenProjectSwitcher) => {
                self.palette.close();
                self.palette_return_focus = None;
                self.ui.switcher_open = true;
            }
            PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat) => {
                self.close_palette(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::ClearSearch) => {
                self.palette.set_query("");
                self.palette_notice = None;
            }
            PaletteResultId::Command(PaletteCommandId::OpenInbox) => {
                self.close_palette(window, cx);
                self.destination = AppDestination::Inbox;
            }
            PaletteResultId::Command(PaletteCommandId::OpenRoutines) => {
                self.close_palette(window, cx);
                self.open_routines(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::OpenUserModel) => {
                self.close_palette(window, cx);
                self.open_user_model(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::NewWork) => {
                self.close_palette(window, cx);
                self.open_new_work(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::ScheduleWork) => {
                self.close_palette(window, cx);
                if let Some(composer) = self.new_work.clone() {
                    schedule_composer_on_next_frame(composer, window);
                }
            }
            PaletteResultId::Command(PaletteCommandId::StartWork) => {
                self.close_palette(window, cx);
                if let Some(composer) = &self.new_work {
                    composer.update(
                        cx,
                        runtime_data::new_work::NewWorkComposer::start_from_palette,
                    );
                }
            }
            PaletteResultId::Command(PaletteCommandId::PreviewSampleVoiceDraft) => {
                self.close_palette(window, cx);
                self.open_new_work(window, cx);
                if let Some(composer) = &self.new_work {
                    composer.update(cx, |composer, cx| {
                        composer.preview_sample_voice_from_palette(window, cx);
                    });
                }
            }
            PaletteResultId::Command(PaletteCommandId::NextSeatNeedingYou) => {
                self.select_next_seat_needing_you(keyboard_navigation);
                self.close_palette(window, cx);
            }
            PaletteResultId::Command(_) => {
                self.palette_notice = Some("This action is not available yet.".to_owned());
            }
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
        if event.keystroke.modifiers.platform && key.eq_ignore_ascii_case("k") {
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
                self.palette.replace_items(app_palette_results(
                    &self.snapshot,
                    selected_id,
                    start_work_reason,
                ));
                self.palette.open();
                self.focus_handle.focus(window, cx);
            }
            cx.notify();
            return;
        }
        if event.keystroke.modifiers.platform
            && event.keystroke.modifiers.shift
            && key.eq_ignore_ascii_case("o")
            && !event.is_held
            && !self.palette.is_open()
            && self.new_work.is_none()
        {
            self.ui.switcher_open = !self.ui.switcher_open;
            window.prevent_default();
            cx.notify();
            return;
        }
        if event.keystroke.modifiers.platform && key.eq_ignore_ascii_case("n") && !event.is_held {
            self.open_new_work(window, cx);
            window.prevent_default();
            return;
        }
        if self.schedule_shortcut_requested(event, key, window, cx) {
            window.prevent_default();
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
        let narrow = window.bounds().size.width < px(960.);
        let detail_has_focus = detail_focus_is_visible(
            narrow,
            self.ui.roster.narrow_detail_focus_active,
            self.ui.roster.wide_focus_target,
        );
        if let Some(tab) = detail_tab_shortcut(
            key,
            event.keystroke.modifiers.platform,
            self.selected_index.is_some(),
            detail_has_focus,
        ) {
            if let Some(view) = &self.seat_view {
                view.update(cx, |view, cx| view.set_tab(tab, cx));
            }
            cx.notify();
            return;
        }
        self.handle_roster_key_down(event, window, cx);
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
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !is_schedule_shortcut(
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.shift,
            key,
            event.is_held,
        ) || !self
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
        if event.keystroke.modifiers.platform && key == TOGGLE_SIDEBAR_SHORTCUT.key {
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
        if self.ui.roster.sidebar_overlay {
            self.overlay_focus_handle.focus(window, cx);
        }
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
        if event.keystroke.modifiers.platform
            && key == TOGGLE_SIDEBAR_SHORTCUT.key
            && !event.is_held
        {
            self.toggle_roster_sidebar(window, cx);
            return;
        }
        match key {
            "up" | "down"
                if !self.snapshot.seats.is_empty()
                    && (!wide_mode
                        || self.ui.roster.wide_sidebar_visibility
                            == WideSidebarVisibility::Visible) =>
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
                if move_narrow_focus_for_tab(
                    &mut self.ui.roster,
                    event.keystroke.modifiers.shift,
                    self.selected_index.is_some(),
                ) {
                    self.focus_handle.focus(window, cx);
                    cx.notify();
                }
            }
            "tab" if wide_mode => {
                self.ui.roster.narrow_detail_focus_active = false;
                self.ui.roster.wide_focus_target = Some(step_wide_focus_target(
                    self.ui.roster.wide_focus_target,
                    event.keystroke.modifiers.shift,
                    sidebar_is_visible(
                        false,
                        self.ui.roster.sidebar_overlay,
                        self.ui.roster.wide_sidebar_visibility,
                    ),
                    !self.snapshot.seats.is_empty()
                        && self.ui.roster.wide_sidebar_visibility == WideSidebarVisibility::Visible,
                ));
                set_keyboard_navigation_active(&mut self.ui.roster, true);
                self.focus_handle.focus(window, cx);
                cx.notify();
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

fn is_schedule_shortcut(platform_modifier: bool, shift: bool, key: &str, is_held: bool) -> bool {
    platform_modifier && shift && key.eq_ignore_ascii_case("s") && !is_held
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
        let (project_switcher, roster, _) = focus_ring_visibility(&self.ui.roster, narrow);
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
            cx.listener(|this, _: &crate::decisions_view::ShowInbox, _, cx| {
                this.destination = AppDestination::Inbox;
                cx.notify();
            }),
        )
        .track_focus(&self.focus_handle)
        .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
            this.clear_keyboard_navigation(cx);
        }))
        .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
            let key = event.keystroke.key.as_str();
            let palette_shortcut =
                event.keystroke.modifiers.platform && key.eq_ignore_ascii_case("k");
            if this.palette.is_open() || palette_shortcut {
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
                let mut finished = started.run.finished.clone();
                let notice = format!("Run started in {}", started.project_name);
                shell.new_work_notice = Some(notice.clone());
                if let Some(host) = shell.runtime_host.as_ref() {
                    shell.runtime_data = Some(
                        host.data()
                            .for_project(project, started.project_name.clone()),
                    );
                }
                shell.destination = AppDestination::Seats;
                shell.pending_run_stream = Some(started.run);
                shell.started_seat_to_select = Some(owner.to_string());
                shell.selected_index = shell
                    .snapshot
                    .seats
                    .iter()
                    .position(|seat| seat.id == owner.to_string());
                shell.request_project_load(cx);
                cx.spawn(async move |this, cx| {
                    if !*finished.borrow() {
                        let _ = finished.changed().await;
                    }
                    let _ = this.update(cx, AppShell::request_project_load);
                })
                .detach();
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

    fn open_routines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            self.new_work_notice = Some("Connect to Runtime to view routines".to_owned());
            cx.notify();
            return;
        };
        let seat_names = self
            .runtime_seats
            .iter()
            .map(|seat| (seat.seat, seat.display_name.clone()))
            .collect();
        let shell = cx.entity().downgrade();
        if let Some(view) = &self.routines_view {
            view.update(cx, |view, cx| view.set_target(data, seat_names, cx));
        } else {
            self.routines_view =
                Some(cx.new(|cx| RoutinesView::new(data, seat_names, shell, window, cx)));
        }
        self.destination = AppDestination::Routines;
        self.selected_index = None;
        self.seat_view_target = None;
        cx.notify();
    }

    fn open_user_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            self.new_work_notice =
                Some("Connect to Runtime to view what Hull has learned".to_owned());
            cx.notify();
            return;
        };
        if let Some(view) = &self.user_model_view {
            view.update(cx, |view, cx| view.set_target(data, window, cx));
        } else {
            self.user_model_view = Some(cx.new(|cx| UserModelView::new(data, window, cx)));
        }
        self.destination = AppDestination::UserModel;
        self.selected_index = None;
        self.seat_view_target = None;
        if let Some(view) = &self.user_model_view {
            view.update(cx, |view, cx| view.focus_scope(window, cx));
        }
        cx.notify();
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

    pub(crate) fn show_project_home(&mut self, cx: &mut Context<Self>) {
        self.destination = AppDestination::ProjectHome;
        cx.notify();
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

    fn initialize_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.destination == AppDestination::Inbox
            && self.inbox.is_none()
            && let Some(data) = self.runtime_data.clone()
        {
            self.inbox =
                Some(cx.new(|cx| crate::decisions_view::DecisionsView::new(data, window, cx)));
        }
    }

    fn open_inbox_decision(
        &mut self,
        id: hull_core::DecisionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.destination = AppDestination::Inbox;
        self.initialize_inbox(window, cx);
        if let Some(inbox) = &self.inbox {
            inbox.update(cx, |inbox, cx| inbox.open_decision(id, cx));
        }
        cx.notify();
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
                    overlay_focus: None,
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
        body = body.child(content);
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
            return project_home_view(self.project_home.as_ref(), theme, &cx.entity().downgrade());
        }
        if self.destination == AppDestination::Routines {
            return self.render_routines_content(theme);
        }
        if self.destination == AppDestination::UserModel {
            return render_user_model_content(self.user_model_view.as_ref(), theme);
        }
        let content = if let Some(index) = self.selected_index {
            let seat_id = self.snapshot.seats.get(index).map(|seat| seat.id.as_str());
            let runtime_seat = seat_id.and_then(|seat_id| {
                self.runtime_seats
                    .iter()
                    .find(|seat| seat.seat.to_string() == seat_id)
                    .cloned()
            });
            if let (Some(data), Some(runtime_seat)) = (self.runtime_data.clone(), runtime_seat) {
                let target_changed = self.seat_view_target.is_none_or(|target| {
                    target.project != runtime_seat.project || target.seat != runtime_seat.seat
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

fn project_home_view(
    model: Option<&ProjectHomeModel>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> gpui::AnyElement {
    let project_name = model.map_or("Project", ProjectHomeModel::project_name);
    let mut content = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP))
        .child(project_home_header(project_name, model, theme, shell));
    if let Some(model) = model {
        content = content.child(project_home_sections(model, theme, shell));
    }
    div()
        .id("project-home-scroll")
        .flex_1()
        .h_full()
        .overflow_y_scroll()
        .bg(theme.bg)
        .child(
            div().w_full().flex().justify_center().child(
                div()
                    .w_full()
                    .max_w(px(PROJECT_HOME_MAX_WIDTH))
                    .px(px(spacing::LG))
                    .py(px(spacing::XL))
                    .child(content),
            ),
        )
        .into_any_element()
}

fn project_home_metadata(model: Option<&ProjectHomeModel>, theme: &Theme) -> impl IntoElement {
    let mut metadata = h_flex()
        .gap(px(spacing::MD))
        .flex_wrap()
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted);
    if let Some(model) = model {
        match &model.metadata {
            ProjectHomeSection::Ready(_) => match model.project_root() {
                Some(root) => {
                    let path = root.display().to_string();
                    let folder_name = root
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or(&path)
                        .to_owned();
                    let tooltip_path = path.clone();
                    metadata = metadata.child(
                        h_flex()
                            .id("project-home-path")
                            .gap(px(spacing::XXXS))
                            .tooltip(move |window, cx| {
                                Tooltip::new(tooltip_path.clone()).build(window, cx)
                            })
                            .child(Icon::new(IconName::Folder).size(px(14.)))
                            .child(folder_name),
                    );
                }
                None => metadata = metadata.child("Folder not set"),
            },
            ProjectHomeSection::Loading => metadata = metadata.child("Loading folder"),
            ProjectHomeSection::Failed(error) => {
                metadata = metadata.child(project_load_error_label(error));
            }
        }
        match &model.seats {
            ProjectHomeSection::Ready(seats) => {
                let (working, idle) = seats.iter().fold((0, 0), |(working, idle), seat| {
                    match home_seat_status(seat) {
                        AppSeatStatus::Running => (working + 1, idle),
                        AppSeatStatus::Idle => (working, idle + 1),
                        _ => (working, idle),
                    }
                });
                metadata = metadata.child(seat_state_summary(working, idle, theme));
            }
            ProjectHomeSection::Loading => metadata = metadata.child("Loading seats"),
            ProjectHomeSection::Failed(_) => metadata = metadata.child("Seat count unavailable"),
        }
        if model.cost.coverage != ProjectCostCoverage::Unknown {
            metadata = metadata.child(
                h_flex()
                    .gap(px(spacing::XXXS))
                    .child(Icon::new(IconName::ChartPie).size(px(14.)))
                    .child(project_cost_label(model)),
            );
        }
    }
    metadata
}

fn project_home_header(
    project_name: &str,
    model: Option<&ProjectHomeModel>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let metadata = project_home_metadata(model, theme);
    let weak = shell.clone();
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(spacing::XS))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(spacing::MD))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(PAGE_TITLE_SIZE))
                        .line_height(px(PAGE_TITLE_LINE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(project_name.to_owned()),
                )
                .child(
                    h_flex()
                        .tab_group()
                        .items_center()
                        .gap(px(spacing::XS))
                        .child(
                            Button::new("project-home-routines")
                                .label("Routines")
                                .ghost()
                                .tab_stop(true)
                                .h(px(28.))
                                .rounded(px(CONTROL_RADIUS))
                                .on_click({
                                    let weak = weak.clone();
                                    move |_, window, cx| {
                                        let _ = weak.update(cx, |shell, cx| {
                                            shell.open_routines(window, cx);
                                        });
                                    }
                                }),
                        )
                        .child(
                            Button::new("project-home-new-work")
                                .label("New work")
                                .outline()
                                .h(px(28.))
                                .rounded(px(CONTROL_RADIUS))
                                .child(Kbd::new(Keystroke::parse("cmd-n").expect("valid shortcut")))
                                .on_click(move |_, window, cx| {
                                    let _ = weak
                                        .update(cx, |shell, cx| shell.open_new_work(window, cx));
                                }),
                        ),
                ),
        )
        .child(metadata)
}

fn home_seat_status(seat: &crate::project_home::ProjectHomeSeat) -> AppSeatStatus {
    crate::fixtures::app_seat_status_for_view(&seat.view)
}

fn seat_state_summary(working: usize, idle: usize, theme: &Theme) -> impl IntoElement {
    h_flex()
        .gap(px(spacing::XXXS))
        .items_center()
        .child(
            h_flex()
                .gap(px(6.))
                .items_center()
                .child(status_dot(AppSeatStatus::Running, theme))
                .child(format!("{working} working")),
        )
        .child("·")
        .child(
            h_flex()
                .gap(px(6.))
                .items_center()
                .child(status_dot(AppSeatStatus::Idle, theme))
                .child(format!("{idle} idle")),
        )
}

fn project_home_activity_label(activity: hull_core::LastActivity) -> String {
    match activity {
        hull_core::LastActivity::At(at) => format!(
            "Idle since {}",
            at.as_utc().with_timezone(&chrono::Local).format("%H:%M")
        ),
        hull_core::LastActivity::NeverActive => "Not started yet".to_owned(),
        hull_core::LastActivity::Unknown => String::new(),
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "Composes independent project sections into one ordered view."
)]
fn project_home_sections(
    model: &ProjectHomeModel,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let mut sections = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP));
    let needs_you = match &model.needs_you {
        ProjectHomeSection::Ready(needs_you) => Some(needs_you),
        _ => None,
    };
    if let Some(needs_you) = needs_you {
        let visible_rows = needs_you
            .rows
            .iter()
            .filter(|row| !model.snoozed.contains(&row.decision.request.id))
            .collect::<Vec<_>>();
        if visible_rows.is_empty() {
            sections = sections.child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("Nothing needs you"),
            );
        } else {
            let mut rows = div()
                .flex()
                .flex_col()
                .w_full()
                .border_1()
                .border_color(theme.border)
                .rounded(px(PROJECT_HOME_CARD_RADIUS))
                .overflow_hidden();
            for (index, row) in visible_rows.iter().enumerate() {
                let title = row.decision.request.question.clone();
                let requester = row.requester_name.as_deref().unwrap_or("A seat").to_owned();
                let waiting = waiting_time_label(row.waiting_seconds);
                let decision_id = row.decision.request.id;
                let group_id = format!("project-home-needs-row-{index}");
                let weak = shell.clone();
                let weak_answer = shell.clone();
                let weak_snooze = shell.clone();
                rows = rows.child(
                    theme.list_row(
                        h_flex()
                            .group(group_id.clone())
                            .w_full()
                            .h(px(PROJECT_HOME_DECISION_ROW_HEIGHT))
                            .items_center()
                            .gap(px(spacing::XS))
                            .px(px(spacing::MD))
                            .when(index > 0, |this| {
                                this.border_t_1().border_color(theme.border)
                            })
                            .child(
                                Button::new(("project-home-needs-you", index))
                                    .text()
                                    .h_full()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(0.))
                                    .justify_start()
                                    .accessibility_label(format!("Open decision: {title}"))
                                    .child(
                                        h_flex().w_full().min_w_0().gap(px(spacing::SM)).child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .gap(px(spacing::XXXS))
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(px(BODY_SIZE))
                                                        .child(title),
                                                )
                                                .child(
                                                    h_flex()
                                                        .gap(px(spacing::XS))
                                                        .text_size(px(META_SIZE))
                                                        .text_color(theme.text_muted)
                                                        .child(requester)
                                                        .child("·")
                                                        .child(waiting),
                                                ),
                                        ),
                                    )
                                    .on_click(move |_, window, cx| {
                                        let _ = weak.update(cx, |shell, cx| {
                                            shell.open_inbox_decision(decision_id, window, cx);
                                        });
                                    }),
                            )
                            .child(
                                Button::new(("project-home-answer", index))
                                    .label("Answer")
                                    .ghost()
                                    .h(px(24.))
                                    .opacity(0.)
                                    .group_hover(group_id.clone(), |style| style.opacity(1.))
                                    .focus(|style| style.opacity(1.))
                                    .on_click(move |_, window, cx| {
                                        let _ = weak_answer.update(cx, |shell, cx| {
                                            shell.open_inbox_decision(decision_id, window, cx);
                                        });
                                    }),
                            )
                            .child(
                                Button::new(("project-home-snooze", index))
                                    .label("Snooze")
                                    .ghost()
                                    .h(px(24.))
                                    .opacity(0.)
                                    .group_hover(group_id, |style| style.opacity(1.))
                                    .focus(|style| style.opacity(1.))
                                    .on_click(move |_, _, cx| {
                                        let _ = weak_snooze.update(cx, |shell, cx| {
                                            if let Some(home) = shell.project_home.as_mut() {
                                                home.snoozed.insert(decision_id);
                                            }
                                            cx.notify();
                                        });
                                    }),
                            ),
                        false,
                    ),
                );
            }
            if needs_you.next.is_some() {
                let weak = shell.clone();
                rows = rows.child(
                    Button::new("project-home-more-decisions")
                        .label("See all in Inbox")
                        .ghost()
                        .on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |shell, cx| {
                                shell.destination = AppDestination::Inbox;
                                shell.initialize_inbox(window, cx);
                                cx.notify();
                            });
                        }),
                );
            }
            sections = sections.child(project_home_section(
                format!("Needs you · {}", visible_rows.len()),
                rows,
                theme,
            ));
        }
    }
    match &model.needs_you {
        ProjectHomeSection::Ready(_) => {}
        ProjectHomeSection::Loading => {
            sections = sections.child(project_home_loading_section("Needs you", theme));
        }
        ProjectHomeSection::Failed(error) => {
            sections = sections.child(project_home_error_section("Needs you", error, theme, shell));
        }
    }

    match &model.seats {
        ProjectHomeSection::Ready(seats) if !seats.is_empty() => {
            let mut list = div()
                .w_full()
                .flex()
                .flex_col()
                .border_1()
                .border_color(theme.border)
                .rounded(px(PROJECT_HOME_CARD_RADIUS))
                .overflow_hidden();
            for (index, seat) in seats.iter().enumerate() {
                let has_task = matches!(
                    &seat.view.current_task,
                    hull_core::ViewAvailability::Available(Some(_))
                );
                let task = match &seat.view.current_task {
                    hull_core::ViewAvailability::Available(Some(task)) => task.title.clone(),
                    _ => project_home_activity_label(seat.view.last_activity),
                };
                let seat_id = seat.view.seat.to_string();
                let seat_id_value = seat.view.seat;
                let status = home_seat_status(seat);
                let live_age = if status == AppSeatStatus::Running {
                    match seat.view.last_activity {
                        hull_core::LastActivity::At(at) => {
                            let elapsed_seconds = chrono::Utc::now()
                                .signed_duration_since(at.as_utc())
                                .num_seconds();
                            let age = if (60..3_600).contains(&elapsed_seconds) {
                                format!("{} min", elapsed_seconds / 60)
                            } else {
                                crate::fixtures::format_relative_age(elapsed_seconds)
                            };
                            Some(format!("Active {age}"))
                        }
                        hull_core::LastActivity::NeverActive | hull_core::LastActivity::Unknown => {
                            None
                        }
                    }
                } else {
                    None
                };
                let role = seat.role.as_deref().unwrap_or("Seat").to_owned();
                let weak = shell.clone();
                let weak_message = shell.clone();
                let group_id = format!("project-home-seat-row-{index}");
                list = list.child(
                    theme.list_row(
                        h_flex()
                            .group(group_id.clone())
                            .h(px(PROJECT_HOME_ROW_HEIGHT))
                            .w_full()
                            .px(px(spacing::MD))
                            .when(index > 0, |this| {
                                this.border_t_1().border_color(theme.border)
                            })
                            .items_center()
                            .gap(px(spacing::XS))
                            .child(
                                Button::new(("project-home-seat", index))
                                    .text()
                                    .h_full()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(0.))
                                    .justify_start()
                                    .accessibility_label(format!(
                                        "{}: {}, {role}, {}",
                                        seat.view.display_name,
                                        if has_task {
                                            &task
                                        } else {
                                            "Idle or not started"
                                        },
                                        status.label()
                                    ))
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .min_w_0()
                                            .gap(px(spacing::SM))
                                            .child(status_dot(status, theme))
                                            .child(
                                                div()
                                                    .max_w(px(160.))
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(px(BODY_SIZE))
                                                    .child(seat.view.display_name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .max_w(px(100.))
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(px(META_SIZE))
                                                    .text_color(theme.text_muted)
                                                    .child(role),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(px(BODY_SIZE))
                                                    .text_color(theme.text_muted)
                                                    .child(task),
                                            )
                                            .when_some(live_age, |row, age| {
                                                row.child(
                                                    div()
                                                        .flex_none()
                                                        .text_size(px(META_SIZE))
                                                        .text_color(theme.text_faint)
                                                        .child(age),
                                                )
                                            }),
                                    )
                                    .on_click(move |_, _, cx| {
                                        let _ = weak.update(cx, |shell, cx| {
                                            if let Some(index) = shell
                                                .snapshot
                                                .seats
                                                .iter()
                                                .position(|seat| seat.id == seat_id)
                                            {
                                                shell.selected_index = Some(index);
                                                shell.rail_index = index;
                                                shell.destination = AppDestination::Seats;
                                            }
                                            cx.notify();
                                        });
                                    }),
                            )
                            .when(status == AppSeatStatus::Idle, |row| {
                                row.child(
                                    Button::new(("project-home-message", index))
                                        .label("Message")
                                        .ghost()
                                        .h(px(24.))
                                        .opacity(0.)
                                        .group_hover(group_id, |style| style.opacity(1.))
                                        .focus(|style| style.opacity(1.))
                                        .on_click(move |_, window, cx| {
                                            let _ = weak_message.update(cx, |shell, cx| {
                                                shell.open_new_work_for_seat(
                                                    seat_id_value,
                                                    window,
                                                    cx,
                                                );
                                            });
                                        }),
                                )
                            }),
                        false,
                    ),
                );
            }
            sections = sections.child(project_home_section("Seats", list, theme));
        }
        ProjectHomeSection::Loading => {
            sections = sections.child(project_home_loading_section("Seats", theme));
        }
        ProjectHomeSection::Failed(error) => {
            sections = sections.child(project_home_error_section("Seats", error, theme, shell));
        }
        ProjectHomeSection::Ready(_) => {}
    }

    sections
}

fn project_home_section(
    title: impl Into<gpui::SharedString> + 'static,
    content: impl IntoElement,
    theme: &Theme,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(spacing::XS))
        .child(project_home_section_heading(title, theme))
        .child(content)
}

fn project_home_section_heading(
    title: impl Into<gpui::SharedString> + 'static,
    theme: &Theme,
) -> impl IntoElement {
    h_flex()
        .gap(px(8.))
        .text_size(px(META_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_muted)
        .child(title.into())
}

fn project_home_loading_section(title: &'static str, theme: &Theme) -> impl IntoElement {
    project_home_section(
        title,
        div().h(px(36.)).w(px(180.)).rounded(px(6.)).bg(theme.hover),
        theme,
    )
}

fn project_home_error_section(
    title: &'static str,
    error: &ProjectLoadError,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let weak = shell.clone();
    project_home_section(
        title,
        h_flex()
            .gap(px(10.))
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(project_load_error_label(error))
            .child(
                Button::new("retry-project-home")
                    .label("Retry")
                    .small()
                    .ghost()
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, AppShell::request_project_home_load);
                    }),
            ),
        theme,
    )
}

fn project_load_error_label(error: &ProjectLoadError) -> &'static str {
    match error {
        ProjectLoadError::Busy => "Project data is busy",
        ProjectLoadError::Runtime => "Couldn't load project data",
        ProjectLoadError::ExecutorStopped => "Project data service stopped",
    }
}

fn project_cost_label(model: &ProjectHomeModel) -> String {
    if model.cost.coverage == ProjectCostCoverage::Unknown {
        return "Cost unknown".to_owned();
    }
    let totals = model
        .cost
        .amounts
        .iter()
        .map(|amount| {
            format!(
                "{} {}.{:02}",
                amount.currency.as_str(),
                amount.micros / 1_000_000,
                (amount.micros % 1_000_000) / 10_000
            )
        })
        .collect::<Vec<_>>();
    if totals.is_empty() {
        return "Cost $0.00".to_owned();
    }
    let prefix = if model.cost.coverage == ProjectCostCoverage::Partial {
        "At least "
    } else {
        ""
    };
    format!("{prefix}{}", totals.join(" · "))
}

fn waiting_time_label(seconds: i64) -> String {
    let minutes = seconds / 60;
    if minutes < 1 {
        "Waiting less than a minute".to_owned()
    } else if minutes < 60 {
        format!("Waiting {minutes} min")
    } else {
        let hours = minutes / 60;
        if hours < 24 {
            format!("Waiting {hours} hr")
        } else {
            format!("Waiting {} days", hours / 24)
        }
    }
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

fn app_shell_palette_overlay(
    palette: &PaletteState,
    notice: Option<&str>,
    window: &Window,
    theme: &Theme,
    shell: gpui::WeakEntity<AppShell>,
    scroll_handle: &ScrollHandle,
) -> impl IntoElement {
    command_palette_overlay(
        palette,
        notice,
        (
            window.bounds().size.width / px(1.0),
            window.bounds().size.height / px(1.0),
        ),
        theme,
        matches!(
            fixture_appearance(window.appearance()),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
        shell,
        scroll_handle,
    )
}

fn new_work_started_notice(notice: &str, theme: &Theme) -> impl IntoElement {
    div()
        .absolute()
        .bottom(px(20.0))
        .right(px(20.0))
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(8.0))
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

fn command_palette_overlay(
    palette: &PaletteState,
    notice: Option<&str>,
    window_size: (f32, f32),
    theme: &Theme,
    dark_appearance: bool,
    shell: gpui::WeakEntity<AppShell>,
    scroll_handle: &ScrollHandle,
) -> impl IntoElement {
    let (window_width, window_height) = window_size;
    let width = 560.0_f32.min((window_width - 32.0).max(0.0));
    let top = window_height * 0.18;
    let max_height = 420.0_f32.min((window_height - top - 16.0).max(0.0));
    let left = (window_width - width) / 2.0;
    let rows = palette_results_rows(palette, theme, &shell, max_height, scroll_handle);
    let mut palette_panel = div()
        .absolute()
        .top(px(top))
        .left(px(left))
        .w(px(width))
        .max_h(px(max_height))
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(10.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.raised)
        .child(palette_search_header(palette, theme))
        .child(rows)
        .child(palette_footer(palette, notice, theme));
    if dark_appearance {
        palette_panel = palette_panel.shadow_lg();
    }
    let outside_shell = shell;
    div()
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .size_full()
        .occlude()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            let _ = outside_shell.update(cx, |shell, cx| {
                shell.close_palette(window, cx);
                shell.palette_notice = None;
                cx.notify();
            });
            cx.stop_propagation();
        })
        .child(palette_panel.on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        }))
}

fn palette_search_header(palette: &PaletteState, theme: &Theme) -> impl IntoElement {
    let query = palette.query();
    div()
        .h(px(44.0))
        .w_full()
        .px(px(11.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .border_b_1()
        .border_color(theme.border)
        .text_size(px(BODY_SIZE))
        .text_color(theme.text_faint)
        .child(
            Icon::new(IconName::Search)
                .size(px(16.0))
                .text_color(theme.text_faint),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(BODY_SIZE))
                .text_color(if query.is_empty() {
                    theme.text_faint
                } else {
                    theme.text
                })
                .child(if query.is_empty() {
                    "Search seats and actions".to_owned()
                } else {
                    palette.query_with_caret()
                }),
        )
        .child(Kbd::new(Keystroke::parse("esc").expect("valid escape key")))
}

fn palette_results_rows(
    palette: &PaletteState,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    max_height: f32,
    scroll_handle: &ScrollHandle,
) -> impl IntoElement {
    let no_matches = !palette.query().is_empty()
        && palette.results().len() == 1
        && matches!(
            &palette.results()[0].id,
            PaletteResultId::Command(PaletteCommandId::ClearSearch)
        );
    let mut rows = div()
        .flex()
        .flex_col()
        .w_full()
        .max_h(px((max_height - 112.0).max(0.0)))
        .id("palette-results")
        .overflow_y_scroll()
        .track_scroll(scroll_handle);
    if let Some(selected_id) = palette.selected_id()
        && let Some(child_index) = palette_row_child_index(palette, selected_id, no_matches)
    {
        scroll_handle.scroll_to_item(child_index);
    }
    if no_matches {
        rows = rows.child(palette_no_matches(palette.query(), theme));
    }

    let mut previous_group: Option<&str> = None;
    for (index, result) in palette.results().iter().enumerate() {
        if !no_matches && previous_group != Some(result.group.as_str()) {
            previous_group = Some(result.group.as_str());
            rows = rows.child(
                div()
                    .h(px(24.0))
                    .flex_shrink_0()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .text_size(px(LABEL_SIZE))
                    .text_color(theme.text_muted)
                    .child(result.group.clone()),
            );
        }
        rows = rows.child(palette_result_row(
            index,
            result,
            palette.selected_id() == Some(&result.id),
            palette.query(),
            theme,
            shell,
        ));
        if palette.seat_overflow_count() > 0
            && matches!(&result.id, PaletteResultId::Seat(_))
            && palette.results()[index + 1..]
                .iter()
                .all(|next| !matches!(&next.id, PaletteResultId::Seat(_)))
            && let Some(message) = palette.seat_overflow_message()
        {
            rows = rows.child(palette_seat_overflow_row(&message, theme));
        }
    }
    rows
}

fn palette_seat_overflow_row(message: &str, theme: &Theme) -> impl IntoElement {
    div()
        .h(px(32.0))
        .flex_shrink_0()
        .w_full()
        .px(px(8.0))
        .flex()
        .items_center()
        .text_size(px(META_SIZE))
        .text_color(theme.text_faint)
        .child(message.to_owned())
}

fn palette_no_matches(query: &str, theme: &Theme) -> impl IntoElement {
    let query_preview = truncate_palette_query(query, 32);
    div()
        .min_h(px(120.0))
        .flex_shrink_0()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .text_size(px(BODY_SIZE))
        .text_color(theme.text)
        .child(format!("No matches for \"{query_preview}\""))
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Try a seat name, a pod, a status or an action."),
        )
}

fn palette_result_row(
    index: usize,
    result: &crate::palette::PaletteResult,
    selected: bool,
    query: &str,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let hover_result_id = result.id.clone();
    let click_result_id = result.id.clone();
    let hover_shell = (*shell).clone();
    let click_shell = (*shell).clone();
    let mut row = theme.list_row(
        div()
            .id(("palette-row", index))
            .h(px(32.0))
            .w_full()
            .flex_shrink_0()
            .px(px(8.0))
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .text_size(px(BODY_SIZE))
            .on_mouse_move(move |_, _, cx| {
                let _ = hover_shell.update(cx, |shell, cx| {
                    if shell.palette.selected_id() != Some(&hover_result_id)
                        && shell.palette.select_result(&hover_result_id)
                    {
                        shell.palette_notice = None;
                        cx.notify();
                    }
                });
            })
            .on_click(move |_, window, cx| {
                let _ = click_shell.update(cx, |shell, cx| {
                    if shell.palette.select_result(&click_result_id) {
                        shell.palette_notice = None;
                        shell.activate_palette_selection(window, cx, false);
                    }
                });
            }),
        selected,
    );
    if selected {
        row = row.child(
            div()
                .absolute()
                .left(px(0.0))
                .top(px(8.0))
                .w(px(2.0))
                .h(px(16.0))
                .rounded(px(1.0))
                .bg(theme.accent),
        );
    }

    row = row.child(palette_result_label(result, query, theme));
    row = row.child(
        div()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .text_ellipsis()
            .child(result.detail.clone()),
    );
    if let Availability::Unavailable(reason) = &result.availability
        && result.detail.as_str() != reason.as_str()
    {
        row = row.child(
            div()
                .max_w(px(180.0))
                .flex_shrink_0()
                .overflow_hidden()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .text_ellipsis()
                .child(reason.clone()),
        );
    } else if matches!(&result.availability, Availability::Available)
        && let Some(shortcut) = &result.shortcut
        && let Ok(stroke) = Keystroke::parse(shortcut)
    {
        row = row.child(Kbd::new(stroke));
    }
    row
}

fn palette_result_label(
    result: &crate::palette::PaletteResult,
    query: &str,
    theme: &Theme,
) -> impl IntoElement {
    let available = matches!(&result.availability, Availability::Available);
    let visible_label = truncate_seat_name(&result.label, 30);
    let highlights = if available {
        label_match_ranges(&visible_label, query)
            .into_iter()
            .map(|range| {
                (
                    range,
                    HighlightStyle {
                        color: Some(theme.accent.into()),
                        font_weight: Some(FontWeight::SEMIBOLD),
                        ..Default::default()
                    },
                )
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    div()
        .flex_1()
        .min_w(px(0.0))
        .text_color(if available {
            theme.text
        } else {
            theme.text_faint
        })
        .child(StyledText::new(visible_label).with_highlights(highlights))
}

fn palette_row_child_index(
    palette: &PaletteState,
    selected_id: &PaletteResultId,
    no_matches: bool,
) -> Option<usize> {
    let mut child_index = usize::from(no_matches);
    let mut previous_group = None;
    for (index, result) in palette.results().iter().enumerate() {
        if !no_matches && previous_group != Some(result.group.as_str()) {
            previous_group = Some(result.group.as_str());
            child_index += 1;
        }
        if &result.id == selected_id {
            return Some(child_index);
        }
        child_index += 1;
        if palette.seat_overflow_count() > 0
            && matches!(&result.id, PaletteResultId::Seat(_))
            && palette.results()[index + 1..]
                .iter()
                .all(|next| !matches!(&next.id, PaletteResultId::Seat(_)))
        {
            child_index += 1;
        }
    }
    None
}

fn fixture_appearance(system_appearance: WindowAppearance) -> WindowAppearance {
    crate::theme::effective_appearance(system_appearance)
}

fn palette_footer(palette: &PaletteState, notice: Option<&str>, theme: &Theme) -> impl IntoElement {
    let footer_status = match palette.selected_result() {
        Some(result) => match &result.availability {
            Availability::Unavailable(_) => "Unavailable".to_owned(),
            Availability::Available => notice.map_or_else(
                || match &result.id {
                    PaletteResultId::Seat(_) => "Open".to_owned(),
                    PaletteResultId::Command(PaletteCommandId::ClearSearch) => "Clear".to_owned(),
                    PaletteResultId::Command(_) => "Run".to_owned(),
                },
                str::to_owned,
            ),
        },
        None => notice.map_or_else(|| "Run".to_owned(), str::to_owned),
    };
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

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn project_list_rows(
    projects: &[hull_runtime::ProjectListItem],
    selected_project: Option<hull_core::ProjectId>,
    loading: bool,
    error: bool,
    next_offset: Option<usize>,
    command_busy: bool,
    open_menu: Option<ProjectId>,
    notice: Option<&str>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    seats: &[AppSeat],
    sidebar_width: f32,
    selection: &SidebarSelection,
) -> impl IntoElement {
    let theme = *theme;
    let mut rows = div().w_full().flex().flex_col().child(
        h_flex()
            .group("projects-header")
            .w_full()
            .h(px(24.))
            .mt(px(8.))
            .px(px(crate::sidebar::GROUP_PAD_X))
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_faint)
            .child("PROJECTS")
            .when(!loading, |this| {
                let weak = shell.clone();
                this.child(
                    Button::new("new-project")
                        .icon(IconName::Plus)
                        .small()
                        .ghost()
                        .opacity(0.)
                        .group_hover("projects-header", |style| style.opacity(1.))
                        .focus(|style| style.opacity(1.))
                        .disabled(command_busy)
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, AppShell::create_project_from_picker);
                        }),
                )
            }),
    );
    if loading && projects.is_empty() {
        rows = rows.children((0..3).map(|index| {
            div()
                .h(px(SEAT_ROW_HEIGHT))
                .px(px(16.))
                .flex()
                .items_center()
                .child(
                    div()
                        .w(px(if index == 0 { 108. } else { 146. }))
                        .h(px(10.))
                        .rounded(px(5.))
                        .bg(theme.hover),
                )
        }));
    } else if error && projects.is_empty() {
        let weak = shell.clone();
        rows = rows.child(
            h_flex()
                .px(px(16.))
                .py(px(8.))
                .gap(px(8.))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Could not load projects")
                .child(
                    Button::new("retry-project-list")
                        .label("Retry")
                        .small()
                        .ghost()
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, AppShell::retry_project_list);
                        }),
                ),
        );
    } else if projects.is_empty() && !loading && !error {
        rows = rows.child(projects_status("No projects yet", &theme));
    }
    for (index, project) in projects.iter().enumerate() {
        let project_id = project.id;
        let project_name = project.name.clone();
        let active = project.archived_at.is_none();
        let selected = active && selected_project == Some(project_id);
        let weak_select = shell.clone();
        let weak_menu = shell.clone();
        let menu_is_open = open_menu == Some(project_id);
        let row = theme.list_row(
            h_flex()
                .id(("project-row-container", index))
                .group(format!("project-row-group-{index}"))
                .w(px(sidebar_width))
                .h(px(28.))
                .rounded(px(CONTROL_RADIUS))
                .child(
                    Button::new(("project-row", index))
                        .ghost()
                        .h(px(28.))
                        .flex_1()
                        .min_w_0()
                        .px(px(crate::sidebar::ROW_PAD_X))
                        .rounded(px(CONTROL_RADIUS))
                        .text_size(px(BODY_SIZE))
                        .justify_start()
                        .focus(|style| style.border_1().border_color(theme.focus))
                        .accessibility_label(format!("Project {}", project.name))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap(px(crate::sidebar::STATUS_GAP))
                                .child(
                                    Icon::new(IconName::Folder)
                                        .size(px(16.))
                                        .text_color(theme.text_faint),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(project.name.clone())
                                        .when(!active, |this| this.text_color(theme.text_muted)),
                                ),
                        )
                        .on_click(move |_, _, cx| {
                            let _ = weak_select.update(cx, |shell, cx| {
                                if active {
                                    shell.switch_project(project_id, project_name.clone(), cx);
                                }
                            });
                        }),
                ),
            selected,
        );
        let row = row.child(
            Button::new(format!("project-menu-{index}"))
                .icon(IconName::Ellipsis)
                .flex_none()
                .accessibility_label("Project actions")
                .tooltip("Project actions")
                .small()
                .ghost()
                .rounded(px(CONTROL_RADIUS))
                .disabled(command_busy)
                .group_hover(format!("project-row-group-{index}"), |style| {
                    style.opacity(1.)
                })
                .focus(|style| style.opacity(1.))
                .opacity(if menu_is_open || selected { 1. } else { 0. })
                .on_click(move |_, _, cx| {
                    let _ = weak_menu.update(cx, |shell, cx| {
                        shell.project_menu = if shell.project_menu == Some(project_id) {
                            None
                        } else {
                            Some(project_id)
                        };
                        cx.notify();
                    });
                }),
        );
        rows = rows.child(row);
        if selected && !seats.is_empty() {
            rows = rows.child(sidebar_seat_roster(
                seats,
                sidebar_width,
                &theme,
                selection,
                shell,
            ));
        }
        if selected {
            let weak_routines = shell.clone();
            rows = rows.child(
                theme.list_row(
                    h_flex()
                        .id("project-routines")
                        .h(px(SEAT_ROW_HEIGHT))
                        .w_full()
                        .px(px(crate::sidebar::ROW_PAD_X))
                        .py_0()
                        .gap_x(px(8.))
                        .rounded(px(CONTROL_RADIUS))
                        .text_size(px(BODY_SIZE))
                        .focus(|style| style.border_1().border_color(theme.focus))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap(px(crate::sidebar::STATUS_GAP))
                                .child(
                                    div()
                                        .w(px(crate::sidebar::STATUS_SLOT))
                                        .flex_shrink_0()
                                        .flex()
                                        .justify_center()
                                        .child(Icon::new(IconName::Calendar).size(px(16.))),
                                )
                                .child(div().min_w_0().truncate().child("Routines")),
                        )
                        .on_click(move |_, window, cx| {
                            let _ = weak_routines
                                .update(cx, |shell, cx| shell.open_routines(window, cx));
                        }),
                    selection.destination == AppDestination::Routines,
                ),
            );
            let weak_user_model = shell.clone();
            rows = rows.child(
                theme.list_row(
                    h_flex()
                        .id("project-user-model")
                        .h(px(SEAT_ROW_HEIGHT))
                        .w_full()
                        .px(px(crate::sidebar::ROW_PAD_X))
                        .py_0()
                        .gap_x(px(8.))
                        .rounded(px(CONTROL_RADIUS))
                        .text_size(px(BODY_SIZE))
                        .focus(|style| style.border_1().border_color(theme.focus))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap(px(crate::sidebar::STATUS_GAP))
                                .child(
                                    div()
                                        .w(px(crate::sidebar::STATUS_SLOT))
                                        .flex_shrink_0()
                                        .flex()
                                        .justify_center()
                                        .child(Icon::new(IconName::CircleUser).size(px(16.))),
                                )
                                .child(div().min_w_0().truncate().child("What Hull has learned")),
                        )
                        .on_click(move |_, window, cx| {
                            let _ = weak_user_model
                                .update(cx, |shell, cx| shell.open_user_model(window, cx));
                        }),
                    selection.destination == AppDestination::UserModel,
                ),
            );
        }
        if menu_is_open {
            let weak = shell.clone();
            let rename = Button::new(format!("rename-project-{index}"))
                .label("Rename")
                .small()
                .ghost()
                .disabled(command_busy)
                .on_click(move |_, window, cx| {
                    let _ =
                        weak.update(cx, |shell, cx| shell.rename_project(project_id, window, cx));
                });
            let weak = shell.clone();
            let state_action = if active { "Archive" } else { "Restore" };
            let archive = Button::new(format!("archive-project-{index}"))
                .label(state_action)
                .small()
                .ghost()
                .disabled(command_busy)
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.project_menu = None;
                        shell.submit_project_command(
                            RuntimeCommand::ArchiveProject {
                                command_id: CommandId::new(),
                                project: project_id,
                                archived: active,
                            },
                            None,
                            cx,
                        );
                    });
                });
            let active_ids = projects
                .iter()
                .filter(|item| item.archived_at.is_none())
                .map(|item| item.id)
                .collect::<Vec<_>>();
            let position = active_ids.iter().position(|id| *id == project_id);
            let weak = shell.clone();
            let move_up = position
                .and_then(|position| position.checked_sub(1).map(|before| (before, position)))
                .map(|(before, _)| {
                    let before_project = active_ids[before];
                    Button::new(format!("project-up-{index}"))
                        .label("Move up")
                        .small()
                        .ghost()
                        .disabled(command_busy)
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |shell, cx| {
                                shell.project_menu = None;
                                shell.submit_project_command(
                                    RuntimeCommand::ReorderProject {
                                        command_id: CommandId::new(),
                                        project: project_id,
                                        before: Some(before_project),
                                    },
                                    None,
                                    cx,
                                );
                            });
                        })
                });
            let weak = shell.clone();
            let move_down = position
                .and_then(|position| (position + 1 < active_ids.len()).then_some(position))
                .map(|position| {
                    let before = active_ids.get(position + 2).copied();
                    Button::new(format!("project-down-{index}"))
                        .label("Move down")
                        .small()
                        .ghost()
                        .disabled(command_busy)
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |shell, cx| {
                                shell.project_menu = None;
                                shell.submit_project_command(
                                    RuntimeCommand::ReorderProject {
                                        command_id: CommandId::new(),
                                        project: project_id,
                                        before,
                                    },
                                    None,
                                    cx,
                                );
                            });
                        })
                });
            rows = rows.child(
                h_flex()
                    .pl(px(32.))
                    .gap(px(4.))
                    .children(move_up)
                    .child(rename)
                    .children(move_down)
                    .child(archive),
            );
        }
    }
    if let Some(notice) = notice {
        rows = rows.child(projects_status(notice, &theme));
    }
    if error && !projects.is_empty() {
        let weak = shell.clone();
        rows = rows.child(
            h_flex()
                .px(px(16.))
                .py(px(6.))
                .gap(px(8.))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Could not load more projects")
                .child(
                    Button::new("retry-project-page")
                        .label("Retry")
                        .small()
                        .ghost()
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, AppShell::retry_project_list);
                        }),
                ),
        );
    } else if next_offset.is_some() {
        let weak = shell.clone();
        rows = rows.child(
            Button::new("load-more-projects")
                .label(if loading {
                    "Loading more…"
                } else {
                    "Load more projects"
                })
                .small()
                .ghost()
                .disabled(loading || command_busy)
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, AppShell::request_more_projects);
                }),
        );
    }
    rows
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

fn pick_workspace_root() -> Result<Option<std::path::PathBuf>, String> {
    #[cfg(target_os = "macos")]
    {
        let marker = objc2::MainThreadMarker::new()
            .ok_or_else(|| "Folder picker must be opened on the main thread".to_owned())?;
        let panel = NSOpenPanel::openPanel(marker);
        panel.setCanChooseDirectories(true);
        panel.setCanChooseFiles(false);
        panel.setAllowsMultipleSelection(false);
        match panel.runModal() {
            response if response == NSModalResponseOK => panel
                .URL()
                .and_then(|url| url.path())
                .map(|path| Some(std::path::PathBuf::from(path.to_string())))
                .ok_or_else(|| "Could not read the selected folder".to_owned()),
            response if response == objc2_app_kit::NSModalResponseCancel => Ok(None),
            _ => Err("Folder picker could not be opened".to_owned()),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("Folder selection is available on macOS".to_owned())
    }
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
        .bg(gpui::black().opacity(0.32))
        .child(
            div()
                .w(px(420.))
                .p(px(20.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .rounded(px(CONTROL_RADIUS))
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
    theme.list_row(
        h_flex()
            .id("sidebar-inbox")
            .h(px(28.))
            .w_full()
            .px(px(crate::sidebar::ROW_PAD_X))
            .py_0()
            .rounded(px(CONTROL_RADIUS))
            .text_size(px(BODY_SIZE))
            .aria_label("Inbox")
            .child(
                h_flex()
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
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(crate::decisions_view::ShowInbox), cx);
            }),
        active,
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
                        let (status, name) = &statuses[index];
                        let selected =
                            destination != AppDestination::Inbox && selected_index == Some(index);
                        let rail_focus = keyboard_row_is_focused(
                            keyboard_navigation_active && destination == AppDestination::Seats,
                            rail_index,
                            index,
                        );
                        let tooltip_name = name.clone();
                        let mut glyph_element = div()
                            .id(("seat-rail", index))
                            .focusable()
                            .size(px(crate::sidebar::RAIL_BUTTON))
                            .rounded(px(crate::sidebar::RAIL_RADIUS))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(status_dot(*status, &theme));
                        if rail_focus {
                            glyph_element = glyph_element.border_1().border_color(theme.focus);
                        }
                        let weak_shell = shell.clone();
                        let button = glyph_element
                            .on_click(move |_, _, cx| {
                                let _ = weak_shell.update(cx, |shell, cx| {
                                    shell.selected_index = Some(index);
                                    shell.rail_index = index;
                                    shell.destination = AppDestination::Seats;
                                    cx.notify();
                                });
                            })
                            .tooltip(move |window, cx| {
                                Tooltip::new(tooltip_name.clone()).build(window, cx)
                            });
                        theme.list_row(
                            div()
                                .h(px(SEAT_ROW_HEIGHT))
                                .w(px(SIDEBAR_RAIL_WIDTH))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(button),
                            selected,
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .flex_1()
            .w_full(),
        )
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
            div()
                .id(match destination {
                    AppDestination::Routines => "rail-routines",
                    AppDestination::UserModel => "rail-user-model",
                    _ => "rail-destination",
                })
                .focusable()
                .size(px(crate::sidebar::RAIL_BUTTON))
                .rounded(px(crate::sidebar::RAIL_RADIUS))
                .flex()
                .items_center()
                .justify_center()
                .when(active, |this| this.bg(theme.selected))
                .when(!active, |this| this.hover(|style| style.bg(theme.hover)))
                .focus(|style| style.border_1().border_color(theme.focus))
                .child(Icon::new(icon).size(px(16.)).text_color(theme.text_muted))
                .on_click(move |_, window, cx| {
                    let _ = shell.update(cx, |shell, cx| match destination {
                        AppDestination::Routines => shell.open_routines(window, cx),
                        AppDestination::UserModel => shell.open_user_model(window, cx),
                        _ => {}
                    });
                })
                .tooltip(move |window, cx| Tooltip::new(label).build(window, cx)),
        )
}

fn rail_inbox_button(theme: &Theme, active: bool) -> impl IntoElement {
    let muted = theme.text_muted;
    theme.list_row(
        div()
            .h(px(SEAT_ROW_HEIGHT))
            .w(px(SIDEBAR_RAIL_WIDTH))
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("rail-inbox")
                    .size(px(crate::sidebar::RAIL_BUTTON))
                    .rounded(px(crate::sidebar::RAIL_RADIUS))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(IconName::Inbox).size(px(16.)).text_color(muted))
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(crate::decisions_view::ShowInbox), cx);
                    })
                    .tooltip(|window, cx| Tooltip::new("Inbox").build(window, cx)),
            ),
        active,
    )
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines, clippy::fn_params_excessive_bools)]
fn project_switcher_header(
    project_name: &str,
    projects: &[hull_runtime::ProjectListItem],
    selected_project: Option<ProjectId>,
    sidebar_width: f32,
    project_command_busy: bool,
    menu_open: bool,
    focused: bool,
    appearance_override: Option<WindowAppearance>,
    increase_contrast: bool,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    switcher_menu: Rc<RefCell<Option<Entity<PopupMenu>>>>,
) -> AnyElement {
    let compact = sidebar_width <= SIDEBAR_RAIL_WIDTH;
    let trigger_width = if compact {
        SIDEBAR_RAIL_WIDTH
    } else {
        sidebar_width - crate::theme::SIDEBAR_HEADER_INSET_X * 2.0
    };
    let menu_width = if compact {
        (SIDEBAR_WIDTH - 16.0).min(360.0)
    } else {
        (sidebar_width - 8.0).min(360.0)
    };
    let project_names = projects
        .iter()
        .filter(|project| project.archived_at.is_none())
        .map(|project| (project.id, project.name.clone()))
        .collect::<Vec<_>>();
    let menu_shell = shell.clone();
    let button = Button::new("hull-project-switcher")
        .ghost()
        .w(px(trigger_width))
        .h(px(crate::theme::SIDEBAR_HEADER_HEIGHT))
        .mx(px(crate::theme::SIDEBAR_HEADER_INSET_X))
        .mt(px(8.))
        .mb(px(4.))
        .px(px(0.))
        .when(compact, |this| {
            this.w(px(SIDEBAR_RAIL_WIDTH)).mx(px(0.)).justify_center()
        })
        .when(compact, |this| this.px(px(0.)))
        .rounded(px(8.))
        .justify_start()
        .when(compact, gpui::Styled::justify_center)
        .when(focused, |this| this.border_1().border_color(theme.focus))
        .when(menu_open, |this| this.bg(theme.selected))
        .focus(|style| style.border_1().border_color(theme.focus))
        .accessibility_label(format!(
            "Project switcher, {project_name}. Press Command-Shift-O to open."
        ))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .when(compact, gpui::Styled::justify_center)
                .gap(px(crate::theme::SIDEBAR_HEADER_GAP))
                .child(
                    div()
                        .size(px(crate::theme::SIDEBAR_MARK_BOX_SIZE))
                        .rounded(px(5.))
                        .bg(theme.raised)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            svg()
                                .data(include_bytes!(
                                    "../../../assets/icon/Hull.icon/Assets/icon.svg"
                                ))
                                .size(px(crate::theme::SIDEBAR_MARK_GLYPH_SIZE))
                                .text_color(theme.text_muted),
                        ),
                )
                .when(!compact, |this| {
                    this.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(crate::theme::SIDEBAR_WORDMARK_SIZE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(project_name.to_owned()),
                    )
                })
                .when(!compact, |this| {
                    this.child(
                        Icon::new(IconName::ChevronsUpDown)
                            .size(px(12.))
                            .text_color(theme.text_faint),
                    )
                }),
        );
    let menu_builder = Rc::new(
        move |menu: gpui_component::menu::PopupMenu,
              window: &mut Window,
              cx: &mut Context<gpui_component::menu::PopupMenu>| {
            let mut menu = menu
                .min_w(px(menu_width))
                .max_w(px(menu_width))
                .item(PopupMenuItem::new("Local").disabled(true))
                .separator()
                .label("Projects");
            for (project, name) in project_names.iter().cloned() {
                let weak = menu_shell.clone();
                let project_name = name.clone();
                menu = menu.item(
                    PopupMenuItem::element({
                        let display_name = name.clone();
                        let tooltip_name = name.clone();
                        let label_width = (menu_width - 64.0).max(0.0);
                        move |_, _| {
                            let tooltip_name = tooltip_name.clone();
                            h_flex().w_full().min_w_0().child(
                                div()
                                    .id(format!("project-switcher-label-{project}"))
                                    .flex_1()
                                    .min_w_0()
                                    .max_w(px(label_width))
                                    .truncate()
                                    .child(display_name.clone())
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(tooltip_name.clone()).build(window, cx)
                                    }),
                            )
                        }
                    })
                    .checked(selected_project == Some(project))
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |shell, cx| {
                            shell.switch_project(project, project_name.clone(), cx);
                        });
                    }),
                );
            }
            let weak_add = menu_shell.clone();
            menu = menu
                .separator()
                .item(
                    PopupMenuItem::new("Add project…")
                        .disabled(project_command_busy)
                        .on_click(move |_, _, cx| {
                            let _ = weak_add.update(cx, AppShell::create_project_from_picker);
                        }),
                )
                .separator();

            let system_shell = menu_shell.clone();
            let light_shell = menu_shell.clone();
            let dark_shell = menu_shell.clone();
            let contrast_shell = menu_shell.clone();
            menu = menu.submenu("Appearance", window, cx, move |appearance_menu, _, _| {
                appearance_menu
                    .item(
                        PopupMenuItem::new("System")
                            .checked(appearance_override.is_none())
                            .on_click({
                                let weak = system_shell.clone();
                                move |_, _, cx| {
                                    let _ = weak.update(cx, |shell, cx| {
                                        shell.set_appearance_override(None, cx);
                                    });
                                }
                            }),
                    )
                    .item(
                        PopupMenuItem::new("Light")
                            .checked(appearance_override == Some(WindowAppearance::Light))
                            .on_click({
                                let weak = light_shell.clone();
                                move |_, _, cx| {
                                    let _ = weak.update(cx, |shell, cx| {
                                        shell.set_appearance_override(
                                            Some(WindowAppearance::Light),
                                            cx,
                                        );
                                    });
                                }
                            }),
                    )
                    .item(
                        PopupMenuItem::new("Dark")
                            .checked(appearance_override == Some(WindowAppearance::Dark))
                            .on_click({
                                let weak = dark_shell.clone();
                                move |_, _, cx| {
                                    let _ = weak.update(cx, |shell, cx| {
                                        shell.set_appearance_override(
                                            Some(WindowAppearance::Dark),
                                            cx,
                                        );
                                    });
                                }
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("Increase contrast")
                            .checked(increase_contrast)
                            .on_click({
                                let weak = contrast_shell.clone();
                                move |_, _, cx| {
                                    let _ = weak.update(cx, |shell, cx| {
                                        shell.ui.increase_contrast = !shell.ui.increase_contrast;
                                        cx.notify();
                                    });
                                }
                            }),
                    )
            });

            menu.item(PopupMenuItem::new("About Hull").action(Box::new(crate::ShowAbout)))
                .separator()
                .item(PopupMenuItem::new("Quit Hull").action(Box::new(crate::Quit)))
        },
    );

    let popover_shell = shell.clone();
    let content_menu = switcher_menu.clone();
    let open_menu = switcher_menu;
    Popover::new("hull-project-switcher-popover")
        .appearance(false)
        .overlay_closable(false)
        .trigger(button)
        .anchor(Anchor::TopLeft)
        .open(menu_open)
        .content(move |_, window, cx| {
            if let Some(menu) = content_menu.borrow().clone() {
                return menu;
            }
            let builder = menu_builder.clone();
            let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
                builder(menu, window, cx)
            });
            let focus_menu = menu.clone();
            window.on_next_frame(move |window, cx| {
                let focus_handle = focus_menu.focus_handle(cx);
                focus_handle.focus(window, cx);
                // PopupMenu's first Down selects the non-interactive identity row.
                // Advance twice so the open menu visibly highlights the first project.
                if let Ok(down) = Keystroke::parse("down") {
                    window.dispatch_keystroke(down.clone(), cx);
                    window.dispatch_keystroke(down, cx);
                }
            });
            let popover = cx.entity().downgrade();
            window
                .subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                    if let Some(popover) = popover.upgrade() {
                        popover.update(cx, |state, cx| state.dismiss(window, cx));
                    }
                })
                .detach();
            *content_menu.borrow_mut() = Some(menu.clone());
            menu
        })
        .on_open_change(move |open, _, cx| {
            let open = *open;
            if !open {
                *open_menu.borrow_mut() = None;
            }
            let _ = popover_shell.update(cx, |shell, cx| {
                shell.ui.switcher_open = open;
                cx.notify();
            });
        })
        .into_any_element()
}

#[allow(clippy::too_many_lines)]
fn seat_row(
    index: usize,
    seat: AppSeat,
    _sidebar_width: f32,
    theme: &Theme,
    state: RowState,
    focus_handle: Option<&FocusHandle>,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let RowState {
        selected,
        keyboard_focused,
    } = state;
    let AppSeat {
        id: _,
        name,
        current_task,
        status,
        age,
        activity_detail,
        held,
        pod: _,
    } = seat;
    let task = current_task.filter(|task| !task.trim().is_empty());
    let has_task = task.is_some();
    let tooltip_text = seat_accessibility_label(&name, status.label(), held, &activity_detail);
    let age = if status == AppSeatStatus::Running {
        age
    } else {
        String::new()
    };
    let name = name.clone();
    let mut row = theme.list_row(
        h_flex()
            .id(("seat-row", index))
            .h(px(if has_task { 44.0 } else { 28.0 }))
            .w_full()
            .pl(px(48.0))
            .pr(px(8.0))
            .py_0()
            .rounded(px(6.0))
            .text_size(px(13.0))
            .focus(|style| style.border_1().border_color(theme.focus))
            .aria_label(tooltip_text.clone())
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(if has_task { 2.0 } else { 0.0 }))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w(px(16.0))
                                    .flex_none()
                                    .flex()
                                    .justify_center()
                                    .child(status_dot(status, theme)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .child(name),
                            )
                            .when(!age.is_empty(), |this| {
                                this.child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_faint)
                                        .child(age),
                                )
                            }),
                    )
                    .when_some(task, |this, task| {
                        this.child(
                            div()
                                .pl(px(24.0))
                                .w_full()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(theme.text_muted)
                                .child(task),
                        )
                    }),
            )
            .on_click(on_click)
            .tooltip(move |window, cx| Tooltip::new(tooltip_text.clone()).build(window, cx)),
        selected,
    );
    if keyboard_focused {
        row = row.border_1().border_color(theme.focus).rounded(px(6.0));
    }
    if let Some(focus_handle) = focus_handle {
        row = row.track_focus(focus_handle);
    }
    row
}

fn truncate_seat_name(name: &str, max_chars: usize) -> String {
    let chars = name.chars().collect::<Vec<_>>();
    if chars.len() <= max_chars || max_chars < 2 {
        return name.to_owned();
    }

    let visible_chars = max_chars - 1;
    if seat_name_has_id_suffix(name) {
        let prefix_chars = visible_chars.div_ceil(2);
        let suffix_chars = visible_chars - prefix_chars;
        let prefix = chars[..prefix_chars].iter().collect::<String>();
        let suffix = chars[chars.len() - suffix_chars..]
            .iter()
            .collect::<String>();
        format!("{prefix}…{suffix}")
    } else {
        let prefix = chars[..visible_chars].iter().collect::<String>();
        format!("{prefix}…")
    }
}

fn seat_name_has_id_suffix(name: &str) -> bool {
    let suffix = name.rsplit(['-', '_']).next().unwrap_or(name);
    !suffix.is_empty() && suffix.chars().all(|character| character.is_ascii_digit())
}

fn seat_accessibility_label(
    name: &str,
    primary_status: &str,
    held: Option<u64>,
    activity_detail: &str,
) -> String {
    if let Some(held) = held.filter(|count| *count > 0) {
        format!("{name}, {primary_status}, {held} messages waiting, {activity_detail}")
    } else {
        format!("{name}, {primary_status}, {activity_detail}")
    }
}

fn keyboard_row_is_focused(navigation_active: bool, rail_index: usize, row_index: usize) -> bool {
    navigation_active && rail_index == row_index
}

fn step_roster_index(index: usize, count: usize, forward: bool) -> usize {
    if forward {
        index.saturating_add(1).min(count.saturating_sub(1))
    } else {
        index.saturating_sub(1)
    }
}

fn project_switcher_only(
    width: f32,
    snapshot: &AppSnapshot,
    theme: &Theme,
    switcher: AnyElement,
    provider_usage: &[crate::provider_usage::ProviderUsage],
) -> impl IntoElement {
    div()
        .w(px(width))
        .h_full()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .bg(theme.surface)
        .border_r_1()
        .border_color(theme.border)
        .child(switcher)
        .child(
            div()
                .px(px(16.))
                .py(px(12.))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Recent projects"),
        )
        .children(snapshot.recent_projects.iter().map(|project| {
            div()
                .h(px(SEAT_ROW_HEIGHT))
                .px(px(16.))
                .flex()
                .items_center()
                .child(project.clone())
        }))
        .child(provider_usage_footer(provider_usage, theme))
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
        .rounded(px(6.))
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
        .h(px(28.))
        .px(px(8.))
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
        .gap(px(8.))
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
        .h(px(28.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(CONTROL_RADIUS))
        .bg(theme.accent)
        .text_color(theme.on_accent)
        .child(label)
}

fn disconnected_banner(theme: &Theme) -> impl IntoElement {
    div()
        .h(px(28.))
        .w_full()
        .pl(px(10.))
        .pr(px(12.))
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
mod tests {
    use super::{
        PaletteFocusTarget, RosterUiState, SeatViewTab, WideFocusTarget, WideSidebarVisibility,
        consume_palette_enter_key_up, detail_focus_is_visible, detail_tab_shortcut,
        disconnected_banner_visible, focus_narrow_detail, focus_ring_visibility, focus_roster_seat,
        increase_contrast_override, is_schedule_shortcut, move_narrow_focus_for_tab,
        palette_row_child_index, project_home_activity_label, seat_accessibility_label,
        seat_name_has_id_suffix, selected_seat_position, selected_seat_unavailability,
        set_keyboard_navigation_active, sidebar_is_visible, status_mark_path,
        step_wide_focus_target, swallow_held_palette_enter, titlebar_leading_inset,
        toggle_sidebar_state, truncate_palette_query, truncate_seat_name, visible_inbox_count,
        wide_focus_target_is_visible,
    };
    use crate::fixtures::{AppScreen, AppSeat, AppSeatStatus, fixture_snapshot};
    use crate::palette::{PaletteState, app_palette_results};
    use crate::theme::{
        SEAT_ROW_HEIGHT, SIDEBAR_RAIL_WIDTH, SIDEBAR_WIDTH, TITLEBAR_CONTENT_LEADING_INSET,
        TITLEBAR_FULLSCREEN_LEADING_INSET, TITLEBAR_HEIGHT, TITLEBAR_TOP_PAD,
        TITLEBAR_WINDOWED_LEADING_INSET, appearance_override,
    };

    #[test]
    fn cmd_shift_s_schedules_only_on_a_fresh_platform_shortcut() {
        assert!(is_schedule_shortcut(true, true, "s", false));
        assert!(is_schedule_shortcut(true, true, "S", false));
        assert!(!is_schedule_shortcut(true, false, "s", false));
        assert!(!is_schedule_shortcut(false, true, "s", false));
        assert!(!is_schedule_shortcut(true, true, "x", false));
        assert!(!is_schedule_shortcut(true, true, "s", true));
    }

    #[test]
    fn started_run_selects_its_seat_after_the_roster_refresh() {
        let existing_seat = AppSeat {
            id: "existing-seat".to_owned(),
            name: "Builder".to_owned(),
            current_task: None,
            pod: None,
            status: AppSeatStatus::Idle,
            age: String::new(),
            activity_detail: String::new(),
            held: None,
        };
        let started_seat = AppSeat {
            id: "started-seat".to_owned(),
            name: "Builder 2".to_owned(),
            current_task: Some("Ship the feature".to_owned()),
            pod: None,
            status: AppSeatStatus::Running,
            age: String::new(),
            activity_detail: String::new(),
            held: None,
        };

        let first_roster = [existing_seat.clone()];
        let mut started_seat_to_select = Some("started-seat".to_owned());

        assert_eq!(
            selected_seat_position(
                &first_roster,
                &mut started_seat_to_select,
                Some("existing-seat")
            ),
            None,
            "a stale roster must not select an unrelated seat"
        );
        assert_eq!(started_seat_to_select.as_deref(), Some("started-seat"));

        let refreshed_roster = [existing_seat, started_seat];
        assert_eq!(
            selected_seat_position(
                &refreshed_roster,
                &mut started_seat_to_select,
                Some("existing-seat")
            ),
            Some(1)
        );
        assert_eq!(started_seat_to_select.as_deref(), Some("started-seat"));

        assert_eq!(
            selected_seat_position(
                &refreshed_roster,
                &mut started_seat_to_select,
                Some("existing-seat")
            ),
            Some(1)
        );

        assert_eq!(
            selected_seat_position(
                &refreshed_roster,
                &mut started_seat_to_select,
                Some("existing-seat")
            ),
            Some(1),
            "subsequent refreshes keep the newly started seat selected"
        );
    }

    #[test]
    fn project_first_sidebar_rows_keep_their_fixture_seat_indices() {
        let snapshot = fixture_snapshot(AppScreen::Populated);
        let indices = snapshot
            .seats
            .iter()
            .enumerate()
            .map(|(fixture_index, _)| fixture_index)
            .collect::<Vec<_>>();

        assert_eq!(indices.len(), snapshot.seats.len());
        assert_eq!(indices, (0..snapshot.seats.len()).collect::<Vec<_>>());
    }

    #[test]
    fn palette_pick_moves_the_roster_focus_ring_to_the_selected_seat() {
        let mut roster = RosterUiState {
            wide_focus_target: Some(WideFocusTarget::ProjectSwitcher),
            ..Default::default()
        };
        let mut rail_index = 2;

        focus_roster_seat(&mut roster, &mut rail_index, 5);

        assert_eq!(rail_index, 5);
        assert!(roster.keyboard_navigation_active);
        assert_eq!(roster.wide_focus_target, Some(WideFocusTarget::Roster));
    }

    #[test]
    fn project_header_and_roster_rows_use_their_token_heights() {
        assert!((SEAT_ROW_HEIGHT - 36.0).abs() < f32::EPSILON);
    }

    #[test]
    fn inbox_count_badge_is_hidden_until_a_nonzero_count_is_ready() {
        use crate::decisions::InboxCountState;

        assert_eq!(visible_inbox_count(InboxCountState::Loading), None);
        assert_eq!(visible_inbox_count(InboxCountState::Ready(0)), None);
        assert_eq!(visible_inbox_count(InboxCountState::Failed), None);
        assert_eq!(visible_inbox_count(InboxCountState::Ready(3)), Some(3));
    }

    #[test]
    fn project_home_activity_labels_distinguish_idle_new_and_unknown() {
        assert_eq!(
            project_home_activity_label(hull_core::LastActivity::NeverActive),
            "Not started yet"
        );
        assert_eq!(
            project_home_activity_label(hull_core::LastActivity::Unknown),
            ""
        );
        assert!(
            project_home_activity_label(hull_core::LastActivity::At(hull_core::Timestamp::now()))
                .starts_with("Idle since ")
        );
    }

    #[test]
    fn long_names_ending_in_an_index_keep_the_id_visible_when_truncated() {
        let truncated = truncate_seat_name("worker-123456789012345678901", 18);
        assert_eq!(truncated.chars().count(), 18);
        assert!(truncated.contains('…'));
        assert_eq!(truncated, "worker-12…45678901");
    }

    #[test]
    fn long_ordinary_names_are_end_ellipsized_without_splitting_unicode() {
        let truncated = truncate_seat_name("a-very-long-display-name", 12);
        assert_eq!(truncated, "a-very-long…");
        assert_eq!(truncate_seat_name("短い名前", 24), "短い名前");
    }

    #[test]
    fn longest_populated_fixture_name_remains_intact_for_cell_ellipsis() {
        let snapshot = fixture_snapshot(AppScreen::Populated);
        let seat = snapshot
            .seats
            .iter()
            .find(|seat| seat.name == "provider-smoke-20261021-a3f9")
            .expect("populated fixture should include the long provider seat");

        assert_eq!(seat.status, AppSeatStatus::Stale);
        assert_eq!(seat.name, "provider-smoke-20261021-a3f9");
        assert!(seat.name.chars().count() > 18);
    }

    #[test]
    fn seat_name_id_suffix_detection_requires_a_numeric_final_segment() {
        assert!(seat_name_has_id_suffix("worker-123"));
        assert!(seat_name_has_id_suffix("worker_123"));
        assert!(!seat_name_has_id_suffix("worker-123-build"));
        assert!(!seat_name_has_id_suffix("worker-name"));
    }

    #[test]
    fn accessibility_label_helper_preserves_full_name_and_status_details() {
        assert_eq!(
            seat_accessibility_label(
                "helper-123456",
                "Waiting",
                Some(2),
                "Last active 2026-10-23 11:20 UTC"
            ),
            "helper-123456, Waiting, 2 messages waiting, Last active 2026-10-23 11:20 UTC"
        );
        assert_eq!(
            seat_accessibility_label("worker", "Idle", None, "Never active"),
            "worker, Idle, Never active"
        );
    }

    #[test]
    fn every_seat_status_uses_its_dedicated_svg_asset() {
        assert_eq!(
            status_mark_path(AppSeatStatus::Running),
            "status/running.svg"
        );
        assert_eq!(
            status_mark_path(AppSeatStatus::Waiting),
            "status/waiting.svg"
        );
        assert_eq!(status_mark_path(AppSeatStatus::Idle), "status/idle.svg");
        assert_eq!(status_mark_path(AppSeatStatus::Unknown), "status/idle.svg");
        assert_eq!(status_mark_path(AppSeatStatus::Failed), "status/failed.svg");
        assert_eq!(status_mark_path(AppSeatStatus::Stale), "status/stale.svg");
        assert_eq!(status_mark_path(AppSeatStatus::Human), "status/you.svg");
    }

    #[test]
    fn roster_keyboard_navigation_stays_within_bounds() {
        assert_eq!(super::step_roster_index(0, 3, false), 0);
        assert_eq!(super::step_roster_index(0, 3, true), 1);
        assert_eq!(super::step_roster_index(2, 3, true), 2);
        assert_eq!(super::step_roster_index(2, 3, false), 1);
        assert_eq!(super::step_roster_index(0, 0, true), 0);
    }

    #[test]
    fn focus_ring_follows_keyboard_navigation_not_mouse_input() {
        let mut roster = RosterUiState::default();
        assert_eq!(focus_ring_visibility(&roster, false), (false, false, false));
        assert_eq!(focus_ring_visibility(&roster, true), (false, false, false));

        // Mouse down clears keyboard modality before click handlers run.
        set_keyboard_navigation_active(&mut roster, false);
        roster.wide_focus_target = Some(WideFocusTarget::Roster);
        roster.narrow_detail_focus_active = true;
        assert_eq!(focus_ring_visibility(&roster, false), (false, false, false));
        assert_eq!(focus_ring_visibility(&roster, true), (false, false, false));
        assert!(roster.narrow_detail_focus_active);

        // Arrow navigation opts into visible focus.
        let mut rail_index = 0;
        focus_roster_seat(&mut roster, &mut rail_index, 0);
        assert_eq!(focus_ring_visibility(&roster, false), (false, true, false));

        // A subsequent mouse down hides the ring until the next keyboard action.
        set_keyboard_navigation_active(&mut roster, false);
        assert_eq!(focus_ring_visibility(&roster, false), (false, false, false));
    }

    #[test]
    fn wide_focus_traversal_cycles_project_roster_detail_and_reverses() {
        assert_eq!(
            step_wide_focus_target(None, false, true, true),
            WideFocusTarget::ProjectSwitcher
        );
        assert_eq!(
            step_wide_focus_target(Some(WideFocusTarget::ProjectSwitcher), false, true, true),
            WideFocusTarget::Roster
        );
        assert_eq!(
            step_wide_focus_target(Some(WideFocusTarget::Roster), false, true, true),
            WideFocusTarget::Detail
        );
        assert_eq!(
            step_wide_focus_target(Some(WideFocusTarget::Detail), false, true, true),
            WideFocusTarget::ProjectSwitcher
        );
        assert_eq!(
            step_wide_focus_target(None, true, true, true),
            WideFocusTarget::Detail
        );
        assert_eq!(
            step_wide_focus_target(Some(WideFocusTarget::Detail), true, true, true),
            WideFocusTarget::Roster
        );
        assert_eq!(
            step_wide_focus_target(Some(WideFocusTarget::ProjectSwitcher), true, true, true),
            WideFocusTarget::Detail
        );
    }

    #[test]
    fn wide_focus_skips_an_empty_roster_and_launch_has_no_target() {
        assert_eq!(
            step_wide_focus_target(None, false, true, false),
            WideFocusTarget::ProjectSwitcher
        );
        assert_eq!(
            step_wide_focus_target(Some(WideFocusTarget::ProjectSwitcher), false, true, false),
            WideFocusTarget::Detail
        );
        assert_eq!(
            step_wide_focus_target(Some(WideFocusTarget::Detail), false, true, false),
            WideFocusTarget::ProjectSwitcher
        );
        assert_eq!(super::RosterUiState::default().wide_focus_target, None);
    }

    #[test]
    fn wide_focus_skips_hidden_project_switcher_and_roster() {
        assert_eq!(
            step_wide_focus_target(Some(WideFocusTarget::ProjectSwitcher), false, false, false),
            WideFocusTarget::Detail
        );
        assert_eq!(
            step_wide_focus_target(Some(WideFocusTarget::ProjectSwitcher), true, false, false),
            WideFocusTarget::Detail
        );
    }

    #[test]
    fn wide_focus_rings_are_hidden_after_resizing_to_narrow_mode() {
        assert!(wide_focus_target_is_visible(
            false,
            Some(WideFocusTarget::Detail),
            WideFocusTarget::Detail,
        ));
        assert!(!wide_focus_target_is_visible(
            true,
            Some(WideFocusTarget::Detail),
            WideFocusTarget::Detail,
        ));
        assert!(!detail_focus_is_visible(
            true,
            false,
            Some(WideFocusTarget::Detail),
        ));
    }

    #[test]
    fn narrow_roster_tab_focuses_detail_and_shift_tab_returns_to_roster() {
        let mut roster = RosterUiState {
            keyboard_navigation_active: true,
            ..Default::default()
        };

        assert!(move_narrow_focus_for_tab(&mut roster, false, true));

        assert!(roster.keyboard_navigation_active);
        assert!(detail_focus_is_visible(
            true,
            roster.narrow_detail_focus_active,
            roster.wide_focus_target,
        ));
        assert_eq!(
            detail_tab_shortcut(
                "1",
                true,
                true,
                detail_focus_is_visible(
                    true,
                    roster.narrow_detail_focus_active,
                    roster.wide_focus_target,
                ),
            ),
            Some(SeatViewTab::Transcript)
        );
        assert_eq!(
            detail_tab_shortcut(
                "2",
                true,
                true,
                detail_focus_is_visible(
                    true,
                    roster.narrow_detail_focus_active,
                    roster.wide_focus_target,
                ),
            ),
            Some(SeatViewTab::Terminal)
        );

        assert!(move_narrow_focus_for_tab(&mut roster, true, true));

        assert!(roster.keyboard_navigation_active);
        assert!(!detail_focus_is_visible(
            true,
            roster.narrow_detail_focus_active,
            roster.wide_focus_target,
        ));
        assert!(!move_narrow_focus_for_tab(&mut roster, false, false));
    }

    #[test]
    fn narrow_return_focus_enables_detail_shortcuts_without_revealing_stale_wide_ring() {
        let mut roster = RosterUiState::default();
        focus_narrow_detail(&mut roster);

        assert!(detail_focus_is_visible(
            true,
            roster.narrow_detail_focus_active,
            roster.wide_focus_target,
        ));
        assert_eq!(
            detail_tab_shortcut(
                "1",
                true,
                true,
                detail_focus_is_visible(
                    true,
                    roster.narrow_detail_focus_active,
                    roster.wide_focus_target,
                ),
            ),
            Some(SeatViewTab::Transcript)
        );
        assert_eq!(
            detail_tab_shortcut(
                "2",
                true,
                true,
                detail_focus_is_visible(
                    true,
                    roster.narrow_detail_focus_active,
                    roster.wide_focus_target,
                ),
            ),
            Some(SeatViewTab::Terminal)
        );
        assert!(!detail_focus_is_visible(
            true,
            false,
            roster.wide_focus_target,
        ));
    }

    #[test]
    fn detail_tab_shortcuts_require_selected_focused_seat() {
        assert_eq!(
            detail_tab_shortcut("1", true, true, true),
            Some(SeatViewTab::Transcript)
        );
        assert_eq!(
            detail_tab_shortcut("2", true, true, true),
            Some(SeatViewTab::Terminal)
        );
        assert_eq!(detail_tab_shortcut("2", false, true, true), None);
        assert_eq!(detail_tab_shortcut("2", true, false, true), None);
        assert_eq!(detail_tab_shortcut("2", true, true, false), None);
    }

    #[test]
    fn held_enter_repeat_after_palette_close_is_swallowed() {
        let mut latched = false;
        assert!(!swallow_held_palette_enter(false, true, &mut latched));
        assert!(latched);
        assert!(swallow_held_palette_enter(true, false, &mut latched));
        assert!(!swallow_held_palette_enter(false, false, &mut latched));
        assert!(!latched);
    }

    #[test]
    fn palette_enter_keyup_is_consumed_after_palette_closes() {
        let mut latched = false;
        assert!(!consume_palette_enter_key_up(true, &mut latched));

        assert!(!swallow_held_palette_enter(false, true, &mut latched));
        assert!(latched);
        assert!(!consume_palette_enter_key_up(false, &mut latched));
        assert!(latched);

        assert!(consume_palette_enter_key_up(true, &mut latched));
        assert!(!latched);
        assert!(!consume_palette_enter_key_up(true, &mut latched));
    }

    #[test]
    fn no_results_query_preview_is_capped_at_32_characters() {
        let preview = truncate_palette_query("abcdefghijklmnopqrstuvwxyz123456789", 32);
        assert_eq!(preview.chars().count(), 32);
        assert!(preview.ends_with('…'));
        assert_eq!(truncate_palette_query("short", 32), "short");
    }

    #[test]
    fn disconnected_roster_marks_every_seat_stale() {
        let snapshot = fixture_snapshot(AppScreen::Disconnected);
        assert!(!snapshot.seats.is_empty());
        assert!(
            snapshot
                .seats
                .iter()
                .all(|seat| seat.status.label() == "Stale")
        );
    }

    #[test]
    fn disconnected_banner_visibility_follows_runtime_state() {
        assert!(disconnected_banner_visible(&fixture_snapshot(
            AppScreen::Disconnected
        )));
        assert!(!disconnected_banner_visible(&fixture_snapshot(
            AppScreen::Populated
        )));
    }

    #[test]
    fn titlebar_insets_match_each_pane_and_fullscreen_state() {
        let matches = |actual: f32, expected: f32| (actual - expected).abs() < f32::EPSILON;
        assert!(matches(TITLEBAR_HEIGHT, 38.0));
        assert!(matches(TITLEBAR_TOP_PAD, 4.0));
        assert!(matches!(TITLEBAR_WINDOWED_LEADING_INSET, 88.0));
        assert!(matches!(TITLEBAR_FULLSCREEN_LEADING_INSET, 12.0));
        assert!(matches!(TITLEBAR_CONTENT_LEADING_INSET, 16.0));
        assert!(matches(titlebar_leading_inset(0.0, false), 88.0));
        assert!(matches(titlebar_leading_inset(SIDEBAR_WIDTH, false), 16.0));
        assert!(matches(
            titlebar_leading_inset(SIDEBAR_RAIL_WIDTH, false),
            40.0
        ));

        assert!(matches(titlebar_leading_inset(0.0, true), 12.0));
        assert!(matches(titlebar_leading_inset(SIDEBAR_WIDTH, true), 16.0));
        assert!(matches(
            titlebar_leading_inset(SIDEBAR_RAIL_WIDTH, true),
            16.0
        ));
    }

    #[test]
    fn palette_selected_row_scroll_index_counts_section_headers() {
        let snapshot = fixture_snapshot(AppScreen::Populated);
        let mut palette = PaletteState::new(app_palette_results(
            &snapshot,
            None,
            Some("Open New work first"),
        ));
        palette.set_query("waiting");
        let selected = palette.selected_id().expect("matching row selected");

        let child_index = palette_row_child_index(&palette, selected, false)
            .expect("selected row has a scroll child index");

        assert_eq!(child_index, 1);
        assert!(
            palette
                .results()
                .iter()
                .any(|result| result.id == *selected)
        );
    }

    #[test]
    fn no_match_scroll_index_skips_the_unrendered_section_header() {
        let snapshot = fixture_snapshot(AppScreen::Populated);
        let mut palette = PaletteState::new(app_palette_results(
            &snapshot,
            None,
            Some("Open New work first"),
        ));
        palette.set_query("no-such-command");
        let selected = palette.selected_id().expect("clear-search row selected");

        assert_eq!(palette_row_child_index(&palette, selected, true), Some(1));
    }

    #[test]
    fn app_local_appearance_override_is_explicit_and_falls_back() {
        assert_eq!(
            appearance_override(Some("dark"), gpui::WindowAppearance::Light),
            gpui::WindowAppearance::Dark
        );
        assert_eq!(
            appearance_override(Some("light"), gpui::WindowAppearance::Dark),
            gpui::WindowAppearance::Light
        );
        assert_eq!(
            appearance_override(Some("automatic"), gpui::WindowAppearance::Dark),
            gpui::WindowAppearance::Dark
        );
    }

    #[test]
    fn app_local_increase_contrast_override_is_explicit_and_falls_back() {
        assert!(increase_contrast_override(Some("1"), false));
        assert!(!increase_contrast_override(Some("0"), true));
        assert!(increase_contrast_override(Some("invalid"), true));
        assert!(!increase_contrast_override(None, false));
    }

    #[test]
    fn toggling_sidebar_from_palette_targets_the_new_visible_surface() {
        let mut roster = RosterUiState::default();
        assert_eq!(
            toggle_sidebar_state(&mut roster, true, true),
            PaletteFocusTarget::SidebarOverlay
        );
        assert!(roster.sidebar_overlay);
        assert!(roster.keyboard_navigation_active);
        assert_eq!(roster.wide_focus_target, Some(WideFocusTarget::Roster));

        assert_eq!(
            toggle_sidebar_state(&mut roster, true, true),
            PaletteFocusTarget::Shell
        );
        assert!(!roster.sidebar_overlay);
        assert!(roster.keyboard_navigation_active);
        assert_eq!(roster.wide_focus_target, Some(WideFocusTarget::Roster));
    }

    #[test]
    fn wide_sidebar_toggle_hides_and_restores_the_sidebar_without_an_overlay() {
        let mut roster = RosterUiState::default();

        assert!(sidebar_is_visible(
            false,
            false,
            roster.wide_sidebar_visibility
        ));
        assert_eq!(
            toggle_sidebar_state(&mut roster, true, false),
            PaletteFocusTarget::Shell
        );
        assert_eq!(
            roster.wide_sidebar_visibility,
            WideSidebarVisibility::Hidden
        );
        assert!(!roster.sidebar_overlay);
        assert!(!sidebar_is_visible(
            false,
            roster.sidebar_overlay,
            roster.wide_sidebar_visibility
        ));
        assert_eq!(roster.wide_focus_target, Some(WideFocusTarget::Detail));

        assert_eq!(
            toggle_sidebar_state(&mut roster, true, false),
            PaletteFocusTarget::Shell
        );
        assert_eq!(
            roster.wide_sidebar_visibility,
            WideSidebarVisibility::Visible
        );
        assert!(!roster.sidebar_overlay);
        assert!(sidebar_is_visible(
            false,
            roster.sidebar_overlay,
            roster.wide_sidebar_visibility
        ));
        assert_eq!(roster.wide_focus_target, Some(WideFocusTarget::Roster));
    }

    #[test]
    fn narrow_sidebar_toggle_remains_an_overlay() {
        assert!(!sidebar_is_visible(
            true,
            true,
            WideSidebarVisibility::Visible
        ));
        assert!(sidebar_is_visible(
            true,
            false,
            WideSidebarVisibility::Hidden
        ));
    }

    #[test]
    fn mouse_wide_sidebar_toggle_updates_target_without_showing_focus_ring() {
        let mut roster = RosterUiState::default();

        toggle_sidebar_state(&mut roster, false, false);

        assert_eq!(
            roster.wide_sidebar_visibility,
            WideSidebarVisibility::Hidden
        );
        assert!(!roster.keyboard_navigation_active);
        assert_eq!(roster.wide_focus_target, Some(WideFocusTarget::Detail));
        assert_eq!(focus_ring_visibility(&roster, false), (false, false, false));
    }

    #[test]
    fn stale_seat_remains_openable_but_removed_seat_is_unavailable() {
        let populated = fixture_snapshot(AppScreen::Populated);
        let seat_id = populated.seats[0].id.as_str();
        assert_eq!(selected_seat_unavailability(&populated, seat_id), None);
        assert_eq!(
            selected_seat_unavailability(&populated, "removed-seat"),
            Some("Seat was removed")
        );

        let disconnected = fixture_snapshot(AppScreen::Disconnected);
        let stale_seat_id = disconnected.seats[0].id.as_str();
        assert_eq!(
            selected_seat_unavailability(&disconnected, stale_seat_id),
            None
        );
    }
}
