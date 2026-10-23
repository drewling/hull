use hull_core::{
    AttentionReason, LastActivity, SeatAttention, SeatLifecycleState, SeatViewSnapshot,
    ViewAvailability,
};
#[cfg(test)]
use std::env;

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
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Runtime snapshots do not yet identify the local user as a roster seat"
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

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Running => "●",
            Self::Waiting => "◐",
            Self::Idle => "○",
            Self::Failed => "×",
            Self::Stale => "◌",
            Self::Human => "■",
            Self::Unknown => "?",
        }
    }
}

#[derive(Clone, Debug)]
pub struct AppSeat {
    pub id: String,
    pub name: String,
    pub pod: Option<String>,
    pub status: AppSeatStatus,
    pub age: String,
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
        let seats = snapshot
            .seats
            .into_iter()
            .map(|seat| {
                let status = match seat.attention {
                    SeatAttention::NeedsAttention {
                        reason: AttentionReason::Waiting | AttentionReason::Blocked,
                    } => AppSeatStatus::Waiting,
                    SeatAttention::NeedsAttention {
                        reason: AttentionReason::Failed,
                    } => AppSeatStatus::Failed,
                    SeatAttention::NeedsAttention {
                        reason: AttentionReason::Stale,
                    } => AppSeatStatus::Stale,
                    SeatAttention::Unknown => AppSeatStatus::Unknown,
                    SeatAttention::None => {
                        match (&seat.current_run, &seat.current_task, &seat.lifecycle) {
                            (ViewAvailability::Available(Some(_)), _, _) => AppSeatStatus::Running,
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
                        }
                    }
                };
                let age = match seat.last_activity {
                    LastActivity::NeverActive => "Never active".to_owned(),
                    LastActivity::At(at) => at.as_utc().format("%Y-%m-%d %H:%M UTC").to_string(),
                    LastActivity::Unknown => "Unknown".to_owned(),
                };
                let pod = match seat.pod {
                    ViewAvailability::Available(Some(pod)) => Some(pod.to_string()),
                    _ => None,
                };
                let held = match seat.delivery.held_delivery_count {
                    ViewAvailability::Available(count) => Some(count),
                    _ => None,
                };
                AppSeat {
                    id: seat.seat.to_string(),
                    name: seat.display_name,
                    pod,
                    status,
                    age,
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

#[cfg(test)]
pub fn fixture_snapshot(screen: AppScreen) -> AppSnapshot {
    let mut seats = if matches!(screen, AppScreen::Populated | AppScreen::Disconnected) {
        fixture_seats(fixture_seat_count())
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

#[cfg(test)]
fn fixture_seat_count() -> usize {
    env::var("HULL_FIXTURE_SEAT_COUNT")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|count| *count > 0)
        .map_or(100, |count| count.min(1_000))
}

#[cfg(test)]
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
                pod: pod.map(str::to_owned),
                status,
                age: match index % 4 {
                    1 => "2m",
                    2 => "1h",
                    _ => "12s",
                }
                .to_owned(),
                held: Some(if index % 13 == 0 { 2 } else { 0 }),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{AppSeatStatus, fixture_seats};

    #[test]
    fn fixture_roster_supports_thousand_rows() {
        let seats = fixture_seats(1_000);

        assert_eq!(seats.len(), 1_000);
        assert_eq!(seats[0].name, "impl");
        assert_eq!(seats[999].name, "seat-999");
        assert!(matches!(seats[0].status, AppSeatStatus::Running));
    }
}
