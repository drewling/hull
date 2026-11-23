use super::*;
use std::fs;

#[test]
fn team_definition_file_round_trips_authored_data_and_omits_runtime_secrets() {
    let root = tempfile::tempdir().expect("project root");
    let definition = definition();
    write_project_team_file(root.path(), &definition, None).expect("write team file");

    let path = root.path().join(TEAM_DEFINITION_FILE_PATH);
    let text = fs::read_to_string(&path).expect("read written file");
    assert!(text.contains("goal = \"Ship the project\""));
    assert!(text.contains("model_route = \"route-a\""));
    assert!(!text.contains("credential"));
    assert!(!text.contains("transcript"));
    assert_eq!(
        read_project_team_file(root.path()).status,
        ProjectTeamFileStatus::Found(definition.clone())
    );

    fs::write(
        &path,
        text.replace("name = \"Worker\"", "name = \"Edited worker\""),
    )
    .expect("edit team file");
    let ProjectTeamFileStatus::Found(edited) = read_project_team_file(root.path()).status else {
        panic!("edited team file should load");
    };
    assert_eq!(edited.seats[1].name, "Edited worker");
}

#[test]
fn missing_and_invalid_team_files_are_reported_without_replacing_invalid_bytes() {
    let root = tempfile::tempdir().expect("project root");
    let missing = read_project_team_file(root.path());
    assert_eq!(missing.status, ProjectTeamFileStatus::Missing);
    assert_eq!(
        missing.issue().expect("missing-file issue").path,
        TEAM_DEFINITION_FILE_PATH
    );

    let path = root.path().join(TEAM_DEFINITION_FILE_PATH);
    fs::create_dir_all(path.parent().expect("team file parent")).expect("create parent");
    fs::write(&path, "not = [valid TOML").expect("write malformed file");
    let invalid = read_project_team_file(root.path());
    assert!(matches!(invalid.status, ProjectTeamFileStatus::Invalid(_)));
    assert!(invalid.issue().is_some());
    assert!(matches!(
        write_project_team_file(root.path(), &definition(), invalid.expected_hash.as_ref()),
        Err(ProjectTeamFileWriteError::InvalidFile)
    ));
    assert_eq!(
        fs::read_to_string(path).expect("preserved file"),
        "not = [valid TOML"
    );
}

#[test]
fn team_file_writer_rejects_a_stale_read_without_overwriting_external_edits() {
    let root = tempfile::tempdir().expect("project root");
    let definition = definition();
    write_project_team_file(root.path(), &definition, None).expect("initial write");
    let stale = read_project_team_file(root.path());
    let path = root.path().join(TEAM_DEFINITION_FILE_PATH);
    fs::write(
        &path,
        fs::read_to_string(&path)
            .expect("existing definition")
            .replace("Portable team", "Manual edit"),
    )
    .expect("external edit");

    assert!(matches!(
        write_project_team_file(root.path(), &definition, stale.expected_hash.as_ref()),
        Err(ProjectTeamFileWriteError::Conflict)
    ));
    assert!(
        fs::read_to_string(path)
            .expect("preserved external edit")
            .contains("Manual edit")
    );
}

#[cfg(unix)]
#[test]
fn team_file_reader_and_writer_do_not_follow_a_symlink() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().expect("project root");
    let outside = tempfile::tempdir().expect("outside root");
    let path = root.path().join(TEAM_DEFINITION_FILE_PATH);
    fs::create_dir_all(path.parent().expect("team file parent")).expect("create parent");
    let outside_file = outside.path().join("team.toml");
    fs::write(&outside_file, "outside data").expect("outside file");
    symlink(&outside_file, &path).expect("team file symlink");

    let read = read_project_team_file(root.path());
    assert!(matches!(read.status, ProjectTeamFileStatus::Invalid(_)));
    assert!(read.expected_hash.is_none());
    assert!(write_project_team_file(root.path(), &definition(), None).is_err());
    assert_eq!(
        fs::read_to_string(outside_file).expect("outside bytes"),
        "outside data"
    );
}

fn definition() -> ProjectTeamDefinition {
    let lead = SeatId::new();
    let worker = SeatId::new();
    let pod = PodId::new();
    ProjectTeamDefinition {
        project: ProjectId::new(),
        name: "Portable team".to_owned(),
        project_lead_seat_id: Some(lead),
        seats: vec![
            ProjectTeamSeat {
                id: lead,
                name: "Lead".to_owned(),
                role: "lead".to_owned(),
                model: SeatModelTarget::HostDefault,
                pod: None,
            },
            ProjectTeamSeat {
                id: worker,
                name: "Worker".to_owned(),
                role: "implementer".to_owned(),
                model: SeatModelTarget::Explicit(
                    SeatModelRoute::new("route-a").expect("valid route"),
                ),
                pod: Some(pod),
            },
        ],
        pods: vec![ProjectTeamPod {
            id: pod,
            name: "Core".to_owned(),
        }],
        missions: vec![ProjectTeamMission {
            id: MissionId::new(),
            name: "First mission".to_owned(),
            goal: Some("Ship the project".to_owned()),
            done_condition: Some("Acceptance passes".to_owned()),
            slices: vec![ProjectTeamSlice {
                id: SliceId::new(),
                name: "First slice".to_owned(),
            }],
        }],
    }
}
