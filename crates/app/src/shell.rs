use gpui::{
    AnyElement, Context, Entity, FocusHandle, FontWeight, InteractiveElement, Keystroke,
    PathPromptOptions, Render, ScrollHandle, Subscription, Task, WeakFocusHandle, Window,
    WindowAppearance, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::kbd::Kbd;
use gpui_component::{Disableable, Icon, IconName, Sizable, h_flex, tooltip::Tooltip};
use hull_core::SeatView;
use std::sync::Arc;
use std::time::Duration;

use objc2_app_kit::NSWorkspace;

use hull_core::{CommandId, Message, ProjectId};

use crate::{
    launch::AppLaunch,
    palette::CommandPalette,
    theme::{
        BODY_SIZE, CONTROL_HEIGHT, CONTROL_HEIGHT_SM, CONTROL_RADIUS, DIALOG_WIDTH, ICON_SIZE,
        LABEL_SIZE, META_SIZE, PROJECT_HOME_MAX_WIDTH, PROJECT_HOME_ROW_HEIGHT,
        PROJECT_HOME_SECTION_GAP, SIDEBAR_RAIL_WIDTH, SIDEBAR_WIDTH, SURFACE_RADIUS, TITLE_SIZE,
        TITLEBAR_CONTENT_LEADING_INSET, TITLEBAR_FULLSCREEN_LEADING_INSET, TITLEBAR_HEIGHT,
        TITLEBAR_TOP_PAD, TITLEBAR_WINDOWED_LEADING_INSET, spacing,
    },
    view_model::{AppSeatStatus, SeatRoster},
};

use crate::keymap::{self, ActionId, KeymapState};
use crate::project_home::{
    ProjectCostSummary, ProjectHomeModel, ProjectHomeRow, ProjectHomeSection,
};

mod away_events;
mod chrome;
#[cfg(test)]
mod chrome_tests;
mod helpers;
mod key_handling;
mod palette_events;
mod render;
mod seat_selection;
mod sidebar_events;
#[cfg(test)]
mod startup_tests;
mod widgets;
use crate::sidebar::Sidebar;
use helpers::{
    DetailLayout, ShellLayout, WideFocusTarget, consume_palette_enter_key_up, focus_narrow_detail,
    focus_roster_seat, move_narrow_focus_for_tab, project_creation_from_root,
    roster_handles_vertical_navigation, schedule_composer_on_next_frame, selected_seat_position,
    set_keyboard_navigation_active, sidebar_is_visible, step_roster_index, step_wide_focus_target,
    toggle_sidebar_state, watch_contrast_preference,
};
mod destination_navigation;
mod destination_persistence;
mod project_acceptance;
mod project_active_work_rendering;
mod project_completed_work_rendering;
mod project_events;
mod project_home_rendering;
mod project_lead_recovery;
mod project_management;
mod project_root_recovery;
mod project_scope_slices;
mod run_changes;
use crate::new_work::NewWorkComposer;
use crate::routines_view::RoutinesView;
use crate::runtime_data::{
    PortableProjectFolderOutcome, ProjectLoadError, ProjectLoadOutcome, ProjectSelection,
    ProjectSelectionEpoch, RuntimeHost, RuntimeProjectData, StartedRun, valid_project_event_page,
};
use crate::seat_view::{SeatView as SeatViewEntity, SeatViewTarget};
use crate::user_model_view::UserModelView;
pub(in crate::shell) use destination_navigation::AppDestination;
use destination_navigation::initial_destination;

#[derive(Clone)]
struct RuntimeHostGlobal(Arc<RuntimeHost>);

impl gpui::Global for RuntimeHostGlobal {}

#[derive(Clone)]
struct PortableImportNotice {
    message: String,
    choose_folder: bool,
}

struct PendingRunStream {
    run: StartedRun,
    authored_message: Option<Message>,
}

struct SettingsReturnState {
    destination: AppDestination,
    selected_index: Option<usize>,
    seat_view_target: Option<SeatViewTarget>,
    reopen_new_work: bool,
    focus: Option<WeakFocusHandle>,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "The shell tracks independent state for concurrently active surfaces and loads."
)]
pub struct AppShell {
    inbox: Option<gpui::Entity<crate::decisions_view::DecisionsView>>,
    inbox_subscription: Option<Subscription>,
    routines_view: Option<gpui::Entity<RoutinesView>>,
    routines_subscription: Option<gpui::Subscription>,
    hull_conversation: Option<gpui::Entity<SeatViewEntity>>,
    hull_conversation_subscription: Option<Subscription>,
    hull_conversation_unread: bool,
    user_model_view: Option<gpui::Entity<UserModelView>>,
    settings_view: Option<gpui::Entity<crate::settings_view::SettingsView>>,
    settings_subscription: Option<gpui::Subscription>,
    pub(crate) new_work: Option<gpui::Entity<NewWorkComposer>>,
    new_work_subscription: Option<Subscription>,
    new_work_notice: Option<String>,
    lead_notice_task: Option<(String, Task<()>)>,
    pending_lead_chat: Option<(ProjectId, AppDestination)>,
    destination: AppDestination,
    destination_generation: u64,
    settings_return: Option<SettingsReturnState>,
    window_title_is_settings: bool,
    snapshot: SeatRoster,
    capture_mode: bool,
    away: Entity<crate::away::AwayView>,
    sidebar: Entity<Sidebar>,
    sidebar_width: f32,
    sidebar_toggle_focus: FocusHandle,
    sidebar_region_focus: FocusHandle,
    sidebar_switcher_focus: FocusHandle,
    away_return_destination: Option<AppDestination>,
    away_return_focus: Option<FocusHandle>,
    runtime_data_dir: Option<std::path::PathBuf>,
    destination_restore_task: Option<Task<()>>,
    destination_read: Option<destination_persistence::DestinationRead>,
    destination_restore_finished: bool,
    destination_restore_overridden: bool,
    destination_writer:
        Option<tokio::sync::watch::Sender<Option<destination_persistence::SavedDestination>>>,
    shell_path: Option<std::path::PathBuf>,
    inherited_shell_environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    startup_cancellation: tokio_util::sync::CancellationToken,
    runtime_host: Option<Arc<RuntimeHost>>,
    runtime_startup_error: Option<String>,
    runtime_startup_details_expanded: bool,
    runtime_data: Option<RuntimeProjectData>,
    project_picker_task: Option<Task<()>>,
    inbox_count: crate::decisions::InboxCountState,
    inbox_count_task: Option<Task<()>>,
    inbox_count_epoch: u64,
    project_command_task: Option<Task<()>>,
    rename_project: Option<ProjectId>,
    rename_input: Entity<InputState>,
    _rename_subscription: Subscription,
    project_notice: Option<String>,
    portable_import_notice: Option<PortableImportNotice>,
    pending_run_stream: Option<PendingRunStream>,
    started_seat_to_select: Option<hull_core::SeatId>,
    seat_view: Option<gpui::Entity<SeatViewEntity>>,
    seat_view_target: Option<SeatViewTarget>,
    runtime_bootstrap_task: Option<Task<()>>,
    selection_epochs: ProjectSelectionEpoch,
    load_in_flight: bool,
    load_pending: bool,
    project_load_task: Option<Task<()>>,
    project_home: Option<ProjectHomeModel>,
    project_home_task: Option<Task<()>>,
    completed_work_task: Option<Task<()>>,
    completed_work_refresh_pending: bool,
    mission_usage_task: Option<Task<()>>,
    mission_usage_refresh: crate::project_home::MissionUsageRefresh,
    project_root_recovery_task: Option<Task<()>>,
    project_event_task: Option<Task<()>>,
    run_change_task: Option<Task<()>>,
    project_event_generation: u64,
    project_event_progress: project_events::ProjectEventProgress,
    capacity_wait_task: Option<Task<()>>,
    _appearance_subscription: Subscription,
    _window_bounds_subscription: Subscription,
    _contrast_task: Task<()>,
    ui: ShellUiState,
    pub(crate) focus_handle: FocusHandle,
    window_handle: gpui::AnyWindowHandle,
    main_content_focus: FocusHandle,
    no_project_open_folder_focus: FocusHandle,
    no_project_open_folder_focus_pending: bool,
    project_home_title_focus: FocusHandle,
    project_completed_work_focus: FocusHandle,
    overlay_focus_handle: FocusHandle,
    new_work_return_focus: Option<WeakFocusHandle>,
    rail_index: usize,
    selected_index: Option<usize>,
    palette: Option<Entity<CommandPalette>>,
    palette_return_focus: Option<FocusHandle>,
}

