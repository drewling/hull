//! Stop team cancels a project's runs and drops messages waiting for its seats.

use super::{AppShell, Context, Window};
pub(crate) use crate::sidebar::StopTeamState;
use crate::toast_stack::ToastWindowExt as _;
use crate::view_model::{AppSeatStatus, app_seat_status_for_view};

struct StopTeamToast;

/// Tooltip for every Stop team control.
pub(crate) const STOP_TEAM_TOOLTIP: &str = "Stop every seat and drop waiting messages";

impl AppShell {
    pub(crate) fn stop_team_state(&self) -> StopTeamState {
        let Some(project) = self.runtime_data.as_ref().map(|data| data.project()) else {
            return StopTeamState::Hidden;
        };
        if self.stop_team_tasks.contains_key(&project) {
            return StopTeamState::Stopping(project);
        }
        let running = self.snapshot.seats.iter().any(|seat| {
            seat.project == project && app_seat_status_for_view(seat) == AppSeatStatus::Running
        });
        if running {
            StopTeamState::Ready(project)
        } else {
            StopTeamState::Hidden
        }
    }

    /// Stops the open project's team; does nothing unless a seat there is running.
    pub(crate) fn stop_team(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let StopTeamState::Ready(project) = self.stop_team_state() else {
            return;
        };
        self.stop_project_team(project, window, cx);
    }

    pub(super) fn stop_project_team(
        &mut self,
        project: hull_core::ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stop_team_tasks.contains_key(&project) {
            return;
        }
        let Some(data) = self.host_runtime_data() else {
            return;
        };
        window.remove_toast::<StopTeamToast>(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = data.stop_project(project).await;
            // The window can close while the team stops.
            this.update_in(cx, |shell, window, cx| {
                shell.stop_team_tasks.remove(&project);
                if let Err(error) = result {
                    tracing::warn!(%project, %error, "failed to stop team");
                    window.push_toast(
                        crate::toast_stack::Notice::error()
                            .id::<StopTeamToast>()
                            .message("Couldn't stop the team. Try again.")
                            .with_dismiss("stop-team-error-dismiss"),
                        cx,
                    );
                }
                shell.sync_sidebar(cx);
                cx.notify();
            })
            .ok();
        });
        self.stop_team_tasks.insert(project, task);
        self.sync_sidebar(cx);
        cx.notify();
    }
}
