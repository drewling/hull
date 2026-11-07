use crate::format::relative_age;
use hull_core::{
    AttentionReason, ExecutionState, LastActivity, PodId, SeatAttention, SeatLifecycleState,
    SeatTaskSummary, SeatView, SeatViewSnapshot, Timestamp, ViewAvailability,
};
use std::collections::HashMap;

#[cfg(any(test, feature = "offscreen-capture"))]
pub(crate) use crate::capture_fixtures::fixture_snapshot;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppScreen {
    NoProject,
    Loading,
    LoadError,
    NoSeats,
    #[cfg_attr(
        not(any(test, feature = "offscreen-capture")),
        expect(
            dead_code,
            reason = "Constructed only by offscreen-capture and test fixtures"
        )
    )]
    Disconnected,
    Populated,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppSeatStatus {
    Running,
    Waiting,
    Idle,
    Failed,
    Stale,
    #[cfg_attr(
        not(any(test, feature = "offscreen-capture")),
        expect(
            dead_code,
            reason = "Human-held status is supported for presentation but not emitted by runtime seat snapshots"
        )
    )]
    Human,
    Unknown,
}

impl AppSeatStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Waiting => "Waiting",
            Self::Idle => "Idle",
            Self::Failed => "Failed",
            Self::Stale => "Stale",
            Self::Human => "You",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Debug)]
pub struct AppSeat {
    pub id: String,
    pub name: String,
    pub current_task: Option<String>,
    pub pod: Option<String>,
    pub status: AppSeatStatus,
    pub age: String,
    pub activity_detail: String,
    pub held: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct AppSnapshot {
    pub screen: AppScreen,
    pub project_name: Option<String>,
    pub seats: Vec<AppSeat>,
}

impl AppSnapshot {
    pub fn loading(project_name: String) -> Self {
        Self {
            screen: AppScreen::Loading,
            project_name: Some(project_name),
            seats: Vec::new(),
        }
    }

    pub fn load_error(project_name: String) -> Self {
        Self {
            screen: AppScreen::LoadError,
            project_name: Some(project_name),
            seats: Vec::new(),
        }
    }

    pub fn from_runtime(project_name: String, snapshot: SeatViewSnapshot) -> Self {
        if snapshot.availability != ViewAvailability::Available(()) {
            return Self::load_error(project_name);
        }
        let observed_at = Timestamp::now();
        let mut pod_labels = HashMap::new();
        let seats = snapshot
            .seats
            .into_iter()
            .map(|seat| {
                let status = app_seat_status_for_view(&seat);
                let (age, activity_detail) = format_last_activity(seat.last_activity, observed_at);
                let pod = match seat.pod {
                    ViewAvailability::Available(Some(pod)) => {
                        Some(runtime_pod_label(pod, &mut pod_labels))
                    }
                    _ => None,
                };
                let held = match seat.delivery.held_delivery_count {
                    ViewAvailability::Available(count) => Some(count),
                    _ => None,
                };
                AppSeat {
                    id: seat.seat.to_string(),
                    name: seat.display_name,
                    current_task: current_task_title(seat.current_task),
                    pod,
                    status,
                    age,
                    activity_detail,
                    held,
                }
            })
            .collect::<Vec<_>>();
        Self {
            screen: if seats.is_empty() {
                AppScreen::NoSeats
            } else {
                AppScreen::Populated
            },
            project_name: Some(project_name),
            seats,
        }
    }
}

pub(crate) fn app_seat_status_for_view(seat: &SeatView) -> AppSeatStatus {
    match seat.attention {
        SeatAttention::NeedsAttention {
            reason: AttentionReason::Waiting | AttentionReason::Blocked,
        } => AppSeatStatus::Waiting,
        SeatAttention::NeedsAttention {
            reason: AttentionReason::Failed,
        } => AppSeatStatus::Failed,
        SeatAttention::NeedsAttention {
            reason: AttentionReason::Stale,
        } => AppSeatStatus::Stale,
        SeatAttention::Unknown | SeatAttention::None
            if seat.last_activity == LastActivity::NeverActive
                && !matches!(seat.current_run, ViewAvailability::Available(Some(_)))
                && seat.delivery.execution != ExecutionState::Active =>
        {
            AppSeatStatus::Idle
        }
        SeatAttention::Unknown => AppSeatStatus::Unknown,
        SeatAttention::None if seat.delivery.execution == ExecutionState::Active => {
            AppSeatStatus::Running
        }
        SeatAttention::None => match (&seat.current_run, &seat.current_task, &seat.lifecycle) {
            (
                ViewAvailability::Available(None),
                ViewAvailability::Available(None),
                ViewAvailability::Available(
                    SeatLifecycleState::Awake
                    | SeatLifecycleState::IdlePending
                    | SeatLifecycleState::Dormant,
                ),
            ) => AppSeatStatus::Idle,
            _ => AppSeatStatus::Unknown,
        },
    }
}

fn current_task_title(current_task: ViewAvailability<Option<SeatTaskSummary>>) -> Option<String> {
    match current_task {
        ViewAvailability::Available(Some(task)) => Some(task.title),
        ViewAvailability::Available(None)
        | ViewAvailability::Unavailable
        | ViewAvailability::Unsupported
        | ViewAvailability::Unknown => None,
    }
}

fn format_last_activity(activity: LastActivity, observed_at: Timestamp) -> (String, String) {
    match activity {
        LastActivity::NeverActive => ("Not started".to_owned(), "Never active".to_owned()),
        LastActivity::At(at) => {
            let age = relative_age(
                observed_at
                    .as_utc()
                    .signed_duration_since(at.as_utc())
                    .num_seconds(),
            );
            let detail = format!("Last active {}", at.as_utc().format("%Y-%m-%d %H:%M UTC"));
            (age, detail)
        }
        LastActivity::Unknown => (String::new(), "Activity time unavailable".to_owned()),
    }
}

fn runtime_pod_label(pod: PodId, labels: &mut HashMap<PodId, String>) -> String {
    let next = format!("Pod {}", labels.len() + 1);
    labels.entry(pod).or_insert(next).clone()
}

#[cfg(test)]
mod tests {
    use super::{
        AppSeatStatus, app_seat_status_for_view, current_task_title, format_last_activity,
        runtime_pod_label,
    };
    use hull_core::{
        DeliveryGuardState, DeliveryPolicy, ExecutionState, LastActivity, PodId, ProjectId,
        QuiescenceState, SeatAttention, SeatDeliveryControl, SeatId, SeatLifecycleState,
        SeatTaskSummary, SeatView, TaskId, Timestamp, ViewAvailability,
    };

