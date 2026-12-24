use crate::updater::{Updater, UpdaterEvent, UpdaterGlobal, display_version};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, FontWeight, InteractiveElement, Keystroke,
    PathPromptOptions, Render, ScrollHandle, Subscription, Task, WeakFocusHandle, Window, div,
    prelude::*, px,
};
use gpui_component::button::Button;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::kbd::Kbd;
use gpui_component::{Disableable, Icon, IconName, h_flex, tooltip::Tooltip};
use hull_core::SeatView;
use std::{rc::Rc, sync::Arc};

use objc2_app_kit::NSWorkspace;

use hull_core::{CommandId, ProjectId};

use crate::sidebar::{SIDEBAR_RAIL_WIDTH, SIDEBAR_WIDTH};
use crate::{
    launch::AppLaunch,
    palette::CommandPalette,
    theme::{
        BODY_SIZE, CONTROL_HEIGHT_SM, CONTROL_RADIUS, META_SIZE, SURFACE_RADIUS, TITLE_SIZE,
        spacing,
    },
    view_model::{AppSeatStatus, SeatRoster},
};

use crate::keymap::{self, ActionId, KeymapState};
use crate::project_home::{ProjectHomeModel, ProjectHomeRow, ProjectHomeSection};

const PROJECT_RENAME_SAVE_ERROR: &str = "Couldn’t rename project.";

mod away_events;
mod chrome;
#[cfg(test)]
pub(crate) mod chrome_tests;
mod helpers;
mod key_handling;
mod palette_events;
mod render;
mod seat_selection;
use seat_selection::HandoffReturn;
mod sidebar_events;
mod startup_error;
mod stop_team;
mod unread;
mod zoom;
pub(crate) use stop_team::STOP_TEAM_TOOLTIP;
#[cfg(test)]
mod startup_tests;
mod widgets;
use crate::sidebar::Sidebar;
use helpers::{
    DetailLayout, ShellLayout, WideFocusTarget, consume_palette_enter_key_up, focus_narrow_detail,
    focus_roster_seat, move_narrow_focus_for_tab, roster_handles_vertical_navigation,
    selected_seat_position, set_keyboard_navigation_active, sidebar_is_visible, step_roster_index,
    step_wide_focus_target, toggle_sidebar_state, watch_contrast_preference,
};
pub(crate) use widgets::{OpenFolder, empty_state, open_folder_bindings, overlay_bindings};
mod completed_results;
mod destination_navigation;
mod destination_persistence;
mod project_active_work_rendering;
mod project_completed_work_rendering;
mod project_events;
mod project_home_metadata;
mod project_home_rendering;
mod project_home_view;
mod project_instructions;
mod project_management;
mod project_rename;
mod project_root_recovery;
mod project_scope_slices;
mod project_secrets;
mod run_changes;
use crate::routines_view::RoutinesView;
use crate::runtime_data::{
    PortableProjectFolderOutcome, ProjectLoadError, ProjectLoadOutcome, ProjectSelection,
    ProjectSelectionEpoch, RuntimeHost, RuntimeProjectData,
};
use crate::seat_view::{SeatView as SeatViewEntity, SeatViewTarget};
pub(in crate::shell) use destination_navigation::AppDestination;

pub(crate) const TITLEBAR_HEIGHT: f32 = 38.0;
const TITLEBAR_SWITCHER_WIDTH: f32 = crate::sidebar::SWITCHER_WIDTH;
const TITLEBAR_TOP_PAD: f32 = 4.0;
const TITLEBAR_WINDOWED_LEADING_INSET: f32 = 88.0;
const TITLEBAR_FULLSCREEN_LEADING_INSET: f32 = 12.0;
const TITLEBAR_CONTENT_LEADING_INSET: f32 = 16.0;

enum ProjectCommandOutcome {
    Saved,
    Created(ProjectId),
    AlreadyExists(ProjectId),
    /// A folder was added or removed; `view` offers to open the project.
    FolderChanged {
        project: ProjectId,
        message: String,
        view: bool,
    },
    FolderFailed(String),
}

#[derive(Clone)]
pub(crate) struct RuntimeHostGlobal(pub(crate) Arc<RuntimeHost>);

impl gpui::Global for RuntimeHostGlobal {}

