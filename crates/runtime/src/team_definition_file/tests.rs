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
    write_project_team_file(
        &bound_root(root.path()),
        &definition,
        &Default::default(),
        None,
    )
    .expect("write team file");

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
fn model_route_gets_an_audit_comment_that_is_never_read_back() {
    let root = tempfile::tempdir().expect("project root");
    let definition = definition();
    let notes = std::collections::BTreeMap::from([(
        "route-a".to_owned(),
        "model at export: big, effort high".to_owned(),
    )]);
    write_project_team_file(&bound_root(root.path()), &definition, &notes, None)
        .expect("write team file");
    let text = fs::read_to_string(root.path().join(TEAM_DEFINITION_FILE_PATH)).unwrap();
    assert!(text.contains("# model at export: big, effort high\nmodel_route = \"route-a\"\n"));
    assert_eq!(
        read_project_team_file(&bound_root(root.path())).status,
        ProjectTeamFileStatus::Found(definition)
    );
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
            &Default::default(),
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
    write_project_team_file(
        &bound_root(root.path()),
        &definition,
        &Default::default(),
        None,
    )
    .expect("initial write");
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
            &Default::default(),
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
    assert!(write_project_team_file(&bound, &definition(), &Default::default(), None).is_err());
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
    assert!(
        write_project_team_file(
            &bound_root(root.path()),
            &definition(),
            &Default::default(),
            None
        )
        .is_err()
    );
    assert_eq!(
        fs::read_to_string(outside_file).expect("outside bytes"),
        "outside data"
    );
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

#[tokio::test]
async fn existing_lead_does_not_read_the_team_export() {
    let directory = tempfile::tempdir().expect("runtime directory");
    let root = directory.path().join("project");
    fs::create_dir(&root).expect("project root");
    let runtime = open_runtime(&directory);
    let project = ProjectId::new();
    runtime
        .create_project(project, "Store graph".to_owned(), root.clone())
        .await
        .expect("create project");
    let first = runtime
        .ensure_default_project_lead(project)
        .await
        .expect("create lead");
    // Project creation now initializes the default lead, which is precisely the
    // existing-lead case this test needs before the export becomes unreadable.
    assert!(!first.created);
    fs::write(root.join(TEAM_DEFINITION_FILE_PATH), "not = [valid TOML")
        .expect("corrupt team file");

    let second = runtime
        .ensure_default_project_lead(project)
        .await
        .expect("read existing lead");
    assert!(!second.created);
    assert_eq!(second.designation, first.designation);
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("shutdown Runtime");
}

#[cfg(unix)]
#[tokio::test]
async fn failed_team_file_export_keeps_the_committed_change() {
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
    let parent = path.parent().expect("team file directory");
    fs::set_permissions(parent, fs::Permissions::from_mode(0o555))
        .expect("make team file directory read-only");

    let result = runtime
        .rename_project(project, "Renamed project".to_owned())
        .await;
    fs::set_permissions(parent, fs::Permissions::from_mode(0o755))
        .expect("restore team file directory permissions");
    result.expect("the store change commits even when the export fails");
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("shutdown Runtime");

    let runtime = open_runtime(&directory);
    runtime
        .pin_project_roots()
        .await
        .expect("pin project roots");
    let (roster, issue) = runtime
        .project_roster_with_team_definition_issue(project, 10)
        .await
        .expect("read project after failed export");
    assert_eq!(roster.project.name, "Renamed project");
    assert_eq!(issue, None);
    let ProjectTeamFileStatus::Found(definition) =
        read_project_team_file(&bound_root(&root)).status
    else {
        panic!("the next open should export the committed change");
    };
    assert_eq!(definition.name, "Renamed project");
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("shutdown Runtime");
}

#[tokio::test]
async fn hand_edited_team_file_is_kept_until_the_project_opens() {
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
    write_authored_team_file(&root, project, "Hand edit");
    let path = root.join(TEAM_DEFINITION_FILE_PATH);
    let edited = fs::read(&path).expect("hand-edited bytes");

    runtime
        .rename_project(project, "Committed in the app".to_owned())
        .await
        .expect("ordinary change");
    assert_eq!(fs::read(&path).expect("team file"), edited);

    let (roster, _) = runtime
        .project_roster_with_team_definition_issue(project, 10)
        .await
        .expect("open project");
    assert_eq!(roster.project.name, "Hand edit");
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
