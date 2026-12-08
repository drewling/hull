use super::*;
use crate::{
    ImportProjectDefinition, ImportProjectDefinitionSeat, NewRun, ProjectDefinitionImportOutcome,
};
use hull_core::{ProjectRelativePath, RunTarget, SourceRevision, TaskId};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tempfile::TempDir;

const BEFORE: &[u8] = b"before instructions";
const AFTER: &[u8] = b"after instructions";

struct ParentSwapReader {
    parent: PathBuf,
    moved: PathBuf,
    outside: PathBuf,
    content: &'static [u8],
    swapped: bool,
}

struct TemporaryEntrySwapReader {
    parent: PathBuf,
    substitute: PathBuf,
    content: &'static [u8],
    swapped: bool,
}

impl std::io::Read for TemporaryEntrySwapReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if !self.swapped {
            let temporary = std::fs::read_dir(&self.parent)?
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .find(|path| {
                    path.file_name().is_some_and(|name| {
                        let name = name.to_string_lossy();
                        name.starts_with(".hull-") && name.ends_with(".tmp")
                    })
                })
                .ok_or_else(|| std::io::Error::other("temporary project file missing"))?;
            std::fs::rename(&self.substitute, temporary)?;
            self.swapped = true;
        }
        let count = self.content.len().min(buffer.len());
        if count == 0 {
            return Ok(0);
        }
        let source = self
            .content
            .get(..count)
            .ok_or_else(|| std::io::Error::other("invalid source range"))?;
        let destination = buffer
            .get_mut(..count)
            .ok_or_else(|| std::io::Error::other("invalid destination range"))?;
        destination.copy_from_slice(source);
        self.content = self
            .content
            .get(count..)
            .ok_or_else(|| std::io::Error::other("invalid remaining range"))?;
        Ok(count)
    }
}

impl std::io::Read for ParentSwapReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if !self.swapped {
            std::fs::rename(&self.parent, &self.moved)?;
            symlink(&self.outside, &self.parent)?;
            self.swapped = true;
        }
        let count = self.content.len().min(buffer.len());
        if count == 0 {
            return Ok(0);
        }
        let source = self
            .content
            .get(..count)
            .ok_or_else(|| std::io::Error::other("invalid source range"))?;
        let destination = buffer
            .get_mut(..count)
            .ok_or_else(|| std::io::Error::other("invalid destination range"))?;
        destination.copy_from_slice(source);
        self.content = self
            .content
            .get(count..)
            .ok_or_else(|| std::io::Error::other("invalid remaining range"))?;
        Ok(count)
    }
}

struct Fixture {
    _directory: TempDir,
    store: Store,
    project_root: PathBuf,
    file_path: PathBuf,
    project: ProjectId,
    owner: SeatId,
    run: RunId,
    source: SourceRevision,
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("temporary Store directory");
    let project_root = directory.path().join("project");
    std::fs::create_dir(&project_root).expect("create project root");
    let file_path = project_root.join("lead.md");
    std::fs::write(&file_path, BEFORE).expect("write initial instructions");
    let project_root = std::fs::canonicalize(project_root).expect("canonicalize project root");
    let store = Store::open(directory.path().join("store.sqlite")).expect("open Store");
    let project = ProjectId::new();
    let owner = SeatId::new();
    let source = SourceRevision::new(
        ProjectRelativePath::new("lead.md").expect("valid source path"),
        ContentHash::sha256(BEFORE),
    );
    let imported = store
        .import_project_definition(ImportProjectDefinition {
            project,
            name: "Portable project".into(),
            root: project_root.clone(),
            project_lead_seat_id: owner,
            initial_model: None,
            seats: vec![ImportProjectDefinitionSeat {
                id: owner,
                name: "Lead".into(),
                role: "lead".into(),
                instructions: source,
            }],
            pods: Vec::new(),
            missions: Vec::new(),
        })
        .expect("import project definition");
    assert_eq!(imported, ProjectDefinitionImportOutcome::Created);
    let task = TaskId::new();
    store
        .create_task(project, task, "Update instructions", owner)
        .expect("create task");
    let run = RunId::new();
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Project { project, task },
            seat: owner,
            route_id: "test-route".into(),
            model: "test-model".into(),
        })
        .expect("start run");
    let source = store
        .portable_seat_source(project, owner)
        .expect("read source pin")
        .expect("lead source pin");
    Fixture {
        _directory: directory,
        store,
        project_root,
        file_path,
        project,
        owner,
        run,
        source,
    }
}

