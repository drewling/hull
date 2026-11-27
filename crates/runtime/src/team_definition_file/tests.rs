use super::*;
use crate::{Runtime, ShutdownMode, project_root::BoundProjectRoot};
use hull_core::ProjectId;
use hull_store::Store;
use std::fs;
use tempfile::TempDir;

#[test]
fn team_definition_file_round_trips_authored_data_and_omits_runtime_secrets() {
    let root = tempfile::tempdir().expect("project root");
    let definition = definition();
    write_project_team_file(&bound_root(root.path()), &definition, None).expect("write team file");

    let path = root.path().join(TEAM_DEFINITION_FILE_PATH);
    let text = fs::read_to_string(&path).expect("read written file");
    assert!(text.contains("goal = \"Ship the project\""));
    assert!(text.contains("model_route = \"route-a\""));
    assert!(text.contains("icon = \"terminal\""));
    assert!(text.contains("role_prompt = \"Build carefully.\""));
    assert!(!text.contains("credential"));
    assert!(!text.contains("transcript"));
    assert_eq!(
        read_project_team_file(&bound_root(root.path())).status,
        ProjectTeamFileStatus::Found(definition.clone())
    );

    fs::write(
        &path,
        text.replace("name = \"Worker\"", "name = \"Edited worker\""),
    )
    .expect("edit team file");
    let ProjectTeamFileStatus::Found(edited) =
        read_project_team_file(&bound_root(root.path())).status
    else {
        panic!("edited team file should load");
    };
    assert_eq!(edited.seats[1].name, "Edited worker");
}