#[derive(Default)]
struct ShellUiState {
    increase_contrast: bool,
    appearance_override: Option<WindowAppearance>,
    roster: RosterUiState,
    palette_enter_key_up_pending: bool,
    loading_scroll_handle: ScrollHandle,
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

impl Drop for AppShell {
    fn drop(&mut self) {
        self.startup_cancellation.cancel();
    }
}

impl AppShell {
    fn use_global_runtime_host(
        &self,
        cx: &mut Context<Self>,
    ) -> Result<Option<Arc<RuntimeHost>>, String> {
        let Some(global) = cx.try_global::<RuntimeHostGlobal>() else {
            return Ok(None);
        };
        let root = self
            .runtime_data_dir
            .clone()
            .map_or_else(RuntimeHost::app_data_dir, Ok)?;
        if !global.0.uses_data_dir(&root) {
            return Err("Hull is already using a different data folder.".to_owned());
        }
        Ok(Some(global.0.clone()))
    }

    fn attach_runtime_host(&mut self, host: Arc<RuntimeHost>, cx: &mut Context<Self>) {
        if self.runtime_startup_error.is_some() && !self.destination_restore_overridden {
            self.set_destination(AppDestination::HullConversation, cx);
            self.destination_restore_overridden = false;
        }
        self.runtime_startup_error = None;
        self.runtime_startup_details_expanded = false;
        self.runtime_data = host.selected_project_data();
        let provider_data = host.data();
        if let Some(root) = provider_data.data_dir().map(std::path::Path::to_owned) {
            self.start_destination_storage(root, cx);
        }
        self.start_destination_restore(provider_data.clone(), cx);
        if let Some(backup) = host.data_reset() {
            let notice = format!("Previous Hull data is preserved in the data folder as {backup}.");
            self.new_work_notice = Some(notice);
        }
        self.runtime_host = Some(host);
        self.start_run_change_consumer(provider_data.clone(), cx);
        if let Some(view) = &self.settings_view {
            view.update(cx, |view, cx| {
                view.set_runtime_state(Some(provider_data), false, cx)
            });
        }
        let briefing_open = self.destination == AppDestination::AwayBriefing;
        if let Some(data) = self.host_runtime_data() {
            self.away
                .update(cx, |away, cx| away.connect(data, briefing_open, cx));
        }
        if self.runtime_data.is_none() {
            self.snapshot = SeatRoster {
                availability: crate::view_model::RosterAvailability::Available,
                project_name: None,
                seats: Vec::new(),
            };
            self.no_project_open_folder_focus_pending = true;
        }
        self.request_project_list(cx);
        self.request_project_entry_load(cx);
    }

