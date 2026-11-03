use crate::fixtures::{AppScreen, AppSeat, AppSeatStatus, AppSnapshot};

pub(crate) fn fixture_snapshot(screen: AppScreen) -> AppSnapshot {
    let seats = if matches!(screen, AppScreen::Populated | AppScreen::Disconnected) {
        realistic_fixture_seats()
    } else {
        Vec::new()
    };
    fixture_snapshot_from_seats(screen, seats)
}

#[cfg(test)]
pub(crate) fn fixture_snapshot_with_seat_count(
    screen: AppScreen,
    seat_count: usize,
) -> AppSnapshot {
    let seats = if matches!(screen, AppScreen::Populated | AppScreen::Disconnected) {
        fixture_seats(seat_count)
    } else {
        Vec::new()
    };
    fixture_snapshot_from_seats(screen, seats)
}

fn fixture_snapshot_from_seats(screen: AppScreen, mut seats: Vec<AppSeat>) -> AppSnapshot {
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
fn fixture_seats(count: usize) -> Vec<AppSeat> {
    realistic_fixture_seats().into_iter().take(count).collect()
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
