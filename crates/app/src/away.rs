use gpui::{
    Context, EventEmitter, IntoElement, ParentElement as _, Styled as _, Task, div, prelude::*, px,
};
use gpui_kit::TestSupportExt as _;
use hull_core::ProjectListItem;
use hull_core::{
    AwayInterval, AwayIntervalId, AwayPolicy, BriefingItem, DecisionId, PresenceMode, ProjectId,
};

use std::rc::Rc;

use crate::runtime_data::RuntimeHostData;
use footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};

const AWAY_BADGE_WIDTH: f32 = 112.0;

pub(crate) mod footer;
mod paging;
mod rendering;
mod requests;

pub(crate) fn status_badge(cx: &gpui::App) -> impl IntoElement {
    use crate::theme::ActiveHullTheme as _;
    use gpui_component::{Icon, IconName};
    let theme = cx.hull_theme();
    div()
        .id("away-status")
        .role(gpui::Role::Status)
        .aria_label("Away is on")
        .w(px(AWAY_BADGE_WIDTH))
        .h(px(crate::theme::CONTROL_HEIGHT))
        .rounded_full()
        .border_1()
        .border_color(theme.accent.opacity(0.4))
        .bg(theme.accent.opacity(0.04))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(crate::theme::spacing::XS))
        .text_size(px(crate::theme::META_SIZE))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.accent)
        .child(Icon::new(IconName::Moon).size(px(crate::theme::INLINE_ICON_SIZE)))
        .child("Away is on")
        .test_support()
}

pub(crate) struct AwayPageNotice;

/// What the shell does for the view: show it, close it, or open what a row points at.
pub(crate) enum AwayEvent {
    ShowBriefing,
    Dismissed,
    BriefingFailed(Rc<()>),
    BriefingPageFailed(Rc<()>),
    OpenDecision {
        project: Option<ProjectId>,
        decision: DecisionId,
    },
    OpenProject {
        id: ProjectId,
        name: String,
    },
}

#[derive(Default, PartialEq, Eq)]
enum Work {
    #[default]
    Idle,
    LoadingPolicy,
    UpdatingPresence,
}

#[derive(Default, PartialEq, Eq)]
pub(crate) enum Returned {
    #[default]
    Unchecked,
    Loading,
    Checked,
}

/// The Away switch and the briefing of the latest returned interval. One task owns every read, so a
/// newer request drops the older one.
#[derive(Default)]
pub(crate) struct AwayView {
    data: Option<RuntimeHostData>,
    projects: Vec<ProjectListItem>,
    policy: Option<AwayPolicy>,
    work: Work,
    status_error: Option<String>,
    pub(crate) interval: Option<AwayInterval>,
    pub(crate) returned: Returned,
    briefing_loaded: bool,
    pub(crate) items: Vec<BriefingItem>,
    briefing_loading: bool,
    next_cursor: Option<String>,
    page_loading: bool,
    page_failure: Option<Rc<()>>,
    page_failure_dismissed: bool,
    page_refresh_required: bool,
    page_first_new: Option<String>,
    page_identity: Rc<()>,
    page_focus: Option<gpui::FocusHandle>,
    page_focus_request: Option<tokio_util::sync::CancellationToken>,
    pub(crate) briefing_failure: Option<Rc<()>>,
    /// The user asked to return; cleared when they navigate elsewhere before the return lands.
    returning: bool,
    open_on_return: Option<AwayIntervalId>,
    focus_done_pending: bool,
    done_focus_request: Option<tokio_util::sync::CancellationToken>,
    scroll: gpui::ScrollHandle,
    task: Option<Task<()>>,
}

impl EventEmitter<AwayEvent> for AwayView {}

impl AwayView {
    pub(crate) fn set_projects(&mut self, projects: &[ProjectListItem]) {
        self.projects = projects.to_vec();
    }

    /// Starts over on a new host, keeping whether the briefing is on screen.
    pub(crate) fn connect(
        &mut self,
        data: RuntimeHostData,
        briefing_open: bool,
        cx: &mut Context<Self>,
    ) {
        self.leave_briefing();
        *self = Self {
            data: Some(data),
            projects: std::mem::take(&mut self.projects),
            focus_done_pending: briefing_open,
            work: Work::LoadingPolicy,
            ..Self::default()
        };
        self.start(requests::Stage::Policy, cx);
        cx.notify();
    }

