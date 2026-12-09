use super::*;

// ponytail: checks the folder Open Terminal starts the shell in. A live PTY stalls the GPUI test
// executor, so typing `pwd` into the shell is checked in the signed Dev build instead.
#[test]
fn terminal_opens_in_each_seats_own_folder() {
    let root = TempDir::new().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (runtime, data, first_target, _, _) = catalog::scripted_model_fixture(
        root.path(),
        &executor,
        Arc::new(ScriptedProvider::new(vec![])),
    );
    let project = first_target.project.unwrap();
    let second_id = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_seat(project, second_id, "Reviewer".into(), "worker".into()))
        .unwrap();
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    for (seat, folder) in [(first_target.seat, "apps/api"), (second_id, "apps/web")] {
        std::fs::create_dir_all(root.path().join(folder)).unwrap();
        database
            .execute(
                "UPDATE seats SET working_directory_path=?2 WHERE id=?1",
                rusqlite::params![seat.to_string(), folder],
            )
            .unwrap();
    }
    for (seat, folder) in [(first_target.seat, "apps/api"), (second_id, "apps/web")] {
        let folder = std::fs::canonicalize(root.path().join(folder)).unwrap();
        let opened = executor
            .block_on(data.seat_working_directory(project, seat))
            .unwrap();
        assert_eq!(std::fs::canonicalize(opened).unwrap(), folder);
    }
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
