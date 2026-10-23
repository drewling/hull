use hull_core::{
    AttentionReason, LastActivity, SeatAttention, SeatLifecycleState, SeatViewSnapshot,
    ViewAvailability,
};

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
        pod: pod.map(str::to_owned),
        status,
        age: age.to_owned(),
        held: Some(held),
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::{AppScreen, AppSeatStatus, fixture_seats, fixture_snapshot};

    #[test]
    fn fixture_roster_supports_thousand_rows() {
        let seats = fixture_seats(1_000);

        assert_eq!(seats.len(), 1_000);
        assert_eq!(seats[0].name, "impl");
        assert_eq!(seats[999].name, "seat-999");
        assert!(matches!(seats[0].status, AppSeatStatus::Running));
    }

    #[test]
    fn realistic_capture_roster_uses_stable_seat_ids() {
        let seats = fixture_seats(12);

        assert_eq!(seats.len(), 12);
        assert_eq!(seats[0].id, "seat-lead");
        assert_eq!(seats[4].id, "seat-impl-core");
        assert_eq!(seats[7].id, "seat-impl-ui");
        assert_eq!(
            seats
                .iter()
                .map(|seat| &seat.id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            12
        );
    }

    #[test]
    fn explicit_static_capture_states_map_to_the_requested_screen() {
        for screen in [
            AppScreen::NoProject,
            AppScreen::Loading,
            AppScreen::LoadError,
            AppScreen::NoSeats,
            AppScreen::Disconnected,
            AppScreen::Populated,
        ] {
            assert_eq!(fixture_snapshot(screen).screen, screen);
        }
    }
}
