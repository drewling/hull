use crate::format::relative_age;
use hull_core::{
    AttentionReason, ExecutionState, LastActivity, SeatAttention, SeatView, SeatViewSnapshot,
    Timestamp, ViewAvailability,
};
use std::collections::HashMap;

#[cfg(any(test, feature = "offscreen-capture"))]
pub(crate) fn fixture_snapshot(screen: AppScreen) -> AppSnapshot {
    use AppSeatStatus::{Failed, Idle, Running, Stale, Waiting};
    let seats = if screen == AppScreen::Populated {
        [
            ("seat-lead", "lead", Some("main"), Running, "12s"),
            ("seat-architect", "architect", Some("design"), Idle, "18m"),
            (
                "seat-researcher",
                "researcher",
                Some("design"),
                Running,
                "40s",
            ),
            ("seat-designer", "designer", Some("design"), Waiting, "3m"),
            ("seat-impl-core", "impl", Some("core"), Running, "4s"),
            ("seat-impl-core-2", "impl-2", Some("core"), Failed, "7m"),
            ("seat-qa", "qa", Some("core"), Running, "1m"),
            ("seat-impl-ui", "impl", Some("ui"), Idle, "2m"),
            ("seat-reviewer", "reviewer", Some("review"), Idle, "1h"),
            (
                "seat-provider-smoke",
                "provider-smoke-20261021-a3f9",
                None,
                Stale,
                "3h",
            ),
            ("seat-docs-writer", "docs-writer", None, Idle, "2d"),
            ("seat-release-notes", "release-notes", None, Running, "22s"),
        ]
        .into_iter()
        .map(|(id, name, pod, status, age)| AppSeat {
            id: id.to_owned(),
            name: name.to_owned(),
            current_task: None,
            pod: pod.map(str::to_owned),
            status,
            age: age.to_owned(),
            activity_detail: format!("Last active {age} ago"),
        })
        .collect()
    } else {
        Vec::new()
    };
    AppSnapshot {
        screen,
        project_name: (screen != AppScreen::NoProject).then(|| "Hull".to_owned()),
        seats,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppScreen {
    NoProject,
    Loading,
    LoadError,
    NoSeats,
    Populated,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppSeatStatus {
    Running,
    Waiting,
    Idle,
    Failed,
    Stale,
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
                        let next = format!("Pod {}", pod_labels.len() + 1);
                        Some(pod_labels.entry(pod).or_insert(next).clone())
                    }
                    _ => None,
                };
                AppSeat {
                    id: seat.seat.to_string(),
                    name: seat.display_name,
                    current_task: match seat.current_task {
                        ViewAvailability::Available(Some(task)) => Some(task.title),
                        ViewAvailability::Available(None)
                        | ViewAvailability::Unavailable
                        | ViewAvailability::Unsupported
                        | ViewAvailability::Unknown => None,
                    },
                    pod,
                    status,
                    age,
                    activity_detail,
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
                && seat.execution != ExecutionState::Running =>
        {
            AppSeatStatus::Idle
        }
        SeatAttention::Unknown => AppSeatStatus::Unknown,
        SeatAttention::None if seat.execution == ExecutionState::Running => AppSeatStatus::Running,
        SeatAttention::None => match (&seat.current_run, &seat.current_task) {
            (ViewAvailability::Available(None), ViewAvailability::Available(None)) => {
                AppSeatStatus::Idle
            }
            _ => AppSeatStatus::Unknown,
        },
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

#[cfg(test)]
mod tests {
    use super::{AppSeatStatus, app_seat_status_for_view, format_last_activity};
    use hull_core::{
        ExecutionState, LastActivity, ProjectId, SeatAttention, SeatId, SeatTaskSummary, SeatView,
        TaskId, Timestamp, UsageSubject, UsageTotals, ViewAvailability,
    };

    fn no_usage() -> UsageTotals {
        UsageTotals::empty(UsageSubject::Seat(SeatId::new()))
    }

    #[test]
    fn never_active_seat_without_a_known_run_is_idle_even_when_projection_is_partial() {
        let seat = SeatView {
            project: ProjectId::new(),
            seat: SeatId::new(),
            pod: ViewAvailability::Unknown,
            display_name: "New seat".to_owned(),
            execution: ExecutionState::Idle,
            attention: SeatAttention::Unknown,
            current_task: ViewAvailability::Unknown,
            current_run: ViewAvailability::Unknown,
            route_label: ViewAvailability::Unknown,
            last_activity: LastActivity::NeverActive,
            usage: no_usage(),
        };

        assert_eq!(app_seat_status_for_view(&seat), AppSeatStatus::Idle);
    }

    #[test]
    fn seat_with_a_running_run_is_running() {
        let seat = SeatView {
            project: ProjectId::new(),
            seat: SeatId::new(),
            pod: ViewAvailability::Unknown,
            display_name: "Builder".to_owned(),
            execution: ExecutionState::Running,
            attention: SeatAttention::None,
            current_task: ViewAvailability::Available(Some(SeatTaskSummary {
                id: TaskId::new(),
                title: "Previously assigned task".to_owned(),
            })),
            current_run: ViewAvailability::Available(Some(hull_core::RunId::new())),
            route_label: ViewAvailability::Unknown,
            last_activity: LastActivity::Unknown,
            usage: no_usage(),
        };

        assert_eq!(app_seat_status_for_view(&seat), AppSeatStatus::Running);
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
}
