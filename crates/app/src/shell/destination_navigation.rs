use gpui::{AppContext, Context, Window};
use hull_core::Scope;

use crate::launch::AppLaunch;
use crate::routines_view::RoutinesView;
use crate::user_model_view::UserModelView;

use super::AppShell;

#[derive(Clone, Copy, PartialEq)]
pub(in crate::shell) enum AppDestination {
    Seats,
    Inbox,
    ProjectHome,
    ProjectScope(Scope),
    Routines,
    UserModel,
    Settings,
}

impl AppDestination {
    pub(super) const fn scope(self) -> Option<Scope> {
        match self {
            Self::ProjectScope(scope) => Some(scope),
            _ => None,
        }
    }
}

pub(super) fn initial_destination(launch: &AppLaunch) -> AppDestination {
    if launch.capture_decision.is_some() {
        AppDestination::Inbox
    } else if launch.fixture.is_some() {
        AppDestination::Seats
    } else {
        AppDestination::ProjectHome
    }
}

impl AppShell {
    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shortcuts_view.is_none() {
            self.shortcuts_view =
                Some(cx.new(|cx| crate::shortcuts_view::ShortcutsView::new(window, cx)));
        }
        self.destination = AppDestination::Settings;
        self.selected_index = None;
        self.seat_view_target = None;
        if let Some(view) = &self.shortcuts_view {
            view.update(cx, |view, cx| view.focus_filter(window, cx));
        }
        cx.notify();
    }

    pub(super) fn open_routines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn open_user_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(crate) fn show_project_home(&mut self, cx: &mut Context<Self>) {
        self.destination = AppDestination::ProjectHome;
        cx.notify();
    }

    pub(super) fn initialize_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.destination == AppDestination::Inbox
            && self.inbox.is_none()
            && let Some(data) = self.runtime_data.clone()
        {
            let filter = if self.capture_answered {
                hull_runtime::DecisionInboxFilter::Answered
            } else {
                hull_runtime::DecisionInboxFilter::WaitingOnYou
            };
            let capture_retry_proposal = self.capture_retry_proposal;
            let inbox = cx.new(|cx| {
                let mut view = crate::decisions_view::DecisionsView::new(
                    data,
                    filter,
                    capture_retry_proposal,
                    window,
                    cx,
                );
                view.restore_session_snoozes(
                    self.session_snoozed_decisions.clone(),
                    self.session_snooze_undo,
                );
                view
            });
            self.inbox_subscription = Some(cx.subscribe(
                &inbox,
                |shell, _inbox, event: &crate::decisions_view::InboxCountInvalidated, cx| {
                    shell.inbox_snoozed_count = event.snoozed_count;
                    shell
                        .session_snoozed_decisions
                        .clone_from(&event.snoozed_decisions);
                    if shell
                        .session_snooze_undo
                        .is_some_and(|decision| !event.snoozed_decisions.contains(&decision))
                    {
                        shell.session_snooze_undo = None;
                    }
                    if let Some(home) = shell.project_home.as_mut() {
                        home.snoozed.clone_from(&shell.session_snoozed_decisions);
                    }
                    shell.refresh_inbox_count(cx);
                    cx.notify();
                },
            ));
            self.inbox = Some(inbox);
            if let (Some(inbox), Some(decision)) = (&self.inbox, self.capture_decision.take()) {
                inbox.update(cx, |inbox, cx| inbox.open_decision(decision, cx));
            }
            self.refresh_inbox_count(cx);
        }
    }

    pub(super) fn enter_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let already_initialized = self.inbox.is_some();
        self.destination = AppDestination::Inbox;
        self.initialize_inbox(window, cx);
        if already_initialized {
            self.refresh_inbox_count(cx);
        }
    }

    pub(super) fn open_inbox_decision(
        &mut self,
        id: hull_core::DecisionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.enter_inbox(window, cx);
        if let Some(inbox) = &self.inbox {
            inbox.update(cx, |inbox, cx| {
                inbox.open_decision(id, cx);
                inbox.focus(window, cx);
            });
        }
        cx.notify();
    }
}
