use gpui::{
    Anchor, AnyElement, Context, DismissEvent, Entity, FocusHandle, Focusable, FontWeight,
    HighlightStyle, InteractiveElement, Keystroke, MouseButton, PathPromptOptions, Render,
    ScrollHandle, StyledText, Subscription, Task, WeakFocusHandle, Window, WindowAppearance, div,
    prelude::*, px, svg,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::kbd::Kbd;
use gpui_component::{
    Disableable, Icon, IconName, Sizable, h_flex, menu::PopupMenu, menu::PopupMenuItem,
    popover::Popover, tooltip::Tooltip,
};
use std::cell::RefCell;
use std::collections::HashSet;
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
        PALETTE_NOTICE_RESERVE_HEIGHT, PALETTE_SEARCH_HEIGHT, PROJECT_HOME_DECISION_ROW_HEIGHT,
        PROJECT_HOME_MAX_WIDTH, PROJECT_HOME_ROW_HEIGHT, PROJECT_HOME_SECTION_GAP,
        PROJECT_LIST_ROW_HEIGHT, RAIL_ICON_SIZE, SEAT_ROW_HEIGHT, SIDEBAR_RAIL_WIDTH,
        SIDEBAR_WIDTH, SURFACE_RADIUS, TITLE_SIZE, TITLEBAR_CONTENT_LEADING_INSET,
        TITLEBAR_FULLSCREEN_LEADING_INSET, TITLEBAR_HEIGHT, TITLEBAR_TOP_PAD,
        TITLEBAR_WINDOWED_LEADING_INSET, Theme, spacing,
    },
};

#[path = "runtime_data/mod.rs"]
pub(crate) mod runtime_data;
use crate::hull_conversation::HullConversationView;
use crate::keymap::{self, ActionId, KeymapState};
use crate::project_home::{ProjectCostCoverage, ProjectHomeModel, ProjectHomeSection};

mod helpers;
mod hull_conversation_sidebar;
mod key_handling;
mod launch_readiness;
mod project_badge;
mod render;
mod widgets;
use helpers::{
    DetailLayout, FocusVisibility, PaletteFocusTarget, ShellLayout, WideFocusTarget,
    focus_narrow_detail, focus_ring_visibility, focus_roster_seat, move_narrow_focus_for_tab,
    project_creation_from_root, roster_handles_vertical_navigation,
    schedule_composer_on_next_frame, selected_seat_position, set_keyboard_navigation_active,
    sidebar_is_visible, step_wide_focus_target, toggle_sidebar_state, watch_contrast_preference,
};
use widgets::{
    consume_palette_enter_key_up, fixture_appearance, palette_footer, palette_notice,
    projects_status, sidebar_seat_roster, status_dot, swallow_held_palette_enter,
    truncate_palette_query,
};
mod away;
mod away_capture;
mod destination_navigation;
mod palette_interactions;
mod palette_rendering;
mod palette_rows;
mod project_activation;
mod project_active_work_rendering;
mod project_events;
mod project_home_age;
mod project_home_rendering;
mod project_lead_recovery;
mod project_list_events;
mod project_recently_done_rendering;
mod seat_control_feedback;
mod sidebar_group_rows;
mod sidebar_keyboard;
mod sidebar_overlay_rendering;
mod sidebar_rendering;
mod sidebar_rows;
mod sidebar_tree_state;

fn sidebar_tree_state_path(keymap_path: &std::path::Path) -> std::path::PathBuf {
    if keymap_path.as_os_str().is_empty() {
        std::env::temp_dir().join(format!("hull-sidebar-{}.json", std::process::id()))
    } else {
        keymap_path.with_file_name("sidebar.json")
    }
}