    #[test]
    fn never_active_seat_without_a_known_run_is_idle_even_when_projection_is_partial() {
        let seat = SeatView {
            project: ProjectId::new(),
            seat: SeatId::new(),
            pod: ViewAvailability::Unknown,
            generation: ViewAvailability::Unknown,
            display_name: "New seat".to_owned(),
            lifecycle: ViewAvailability::Unknown,
            attention: SeatAttention::Unknown,
            current_task: ViewAvailability::Unknown,
            current_run: ViewAvailability::Unknown,
            route_label: ViewAvailability::Unknown,
            last_activity: LastActivity::NeverActive,
            usage: ViewAvailability::Unknown,
            delivery: SeatDeliveryControl {
                desired_policy: ViewAvailability::Available(DeliveryPolicy::Automatic),
                effective_guard: DeliveryGuardState::Unknown,
                execution: ExecutionState::Unknown,
                quiescence: QuiescenceState::Unknown,
                control_revision: ViewAvailability::Unknown,
                held_delivery_count: ViewAvailability::Unknown,
                reason: None,
            },
        };

        assert_eq!(app_seat_status_for_view(&seat), AppSeatStatus::Idle);
    }

    #[test]
    fn persisted_running_row_is_unknown_until_runtime_observes_local_execution() {
        let mut seat = SeatView {
            project: ProjectId::new(),
            seat: SeatId::new(),
            pod: ViewAvailability::Unknown,
            generation: ViewAvailability::Unknown,
            display_name: "Builder".to_owned(),
            lifecycle: ViewAvailability::Available(SeatLifecycleState::Awake),
            attention: SeatAttention::None,
            current_task: ViewAvailability::Available(Some(SeatTaskSummary {
                id: TaskId::new(),
                title: "Previously assigned task".to_owned(),
            })),
            current_run: ViewAvailability::Available(Some(hull_core::RunId::new())),
            route_label: ViewAvailability::Unknown,
            last_activity: LastActivity::Unknown,
            usage: ViewAvailability::Unknown,
            delivery: SeatDeliveryControl {
                desired_policy: ViewAvailability::Available(DeliveryPolicy::Automatic),
                effective_guard: DeliveryGuardState::Unknown,
                execution: ExecutionState::Unknown,
                quiescence: QuiescenceState::Unknown,
                control_revision: ViewAvailability::Unknown,
                held_delivery_count: ViewAvailability::Unknown,
                reason: None,
            },
        };

        assert_eq!(app_seat_status_for_view(&seat), AppSeatStatus::Unknown);

        seat.delivery.execution = ExecutionState::Active;
        assert_eq!(app_seat_status_for_view(&seat), AppSeatStatus::Running);
    }

    #[test]
    fn current_task_title_preserves_available_title_and_does_not_invent_unknown_work() {
        assert_eq!(
            current_task_title(ViewAvailability::Available(Some(SeatTaskSummary {
                id: TaskId::new(),
                title: "Ship the seat task projection".to_owned(),
            }))),
            Some("Ship the seat task projection".to_owned())
        );
        for unavailable in [
            ViewAvailability::Available(None),
            ViewAvailability::Unavailable,
            ViewAvailability::Unsupported,
            ViewAvailability::Unknown,
        ] {
            assert_eq!(current_task_title(unavailable), None);
        }
    }

    #[test]
    fn activity_detail_keeps_full_timestamp_and_explicit_unknown_states() {
        let observed_at = Timestamp::now();
        let (age, detail) = format_last_activity(LastActivity::At(observed_at), observed_at);
        assert_eq!(age, "now");
        assert_eq!(
            detail,
            format!(
                "Last active {}",
                observed_at.as_utc().format("%Y-%m-%d %H:%M UTC")
            )
        );
        let never = format_last_activity(LastActivity::NeverActive, observed_at);
        assert_eq!(never, ("Not started".to_owned(), "Never active".to_owned()));
        assert_eq!(
            format_last_activity(LastActivity::Unknown, observed_at),
            (String::new(), "Activity time unavailable".to_owned())
        );
    }

    #[test]
    fn runtime_pod_labels_are_short_stable_and_first_seen_ordered() {
        let mut labels = std::collections::HashMap::new();
        let first = PodId::new();
        let second = PodId::new();

        assert_eq!(runtime_pod_label(first, &mut labels), "Pod 1");
        assert_eq!(runtime_pod_label(second, &mut labels), "Pod 2");
        assert_eq!(runtime_pod_label(first, &mut labels), "Pod 1");
        assert_eq!(runtime_pod_label(second, &mut labels), "Pod 2");
    }
}