    /// The briefing was asked for: focus Done and read it again if nothing usable is loaded.
    pub(crate) fn show(&mut self, window: &gpui::Window, cx: &mut Context<Self>) {
        use crate::toast_stack::ToastWindowExt as _;

        self.focus_done_pending = true;
        if let Some(failure) = &self.page_failure
            && !self.page_failure_dismissed
            && !window.has_toast::<AwayPageNotice>(cx)
        {
            cx.emit(AwayEvent::BriefingPageFailed(failure.clone()));
        }
        if let Some(failure) = &self.briefing_failure
            && !window.has_toast::<Self>(cx)
        {
            cx.emit(AwayEvent::BriefingFailed(failure.clone()));
        }
        let needs_load = self.work == Work::Idle
            && self.returned != Returned::Loading
            && self.briefing_failure.is_none()
            && (self.interval.is_none() || !self.briefing_loaded);
        if needs_load {
            self.load_briefing(cx);
        }
        cx.notify();
    }

    pub(crate) fn leave_briefing(&mut self) {
        self.page_identity = Rc::new(());
        self.focus_done_pending = false;
        if let Some(request) = self.done_focus_request.take() {
            request.cancel();
        }
        if let Some(request) = self.page_focus_request.take() {
            request.cancel();
        }
    }

    /// Leaving for another screen withdraws a pending "open the briefing on return".
    pub(crate) fn cancel_return(&mut self) {
        self.returning = false;
        self.open_on_return = None;
    }

    pub(crate) fn is_away(&self) -> bool {
        self.policy
            .as_ref()
            .is_some_and(|policy| policy.mode == PresenceMode::Away)
    }

    pub(crate) fn footer_state(&self) -> AwayFooterState {
        let status = if self.work == Work::LoadingPolicy
            || self.policy.is_none() && self.status_error.is_none()
        {
            AwayFooterStatus::Loading
        } else {
            match self.policy.as_ref().map(|policy| policy.mode) {
                Some(PresenceMode::Present) => AwayFooterStatus::Present,
                Some(PresenceMode::Away) => AwayFooterStatus::Away,
                None => AwayFooterStatus::Unavailable,
            }
        };
        let briefing = if self.briefing_failure.is_some() || self.interval.is_some() {
            AwayBriefingState::Available
        } else {
            AwayBriefingState::Hidden
        };
        AwayFooterState {
            status,
            busy: self.work != Work::Idle,
            briefing,
        }
    }

    pub(crate) fn fail_briefing(&mut self, cx: &mut Context<Self>) {
        let failure = Rc::new(());
        self.briefing_failure = Some(failure.clone());
        cx.emit(AwayEvent::BriefingFailed(failure));
    }

    fn clear_loaded(&mut self) {
        self.interval = None;
        self.briefing_loaded = false;
        self.next_cursor = None;
        self.page_loading = false;
        self.page_failure = None;
        self.page_refresh_required = false;
        self.page_first_new = None;
        self.page_identity = Rc::new(());
        self.items.clear();
    }

