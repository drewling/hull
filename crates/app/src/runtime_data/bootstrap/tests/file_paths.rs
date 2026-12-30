use super::fixtures::ComposerStartFixture;
use hull_core::SeatId;
use hull_runtime::ShutdownMode;
use rusqlite::params;
use std::path::PathBuf;

#[test]
fn seat_file_paths_use_the_saved_working_directory() {
    let fixture = ComposerStartFixture::new();
    let seat = SeatId::new();
    let directory = fixture.root.join("nested");
    let file = directory.join("note.md");
    std::fs::create_dir(&directory).unwrap();
    std::fs::write(&file, "saved working directory").unwrap();
    fixture
        .executor
        .block_on(fixture.runtime.create_seat(
            fixture.project,
            seat,
            "File worker".into(),
            "worker".into(),
        ))
        .unwrap();
    rusqlite::Connection::open(fixture.root.join("hull.sqlite"))
        .unwrap()
        .execute(
            "UPDATE seats SET working_directory_path=?3 WHERE project_id=?1 AND id=?2",
            params![fixture.project.to_string(), seat.to_string(), "nested"],
        )
        .unwrap();

    let (path, folders) = fixture.executor.block_on(
        fixture
            .data
            .host_data()
            .resolve_seat_path(Some((fixture.project, seat)), PathBuf::from("note.md")),
    );

    assert_eq!(path.unwrap(), std::fs::canonicalize(file).unwrap());
    assert!(folders.is_some());
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