#[test]
fn missing_and_invalid_team_files_are_reported_without_replacing_invalid_bytes() {
    let root = tempfile::tempdir().expect("project root");
    let missing = read_project_team_file(&bound_root(root.path()));
    assert_eq!(missing.status, ProjectTeamFileStatus::Missing);
    assert_eq!(
        missing.issue().expect("missing-file issue").path,
        TEAM_DEFINITION_FILE_PATH
    );

    let path = root.path().join(TEAM_DEFINITION_FILE_PATH);
    fs::create_dir_all(path.parent().expect("team file parent")).expect("create parent");
    fs::write(&path, "not = [valid TOML").expect("write malformed file");
    let invalid = read_project_team_file(&bound_root(root.path()));
    assert!(matches!(invalid.status, ProjectTeamFileStatus::Invalid(_)));
    assert!(invalid.issue().is_some());
    assert!(matches!(
        write_project_team_file(
            &bound_root(root.path()),
            &definition(),
            invalid.expected_hash.as_ref()
        ),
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
    write_project_team_file(&bound_root(root.path()), &definition, None).expect("initial write");
    let stale = read_project_team_file(&bound_root(root.path()));
    let path = root.path().join(TEAM_DEFINITION_FILE_PATH);
    fs::write(
        &path,
        fs::read_to_string(&path)
            .expect("existing definition")
            .replace("Portable team", "Manual edit"),
    )
    .expect("external edit");

    assert!(matches!(
        write_project_team_file(
            &bound_root(root.path()),
            &definition,
            stale.expected_hash.as_ref()
        ),
        Err(ProjectTeamFileWriteError::Conflict)
    ));
    assert!(
        fs::read_to_string(path)
            .expect("preserved external edit")
            .contains("Manual edit")
    );
}

#[test]
fn team_file_reader_and_writer_reject_a_replaced_project_root() {
    let directory = tempfile::tempdir().expect("container directory");
    let root = directory.path().join("project");
    fs::create_dir(&root).expect("project root");
    let original = root.join(TEAM_DEFINITION_FILE_PATH);
    fs::create_dir_all(original.parent().expect("team file parent")).expect("create parent");
    fs::write(&original, "original bytes").expect("write original file");
    let bound = bound_root(&root);

    fs::rename(&root, directory.path().join("original-root")).expect("move bound root");
    fs::create_dir(&root).expect("replacement root");
    let replacement = root.join(TEAM_DEFINITION_FILE_PATH);
    fs::create_dir_all(replacement.parent().expect("replacement parent"))
        .expect("create replacement parent");
    fs::write(&replacement, "replacement bytes").expect("write replacement file");

    assert!(matches!(
        read_project_team_file(&bound).status,
        ProjectTeamFileStatus::Unavailable(_)
    ));
    assert!(write_project_team_file(&bound, &definition(), None).is_err());
    assert_eq!(
        fs::read_to_string(replacement).expect("replacement file bytes"),
        "replacement bytes"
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

    let read = read_project_team_file(&bound_root(root.path()));
    assert!(matches!(read.status, ProjectTeamFileStatus::Unavailable(_)));
    assert!(read.expected_hash.is_none());
    assert!(write_project_team_file(&bound_root(root.path()), &definition(), None).is_err());
    assert_eq!(
        fs::read_to_string(outside_file).expect("outside bytes"),
        "outside data"
    );
}

#[tokio::test]
async fn project_roster_applies_authored_team_file_before_reading_store_roster() {
    let directory = tempfile::tempdir().expect("runtime directory");
    let root = directory.path().join("project");
    fs::create_dir(&root).expect("project root");
    let runtime = open_runtime(&directory);
    let project = ProjectId::new();
    runtime
        .create_project(project, "Store graph".to_owned(), root.clone())
        .await
        .expect("create project");
    write_authored_team_file(&root, project, "Authored team");

    let roster = runtime
        .project_roster(project, 10)
        .await
        .expect("read synced roster");
    assert_eq!(roster.project.name, "Authored team");
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("shutdown Runtime");
}

#[tokio::test]
async fn project_rename_is_written_through_before_the_next_roster_read() {
    let directory = tempfile::tempdir().expect("runtime directory");
    let root = directory.path().join("project");
    fs::create_dir(&root).expect("project root");
    let runtime = open_runtime(&directory);
    let project = ProjectId::new();
    runtime
        .create_project(project, "Store graph".to_owned(), root.clone())
        .await
        .expect("create project");
    runtime
        .project_roster(project, 10)
        .await
        .expect("materialize team file");

    runtime
        .rename_project(project, "Renamed project".to_owned())
        .await
        .expect("rename project");
    let ProjectTeamFileStatus::Found(definition) =
        read_project_team_file(&bound_root(&root)).status
    else {
        panic!("Runtime should keep a valid team definition");
    };
    assert_eq!(definition.name, "Renamed project");
    let (roster, issue) = runtime
        .project_roster_with_team_definition_issue(project, 10)
        .await
        .expect("read renamed roster");
    assert_eq!(roster.project.name, "Renamed project");
    assert_eq!(issue, None);
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("shutdown Runtime");
}

#[cfg(unix)]
#[tokio::test]
async fn team_file_write_failure_rolls_back_and_clears_stale_sync_issue() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("runtime directory");
    let root = directory.path().join("project");
    fs::create_dir(&root).expect("project root");
    let runtime = open_runtime(&directory);
    let project = ProjectId::new();
    runtime
        .create_project(project, "Store graph".to_owned(), root.clone())
        .await
        .expect("create project");
    runtime
        .project_roster(project, 10)
        .await
        .expect("materialize team file");
    let path = root.join(TEAM_DEFINITION_FILE_PATH);
    let original = fs::read(&path).expect("team file bytes");
    let parent = path.parent().expect("team file directory");
    fs::set_permissions(parent, fs::Permissions::from_mode(0o555))
        .expect("make team file directory read-only");

    let result = runtime
        .rename_project(project, "Unpersisted project".to_owned())
        .await;
    fs::set_permissions(parent, fs::Permissions::from_mode(0o755))
        .expect("restore team file directory permissions");
    assert!(matches!(
        result,
        Err(RuntimeError::ProjectTeamDefinitionSyncFailed)
    ));
    assert_eq!(fs::read(path).expect("preserved team file"), original);
    let (roster, issue) = runtime
        .project_roster_with_team_definition_issue(project, 10)
        .await
        .expect("read project after failed write");
    assert_eq!(roster.project.name, "Store graph");
    assert_eq!(issue, None);
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("shutdown Runtime");
}

#[cfg(unix)]
#[tokio::test]
async fn team_file_write_failure_keeps_a_new_store_seat_for_retry() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("runtime directory");
    let root = directory.path().join("project");
    fs::create_dir(&root).expect("project root");
    let runtime = open_runtime(&directory);
    let project = ProjectId::new();
    runtime
        .create_project(project, "Store graph".to_owned(), root.clone())
        .await
        .expect("create project");
    runtime
        .project_roster(project, 10)
        .await
        .expect("materialize team file");

    let path = root.join(TEAM_DEFINITION_FILE_PATH);
    let original = fs::read(&path).expect("team file bytes");
    let parent = path.parent().expect("team file directory");
    fs::set_permissions(parent, fs::Permissions::from_mode(0o555))
        .expect("make team file directory read-only");
    let seat = SeatId::new();
    let result = runtime
        .create_seat(project, seat, "Worker".to_owned(), "implementer".to_owned())
        .await;
    fs::set_permissions(parent, fs::Permissions::from_mode(0o755))
        .expect("restore team file directory permissions");

    assert!(result.is_ok());
    assert_eq!(fs::read(&path).expect("preserved team file"), original);
    let roster = runtime
        .project_roster(project, 10)
        .await
        .expect("retry team-file sync");
    assert!(roster.seats.iter().any(|candidate| candidate.id == seat));
    assert!(
        fs::read_to_string(path)
            .expect("retried team file")
            .contains("name = \"Worker\"")
    );
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("shutdown Runtime");
}

#[tokio::test]
async fn missing_team_file_is_materialized_from_store_graph() {
    let directory = tempfile::tempdir().expect("runtime directory");
    let root = directory.path().join("project");
    fs::create_dir(&root).expect("project root");
    let runtime = open_runtime(&directory);
    let project = ProjectId::new();
    runtime
        .create_project(project, "Store graph".to_owned(), root.clone())
        .await
        .expect("create project");

    runtime
        .project_roster(project, 10)
        .await
        .expect("read roster and materialize file");
    let ProjectTeamFileStatus::Found(definition) =
        read_project_team_file(&bound_root(&root)).status
    else {
        panic!("Runtime should materialize a valid team definition");
    };
    assert_eq!(definition.project, project);
    assert_eq!(definition.name, "Store graph");
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("shutdown Runtime");
}

#[tokio::test]
async fn invalid_team_file_falls_back_to_store_and_preserves_bytes() {
    let directory = tempfile::tempdir().expect("runtime directory");
    let root = directory.path().join("project");
    fs::create_dir(&root).expect("project root");
    let runtime = open_runtime(&directory);
    let project = ProjectId::new();
    write_authored_team_file(&root, project, "");
    let path = root.join(TEAM_DEFINITION_FILE_PATH);
    let original = fs::read(&path).expect("invalid team file bytes");
    assert!(
        runtime
            .import_project_folder(root.clone())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        runtime
            .list_projects(0, 10)
            .await
            .unwrap()
            .projects
            .is_empty()
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    runtime
        .create_project(project, "Store graph".to_owned(), root.clone())
        .await
        .expect("create project");

    let (roster, issue) = runtime
        .project_roster_with_team_definition_issue(project, 10)
        .await
        .expect("invalid file must not block roster");
    assert_eq!(roster.project.name, "Store graph");
    assert_eq!(issue, Some(ProjectTeamDefinitionIssueKind::InvalidFile));
    assert_eq!(fs::read(&path).expect("preserved team file"), original);
    let home = runtime.project_home_snapshot(project, 10, false).await;
    assert_eq!(home.team_file_rejected, Some(true));
    assert_eq!(home.roster.unwrap().project.name, "Store graph");

    let moved_root = directory.path().join("moved-project");
    fs::rename(&root, &moved_root).expect("move project root out of reach");
    let home = runtime.project_home_snapshot(project, 10, false).await;
    assert_eq!(home.team_file_rejected, Some(false));
    assert_eq!(home.roster.unwrap().project.name, "Store graph");
    fs::rename(&moved_root, &root).expect("restore the bound project root");

    write_authored_team_file(&root, project, "Updated team");
    let home = runtime.project_home_snapshot(project, 10, false).await;
    assert_eq!(home.team_file_rejected, Some(false));
    assert_eq!(home.roster.unwrap().project.name, "Updated team");

    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let home = runtime.project_home_snapshot(project, 10, false).await;
    assert_eq!(home.team_file_rejected, Some(false));
    assert_eq!(home.roster.unwrap().project.name, "Updated team");
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("shutdown Runtime");
}

#[tokio::test]
async fn team_file_only_folder_import_creates_the_authored_project() {
    let directory = tempfile::tempdir().expect("runtime directory");
    let root = directory.path().join("project");
    fs::create_dir(&root).expect("project root");
    let runtime = open_runtime(&directory);
    let definition = definition();
    let project = definition.project;
    write_project_team_file(&bound_root(&root), &definition, None).expect("write team file");

    let imported = runtime
        .import_project_folder(root.clone())
        .await
        .expect("import team file")
        .expect("team file should import");
    assert_eq!(imported.project, project);
    assert!(imported.created);
    let roster = runtime
        .project_roster(project, 10)
        .await
        .expect("read imported roster");
    assert_eq!(roster.project.name, definition.name);
    assert_eq!(
        runtime
            .project_lead_designation(project)
            .await
            .unwrap()
            .seat,
        definition.project_lead_seat_id
    );
    for seat in &definition.seats {
        assert!(roster.seats.iter().any(|item| item.id == seat.id
            && item.name == seat.name
            && item.role == seat.role
            && item.pod == seat.pod));
        assert_eq!(
            runtime
                .seat_model_selection(project, seat.id)
                .await
                .unwrap()
                .selection
                .current,
            seat.model
        );
    }
    for pod in &definition.pods {
        assert!(
            roster
                .pods
                .iter()
                .any(|item| item.id == pod.id && item.name == pod.name)
        );
    }
    let missions = runtime.project_mission_snapshot(project).await.unwrap();
    for mission in &definition.missions {
        let restored = missions
            .missions
            .iter()
            .find(|item| item.id == mission.id)
            .unwrap();
        assert_eq!(
            (&restored.name, &restored.goal, &restored.done_condition),
            (&mission.name, &mission.goal, &mission.done_condition)
        );
        for slice in &mission.slices {
            assert!(
                restored
                    .slices
                    .iter()
                    .any(|item| item.id == slice.id && item.name == slice.name)
            );
        }
    }
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("shutdown Runtime");
}

#[tokio::test]
async fn team_file_without_a_model_imports_an_unselected_seat() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    fs::create_dir(&root).unwrap();
    let definition = definition();
    let seat = definition.seats[1].id;
    write_project_team_file(&bound_root(&root), &definition, None).unwrap();
    let path = root.join(TEAM_DEFINITION_FILE_PATH);
    let contents = fs::read_to_string(&path).unwrap();
    assert!(contents.contains("model_route = \"route-a\""));
    fs::write(&path, contents.replace("model_route = \"route-a\"\n", "")).unwrap();

    let runtime = open_runtime(&directory);
    let imported = runtime.import_project_folder(root).await.unwrap().unwrap();
    assert_eq!(imported.project, definition.project);
    assert!(
        runtime
            .seat_model_selection(definition.project, seat)
            .await
            .unwrap()
            .selection
            .current
            .is_none()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn bound_root(root: &std::path::Path) -> BoundProjectRoot {
    BoundProjectRoot::open(fs::canonicalize(root).expect("canonical project root"))
        .expect("bind project root")
}

fn open_runtime(directory: &TempDir) -> Runtime {
    Runtime::new(
        Store::open(directory.path().join("hull.sqlite3")).expect("open Store"),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("create Runtime")
}

fn write_authored_team_file(root: &std::path::Path, project: ProjectId, name: &str) {
    let path = root.join(TEAM_DEFINITION_FILE_PATH);
    fs::create_dir_all(path.parent().expect("team file parent")).expect("create team folder");
    fs::write(
        path,
        format!(
            r#"version = 1
seats = []
pods = []
missions = []

[project]
id = "{project}"
name = "{name}"
"#
        ),
    )
    .expect("write team file");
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
                icon: None,
                role_prompt: None,
                model: None,
                pod: None,
            },
            ProjectTeamSeat {
                id: worker,
                name: "Worker".to_owned(),
                role: "implementer".to_owned(),
                icon: Some("terminal".to_owned()),
                role_prompt: Some("Build carefully.".to_owned()),
                model: Some(SeatModelRoute::new("route-a").expect("valid route")),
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