fn request(fixture: &Fixture, owner: SeatId) -> ReplaceLeadSeatInstruction {
    ReplaceLeadSeatInstruction {
        project_root: fixture.project_root.clone(),
        project: fixture.project,
        run: fixture.run,
        expected_source: fixture.source.clone(),
        before_bytes: BEFORE.to_vec(),
        bytes: AFTER.to_vec(),
        owner,
    }
}

fn assert_source_unchanged(fixture: &Fixture) {
    assert_eq!(
        fixture
            .store
            .portable_seat_source(fixture.project, fixture.owner)
            .expect("read source pin"),
        Some(fixture.source.clone())
    );
}

#[test]
fn wrong_owner_cannot_replace_pinned_instructions() {
    let fixture = fixture();
    let result = fixture
        .store
        .replace_lead_seat_instruction(request(&fixture, SeatId::new()));

    assert!(matches!(
        result,
        Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
    ));
    assert_eq!(std::fs::read(&fixture.file_path).unwrap(), BEFORE);
    assert_source_unchanged(&fixture);
}

#[test]
fn symlinked_instruction_file_cannot_leave_the_project() {
    let fixture = fixture();
    let outside = fixture._directory.path().join("outside.md");
    std::fs::write(&outside, BEFORE).unwrap();
    std::fs::remove_file(&fixture.file_path).unwrap();
    symlink(&outside, &fixture.file_path).unwrap();

    let result = fixture
        .store
        .replace_lead_seat_instruction(request(&fixture, fixture.owner));

    assert!(matches!(
        result,
        Err(StoreError::Project(
            crate::ProjectErrorKind::InvalidSourcePath
        ))
    ));
    assert_eq!(std::fs::read(&outside).unwrap(), BEFORE);
    assert_source_unchanged(&fixture);
}

#[test]
fn stale_store_source_cannot_replace_pinned_instructions() {
    let fixture = fixture();
    let stale_hash = ContentHash::sha256(b"newer source");
    fixture
        .store
        .with_connection(|connection| {
            connection.execute(
                "UPDATE portable_definition_sources SET content_hash=?1
                  WHERE project_id=?2 AND entity_kind='seat' AND entity_id=?3",
                rusqlite::params![
                    stale_hash.as_str(),
                    fixture.project.to_string(),
                    fixture.owner.to_string()
                ],
            )?;
            Ok(())
        })
        .expect("change source pin");

    let result = fixture
        .store
        .replace_lead_seat_instruction(request(&fixture, fixture.owner));

    assert!(matches!(
        result,
        Err(StoreError::Project(
            crate::ProjectErrorKind::SourceRevisionChanged
        ))
    ));
    assert_eq!(std::fs::read(&fixture.file_path).unwrap(), BEFORE);
}

#[test]
fn external_file_edit_survives_source_conflict() {
    let fixture = fixture();
    let external = b"newer external instructions";
    std::fs::write(&fixture.file_path, external).expect("write external edit");

    let result = fixture
        .store
        .replace_lead_seat_instruction(request(&fixture, fixture.owner));

    assert!(matches!(
        result,
        Err(StoreError::Project(
            crate::ProjectErrorKind::SourceRevisionChanged
        ))
    ));
    assert_eq!(std::fs::read(&fixture.file_path).unwrap(), external);
    assert_source_unchanged(&fixture);
}