    /// Only the interval the user just returned from may open the briefing by itself.
    fn matches_return(&self, interval: &AwayInterval) -> bool {
        self.open_on_return
            .is_none_or(|id| interval.id == id && interval.ended.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    async fn scrolling_to_briefing_end_keeps_failed_page_retry_available(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{AppContext as _, Modifiers, ScrollDelta, ScrollWheelEvent, point, px, size};
        use hull_core::{AwayPolicyRevision, BriefingKind, Timestamp};

        cx.executor().allow_parking();
        cx.update(crate::theme::init_test_app);
        let root = tempfile::tempdir().unwrap();
        let executor = tokio::runtime::Runtime::new().unwrap();
        let runtime = executor
            .block_on(hull_runtime::Runtime::open_local(root.path()))
            .unwrap();
        let data = crate::runtime_data::RuntimeHostData::for_test(
            runtime,
            executor.handle().clone(),
            hull_core::ProjectId::new(),
            hull_runtime::HostProviderRouteSettings::default(),
        );
        let fixture = AwayView {
            data: Some(data),
            interval: Some(AwayInterval {
                id: AwayIntervalId::new(),
                policy_revision: AwayPolicyRevision::FIRST,
                started_at: Timestamp::now(),
                ended: None,
            }),
            briefing_loaded: true,
            items: (0..24)
                .map(|index| BriefingItem {
                    id: format!("update-{index}"),
                    occurred_at: Timestamp::now(),
                    project: None,
                    kind: BriefingKind::WorkCompleted,
                    task: None,
                    decision: None,
                    run: None,
                    seat: None,
                    summary: Some(format!("Update {index}")),
                    detail: None,
                    reason: None,
                    evidence: Vec::new(),
                })
                .collect(),
            next_cursor: Some("invalid-continuation".into()),
            ..AwayView::default()
        };
        let slot = Rc::new(std::cell::RefCell::new(None));
        let mounted = slot.clone();
        let (_, window) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|_| fixture);
            *mounted.borrow_mut() = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = slot.borrow().clone().unwrap();
        window.simulate_resize(size(px(760.), px(480.)));
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(view.read(cx).page_failure.is_none());
            assert!(!view.read(cx).page_loading);
        });
        window.simulate_event(ScrollWheelEvent {
            position: point(px(400.), px(300.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-10000.))),
            modifiers: Modifiers::default(),
            ..Default::default()
        });
        window
            .condition(&view, |view, _| view.page_failure.is_some())
            .await;
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let first = view.read(cx).page_failure.clone().unwrap();
            view.update(cx, |view, cx| {
                assert!(
                    !view.retry_page(&Rc::new(()), cx),
                    "stale retry must not start a request"
                );
                view.dismiss_page_failure(&Rc::new(()), cx);
                assert!(
                    !view.page_failure_dismissed,
                    "stale dismiss must not hide recovery"
                );
                view.dismiss_page_failure(&first, cx);
                assert!(
                    view.page_failure_dismissed,
                    "dismissal retains contextual retry"
                );
            });
            for _ in 0..3 {
                window.draw(cx).clear(cx);
            }
            assert!(
                view.read(cx)
                    .page_failure
                    .as_ref()
                    .is_some_and(|failure| Rc::ptr_eq(failure, &first))
            );
            let controls = gpui_kit::base::test_support::snapshots(window);
            assert!(controls.iter().any(|item| item.label() == Some("Retry")));
            assert!(
                !controls
                    .iter()
                    .any(|item| item.label() == Some("Load more"))
            );
        });
    }

    #[gpui::test]
    fn briefing_sections_expose_only_populated_headings(cx: &mut gpui::TestAppContext) {
        use hull_core::{AwayPolicyRevision, BriefingKind, Timestamp};
        cx.update(crate::theme::init_test_app);
        let item = |id: &str, kind| BriefingItem {
            id: id.to_owned(),
            occurred_at: Timestamp::now(),
            project: None,
            kind,
            task: None,
            decision: None,
            run: None,
            seat: None,
            summary: Some(id.to_owned()),
            detail: None,
            reason: None,
            evidence: Vec::new(),
        };
        let fixture = AwayView {
            interval: Some(AwayInterval {
                id: AwayIntervalId::new(),
                policy_revision: AwayPolicyRevision::FIRST,
                started_at: Timestamp::now(),
                ended: None,
            }),
            briefing_loaded: true,
            items: vec![
                item("waiting", BriefingKind::Waiting),
                item("update", BriefingKind::WorkCompleted),
            ],
            ..AwayView::default()
        };
        let (view, window) = cx.add_window_view(move |_, _| fixture);
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let headings = gpui_kit::base::test_support::snapshots(window);
            let heading = |label| {
                headings
                    .iter()
                    .find(|item| {
                        item.role() == Some(gpui::Role::Heading) && item.label() == Some(label)
                    })
                    .expect("section heading")
                    .bounds()
            };
            assert!(
                heading("Waiting").top() < heading("Updates").top(),
                "headings remain in section order"
            );
            view.update(cx, |view, cx| {
                view.items.retain(|item| item.kind == BriefingKind::Waiting);
                cx.notify();
            });
            window.draw(cx).clear(cx);
            let items = gpui_kit::base::test_support::snapshots(window);
            assert!(
                items
                    .iter()
                    .any(|item| item.role() == Some(gpui::Role::Heading)
                        && item.label() == Some("Waiting"))
            );
            assert!(
                !items.iter().any(|item| item.label() == Some("Updates")),
                "empty section has no heading"
            );
        });
    }

    #[test]
    fn briefing_project_destination_requires_a_matching_list_entry() {
        let visible_project = ProjectId::new();
        let projects = vec![ProjectListItem {
            id: visible_project,
            name: "Visible project".to_owned(),
            root: "/project".into(),
            created_at: hull_core::Timestamp::now(),
            order: 0,
            archived_at: None,
        }];

        assert_eq!(
            rendering::project_named(visible_project, &projects)
                .map(|project| project.name.as_str()),
            Some("Visible project")
        );
        assert!(rendering::project_named(ProjectId::new(), &projects).is_none());
    }

    #[test]
    fn return_intent_matches_only_the_exact_ended_interval() {
        let id = AwayIntervalId::new();
        let state = AwayView {
            open_on_return: Some(id),
            ..AwayView::default()
        };
        let interval = |id, ended: bool| AwayInterval {
            id,
            policy_revision: hull_core::AwayPolicyRevision::FIRST,
            started_at: hull_core::Timestamp::now(),
            ended: ended.then(|| hull_core::AwayIntervalEnd {
                returned_at: hull_core::Timestamp::now(),
                policy_revision: hull_core::AwayPolicyRevision::FIRST,
            }),
        };

        assert!(state.matches_return(&interval(id, true)));
        assert!(!state.matches_return(&interval(AwayIntervalId::new(), true)));
        assert!(!state.matches_return(&interval(id, false)));
    }
}
