use super::super::initial_destination;
use super::*;
use crate::launch::AppLaunch;

#[test]
fn clean_launch_opens_hull_chat() {
    let launch = AppLaunch {
        data_dir: None,
        fixture: None,
    };
    assert!(matches!(
        initial_destination(&launch),
        AppDestination::HullConversation
    ));
}

#[test]
fn capture_launch_preserves_fixture_destination() {
    let launch = AppLaunch {
        data_dir: None,
        fixture: Some(crate::fixtures::fixture_snapshot(
            crate::fixtures::AppScreen::Populated,
        )),
    };
    assert!(matches!(
        initial_destination(&launch),
        AppDestination::Seats
    ));
}

#[test]
fn destination_preferences_preserve_existing_settings() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("preferences.json");
    std::fs::write(&path, r#"{"hold_to_talk":false}"#).unwrap();
    let saved = SavedDestination {
        destination: AppDestination::Seats,
        project: Some(ProjectId::new()),
        seat: Some(SeatId::new()),
    };
    save_destination(&path, &saved).unwrap();
    assert_eq!(load_destination(&path).unwrap(), Some(saved));
    assert_eq!(
        crate::voice_preferences::read_preferences(&path).unwrap()["hold_to_talk"],
        false
    );
}

#[test]
fn project_free_screens_restore_without_selecting_a_project() {
    let directory = tempfile::tempdir().unwrap();
    let host = crate::runtime_data::RuntimeHost::start_at(directory.path().to_path_buf()).unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for destination in [
        AppDestination::HullConversation,
        AppDestination::Inbox,
        AppDestination::Settings,
        AppDestination::AwayBriefing,
    ] {
        let saved = SavedDestination {
            destination,
            project: None,
            seat: None,
        };
        let (project, seat) = executor
            .block_on(resolve_destination(&host.data(), &saved))
            .unwrap();
        assert!(project.is_none());
        assert!(seat.is_none());
    }
}

#[test]
fn restored_seat_requires_its_project_and_seat_to_exist() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("preferences.json");
    let host = crate::runtime_data::RuntimeHost::start_at(directory.path().to_path_buf()).unwrap();
    let project = crate::runtime_data::test_support::create_host_project(&host);
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let selection = super::super::ProjectSelection::new(project.project(), CommandId::new());
    let snapshot = executor
        .block_on(project.load_project(selection))
        .result
        .unwrap();
    let seat = snapshot.seats.first().unwrap().seat;
    let mut saved = SavedDestination {
        destination: AppDestination::Seats,
        project: Some(project.project()),
        seat: Some(seat),
    };
    save_destination(&path, &saved).unwrap();
    let restored = load_destination(&path).unwrap().unwrap();
    let (restored_project, restored_seats) = executor
        .block_on(resolve_destination(&host.data(), &restored))
        .unwrap();
    assert_eq!(restored_project.unwrap().project(), project.project());
    assert!(
        restored_seats
            .unwrap()
            .seats
            .iter()
            .any(|item| item.seat == seat)
    );
    saved.seat = Some(SeatId::new());
    assert!(
        executor
            .block_on(resolve_destination(&host.data(), &saved))
            .is_none()
    );
    saved.project = Some(ProjectId::new());
    assert!(
        executor
            .block_on(resolve_destination(&host.data(), &saved))
            .is_none()
    );
    saved.project = Some(project.project());
    saved.seat = Some(seat);
    std::fs::remove_dir_all(directory.path().join("test-project")).unwrap();
    assert!(
        executor
            .block_on(resolve_destination(&host.data(), &saved))
            .is_none()
    );
}