#[test]
fn portable_instruction_replacement_preserves_target_mode() {
    let root = tempfile::tempdir().expect("project root");
    let file = root.path().join("lead.md");
    std::fs::write(&file, BEFORE).expect("write target file");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o4751))
        .expect("set target mode");
    let path = ProjectRelativePath::new("lead.md").expect("valid source path");
    let target = open_project_file_target(root.path(), &path, false).unwrap();

    let result = replace_in_directory(
        &target.parent,
        &target.leaf,
        Some(&ContentHash::sha256(BEFORE)),
        Some(std::io::Cursor::new(AFTER)),
    );

    assert_eq!(result, Ok(Some(ContentHash::sha256(AFTER))));
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o7777,
        0o4751
    );
}

#[test]
fn portable_instruction_rejects_a_replaced_temporary_entry() {
    let root = tempfile::tempdir().expect("project root");
    let file = root.path().join("file");
    let substitute = root.path().join("substitute");
    std::fs::write(&file, BEFORE).expect("write target file");
    std::fs::write(&substitute, b"substituted").expect("write replacement file");
    std::fs::set_permissions(&substitute, std::fs::Permissions::from_mode(0o4751))
        .expect("set replacement file mode");
    let path = ProjectRelativePath::new("file").expect("valid source path");
    let target = open_project_file_target(root.path(), &path, false).unwrap();
    let reader = TemporaryEntrySwapReader {
        parent: root.path().to_path_buf(),
        substitute,
        content: AFTER,
        swapped: false,
    };

    let result = replace_in_directory(
        &target.parent,
        &target.leaf,
        Some(&ContentHash::sha256(BEFORE)),
        Some(reader),
    );

    assert_eq!(result, Err(ProjectFileWriteError::Conflict));
    assert_eq!(std::fs::read(file).unwrap(), BEFORE);
    let remaining_temporary_entries: Vec<_> = std::fs::read_dir(root.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name().is_some_and(|name| {
                let name = name.to_string_lossy();
                name.starts_with(".hull-") && name.ends_with(".tmp")
            })
        })
        .collect();
    assert_eq!(remaining_temporary_entries.len(), 1);
    assert_eq!(
        std::fs::read(&remaining_temporary_entries[0]).unwrap(),
        b"substituted"
    );
    assert_eq!(
        std::fs::metadata(&remaining_temporary_entries[0])
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o4751
    );
}

#[test]
fn portable_instruction_write_stays_in_the_open_parent_after_symlink_swap() {
    let root = tempfile::tempdir().expect("project root");
    let outside = tempfile::tempdir().expect("outside directory");
    let parent = root.path().join("parent");
    let moved = root.path().join("moved");
    std::fs::create_dir(&parent).expect("create target parent");
    std::fs::write(parent.join("file"), BEFORE).expect("write target file");
    std::fs::write(outside.path().join("file"), b"outside").expect("write outside file");
    let path = ProjectRelativePath::new("parent/file").expect("valid source path");
    let reader = ParentSwapReader {
        parent: parent.clone(),
        moved: moved.clone(),
        outside: outside.path().to_path_buf(),
        content: AFTER,
        swapped: false,
    };

    let target = open_project_file_target(root.path(), &path, true).unwrap();
    let result = replace_in_directory(
        &target.parent,
        &target.leaf,
        Some(&ContentHash::sha256(BEFORE)),
        Some(reader),
    );

    assert_eq!(result, Ok(Some(ContentHash::sha256(AFTER))));
    assert_eq!(std::fs::read(moved.join("file")).unwrap(), AFTER);
    assert_eq!(
        std::fs::read(outside.path().join("file")).unwrap(),
        b"outside"
    );
    assert!(parent.is_symlink());
}