use crate::routines_view::RoutinesView;
use crate::seat_view::{SeatView as SeatViewEntity, SeatViewTarget};
use crate::user_model_view::UserModelView;
pub(in crate::shell) use destination_navigation::AppDestination;
use destination_navigation::initial_destination;
use runtime_data::new_work::NewWorkComposer;
use runtime_data::{
    PortableProjectFolderOutcome, ProjectListSnapshotLoadOutcome, ProjectLoadError,
    ProjectLoadOutcome, ProjectSelection, ProjectSelectionEpoch, RuntimeHost, RuntimeProjectData,
    StartedRun, valid_project_event_page,
};
#[allow(
    clippy::wildcard_imports,
    reason = "Keeps the established sidebar row variants in scope without repeating each name."
)]
use sidebar_rows::*;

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
struct PortableImportNotice {
    message: String,
    choose_folder: bool,
}

fn portable_import_capture_notice(capture_mode: bool) -> Option<PortableImportNotice> {
    #[cfg(feature = "offscreen-capture")]
    {
        if !capture_mode && std::env::var_os("HULL_CAPTURE_OFFSCREEN").is_none() {
            return None;
        }
        let state = std::env::var("HULL_CAPTURE_PORTABLE_IMPORT_NOTICE").ok()?;
        let (message, choose_folder) = match state.as_str() {
            "validation" => (
                "Could not import Example Project: its project definition or referenced files are invalid.",
                true,
            ),
            "conflict" => (
                "Your local projects and seats are unchanged. Example Project conflicts with an existing project definition.",
                true,
            ),
            "success" => ("Example Project and its team were imported.", false),
            _ => return None,
        };
        Some(PortableImportNotice {
            message: message.to_owned(),
            choose_folder,
        })
    }
    #[cfg(not(feature = "offscreen-capture"))]
    {
        let _ = capture_mode;
        None
    }
}

#[derive(Clone)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Read-only render snapshot of independent keyboard, unread, flyout and expansion flags."
)]
struct SidebarSelection {
    rail_index: usize,
    keyboard_navigation_active: bool,
    selected_index: Option<usize>,
    hull_conversation_unread: bool,
    overlay_focus: Option<(usize, FocusHandle)>,
    project_rail_focus: FocusHandle,
    project_tree_focus: FocusHandle,
    project_overlay_open: bool,
    project_tree_expanded: bool,
    destination: AppDestination,
}

#[cfg(test)]
#[path = "shell/tests.rs"]
mod tests;

