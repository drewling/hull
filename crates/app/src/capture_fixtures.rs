use crate::fixtures::{AppScreen, AppSeat, AppSeatStatus, AppSnapshot};

pub(crate) fn fixture_snapshot(screen: AppScreen) -> AppSnapshot {
    let seats = if matches!(screen, AppScreen::Populated | AppScreen::Disconnected) {
        realistic_fixture_seats()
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
        seats,
    }
}

fn realistic_fixture_seats() -> Vec<AppSeat> {
    use AppSeatStatus::{Failed, Human, Idle, Running, Stale, Waiting};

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
        ("seat-impl-ui", "impl", Some("ui"), Human, "2m"),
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
}