struct SettingsReturnState {
    destination: AppDestination,
    selected_seat: Option<(hull_core::ProjectId, hull_core::SeatId)>,
    focus: Option<WeakFocusHandle>,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "The shell tracks independent state for concurrently active surfaces and loads."
)]
pub struct AppShell {
    inbox: Option<gpui::Entity<crate::decisions_view::DecisionsView>>,
    inbox_subscription: Option<Subscription>,
    inbox_seat_subscription: Option<Subscription>,
    routines_view: Option<gpui::Entity<RoutinesView>>,
    routines_subscription: Option<gpui::Subscription>,
    hull_conversation: Option<gpui::Entity<SeatViewEntity>>,
    settings_view: Option<gpui::Entity<crate::settings_view::SettingsView>>,
    settings_subscription: Option<gpui::Subscription>,
    new_work_notice: Option<String>,
    pending_data_reset_notice: Option<String>,
    seat_navigation_task: Option<gpui::Task<()>>,
    pending_lead_command: Option<String>,
    pending_palette_draft: Option<Rc<crate::palette::PaletteDraft>>,
    lead_read_failure: Option<Rc<project_events::LeadReadFailure>>,
    lead_read_retry_task: Option<(Rc<()>, Task<()>)>,
    destination: AppDestination,
    settings_return: Option<SettingsReturnState>,
    snapshot: SeatRoster,
    away: Entity<crate::away::AwayView>,
    sidebar: Entity<Sidebar>,
    sidebar_toggle_focus: FocusHandle,
    project_files_focus: FocusHandle,
    sidebar_region_focus: FocusHandle,
    sidebar_resize_focus: FocusHandle,
    sidebar_switcher_focus: FocusHandle,
    /// Whether Away was on at the last change, and the pending exit that keeps its badge on screen
    /// while it fades out.
    away_badge_on: bool,
    away_badge_leaving: Option<Task<()>>,
    away_return_destination: Option<AppDestination>,
    away_return_focus: Option<FocusHandle>,
    runtime_data_dir: Option<std::path::PathBuf>,
    destination_restore_task: Option<Task<()>>,
    destination_read: Option<destination_persistence::DestinationRead>,
    destination_restore_finished: bool,
    destination_restore_overridden: bool,
    destination_read_error: Option<String>,
    destination_restore_error: Option<String>,
    destination_write_failed: Option<std::sync::Arc<()>>,
    destination_write_status: Option<tokio::sync::watch::Receiver<Option<std::sync::Arc<()>>>>,
    destination_writer:
        Option<tokio::sync::watch::Sender<Option<destination_persistence::SavedDestination>>>,
    shell_path: Option<std::path::PathBuf>,
    inherited_shell_environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    startup_cancellation: tokio_util::sync::CancellationToken,
    runtime_host: Option<Arc<RuntimeHost>>,
    runtime_startup_error: Option<Rc<str>>,
    startup_retry_allowed: bool,
    startup_composer: gpui::Entity<crate::composer_pill::Composer>,
    startup_composer_failure: Option<Rc<str>>,
    startup_composer_synced: bool,
    startup_welcome_scroll: gpui::ScrollHandle,
    runtime_startup_toast_failure: Option<Rc<str>>,
    runtime_startup_toast_dismissed: Option<Rc<str>>,
    runtime_data: Option<RuntimeProjectData>,
    project_picker_task: Option<Task<()>>,
    project_picker_failure: Option<Rc<()>>,
    workspace_inbox_count: Entity<crate::decisions_view::WorkspaceInboxCount>,
    project_command_task: Option<Task<()>>,
    stop_team_task: Option<(ProjectId, Task<()>)>,
    archive_failed: Option<ProjectId>,
    rename_project: Option<ProjectId>,
    rename_dialog: Option<(gpui::FocusHandle, Rc<()>)>,
    rename_input: Entity<InputState>,
    _rename_subscription: Subscription,
    project_notice: Option<String>,
    started_seat_to_select: Option<hull_core::SeatId>,
    seat_view: Option<gpui::Entity<SeatViewEntity>>,
    /// Each seat's open Terminal tabs, kept while Hull runs so switching seats leaves the shells
    /// running. The subscription drops them when the last shell exits.
    seat_terminals: std::collections::HashMap<
        SeatViewTarget,
        (gpui::Entity<crate::seat_view::TerminalTabs>, Subscription),
    >,
    /// The project's seat chats tiled beside the lead, while the seat header's toggle is on.
    team_tiles: Option<gpui::Entity<crate::seat_view::TeamTiles>>,
    /// The chat a handoff was opened from, kept alive so Back restores its scroll and draft.
    handoff_return: Option<HandoffReturn>,
    runtime_bootstrap_task: Option<Task<()>>,
    selection_epochs: ProjectSelectionEpoch,
    load_in_flight: bool,
    load_pending: bool,
    project_load_task: Option<Task<()>>,
    project_home: Option<ProjectHomeModel>,
    project_home_task: Option<Task<()>>,
    /// A change arrived during that load, so one more follows it.
    project_home_refresh_queued: bool,
    project_metadata_task: Option<(ProjectSelection, Task<()>)>,
    project_mission_tree_task: Option<(ProjectSelection, Task<()>)>,
    project_seats_task: Option<(ProjectSelection, Task<()>)>,
    completed_results: Option<gpui::Entity<completed_results::CompletedResults>>,
    completed_results_subscription: Option<gpui::Subscription>,
    completed_results_observation: Option<gpui::Subscription>,
    mission_usage_task: Option<Task<()>>,
    mission_usage_failure: Option<Rc<()>>,
    mission_usage_refresh: crate::project_home::MissionUsageRefresh,
    project_root_recovery_task: Option<Task<()>>,
    run_change_task: Option<Task<()>>,
    unread: unread::UnreadState,
    actionable_decisions:
        Option<std::collections::HashSet<(Option<ProjectId>, hull_core::DecisionId)>>,
    _appearance_subscription: Subscription,
    _window_bounds_subscription: Subscription,
    _contrast_observer: helpers::ContrastObserver,
    _contrast_task: Task<()>,
    ui: ShellUiState,
    pub(crate) focus_handle: FocusHandle,
    window_handle: gpui::AnyWindowHandle,
    main_content_focus: FocusHandle,
    roster_retry_focus: FocusHandle,
    no_project_open_folder_focus: FocusHandle,
    no_project_open_folder_focus_pending: bool,
    /// J/K stops on Project Home; key handlers focus them outside render.
    project_home_view: gpui::Entity<project_home_view::ProjectHomeView>,
    overlay_focus_handle: FocusHandle,
    rail_index: usize,
    selected_index: Option<usize>,
    palette: Option<Entity<CommandPalette>>,
    palette_return_focus: Option<FocusHandle>,
}

