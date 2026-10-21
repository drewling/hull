use std::env;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FixtureScreen {
    NoProject,
    Loading,
    LoadError,
    NoSeats,
    Disconnected,
    Populated,
}

impl FixtureScreen {
    fn from_env() -> Self {
        match env::var("HULL_FIXTURE_STATE").as_deref() {
            Ok("no-project") => Self::NoProject,
            Ok("loading") => Self::Loading,
            Ok("error") => Self::LoadError,
            Ok("no-seats") => Self::NoSeats,
            Ok("disconnected") => Self::Disconnected,
            _ => Self::Populated,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum SeatStatus {
    Running,
    Waiting,
    Idle,
    Failed,
    Stale,
    Human,
}

impl SeatStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Waiting => "Waiting",
            Self::Idle => "Idle",
            Self::Failed => "Failed",
            Self::Stale => "Stale",
            Self::Human => "You",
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
        }
    }
}

#[derive(Clone, Debug)]
pub struct SeatFixture {
    pub id: String,
    pub name: String,
    pub pod: Option<&'static str>,
    pub status: SeatStatus,
    pub age: &'static str,
    pub held: u8,
}

#[derive(Clone, Debug)]
pub struct FixtureSnapshot {
    pub screen: FixtureScreen,
    pub project_name: Option<&'static str>,
    pub recent_projects: Vec<&'static str>,
    pub seats: Vec<SeatFixture>,
}

/// App-local fixture adapter for deterministic shell snapshots while real-runtime wiring is pending.
/// Runtime now provides the production facade; keep fixture construction isolated so shell UI does
/// not depend on fixture state or production DTOs.
pub trait FixtureRuntime {
    fn snapshot(&self) -> FixtureSnapshot;
}

#[derive(Default)]
pub struct LocalFixtureRuntime;

impl FixtureRuntime for LocalFixtureRuntime {
    fn snapshot(&self) -> FixtureSnapshot {
        fixture_snapshot(FixtureScreen::from_env())
    }
}

pub fn fixture_snapshot(screen: FixtureScreen) -> FixtureSnapshot {
    let mut seats = if matches!(
        screen,
        FixtureScreen::Populated | FixtureScreen::Disconnected
    ) {
        fixture_seats(fixture_seat_count())
    } else {
        Vec::new()
    };
    if screen == FixtureScreen::Disconnected {
        for seat in &mut seats {
            seat.status = SeatStatus::Stale;
        }
    }
    FixtureSnapshot {
        screen,
        project_name: if screen == FixtureScreen::NoProject {
            None
        } else {
            Some("Hull")
        },
        recent_projects: if screen == FixtureScreen::NoProject {
            vec!["Hull", "OpenRig", "jcode"]
        } else {
            Vec::new()
        },
        seats,
    }
}

fn fixture_seat_count() -> usize {
    env::var("HULL_FIXTURE_SEAT_COUNT")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|count| *count > 0)
        .map_or(100, |count| count.min(1_000))
}

fn fixture_seats(count: usize) -> Vec<SeatFixture> {
    const PODS: [Option<&str>; 5] = [Some("core"), Some("ui"), Some("runtime"), Some("qa"), None];
    const STATUSES: [SeatStatus; 6] = [
        SeatStatus::Running,
        SeatStatus::Waiting,
        SeatStatus::Idle,
        SeatStatus::Failed,
        SeatStatus::Stale,
        SeatStatus::Human,
    ];

    (0..count)
        .map(|index| {
            let pod = PODS[(index / 20).min(PODS.len() - 1)];
            let status = STATUSES[index % STATUSES.len()];
            SeatFixture {
                id: format!("fixture-seat-{index:03}"),
                name: match index {
                    0 => "impl".to_owned(),
                    1 => "qa".to_owned(),
                    2 => "provider-agent-20261021-very-long-name".to_owned(),
                    _ => format!("seat-{index:03}"),
                },
                pod,
                status,
                age: match index % 4 {
                    1 => "2m",
                    2 => "1h",
                    _ => "12s",
                },
                held: if index % 13 == 0 { 2 } else { 0 },
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{SeatStatus, fixture_seats};

    #[test]
    fn fixture_roster_supports_thousand_rows() {
        let seats = fixture_seats(1_000);

        assert_eq!(seats.len(), 1_000);
        assert_eq!(seats[0].name, "impl");
        assert_eq!(seats[999].name, "seat-999");
        assert!(matches!(seats[0].status, SeatStatus::Running));
    }
}