#[test]
fn failed_source_metadata_update_restores_installed_instructions() {
    let fixture = fixture();
    fixture
        .store
        .with_connection(|connection| {
            connection.execute_batch(
                "CREATE TRIGGER reject_instruction_source_update
                 BEFORE UPDATE ON portable_definition_sources
                 BEGIN SELECT RAISE(ABORT,'injected metadata failure'); END;",
            )?;
            Ok(())
        })
        .expect("install metadata failure trigger");

    let result = fixture
        .store
        .replace_lead_seat_instruction(request(&fixture, fixture.owner));

    assert!(matches!(
        result,
        Err(StoreError::Persistence(crate::PersistenceError::Sqlite(_)))
    ));
    assert_eq!(std::fs::read(&fixture.file_path).unwrap(), BEFORE);
    assert_source_unchanged(&fixture);
}

#[test]
fn failed_metadata_commit_does_not_overwrite_a_newer_external_edit() {
    let fixture = fixture();
    let external = b"external edit during metadata commit";
    let external_path = fixture.file_path.clone();
    let wrote_external = Arc::new(AtomicBool::new(false));
    let hook_wrote_external = wrote_external.clone();
    fixture
        .store
        .with_connection(|connection| {
            connection.commit_hook(Some(move || {
                if std::fs::read(&external_path).is_ok_and(|bytes| bytes == AFTER) {
                    hook_wrote_external.store(
                        std::fs::write(&external_path, external).is_ok(),
                        Ordering::SeqCst,
                    );
                    true
                } else {
                    false
                }
            }))?;
            Ok(())
        })
        .expect("install deterministic commit hook");

    let result = fixture
        .store
        .replace_lead_seat_instruction(request(&fixture, fixture.owner));
    fixture
        .store
        .with_connection(|connection| {
            connection.commit_hook(None::<fn() -> bool>)?;
            Ok(())
        })
        .expect("remove commit hook");

    assert!(wrote_external.load(Ordering::SeqCst));
    assert!(matches!(
        result,
        Err(StoreError::Persistence(crate::PersistenceError::Io(_)))
    ));
    assert_eq!(std::fs::read(&fixture.file_path).unwrap(), external);
    assert_source_unchanged(&fixture);
}

#[test]
fn compensation_restores_the_opened_parent_after_a_root_symlink_swap() {
    let fixture = fixture();
    let moved_root = fixture._directory.path().join("moved-project");
    let outside_root = fixture._directory.path().join("outside-project");
    std::fs::create_dir(&outside_root).expect("create outside project");
    std::fs::write(outside_root.join("lead.md"), b"outside").expect("write outside file");
    let project_root = fixture.project_root.clone();
    let hook_project_root = project_root.clone();
    let hook_moved_root = moved_root.clone();
    let hook_outside_root = outside_root.clone();
    let root_swapped = Arc::new(AtomicBool::new(false));
    let hook_root_swapped = root_swapped.clone();
    fixture
        .store
        .with_connection(|connection| {
            connection.commit_hook(Some(move || {
                if std::fs::read(hook_project_root.join("lead.md"))
                    .is_ok_and(|bytes| bytes == AFTER)
                {
                    let swapped = std::fs::rename(&hook_project_root, &hook_moved_root)
                        .and_then(|()| symlink(&hook_outside_root, &hook_project_root))
                        .is_ok();
                    hook_root_swapped.store(swapped, Ordering::SeqCst);
                    true
                } else {
                    false
                }
            }))?;
            Ok(())
        })
        .expect("install root-swap commit hook");

    let result = fixture
        .store
        .replace_lead_seat_instruction(request(&fixture, fixture.owner));
    fixture
        .store
        .with_connection(|connection| {
            connection.commit_hook(None::<fn() -> bool>)?;
            Ok(())
        })
        .expect("remove root-swap commit hook");

    assert!(root_swapped.load(Ordering::SeqCst));
    assert!(matches!(
        result,
        Err(StoreError::Persistence(crate::PersistenceError::Sqlite(_)))
    ));
    assert_eq!(std::fs::read(moved_root.join("lead.md")).unwrap(), BEFORE);
    assert_eq!(
        std::fs::read(outside_root.join("lead.md")).unwrap(),
        b"outside"
    );
    assert_source_unchanged(&fixture);
}