#[derive(Default)]
struct ShellUiState {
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
            .map_or_else(RuntimeHost::app_data_dir, Ok)
            .map_err(startup_error::startup_error_copy)?;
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
        self.startup_retry_allowed = true;
        self.runtime_startup_toast_dismissed = None;
        let provider_data = host.data();
        if let Some(root) = provider_data.data_dir().map(std::path::Path::to_owned) {
            self.start_destination_storage(root, cx);
        }
        self.start_destination_restore(provider_data.clone(), cx);
        if host.data_reset().is_some() {
            self.pending_data_reset_notice = Some("Previous data saved as backup.".to_owned());
        }
        self.runtime_host = Some(host);
        #[cfg(feature = "offscreen-capture")]
        if std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
            && matches!(
                std::env::var("HULL_CAPTURE_STARTUP_FAILURE").as_deref(),
                Ok("1" | "long")
            )
            && provider_data
                .data_dir()
                .is_some_and(crate::offscreen_capture::is_marked_scratch)
        {
            let message =
                "Hull couldn’t prepare your environment. Check your account settings, then retry.";
            self.runtime_startup_error = Some(message.into());
        }
        self.start_run_change_consumer(&provider_data, cx);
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
        if let Some(updater) = cx
            .try_global::<UpdaterGlobal>()
            .map(|global| global.0.clone())
        {
            updater.update(cx, |updater, cx| updater.check_at_launch(cx));
        }
        cx.notify();
    }

    /// Imports before attaching the host, so no Inbox, Delivered or composer reads stale preferences.
    fn attach_runtime_host_after_legacy_import(
        &mut self,
        host: Arc<RuntimeHost>,
        cx: &mut Context<Self>,
    ) {
        let Some(legacy) = cx
            .try_global::<crate::voice_preferences::VoicePreferences>()
            .and_then(crate::voice_preferences::VoicePreferences::legacy)
        else {
            self.attach_runtime_host(host, cx);
            return;
        };
        cx.spawn(async move |this, cx| {
            if let Err(error) = host.data().import_legacy(legacy.clone()).await {
                tracing::warn!(%error, "could not import legacy dismissals and drafts; they will retry at next launch");
                this.update(cx, |shell, cx| {
                    shell.pending_data_reset_notice = Some(
                        "Couldn’t move your saved drafts and dismissals. They are safe; restart Hull to retry."
                            .to_owned(),
                    );
                    shell.attach_runtime_host(host, cx);
                })
                .ok();
                return;
            }
            this.update(cx, |shell, cx| {
                let Some(preferences) = cx.try_global::<crate::voice_preferences::VoicePreferences>() else {
                    shell.attach_runtime_host(host, cx);
                    return;
                };
                // A concurrent legacy change is another complete import unit; leave it for retry.
                if preferences.legacy().as_ref() == Some(&legacy)
                    && let Err(error) = cx
                        .global_mut::<crate::voice_preferences::VoicePreferences>()
                        .clear_legacy()
                {
                    tracing::warn!(%error, "legacy dismissals and drafts were imported but could not be removed from preferences");
                    shell.pending_data_reset_notice = Some(
                        "Saved drafts and dismissals were moved, but cleanup will retry when Hull restarts."
                            .to_owned(),
                    );
                }
                shell.attach_runtime_host(host, cx);
            })
            .ok();
        })
        .detach();
    }

    fn on_updater_event(
        &mut self,
        _: &Entity<Updater>,
        event: &UpdaterEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::toast_stack::ToastWindowExt as _;
        let UpdaterEvent::Available(version) = event;
        window.push_toast(
            crate::toast_stack::Notice::default()
                .id::<Updater>()
                .message(format!("Hull {} is available", display_version(version)))
                .with_dismiss("dismiss-update-available")
                .action(|_, cx| {
                    let notification = cx.weak_entity();
                    crate::components::action_button(
                        "open-about-from-update",
                        crate::components::ActionVariant::Default,
                        crate::components::ActionSize::Default,
                    )
                    .label("About Hull")
                    .flex_shrink_0()
                    .on_click(move |_, window, cx| {
                        // `cx.dispatch_action` would re-enter this window mid-click and be dropped.
                        window.dispatch_action(Box::new(crate::ShowAbout), cx);
                        notification
                            .update(cx, |notice, cx| notice.dismiss(window, cx))
                            .ok();
                    })
                }),
            cx,
        );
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
                #[cfg(target_os = "macos")]
                crate::keep_awake::notify_desktop_changed();
                crate::skill_install_notice::install(host.data().runtime.clone(), cx);
                Ok(host)
            }
        }
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>, launch: AppLaunch) -> Self {
        if cx.try_global::<KeymapState>().is_none() {
            cx.set_global(KeymapState::load(launch.data_dir.as_deref()));
        }
        let (snapshot, destination) = (
            SeatRoster::loading("Hull".to_owned()),
            AppDestination::HullConversation,
        );
        let startup_composer = {
            let editor = cx.new(|cx| {
                gpui_component::input::TextareaState::new(window, cx).placeholder("Message Hull…")
            });
            let composer = cx.new(|cx| {
                crate::composer_pill::Composer::new(
                    crate::seat_view::composer_config(false),
                    editor,
                    None,
                    cx,
                )
            });
            cx.subscribe_in(&composer, window, |shell, _, event, window, cx| {
                if let crate::composer_pill::ComposerEvent::RecoveryAction(..) = event
                    && let Some(failure) = shell.startup_composer_failure.clone()
                {
                    shell.retry_startup_failure(&failure, window, cx);
                }
            })
            .detach();
            composer
        };
        let project_items = Vec::new();
        #[cfg(target_os = "macos")]
        cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                cx.set_reduce_motion(
                    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion(),
                );
                crate::configure_sidebar_material(window, cx);
            }
        })
        .detach();
        // Coming back to Hull counts as seeing the open chat.
        cx.observe_window_activation(window, |shell, window, cx| shell.see_open_chat(window, cx))
            .detach();
        let appearance_subscription = cx.observe_window_appearance(window, |_, _, cx| {
            apply_theme(cx.window_appearance(), cx);
        });
        // Reduce transparency also changes the window behind the sidebar.
        cx.observe_global_in::<crate::theme::Theme>(window, |_, window, cx| {
            crate::configure_sidebar_material(window, cx);
        })
        .detach();
        let window_bounds_subscription = cx.observe_window_bounds(window, |shell, window, cx| {
            shell.close_sidebar_overlay_after_resize(window, cx);
        });
        Self::install_notification_response(window, cx);
        zoom::restore_zoom(window, cx);
        let (contrast_observer, contrast_task) = watch_contrast_preference(cx);
        let focus_handle = cx.focus_handle();
        let window_handle = window.window_handle();
        let main_content_focus = cx.focus_handle();
        let sidebar_toggle_focus = cx.focus_handle().tab_stop(true);
        let sidebar_region_focus = cx.focus_handle();
        let sidebar_resize_focus = cx.focus_handle().tab_stop(true);
        let sidebar_switcher_focus = cx.focus_handle();
        let no_project_open_folder_focus = cx.focus_handle().tab_stop(true);
        let no_project_open_folder_focus_pending = snapshot.project_name.is_none();
        let project_home_view = cx.new(project_home_view::ProjectHomeView::new);
        cx.subscribe_in(&project_home_view, window, Self::on_project_home_event)
            .detach();
        let overlay_focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        // Shortcuts follow focus: if the focused element leaves the screen, the shell takes it.
        cx.on_focus_lost(window, |shell, window, cx| {
            shell.focus_handle.focus(window, cx)
        })
        .detach();
        let rename_input = cx.new(|cx| InputState::new(window, cx).placeholder("Project name"));
        let rename_subscription = cx.subscribe(&rename_input, |shell, _, event, cx| match event {
            InputEvent::Change => {
                shell.project_notice = None;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                if let (Some(project), Some((_, intent))) =
                    (shell.rename_project, shell.rename_dialog.clone())
                {
                    shell.save_project_rename(project, &intent, cx);
                }
            }
            _ => {}
        });
        let sidebar = cx.new(|_| Sidebar::new(project_items));
        cx.subscribe_in(&sidebar, window, Self::on_sidebar_event)
            .detach();
        cx.observe(&sidebar, |_, _, cx| cx.notify()).detach();
        let away = cx.new(|_| crate::away::AwayView::default());
        cx.subscribe_in(&away, window, Self::on_away_event).detach();
        cx.observe(&away, |shell, away, cx| {
            let on = away.read(cx).is_away();
            shell.sync_away_badge(on, cx);
            cx.notify();
        })
        .detach();
        if let Some(updater) = cx
            .try_global::<UpdaterGlobal>()
            .map(|global| global.0.clone())
        {
            cx.subscribe_in(&updater, window, Self::on_updater_event)
                .detach();
        }
        let workspace_inbox_count =
            cx.new(|_| crate::decisions_view::WorkspaceInboxCount::default());
        cx.observe_in(
            &workspace_inbox_count,
            window,
            |shell, count, window, cx| {
                if let Some(decisions) = count.read(cx).decisions.clone() {
                    shell.reconcile_decision_notifications(decisions, window, cx);
                }
                cx.notify();
            },
        )
        .detach();
        let mut shell = Self {
            inbox: None,
            inbox_subscription: None,
            inbox_seat_subscription: None,
            routines_view: None,
            routines_subscription: None,
            hull_conversation: None,
            settings_view: None,
            settings_subscription: None,
            new_work_notice: None,
            pending_data_reset_notice: None,
            seat_navigation_task: None,
            pending_lead_command: None,
            pending_palette_draft: None,
            lead_read_failure: None,
            lead_read_retry_task: None,
            destination,
            settings_return: None,
            snapshot,
            away,
            away_badge_on: false,
            away_badge_leaving: None,
            away_return_destination: None,
            away_return_focus: None,
            runtime_data_dir: launch.data_dir,
            destination_restore_task: None,
            destination_read: None,
            destination_restore_finished: false,
            destination_restore_overridden: false,
            destination_read_error: None,
            destination_restore_error: None,
            destination_write_failed: None,
            destination_write_status: None,
            destination_writer: None,
            shell_path: launch.shell_path,
            inherited_shell_environment: launch.inherited_shell_environment,
            startup_cancellation: tokio_util::sync::CancellationToken::new(),
            runtime_host: None,
            runtime_startup_error: None,
            startup_retry_allowed: true,
            startup_composer,
            startup_composer_failure: None,
            startup_composer_synced: false,
            startup_welcome_scroll: gpui::ScrollHandle::new(),
            runtime_startup_toast_failure: None,
            runtime_startup_toast_dismissed: None,
            runtime_data: None,
            sidebar,
            sidebar_toggle_focus,
            project_files_focus: cx.focus_handle().tab_stop(true),
            sidebar_region_focus,
            sidebar_resize_focus,
            sidebar_switcher_focus,
            project_picker_task: None,
            workspace_inbox_count,
            project_command_task: None,
            stop_team_task: None,
            archive_failed: None,
            rename_project: None,
            rename_dialog: None,
            rename_input,
            _rename_subscription: rename_subscription,
            project_notice: None,
            project_picker_failure: None,
            started_seat_to_select: None,
            seat_view: None,
            seat_terminals: std::collections::HashMap::new(),
            team_tiles: None,
            handoff_return: None,
            runtime_bootstrap_task: None,
            selection_epochs: ProjectSelectionEpoch::default(),
            load_in_flight: false,
            load_pending: false,
            project_load_task: None,
            project_home: None,
            project_home_task: None,
            project_home_refresh_queued: false,
            project_metadata_task: None,
            project_mission_tree_task: None,
            project_seats_task: None,
            completed_results: None,
            completed_results_subscription: None,
            completed_results_observation: None,
            mission_usage_task: None,
            mission_usage_failure: None,
            mission_usage_refresh: crate::project_home::MissionUsageRefresh::default(),
            project_root_recovery_task: None,
            run_change_task: None,
            actionable_decisions: None,
            unread: Default::default(),
            _appearance_subscription: appearance_subscription,
            _window_bounds_subscription: window_bounds_subscription,
            _contrast_observer: contrast_observer,
            _contrast_task: contrast_task,
            ui: ShellUiState {
                ..Default::default()
            },
            focus_handle,
            window_handle,
            main_content_focus,
            roster_retry_focus: cx.focus_handle(),
            no_project_open_folder_focus,
            no_project_open_folder_focus_pending,
            project_home_view,
            overlay_focus_handle,
            rail_index: 0,
            selected_index: None,
            palette: None,
            palette_return_focus: None,
        };
        #[cfg(feature = "offscreen-capture")]
        if cx
            .try_global::<crate::offscreen_capture::CaptureScenario>()
            .is_some_and(|scenario| scenario.away.is_some())
        {
            shell.destination = AppDestination::AwayBriefing;
            shell.away_return_destination = Some(AppDestination::ProjectHome);
        }
        shell.start_runtime_host(cx);
        cx.observe_in(&cx.entity(), window, |shell, _, window, cx| {
            // Runs after every shell state change and before render, so `render` only reads.
            let title = if shell.destination == AppDestination::Settings {
                "Settings"
            } else {
                "Hull"
            };
            if window.window_title() != title {
                window.set_window_title(title);
            }
            shell.see_open_chat(window, cx);
            shell.sync_sidebar(cx);
            shell.ensure_hull_view(window, cx);
            if let Some(view) = &shell.seat_view {
                let active = shell.active_seat_view(cx) == Some(view);
                view.update(cx, |view, cx| view.set_active(active, cx));
            }
            let destination_changed = shell
                .destination_writer
                .as_ref()
                .zip(shell.current_saved_destination().as_ref())
                .is_some_and(|(writer, saved)| writer.borrow().as_ref() != Some(saved));
            if destination_changed {
                shell.persist_current_destination();
            }
            if shell.destination == AppDestination::Settings
                && let Some(settings) = &shell.settings_view
            {
                let projects = shell
                    .sidebar
                    .read(cx)
                    .projects()
                    .iter()
                    .filter(|project| project.archived_at.is_none())
                    .map(|project| (project.id, project.name.clone()))
                    .collect();
                let current = shell.runtime_data.as_ref().map(|data| data.project());
                settings.update(cx, |view, cx| view.set_projects(projects, current, cx));
            }
            if shell.destination == AppDestination::AwayBriefing {
                let projects = shell.sidebar.read(cx).projects().to_vec();
                shell
                    .away
                    .update(cx, |away, _| away.set_projects(&projects));
            }
        })
        .detach();
        apply_theme(cx.window_appearance(), cx);
        shell.sync_sidebar(cx);
        shell
    }

    fn install_notification_response(window: &mut Window, cx: &mut Context<Self>) {
        let shell = cx.entity().downgrade();
        let window_handle = window.window_handle();
        cx.on_system_notification_response(move |response, cx| {
            let decision = project_events::parse_decision_notification_tag(&response.tag);
            let chat = unread::parse_chat_notification_tag(&response.tag);
            if decision.is_none() && chat.is_none() {
                return;
            }
            // The view or window may already be closed.
            window_handle
                .update(cx, |_, window, cx| {
                    window.activate_window();
                    // The view or window may already be closed.
                    shell
                        .update(cx, |shell, cx| {
                            if let Some((project, decision)) = decision {
                                shell.open_notified_decision(project, decision, window, cx);
                            } else if let Some((project, seat)) = chat {
                                let link = seat_selection::SeatLink::Inbox;
                                shell.open_seat_link(project, seat, link, window, cx);
                            }
                        })
                        .ok();
                })
                .ok();
        });
    }

    fn start_runtime_host(&mut self, cx: &mut Context<Self>) {
        if self.runtime_bootstrap_task.is_some() || self.runtime_host.is_some() {
            return;
        }
        match self.use_global_runtime_host(cx) {
            Ok(Some(host)) => {
                self.attach_runtime_host_after_legacy_import(host, cx);
                return;
            }
            Ok(None) => {}
            Err(error) => {
                self.runtime_startup_error = Some(error.into());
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
            let shell_path =
                shell_path.ok_or(crate::runtime_data::HostStartupIssue::LoginShellUnknown)?;
            RuntimeHost::start_at(root, shell_path, inherited_environment, cancellation)
                .map(Arc::new)
        });
        self.runtime_bootstrap_task = Some(cx.spawn(async move |this, cx| {
            let result = bootstrap.await;
            eprintln!("hull: startup result received by shell");
            // The view or window may already be closed.
            this.update(cx, |shell, cx| {
                shell.runtime_bootstrap_task = None;
                match result {
                    Ok(host) => {
                        let host = match Self::install_global_runtime_host(host, cx) {
                            Ok(host) => host,
                            Err(error) => {
                                shell.runtime_startup_error = Some(error.into());
                                if let Some(view) = &shell.settings_view {
                                    view.update(cx, |view, cx| {
                                        view.set_runtime_state(None, false, cx)
                                    });
                                }
                                cx.notify();
                                return;
                            }
                        };
                        shell.attach_runtime_host_after_legacy_import(host, cx);
                        eprintln!("hull: runtime host attached to shell");
                    }
                    Err(error) => {
                        shell.startup_retry_allowed =
                            error.issue != crate::runtime_data::HostStartupIssue::NewerData;
                        shell.runtime_startup_error =
                            Some(startup_error::startup_error_copy(error).into());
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
        if self.runtime_bootstrap_task.is_some() {
            return;
        }
        if let Some(host) = &self.runtime_host {
            host.data().retry_shell_environment();
            return;
        }
        self.start_runtime_host(cx);
    }

    fn toggle_sidebar_from_control(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let narrow = window.bounds().size.width < px(crate::theme::NARROW_WINDOW_BREAKPOINT);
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
        let narrow = window.bounds().size.width < px(crate::theme::NARROW_WINDOW_BREAKPOINT);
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
                    | crate::view_model::AppSeatStatus::ModelUnavailable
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

/// Applies the theme from the saved Appearance choices. What was never chosen follows macOS.
pub(crate) fn apply_theme(system: gpui::WindowAppearance, cx: &mut gpui::App) {
    #[cfg(target_os = "macos")]
    let (system_contrast, system_transparency) = {
        let workspace = NSWorkspace::sharedWorkspace();
        (
            workspace.accessibilityDisplayShouldIncreaseContrast(),
            workspace.accessibilityDisplayShouldReduceTransparency(),
        )
    };
    #[cfg(not(target_os = "macos"))]
    let (system_contrast, system_transparency) = (false, false);
    let preferences = cx.try_global::<crate::voice_preferences::VoicePreferences>();
    let appearance = preferences.and_then(|preferences| preferences.appearance);
    let contrast = cx
        .try_global::<crate::theme::AppearanceOverrides>()
        .and_then(|overrides| overrides.increase_contrast)
        .or_else(|| preferences.and_then(|preferences| preferences.increase_contrast))
        .unwrap_or(system_contrast);
    let transparency = preferences
        .and_then(|preferences| preferences.reduce_transparency)
        .unwrap_or(system_transparency);
    let appearance = appearance.unwrap_or_else(|| crate::theme::effective_appearance(system, cx));
    crate::theme::Theme::set_active(appearance, contrast, transparency, cx);
}
