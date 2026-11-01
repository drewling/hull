use crate::format::relative_age;
use hull_core::{
    AttentionReason, ExecutionState, LastActivity, PodId, SeatAttention, SeatLifecycleState,
    SeatTaskSummary, SeatView, SeatViewSnapshot, Timestamp, ViewAvailability,
};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppScreen {
    NoProject,
    Loading,
    LoadError,
    NoSeats,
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
    pub recent_projects: Vec<String>,
    pub seats: Vec<AppSeat>,
}

impl AppSnapshot {
    pub fn loading(project_name: String) -> Self {
        Self {
            screen: AppScreen::Loading,
            project_name: Some(project_name),
            recent_projects: Vec::new(),
            seats: Vec::new(),
        }
    }

    pub fn load_error(project_name: String) -> Self {
        Self {
            screen: AppScreen::LoadError,
            project_name: Some(project_name),
            recent_projects: Vec::new(),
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
            recent_projects: Vec::new(),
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
pub fn fixture_snapshot(screen: AppScreen) -> AppSnapshot {
    fixture_snapshot_with_seat_count(screen, 12)
}

pub fn fixture_snapshot_with_seat_count(screen: AppScreen, seat_count: usize) -> AppSnapshot {
    let mut seats = if matches!(screen, AppScreen::Populated | AppScreen::Disconnected) {
        fixture_seats(seat_count)
    } else {
        Vec::new()
    };
    if screen == AppScreen::Disconnected {
        for seat in &mut seats {
            seat.status = AppSeatStatus::Stale;
        }
    }
    AppSnapshot {
        screen,
        project_name: if screen == AppScreen::NoProject {
            None
        } else {
            Some("Hull".to_owned())
        },
        recent_projects: if screen == AppScreen::NoProject {
            vec!["Hull".to_owned(), "OpenRig".to_owned(), "jcode".to_owned()]
        } else {
            Vec::new()
        },
        seats,
    }
}

fn fixture_seats(count: usize) -> Vec<AppSeat> {
    const PODS: [Option<&str>; 5] = [Some("core"), Some("ui"), Some("runtime"), Some("qa"), None];
    const STATUSES: [AppSeatStatus; 6] = [
        AppSeatStatus::Running,
        AppSeatStatus::Waiting,
        AppSeatStatus::Idle,
        AppSeatStatus::Failed,
        AppSeatStatus::Stale,
        AppSeatStatus::Human,
    ];

    if count == 12 {
        return realistic_fixture_seats();
    }

    (0..count)
        .map(|index| {
            let pod = PODS[(index / 20).min(PODS.len() - 1)];
            let status = STATUSES[index % STATUSES.len()];
            AppSeat {
                id: format!("fixture-seat-{index:03}"),
                name: match index {
                    0 => "impl".to_owned(),
                    1 => "qa".to_owned(),
                    2 => "provider-agent-20261021-very-long-name".to_owned(),
                    _ => format!("seat-{index:03}"),
                },
                current_task: None,
                pod: pod.map(str::to_owned),
                status,
                age: match index % 4 {
                    1 => "2m",
                    2 => "1h",
                    _ => "12s",
                }
                .to_owned(),
                activity_detail: match index % 4 {
                    1 => "Last active 2 minutes ago",
                    2 => "Last active 1 hour ago",
                    _ => "Last active 12 seconds ago",
                }
                .to_owned(),
                held: Some(if index % 13 == 0 { 2 } else { 0 }),
            }
        })
        .collect()
}

fn realistic_fixture_seats() -> Vec<AppSeat> {
    use AppSeatStatus::{Failed, Human, Idle, Running, Stale, Waiting};

    [
        ("seat-lead", "lead", Some("main"), Running, "12s", 0),
        (
            "seat-architect",
            "architect",
            Some("design"),
            Idle,
            "18m",
            0,
        ),
        (
            "seat-researcher",
            "researcher",
            Some("design"),
            Running,
            "40s",
            0,
        ),
        (
            "seat-designer",
            "designer",
            Some("design"),
            Waiting,
            "3m",
            0,
        ),
        ("seat-impl-core", "impl", Some("core"), Running, "4s", 2),
        ("seat-impl-core-2", "impl-2", Some("core"), Failed, "7m", 0),
        ("seat-qa", "qa", Some("core"), Running, "1m", 0),
        ("seat-impl-ui", "impl", Some("ui"), Human, "2m", 0),
        ("seat-reviewer", "reviewer", Some("review"), Idle, "1h", 0),
        (
            "seat-provider-smoke",
            "provider-smoke-20261021-a3f9",
            None,
            Stale,
            "3h",
            0,
        ),
        ("seat-docs-writer", "docs-writer", None, Idle, "2d", 0),
        (
            "seat-release-notes",
            "release-notes",
            None,
            Running,
            "22s",
            0,
        ),
    ]
    .into_iter()
    .map(|(id, name, pod, status, age, held)| AppSeat {
        id: id.to_owned(),
        name: name.to_owned(),
        current_task: None,
        pod: pod.map(str::to_owned),
        status,
        age: age.to_owned(),
        activity_detail: format!("Last active {age} ago"),
        held: Some(held),
    })
    .collect()
}

#[cfg(test)]
mod tests {
    
    
















}