#[allow(
    clippy::struct_excessive_bools,
    reason = "AppShell stores independent UI state flags for concurrently active shell surfaces."
)]
pub struct AppShell {
    inbox: Option<gpui::Entity<crate::decisions_view::DecisionsView>>,
    inbox_subscription: Option<Subscription>,
    capture_decision: Option<hull_core::DecisionId>,
    capture_answered: bool,
    capture_retry_proposal: bool,
    routines_view: Option<gpui::Entity<RoutinesView>>,
    hull_conversation: Option<gpui::Entity<HullConversationView>>,
    hull_conversation_subscription: Option<Subscription>,
    hull_conversation_unread: bool,
    user_model_view: Option<gpui::Entity<UserModelView>>,
    shortcuts_view: Option<gpui::Entity<crate::shortcuts_view::ShortcutsView>>,
    new_work: Option<gpui::Entity<NewWorkComposer>>,
    new_work_subscription: Option<Subscription>,
    new_work_notice: Option<String>,
    destination: AppDestination,
    window_title_is_settings: bool,
    snapshot: AppSnapshot,
    capture_mode: bool,
    runtime_data_dir: Option<std::path::PathBuf>,
    runtime_host: Option<Arc<RuntimeHost>>,
    runtime_data: Option<RuntimeProjectData>,
    away: away::AwayUiState,
    provider_usage: Vec<crate::provider_usage::ProviderUsage>,
    provider_usage_task: Option<Task<()>>,
    project_items: Vec<hull_runtime::ProjectListItem>,
    project_list_next_offset: Option<usize>,
    project_list_loading: bool,
    project_list_refreshing: bool,
    project_list_error: bool,
    project_list_task: Option<Task<()>>,
    project_list_event_task: Option<Task<()>>,
    project_picker_task: Option<Task<()>>,
    inbox_count: crate::decisions::InboxCountState,
    session_snoozed_decisions: HashSet<hull_core::DecisionId>,
    session_snooze_undo: Option<hull_core::DecisionId>,
    inbox_count_task: Option<Task<()>>,
    inbox_count_epoch: u64,
    project_command_task: Option<Task<()>>,
    project_menu: Option<ProjectId>,
    switcher_menu: Rc<RefCell<Option<Entity<PopupMenu>>>>,
    rename_project: Option<ProjectId>,
    rename_input: Entity<InputState>,
    _rename_subscription: Subscription,
    project_notice: Option<String>,
    portable_import_notice: Option<PortableImportNotice>,
    runtime_seats: Vec<hull_core::SeatView>,
    pending_run_stream: Option<StartedRun>,
    started_seat_to_select: Option<String>,
    seat_view: Option<gpui::Entity<SeatViewEntity>>,
    seat_control_notice: Option<seat_control_feedback::SeatControlNotice>,
    seat_control_subscription: Option<Subscription>,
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
    usable_shell_ready_signpost: launch_readiness::UsableShellReadySignpost,
    project_event_task: Option<Task<()>>,
    project_event_generation: u64,
    project_event_progress: project_events::ProjectEventProgress,
    capacity_wait_task: Option<Task<()>>,
    _appearance_subscription: Subscription,
    _activation_subscription: Subscription,
    _contrast_task: Task<()>,
    ui: ShellUiState,
    focus_handle: FocusHandle,
    window_handle: gpui::AnyWindowHandle,
    main_content_focus: FocusHandle,
    overlay_focus_handle: FocusHandle,
    project_rail_focus: FocusHandle,
    project_tree_focus: FocusHandle,
    project_overlay_open: bool,
    project_tree_expanded: bool,
    project_overlay_return_focus: Option<FocusHandle>,
    palette_return_focus: Option<FocusHandle>,
    new_work_return_focus: Option<WeakFocusHandle>,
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

impl AppShell {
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