    fn install_global_runtime_host(
        host: Arc<RuntimeHost>,
        cx: &mut Context<Self>,
    ) -> Result<Arc<RuntimeHost>, String> {
        match cx.try_global::<RuntimeHostGlobal>() {
            Some(global) if global.0.shares_data_dir_with(&host) => Ok(global.0.clone()),
            Some(_) => {
                Err("Runtime is already initialized with a different data directory".to_owned())
            }
            None => {
                cx.set_global(RuntimeHostGlobal(host.clone()));
                Ok(host)
            }
        }
    }

    pub(crate) fn restore_focus_after_new_work(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(focus) = self
            .new_work_return_focus
            .take()
            .and_then(|focus| focus.upgrade())
        {
            focus.focus(window, cx);
        } else {
            self.focus_handle.focus(window, cx);
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Initializes the shell's owned views, focus handles, and runtime state as one setup sequence."
    )]
    pub fn new(window: &mut Window, cx: &mut Context<Self>, launch: AppLaunch) -> Self {
        if cx.try_global::<KeymapState>().is_none() {
            cx.set_global(KeymapState::load(launch.data_dir.as_deref()));
        }
        #[cfg(test)]
        let snapshot = launch
            .fixture
            .clone()
            .unwrap_or_else(|| SeatRoster::loading("Hull".to_owned()));
        #[cfg(not(test))]
        let snapshot = SeatRoster::loading("Hull".to_owned());
        #[cfg(test)]
        let capture_mode = launch.fixture.is_some();
        #[cfg(not(test))]
        let capture_mode = false;
        let project_items = Vec::new();
        let destination = initial_destination(&launch);
        let appearance_subscription =
            cx.observe_window_appearance(window, |shell, _window, cx| shell.apply_theme(cx));
        let window_bounds_subscription = cx.observe_window_bounds(window, |shell, window, cx| {
            shell.close_sidebar_overlay_after_resize(window, cx);
        });
        if !capture_mode {
            let shell = cx.entity().downgrade();
            let window_handle = window.window_handle();
            cx.on_system_notification_response(move |response, cx| {
                let Some((project, decision)) =
                    project_events::parse_decision_notification_tag(&response.tag)
                else {
                    return;
                };
                // The view or window may already be closed.
                window_handle
                    .update(cx, |_, window, cx| {
                        window.activate_window();
                        // The view or window may already be closed.
                        shell
                            .update(cx, |shell, cx| {
                                shell.open_notified_decision(project, decision, window, cx);
                            })
                            .ok();
                    })
                    .ok();
            });
        }
        let increase_contrast = current_increase_contrast(cx);
        let contrast_task = watch_contrast_preference(cx);
        let focus_handle = cx.focus_handle();
        let window_handle = window.window_handle();
        let main_content_focus = cx.focus_handle();
        let sidebar_toggle_focus = cx.focus_handle().tab_stop(true);
        let sidebar_region_focus = cx.focus_handle();
        let sidebar_switcher_focus = cx.focus_handle();
        let no_project_open_folder_focus = cx.focus_handle().tab_stop(true);
        let no_project_open_folder_focus_pending = snapshot.project_name.is_none();
        let project_home_title_focus = cx.focus_handle().tab_stop(true);
        let project_completed_work_focus = cx.focus_handle().tab_stop(true);
        let overlay_focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let rename_input = cx.new(|cx| InputState::new(window, cx).placeholder("Project name"));
        let rename_subscription = cx.subscribe(&rename_input, |_shell, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                let _ = input.read(cx).value();
                cx.notify();
            }
        });
        let sidebar = cx.new(|_| Sidebar::new(project_items));
        cx.subscribe_in(&sidebar, window, Self::on_sidebar_event)
            .detach();
        cx.observe(&sidebar, |_, _, cx| cx.notify()).detach();
        let away = cx.new(|_| crate::away::AwayView::default());
        cx.subscribe_in(&away, window, Self::on_away_event).detach();
        cx.observe(&away, |_, _, cx| cx.notify()).detach();
        let mut shell = Self {
            inbox: None,
            inbox_subscription: None,
            routines_view: None,
            routines_subscription: None,
            hull_conversation: None,
            hull_conversation_subscription: None,
            hull_conversation_unread: false,
            user_model_view: None,
            settings_view: None,
            settings_subscription: None,
            new_work: None,
            new_work_subscription: None,
            new_work_notice: None,
            lead_notice_task: None,
            pending_lead_chat: None,
            destination,
            destination_generation: 0,
            settings_return: None,
            window_title_is_settings: false,
            snapshot,
            capture_mode,
            away,
            away_return_destination: None,
            away_return_focus: None,
            runtime_data_dir: launch.data_dir,
            destination_restore_task: None,
            destination_read: None,
            destination_restore_finished: false,
            destination_restore_overridden: false,
            destination_writer: None,
            shell_path: launch.shell_path,
            inherited_shell_environment: launch.inherited_shell_environment,
            startup_cancellation: tokio_util::sync::CancellationToken::new(),
            runtime_host: None,
            runtime_startup_error: None,
            runtime_startup_details_expanded: false,
            runtime_data: None,
            sidebar,
            sidebar_width: SIDEBAR_WIDTH,
            sidebar_toggle_focus,
            sidebar_region_focus,
            sidebar_switcher_focus,
            project_picker_task: None,
            inbox_count: crate::decisions::InboxCountState::Loading,
            inbox_count_task: None,
            inbox_count_epoch: 0,
            project_command_task: None,
            rename_project: None,
            rename_input,
            _rename_subscription: rename_subscription,
            project_notice: None,
            portable_import_notice: None,
            pending_run_stream: None,
            started_seat_to_select: None,
            seat_view: None,
            seat_view_target: None,
            runtime_bootstrap_task: None,
            selection_epochs: ProjectSelectionEpoch::default(),
            load_in_flight: false,
            load_pending: false,
            project_load_task: None,
            project_home: None,
            project_home_task: None,
            completed_work_task: None,
            completed_work_refresh_pending: false,
            mission_usage_task: None,
            mission_usage_refresh: crate::project_home::MissionUsageRefresh::default(),
            project_root_recovery_task: None,
            project_event_task: None,
            run_change_task: None,
            project_event_generation: 0,
            project_event_progress: project_events::ProjectEventProgress::default(),
            capacity_wait_task: None,
            _appearance_subscription: appearance_subscription,
            _window_bounds_subscription: window_bounds_subscription,
            _contrast_task: contrast_task,
            ui: ShellUiState {
                increase_contrast,
                ..Default::default()
            },
            focus_handle,
            window_handle,
            main_content_focus,
            no_project_open_folder_focus,
            no_project_open_folder_focus_pending,
            project_home_title_focus,
            project_completed_work_focus,
            overlay_focus_handle,
            new_work_return_focus: None,
            rail_index: 0,
            selected_index: None,
            palette: None,
            palette_return_focus: None,
        };
        #[cfg(feature = "offscreen-capture")]
        if cx
            .try_global::<crate::offscreen_capture::CaptureScenario>()
            .is_some_and(|scenario| scenario.project_open_busy)
        {
            shell.portable_import_notice = Some(PortableImportNotice {
                message: "A project change is still in progress. Try opening this folder again when it finishes.".to_owned(),
                choose_folder: false,
            });
        }
        #[cfg(feature = "offscreen-capture")]
        if cx
            .try_global::<crate::offscreen_capture::CaptureScenario>()
            .is_some_and(|scenario| scenario.away.is_some())
        {
            shell.destination = AppDestination::AwayBriefing;
            shell.away_return_destination = Some(AppDestination::ProjectHome);
        }
        if !shell.capture_mode {
            shell.start_runtime_host(cx);
        }
        cx.observe_in(&cx.entity(), window, |shell, _, window, cx| {
            // Runs after every shell state change and before render, so `render` only reads.
            let settings_title = shell.destination == AppDestination::Settings;
            if shell.window_title_is_settings != settings_title {
                window.set_window_title(if settings_title { "Settings" } else { "Hull" });
                shell.window_title_is_settings = settings_title;
            }
            shell.sync_sidebar(cx);
            shell.ensure_hull_view(window, cx);
            shell.persist_current_destination();
            let away = shell.away.read(cx).is_away();
            if let Some(chat) = &shell.hull_conversation {
                chat.update(cx, |chat, cx| chat.set_away(away, cx));
            }
            if shell.destination == AppDestination::AwayBriefing {
                let projects = shell.sidebar.read(cx).projects().to_vec();
                shell
                    .away
                    .update(cx, |away, _| away.set_projects(&projects));
            }
        })
        .detach();
        shell.sync_sidebar(cx);
        shell
    }

    fn start_runtime_host(&mut self, cx: &mut Context<Self>) {
        if self.capture_mode || self.runtime_bootstrap_task.is_some() || self.runtime_host.is_some()
        {
            return;
        }
        self.runtime_startup_details_expanded = false;
        match self.use_global_runtime_host(cx) {
            Ok(Some(host)) => {
                self.attach_runtime_host(host, cx);
                return;
            }
            Ok(None) => {}
            Err(error) => {
                self.runtime_startup_error = Some(error);
                self.runtime_startup_details_expanded = false;
                return;
            }
        }
        if let Some(view) = &self.settings_view {
            view.update(cx, |view, cx| view.set_runtime_state(None, true, cx));
        }
        let data_dir = self.runtime_data_dir.clone();
        let shell_path = self.shell_path.clone();
        let inherited_environment = self.inherited_shell_environment.clone();
        let cancellation = self.startup_cancellation.clone();
        let bootstrap = cx.background_spawn(async move {
            let root = data_dir.map_or_else(RuntimeHost::app_data_dir, Ok)?;
            let shell_path = shell_path
                .ok_or_else(|| "Hull could not determine your login shell.".to_owned())?;
            RuntimeHost::start_at(root, shell_path, inherited_environment, cancellation)
                .map(Arc::new)
        });
        self.runtime_bootstrap_task = Some(cx.spawn(async move |this, cx| {
            let result = bootstrap.await;
            // The view or window may already be closed.
            this.update(cx, |shell, cx| {
                shell.runtime_bootstrap_task = None;
                match result {
                    Ok(host) => {
                        let host = match Self::install_global_runtime_host(host, cx) {
                            Ok(host) => host,
                            Err(error) => {
                                shell.runtime_startup_error = Some(error);
                                shell.runtime_startup_details_expanded = false;
                                return;
                            }
                        };
                        shell.attach_runtime_host(host, cx);
                    }
                    Err(error) => {
                        shell.runtime_startup_error = Some(error);
                        shell.runtime_startup_details_expanded = false;
                        if let Some(view) = &shell.settings_view {
                            view.update(cx, |view, cx| view.set_runtime_state(None, false, cx));
                        }
                        shell.snapshot = SeatRoster::load_error("Hull".to_owned());
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
        cx.notify();
    }

    pub(crate) fn retry_runtime_host(&mut self, cx: &mut Context<Self>) {
        if self.runtime_bootstrap_task.is_some() || self.runtime_host.is_some() {
            return;
        }
        self.start_runtime_host(cx);
    }

    fn toggle_sidebar_from_control(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let narrow = window.bounds().size.width < px(960.);
        let hiding = if narrow {
            self.ui.roster.sidebar_overlay
        } else {
            self.ui.roster.wide_sidebar_visibility == WideSidebarVisibility::Visible
        };
        if hiding {
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.set_switcher_open(false, cx));
        }
        toggle_sidebar_state(&mut self.ui.roster, narrow);
        self.sidebar_toggle_focus.focus(window, cx);
        cx.notify();
    }

    fn toggle_sidebar_with_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let narrow = window.bounds().size.width < px(960.);
        let hiding = if narrow {
            self.ui.roster.sidebar_overlay
        } else {
            self.ui.roster.wide_sidebar_visibility == WideSidebarVisibility::Visible
        };
        let sidebar_has_focus = if narrow {
            self.overlay_focus_handle.contains_focused(window, cx)
        } else {
            self.sidebar_region_focus.contains_focused(window, cx)
        };
        let switcher_has_focus =
            !narrow && self.sidebar_switcher_focus.contains_focused(window, cx);
        if hiding && sidebar_has_focus {
            self.ui.roster.wide_focus_target = Some(WideFocusTarget::Roster);
            set_keyboard_navigation_active(&mut self.ui.roster, true);
            self.overlay_focus_handle.focus(window, cx);
        }
        if hiding {
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.set_switcher_open(false, cx));
        }
        toggle_sidebar_state(&mut self.ui.roster, narrow);
        if switcher_has_focus {
            self.sidebar_switcher_focus.focus(window, cx);
        }
        cx.notify();
    }

    fn toggle_sidebar_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_is_open(cx) {
            self.close_palette(window, cx);
        }
        self.toggle_sidebar_with_focus(window, cx);
    }

    fn select_next_seat_needing_you(
        &mut self,
        keyboard_navigation: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.snapshot.seats.len();
        if let Some(offset) = (1..=count).find(|offset| {
            let index = (self.rail_index + *offset) % count;
            matches!(
                crate::view_model::app_seat_status_for_view(&self.snapshot.seats[index]),
                crate::view_model::AppSeatStatus::Waiting
                    | crate::view_model::AppSeatStatus::Failed
            )
        }) {
            let index = (self.rail_index + offset) % count;
            self.rail_index = index;
            self.selected_index = Some(index);
            self.started_seat_to_select = None;
            self.sync_seat_view(window, cx);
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
}

fn selected_seat_unavailability(
    snapshot: &SeatRoster,
    seat_id: hull_core::SeatId,
) -> Option<&'static str> {
    (!snapshot.seats.iter().any(|seat| seat.seat == seat_id)).then_some("Seat was removed")
}

#[cfg(target_os = "macos")]
fn system_increase_contrast_enabled() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast()
}

#[cfg(not(target_os = "macos"))]
fn system_increase_contrast_enabled() -> bool {
    false
}

pub(crate) fn current_increase_contrast(cx: &gpui::App) -> bool {
    cx.try_global::<crate::theme::AppearanceOverrides>()
        .and_then(|overrides| overrides.increase_contrast)
        .unwrap_or_else(system_increase_contrast_enabled)
}

impl AppShell {
    fn initialize_new_work(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_work.is_some() {
            return;
        }
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let composer = cx.new(|cx| NewWorkComposer::new(data, window, cx));
        cx.subscribe_in(
            &composer,
            window,
            |shell, _, _: &crate::new_work::NewWorkClosed, window, cx| {
                shell.restore_focus_after_new_work(window, cx);
            },
        )
        .detach();
        self.new_work_subscription = Some(cx.observe_in(
            &composer,
            window,
            |shell, composer, window, cx| {
                let started = composer.update(cx, |composer, _| composer.take_started_work());
                let queued_routine =
                    composer.update(cx, |composer, _| composer.take_queued_routine());
                let routine_notice =
                    composer.update(cx, |composer, _| composer.take_routine_notice());
                if let Some(notice) = routine_notice {
                    shell.new_work_notice = Some(notice.clone());
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(6)).await;
                        this.update(cx, |shell, cx| {
                            if shell.new_work_notice.as_deref() == Some(notice.as_str()) {
                                shell.new_work_notice = None;
                                cx.notify();
                            }
                        })
                        .ok();
                    })
                    .detach();
                    cx.notify();
                } else if let Some(started) = started {
                    let Some(project) = started.run.project else {
                        shell.new_work_notice = Some("The work started without a project.".into());
                        cx.notify();
                        return;
                    };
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
                            shell.request_project_entry_load(cx);
                        }
                    }
                    shell.set_destination(AppDestination::Seats, cx);
                    shell.pending_run_stream = Some(PendingRunStream {
                        run: started.run,
                        authored_message: started.authored_message,
                    });
                    shell.started_seat_to_select = Some(owner);
                    shell.selected_index = shell
                        .snapshot
                        .seats
                        .iter()
                        .position(|seat| seat.seat == owner);
                    shell.sync_seat_view(window, cx);
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(4)).await;
                        this.update(cx, |shell, cx| {
                            if shell.new_work_notice.as_deref() == Some(notice.as_str()) {
                                shell.new_work_notice = None;
                                cx.notify();
                            }
                        })
                        .ok();
                    })
                    .detach();
                    cx.notify();
                } else if let Some(queued) = queued_routine {
                    shell.new_work_notice = Some(format!(
                        "Routine request is waiting for the lead in {}.",
                        queued.project_name
                    ));
                    shell.navigate_to_queued_seat(queued, window, cx);
                }
            },
        ));
        self.new_work = Some(composer);
    }

    fn navigate_to_queued_seat(
        &mut self,
        queued: crate::new_work::QueuedRoutineIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let crate::new_work::QueuedRoutineIntent {
            project,
            project_name,
            owner,
        } = queued;
        if self
            .runtime_data
            .as_ref()
            .is_none_or(|data| data.project() != project)
        {
            self.reset_project_event_consumer();
            if let Some(host) = self.runtime_host.as_ref() {
                self.runtime_data = Some(host.data().for_project(project, project_name));
                self.request_project_entry_load(cx);
            }
        }
        self.set_destination(AppDestination::Seats, cx);
        self.pending_run_stream = None;
        self.started_seat_to_select = Some(owner);
        self.selected_index = self
            .snapshot
            .seats
            .iter()
            .position(|seat| seat.seat == owner);
        self.sync_seat_view(window, cx);
        cx.notify();
    }

    fn open_new_work(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_new_work_focus(window, cx);
        self.initialize_new_work(window, cx);
        if let (Some(data), Some(composer)) = (&self.runtime_data, &self.new_work) {
            let project = data.project();
            let project_name = data.project_name().to_owned();
            composer.update(cx, |composer, cx| {
                composer.open_for_project(project, project_name, window, cx);
            });
        } else {
            self.new_work_notice =
                Some("Open a project or reconnect to Hull to start work".to_owned());
            cx.notify();
        }
    }

    fn remember_new_work_focus(&mut self, window: &Window, cx: &Context<Self>) {
        let composer_is_open = self
            .new_work
            .as_ref()
            .is_some_and(|composer| composer.read(cx).is_open());
        if !composer_is_open {
            self.new_work_return_focus = window.focused(cx).map(|focus| focus.downgrade());
        }
    }
}
