use super::{
    AttemptId, ProjectId, ProjectRelativePath, RunId, SeatId, SeatWorkingDirectory, Store,
    StoreError, TransactionBehavior,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

/// Changes a seat's working directory on behalf of one active run attempt.
///
/// The project and owner seat are explicit, so callers cannot
/// redirect an agent mutation to another project or seat.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SetSeatWorkingDirectoryForRunInput {
    pub project: ProjectId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub owner: SeatId,
    pub path: Option<ProjectRelativePath>,
}

impl Store {
    /// Lists current seats that own dedicated checkouts in one project.
    pub fn project_seat_checkouts(
        &self,
        project: ProjectId,
    ) -> Result<Vec<(String, std::path::PathBuf)>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            super::validate_project_exists(&transaction, project)?;
            let mut statement = transaction.prepare(
                "SELECT name, checkout_path FROM seats WHERE project_id=?1 AND checkout_path IS NOT NULL",
            )?;
            statement
                .query_map([project.to_string()], |row| {
                    let name = row.get(0)?;
                    let bytes: Vec<u8> = row.get(1)?;
                    Ok((
                        name,
                        std::path::PathBuf::from(
                            <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes),
                        ),
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()
                .map_err(StoreError::from)
        })
    }

    /// Reads the durable working-directory preference for a project seat.
    ///
    /// An absent path selects the registered project root. Store does not resolve the path or
    /// inspect the project filesystem.
    ///
    /// # Errors
    /// Returns `SeatNotFound` when the exact project/seat pair does not exist, or a storage or
    /// malformed-record error when the persisted value cannot be read.
    pub fn seat_working_directory(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<SeatWorkingDirectory, StoreError> {
        self.with_connection(|connection| load_working_directory(connection, project, seat))
    }

    /// Saves or clears the calling seat's project-relative working directory for its active run.
    ///
    /// The explicit project, active run attempt, and owner seat are checked in the same
    /// immediate transaction as persistence. Runtime remains responsible for resolving
    /// and validating the path against the project filesystem.
    ///
    /// # Errors
    /// Returns an error when the run/project/owner is invalid or persistence fails.
    pub fn set_seat_working_directory_for_run(
        &self,
        input: SetSeatWorkingDirectoryForRunInput,
    ) -> Result<SeatWorkingDirectory, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let record = crate::load_run(&transaction, input.run)?;
            if record.context.project() != Some(input.project) {
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            }
            crate::runs::validate_live_run(&transaction, &record, input.owner)?;
            if record.attempt != input.attempt {
                return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
            }
            let changed = transaction.execute(
                "UPDATE seats SET working_directory_path=?3 WHERE project_id=?1 AND id=?2",
                params![
                    input.project.to_string(),
                    input.owner.to_string(),
                    input.path.as_ref().map(ProjectRelativePath::as_str),
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
            }
            let checkout =
                load_working_directory(&transaction, input.project, input.owner)?.checkout;
            transaction.commit()?;
            Ok(SeatWorkingDirectory {
                project: input.project,
                seat: input.owner,
                checkout,
                path: input.path,
            })
        })
    }
}

fn load_working_directory(
    connection: &Connection,
    project: ProjectId,
    seat: SeatId,
) -> Result<SeatWorkingDirectory, StoreError> {
    let row: Option<(Option<String>, Option<Vec<u8>>)> = connection
        .query_row(
            "SELECT working_directory_path, checkout_path FROM seats WHERE project_id=?1 AND id=?2",
            params![project.to_string(), seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((path, checkout)) = row else {
        return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
    };
    let path = path
        .map(ProjectRelativePath::new)
        .transpose()
        .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
    Ok(SeatWorkingDirectory {
        project,
        seat,
        checkout: checkout.map(|bytes| {
            std::path::PathBuf::from(
                <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes),
            )
        }),
        path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::Scope;
    use tempfile::TempDir;

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "One Store test covers scope authorization, current ownership, and persisted directory changes."
    )]
    fn run_bound_working_directory_change_checks_scope_and_current_owner() {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = hull_core::TaskId::new();
        store
            .create_project(
                project,
                "Run working directory",
                std::path::Path::new("/project"),
            )
            .unwrap();
        store
            .create_seat(project, seat, "Worker", "worker")
            .unwrap();
        store
            .create_work(super::super::CreateWorkInput {
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Set working directory".into(),
                outcome: "The active seat sets its working directory".into(),
                done_condition: "The preference is persisted".into(),
                owner: seat,
                input: vec![hull_core::Message::new(
                    hull_core::MessageId::new(),
                    hull_core::Role::User,
                    vec![hull_core::ContentBlock::Text {
                        text: "Do the requested work.".into(),
                    }],
                )],
            })
            .unwrap();

        let run = RunId::new();
        store
            .begin_run(&crate::NewRun {
                id: run,
                target: hull_core::RunTarget::Project { project, task },
                seat,
                route_id: "route".to_owned(),
                model: "model".to_owned(),
            })
            .unwrap();
        let attempt = AttemptId::FIRST;

        let input = SetSeatWorkingDirectoryForRunInput {
            project,
            run,
            attempt,
            owner: seat,
            path: Some(ProjectRelativePath::new("apps/worker").unwrap()),
        };
        let changed = store
            .set_seat_working_directory_for_run(input.clone())
            .unwrap();
        assert_eq!(changed.project, project);
        assert_eq!(changed.seat, seat);
        assert_eq!(changed.path, input.path);
        let wrong_attempt = SetSeatWorkingDirectoryForRunInput {
            attempt: attempt.next().unwrap(),
            ..input.clone()
        };
        assert!(matches!(
            store.set_seat_working_directory_for_run(wrong_attempt),
            Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
        ));

        let wrong_project_replay = SetSeatWorkingDirectoryForRunInput {
            project: ProjectId::new(),
            ..input.clone()
        };
        assert!(matches!(
            store.set_seat_working_directory_for_run(wrong_project_replay),
            Err(StoreError::Project(crate::ProjectErrorKind::NotFound))
        ));
        let wrong_owner_replay = SetSeatWorkingDirectoryForRunInput {
            owner: SeatId::new(),
            ..input.clone()
        };
        assert!(matches!(
            store.set_seat_working_directory_for_run(wrong_owner_replay),
            Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
        ));

        assert_eq!(
            store.seat_working_directory(project, seat).unwrap(),
            changed
        );
    }
}