    #[allow(
        clippy::too_many_lines,
        reason = "Initializes the shell's owned views, focus handles, and runtime state as one setup sequence."
    )]
    pub fn new(window: &mut Window, cx: &mut Context<Self>, launch: AppLaunch) -> Self {
        if cx.try_global::<KeymapState>().is_none() {
            cx.set_global(KeymapState::load());
        }
        if cx
            .try_global::<sidebar_tree_state::SidebarTreeState>()
            .is_none()
        {
            let keymap_path = cx.global::<KeymapState>().file_path.clone();
            let path = sidebar_tree_state_path(&keymap_path);
            cx.set_global(sidebar_tree_state::SidebarTreeState::load(path));
        }
        let snapshot = launch
            .fixture
            .clone()
            .unwrap_or_else(|| AppSnapshot::loading("Hull".to_owned()));
        let appearance_subscription =
            cx.observe_window_appearance(window, |_this, _window, cx| cx.notify());
        let activation_subscription = cx.observe_window_activation(window, |shell, window, cx| {
            if window.is_window_active() {
                return;
            }
            #[cfg(target_os = "macos")]
            if let Some(composer) = shell.new_work.as_ref() {
                composer.update(cx, |composer, cx| {
                    composer.release_hold_to_talk(cx);
                });
            }
            #[cfg(target_os = "macos")]
            if let Some(seat_view) = shell.seat_view.as_ref() {
                seat_view.update(cx, |seat_view, cx| {
                    seat_view.release_hold_to_talk(cx);
                });
            }
            #[cfg(target_os = "macos")]
            if let Some(inbox) = shell.inbox.as_ref() {
                inbox.update(cx, |inbox, cx| {
                    inbox.release_hold_to_talk(cx);
                });
            }
        });
        let increase_contrast = fixture_increase_contrast(system_increase_contrast_enabled());
        let contrast_task = watch_contrast_preference(cx);
        let focus_handle = cx.focus_handle();
        let window_handle = window.window_handle();
        let main_content_focus = cx.focus_handle();
        let overlay_focus_handle = cx.focus_handle();
        let project_rail_focus = cx.focus_handle();
        let project_tree_focus = cx.focus_handle();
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
            hull_conversation: None,
            hull_conversation_subscription: None,
            hull_conversation_unread: false,
            user_model_view: None,
            shortcuts_view: None,
            new_work: None,
            new_work_subscription: None,
            new_work_notice: None,
            destination: initial_destination(&launch),
            window_title_is_settings: false,
            snapshot,
            capture_mode: launch.fixture.is_some(),
            runtime_data_dir: launch.data_dir,
            runtime_host: None,
            runtime_data: None,
            away: away::AwayUiState::default(),
            provider_usage,
            provider_usage_task: None,
            project_items: Vec::new(),
            project_list_next_offset: None,
            project_list_loading: false,
            project_list_refreshing: false,
            project_list_error: false,
            project_list_task: None,
            project_list_event_task: None,
            project_picker_task: None,
            inbox_count: crate::decisions::InboxCountState::Loading,
            session_snoozed_decisions: HashSet::new(),
            session_snooze_undo: None,
            inbox_count_task: None,
            inbox_count_epoch: 0,
            project_command_task: None,
            project_menu: None,
            switcher_menu: Rc::new(RefCell::new(None)),
            rename_project: None,
            rename_input,
            _rename_subscription: rename_subscription,
            project_notice: None,
            portable_import_notice: portable_import_capture_notice(launch.fixture.is_some()),
            runtime_seats: Vec::new(),
            pending_run_stream: None,
            started_seat_to_select: None,
            seat_view: None,
            seat_control_notice: None,
            seat_control_subscription: None,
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
            usable_shell_ready_signpost: launch_readiness::UsableShellReadySignpost::default(),
            project_event_task: None,
            project_event_generation: 0,
            project_event_progress: project_events::ProjectEventProgress::default(),
            capacity_wait_task: None,
            _appearance_subscription: appearance_subscription,
            _activation_subscription: activation_subscription,
            _contrast_task: contrast_task,
            ui: ShellUiState {
                increase_contrast,
                ..Default::default()
            },
            focus_handle,
            window_handle,
            main_content_focus,
            overlay_focus_handle,
            project_rail_focus,
            project_tree_focus,
            project_overlay_open: false,
            project_tree_expanded: true,
            project_overlay_return_focus: None,
            palette_return_focus: None,
            new_work_return_focus: None,
            palette_scroll_handle: ScrollHandle::new(),
            rail_index: 0,
            selected_index: None,
            palette,
            palette_notice: None,
            palette_command_epoch: 0,
        };
        shell.initialize_away_capture();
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
            let bootstrap_succeeded = result.is_ok();
            let selected_project_restored = result
                .as_ref()
                .is_ok_and(|host| host.selected_project_data().is_some());
            tracing::info!(
                bootstrap_succeeded,
                selected_project_restored,
                "runtime host bootstrap completed"
            );
            if this
                .update(cx, |shell, cx| {
                    shell.runtime_bootstrap_task = None;
                    if let Ok(host) = result {
                        shell.runtime_data = host.selected_project_data();
                        shell.runtime_host = Some(host);
                        let selected_project_attached = shell.runtime_data.is_some();
                        tracing::info!(selected_project_attached, "runtime host attached to shell");
                        if shell.runtime_data.is_none() {
                            shell.set_destination(AppDestination::HullConversation, cx);
                        }
                        shell.initialize_away(cx);
                        shell.request_project_list(cx);
                        shell.request_project_entry_load(cx);
                        shell.request_provider_usage_snapshot(cx);
                    } else {
                        tracing::warn!("runtime host bootstrap could not attach to the shell");
                        shell.snapshot = AppSnapshot::load_error("Hull".to_owned());
                        cx.notify();
                    }
                })
                .is_err()
            {
                tracing::warn!("runtime host bootstrap completion could not update the shell");
            }
        }));
    }

    fn request_provider_usage_snapshot(&mut self, cx: &mut Context<Self>) {
        if self.provider_usage_task.is_some() {
            return;
        }
        let Some(data) = self.host_runtime_data() else {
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
            tracing::info!(
                offset,
                "project list request skipped because a task is active"
            );
            return;
        }
        if self.project_list_refreshing {
            tracing::info!(
                offset,
                "project list request skipped because a refresh is active"
            );
            return;
        }
        let Some(data) = self.host_runtime_data() else {
            tracing::info!(
                offset,
                "project list request skipped because host data is unavailable"
            );
            return;
        };
        let selected_project = self.runtime_data.as_ref().map(RuntimeProjectData::project);
        tracing::info!(
            offset,
            selected_project_present = selected_project.is_some(),
            "project list request scheduled"
        );
        self.inbox_count_epoch = self.inbox_count_epoch.wrapping_add(1);
        self.inbox_count = crate::decisions::InboxCountState::Loading;
        self.project_list_loading = true;
        self.project_list_error = false;
        let task = cx.spawn(async move |this, cx| {
            tracing::info!(offset, "project list UI task started");
            let outcome = data.load_project_list_snapshot(offset, 500).await;
            let succeeded = outcome.result.is_ok();
            tracing::info!(offset, succeeded, "project list UI task resolved");
            if this
                .update(cx, |shell, cx| shell.finish_project_list_load(outcome, cx))
                .is_err()
            {
                tracing::warn!(offset, "project list completion could not update the shell");
            }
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
        if self.project_command_task.is_some() {
            return;
        }
        let Some(data) = self.host_runtime_data() else {
            self.project_notice = Some("Runtime is not connected".to_owned());
            cx.notify();
            return;
        };
        let folder_name = root
            .file_name()
            .map(|name| name.to_string_lossy())
            .map(|name| {
                name.chars()
                    .filter(|ch| !ch.is_control())
                    .collect::<String>()
            })
            .map(|name| Self::compact_folder_name(&name))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "selected folder".to_owned());
        self.portable_import_notice = None;
        self.project_notice = None;
        let task = cx.spawn(async move |this, cx| {
            let outcome = data.import_project_folder(root.clone()).await;
            let _ = this.update(cx, |shell, cx| {
                shell.project_command_task = None;
                match outcome {
                    PortableProjectFolderOutcome::NotDefined => {
                        let (command, selection) = project_creation_from_root(root);
                        shell.submit_project_command(command, Some(selection), cx);
                    }
                    PortableProjectFolderOutcome::Imported(import) => {
                        shell.switch_project(import.project, import.name.clone(), cx);
                        shell.request_project_list(cx);
                        shell.portable_import_notice = Some(PortableImportNotice {
                            message: if import.created {
                                format!("{} and its team were imported.", import.name)
                            } else {
                                format!("{} is already up to date.", import.name)
                            },
                            choose_folder: false,
                        });
                    }
                    PortableProjectFolderOutcome::InvalidDefinition => {
                        shell.portable_import_notice = Some(PortableImportNotice {
                            message: format!(
                                "Could not import {folder_name}: its project definition or referenced files are invalid."
                            ),
                            choose_folder: true,
                        });
                    }
                    PortableProjectFolderOutcome::Conflict => {
                        shell.portable_import_notice = Some(PortableImportNotice {
                            message: format!(
                                "Your local projects and seats are unchanged. {folder_name} conflicts with an existing project definition."
                            ),
                            choose_folder: true,
                        });
                    }
                    PortableProjectFolderOutcome::Unavailable => {
                        shell.portable_import_notice = Some(PortableImportNotice {
                            message: format!(
                                "Could not open {folder_name} right now. Your local projects and seats are unchanged."
                            ),
                            choose_folder: true,
                        });
                    }
                }
                cx.notify();
            });
        });
        self.project_command_task = Some(task);
        cx.notify();
    }

    fn compact_folder_name(name: &str) -> String {
        let characters = name.chars().collect::<Vec<_>>();
        if characters.len() <= 36 {
            return name.to_owned();
        }
        let prefix = characters.iter().take(16).collect::<String>();
        let suffix = characters.iter().rev().take(16).rev().collect::<String>();
        format!("{prefix}…{suffix}")
    }

    fn switch_project(&mut self, project: ProjectId, name: String, cx: &mut Context<Self>) {
        if self
            .runtime_data
            .as_ref()
            .is_some_and(|data| data.project() == project)
        {
            self.set_destination(AppDestination::ProjectHome, cx);
            self.selected_index = None;
            self.started_seat_to_select = None;
            self.seat_view_target = None;
            self.request_project_entry_load(cx);
            cx.notify();
            return;
        }
        if let Some(data) = self.host_runtime_data() {
            self.reset_project_event_consumer();
            self.runtime_data = Some(data.for_project(project, name));
            self.set_destination(AppDestination::ProjectHome, cx);
            self.selected_index = None;
            self.started_seat_to_select = None;
            self.seat_view_target = None;
            self.request_project_entry_load(cx);
            cx.notify();
        }
    }

    pub(super) fn open_project_scope(&mut self, scope: hull_core::Scope, cx: &mut Context<Self>) {
        let scope_is_present = self.project_home.as_ref().is_some_and(|home| {
            home.project == scope.project()
                && matches!(
                    &home.mission_tree,
                    crate::project_home::ProjectHomeSection::Ready(snapshot)
                        if crate::project_home::scope_is_in_mission_snapshot(scope, snapshot)
                )
        });
        if !scope_is_present
            || self
                .runtime_data
                .as_ref()
                .is_none_or(|data| data.project() != scope.project())
        {
            return;
        }
        self.set_destination(AppDestination::ProjectScope(scope), cx);
        self.selected_index = None;
        self.started_seat_to_select = None;
        self.seat_view_target = None;
        self.request_project_home_load(cx);
        cx.notify();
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
        self.project_event_progress = project_events::ProjectEventProgress::default();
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
        let Some(data) = self.host_runtime_data() else {
            self.project_notice = Some("Runtime is not connected".to_owned());
            cx.notify();
            return;
        };
        if self.project_command_task.is_some() {
            return;
        }
        self.project_notice = None;
        let entry_generation = self.project_event_generation;
        let task = cx.spawn(async move |this, cx| {
            let result = data.submit_project_command(command).await;
            let _ = this.update(cx, |shell, cx| {
                shell.project_command_task = None;
                match result {
                    Ok(_) => {
                        if let Some((project, name)) = select_created
                            && shell.project_event_generation == entry_generation
                        {
                            shell.switch_project(project, name, cx);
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
        outcome: ProjectListSnapshotLoadOutcome,
        cx: &mut Context<Self>,
    ) {
        tracing::info!(
            offset = outcome.offset,
            succeeded = outcome.result.is_ok(),
            "project list completion applied to the shell"
        );
        let completed_initial_load = outcome.offset == 0 && outcome.result.is_ok();
        self.project_list_loading = false;
        let mut should_refresh_inbox_count = false;
        let mut snapshot_cursor = None;
        if let Ok(snapshot) = outcome.result {
            if outcome.offset == 0 {
                snapshot_cursor = Some(snapshot.cursor);
            }
            let page = snapshot.page;
            if outcome.offset == 0 {
                self.project_items = page.projects;
            } else if outcome.offset == self.project_items.len() {
                self.project_items.extend(page.projects);
            }
            self.project_list_next_offset = page.next_offset;
            self.project_list_error = false;
            should_refresh_inbox_count = outcome.offset == 0;
        } else {
            self.project_list_error = true;
            self.inbox_count = crate::decisions::InboxCountState::Failed;
        }
        if completed_initial_load
            && self.runtime_data.is_none()
            && self.destination == AppDestination::HullConversation
            && self.snapshot.screen == AppScreen::Loading
        {
            self.snapshot = AppSnapshot::no_project();
        }
        drop(self.project_list_task.take());
        if should_refresh_inbox_count {
            self.refresh_inbox_count(cx);
        }
        if let (Some(cursor), Some(data)) = (snapshot_cursor, self.host_runtime_data())
            && self.project_list_event_task.is_none()
        {
            self.start_project_list_event_consumer(data, cursor, cx);
        }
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
        if self.selection_epochs.is_current(outcome.selection)
            && self
                .runtime_data
                .as_ref()
                .is_some_and(|data| data.project() == outcome.selection.project())
        {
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
                // Refresh the selected project's read-only sections after activation so
                // lead provisioning or a safe context failure is visible on its home.
                self.request_project_home_load(cx);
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

    fn remember_palette_focus(&mut self, window: &Window, cx: &Context<Self>) {
        self.palette_return_focus = window.focused(cx).or_else(|| {
            Some(if self.ui.roster.sidebar_overlay {
                self.overlay_focus_handle.clone()
            } else {
                self.focus_handle.clone()
            })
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
                    Ok(registry) => {
                        shell.palette_notice = registry.incomplete_discovery_warning();
                        append_prompt_commands(&mut items, registry.entries());
                    }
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
        self.project_overlay_open = false;
        self.project_overlay_return_focus = None;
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
}

fn inbox_count_project_ids(projects: &[hull_runtime::ProjectListItem]) -> Vec<ProjectId> {
    projects.iter().map(|project| project.id).collect()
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

pub(crate) fn current_increase_contrast() -> bool {
    fixture_increase_contrast(system_increase_contrast_enabled())
}

fn increase_contrast_override(value: Option<&str>, fallback: bool) -> bool {
    match value {
        Some("1") => true,
        Some("0") => false,
        _ => fallback,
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
            let queued_routine = composer.update(cx, |composer, _| composer.take_queued_routine());
            let routine_notice = composer.update(cx, |composer, _| composer.take_routine_notice());
            if let Some(notice) = routine_notice {
                shell.new_work_notice = Some(notice.clone());
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(6)).await;
                    let _ = this.update(cx, |shell, cx| {
                        if shell.new_work_notice.as_deref() == Some(notice.as_str()) {
                            shell.new_work_notice = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
                cx.notify();
            } else if let Some(started) = started {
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
                        shell.request_project_entry_load(cx);
                    }
                }
                shell.set_destination(AppDestination::Seats, cx);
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
            } else if let Some(queued) = queued_routine {
                shell.new_work_notice = Some(format!(
                    "Routine request queued for the lead in {}",
                    queued.project_name
                ));
                if shell
                    .runtime_data
                    .as_ref()
                    .is_none_or(|data| data.project() != queued.project)
                {
                    shell.reset_project_event_consumer();
                    if let Some(host) = shell.runtime_host.as_ref() {
                        shell.runtime_data =
                            Some(host.data().for_project(queued.project, queued.project_name));
                        shell.request_project_entry_load(cx);
                    }
                }
                shell.set_destination(AppDestination::Seats, cx);
                shell.pending_run_stream = None;
                shell.started_seat_to_select = Some(queued.owner.to_string());
                shell.selected_index = shell
                    .snapshot
                    .seats
                    .iter()
                    .position(|seat| seat.id == queued.owner.to_string());
                cx.notify();
            }
        }));
        self.new_work = Some(composer);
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
            self.new_work_notice = Some("Connect to Runtime before starting work".to_owned());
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

    fn open_new_work_for_seat(
        &mut self,
        seat: hull_core::SeatId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remember_new_work_focus(window, cx);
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
}
