//! Runtime read projections.

use super::{
    DecisionHistoryPage, DecisionId, DecisionInboxFilter, DecisionInboxPage, DecisionReadContext,
    ProjectId, ProjectListPage, ProjectMissionSnapshot, ProjectRoster, RunId, Runtime,
    RuntimeError, SeatId, StoreError, TaskId,
};
use hull_core::WorkDismissalKind;
/// Files found in a bounded project scan for the composer.
#[derive(Default)]
pub struct ProjectFileSuggestions {
    absolute_root: Option<std::path::PathBuf>,
    pub paths: Vec<String>,
    pub incomplete: bool,
}

/// A bounded text-file read for the file viewer. `next_offset` is `None` at EOF.
pub struct UserConfirmedFilePage {
    pub bytes: Vec<u8>,
    pub offset: u64,
    pub next_offset: Option<u64>,
    pub identity: UserConfirmedFileIdentity,
}

/// Metadata sufficient to avoid redrawing an unchanged visible file page.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UserConfirmedFileIdentity {
    length: u64,
    device: u64,
    inode: u64,
    modified: Option<std::time::SystemTime>,
    changed: (i64, i64),
}

impl UserConfirmedFileIdentity {
    pub fn is_reliable(&self) -> bool {
        self.modified.is_some()
    }
}

const FILE_VIEWER_PAGE_BYTES: usize = 64 * 1024;

fn open_user_file(path: std::path::PathBuf) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    options.open(path)
}

/// The other worktrees Git lists for the repository at `root`.
fn git_worktrees(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(root.join(".git/worktrees")) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| {
            let link = std::fs::read_to_string(entry.ok()?.path().join("gitdir")).ok()?;
            Some(std::path::Path::new(link.trim()).parent()?.to_path_buf())
        })
        .collect()
}

fn file_offset_for_line(file: &mut std::fs::File, first_line: usize) -> std::io::Result<u64> {
    use std::io::BufRead as _;
    if first_line == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "line numbers start at one",
        ));
    }
    let mut reader = std::io::BufReader::new(file);
    let mut offset = 0_u64;
    let mut line = 1;
    while line < first_line {
        let bytes = reader.fill_buf()?;
        let Some(newline) = bytes.iter().position(|byte| *byte == b'\n') else {
            if bytes.is_empty() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "the file ends before the cited line",
                ));
            }
            offset += bytes.len() as u64;
            let consumed = bytes.len();
            reader.consume(consumed);
            continue;
        };
        let consumed = newline + 1;
        offset += consumed as u64;
        reader.consume(consumed);
        line += 1;
    }
    Ok(offset)
}

fn read_file_page(path: std::path::PathBuf, offset: u64) -> std::io::Result<UserConfirmedFilePage> {
    read_file_page_from_file(open_user_file(path)?, offset)
}

/// Reads up to one page from `offset`, ending before a UTF-8 character it would split. Other
/// bytes come back as read, so the viewer can tell a binary file from text.
fn read_file_page_from_file(
    mut file: std::fs::File,
    offset: u64,
) -> std::io::Result<UserConfirmedFilePage> {
    use std::io::{Read as _, Seek as _};
    let metadata = file.metadata()?;
    let length = metadata.len();
    if !metadata.is_file() || offset > length {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a readable file page",
        ));
    }
    file.seek(std::io::SeekFrom::Start(offset))?;
    let mut bytes = vec![0; FILE_VIEWER_PAGE_BYTES + 4];
    let read = file.read(&mut bytes)?;
    bytes.truncate(read);
    while std::str::from_utf8(&bytes).is_err_and(|error| error.error_len().is_none()) {
        bytes.pop();
    }
    let end = offset + bytes.len() as u64;
    Ok(UserConfirmedFilePage {
        bytes,
        offset,
        next_offset: (end < length).then_some(end),
        identity: file_identity(&metadata),
    })
}

/// Reads up to one page that ends at `end`, which must be a line start. A page that does not
/// start the file begins after its first newline, unless that would leave it empty.
fn read_file_page_before(file: std::fs::File, end: u64) -> std::io::Result<UserConfirmedFilePage> {
    let start = end.saturating_sub(FILE_VIEWER_PAGE_BYTES as u64);
    let mut page = read_file_page_from_file(file, start)?;
    page.bytes
        .truncate(usize::try_from(end - start).unwrap_or(usize::MAX));
    let mut skip = 0;
    if start > 0 {
        // A UTF-8 continuation byte cannot begin a character.
        skip = page
            .bytes
            .iter()
            .take_while(|byte| (**byte & 0xC0) == 0x80)
            .count();
        if let Some(newline) = page.bytes[skip..].iter().position(|byte| *byte == b'\n')
            && skip + newline + 1 < page.bytes.len()
        {
            skip += newline + 1;
        }
    }
    page.bytes.drain(..skip);
    page.offset = start + skip as u64;
    page.next_offset = Some(end);
    Ok(page)
}

#[cfg(unix)]
fn file_identity(metadata: &std::fs::Metadata) -> UserConfirmedFileIdentity {
    use std::os::unix::fs::MetadataExt as _;
    UserConfirmedFileIdentity {
        length: metadata.len(),
        device: metadata.dev(),
        inode: metadata.ino(),
        modified: metadata.modified().ok(),
        changed: (metadata.ctime(), metadata.ctime_nsec()),
    }
}

#[cfg(not(unix))]
fn file_identity(metadata: &std::fs::Metadata) -> UserConfirmedFileIdentity {
    UserConfirmedFileIdentity {
        length: metadata.len(),
        device: 0,
        inode: 0,
        modified: None,
        changed: (0, 0),
    }
}

impl ProjectFileSuggestions {
    /// Returns the path the receiving seat can resolve from its working directory.
    pub fn mention(&self, path: &str) -> String {
        self.absolute_root.as_ref().map_or_else(
            || path.to_owned(),
            |root| root.join(path).display().to_string(),
        )
    }
}

impl Runtime {
    /// Reads one UTF-8-aligned page of a user-confirmed regular file.
    pub async fn read_user_confirmed_file_page(
        &self,
        project: Option<ProjectId>,
        path: std::path::PathBuf,
        offset: u64,
    ) -> Result<UserConfirmedFilePage, RuntimeError> {
        let path = self.resolve_user_file_path(project, path).await?;
        self.blocking_call(move || read_file_page(path, offset).map_err(RuntimeError::UserFileRead))
            .await
    }

    /// Reads the page that ends where the page at `end` begins, for paging back from a cited
    /// line.
    pub async fn read_user_confirmed_file_page_before(
        &self,
        project: Option<ProjectId>,
        path: std::path::PathBuf,
        end: u64,
    ) -> Result<UserConfirmedFilePage, RuntimeError> {
        let path = self.resolve_user_file_path(project, path).await?;
        self.blocking_call(move || {
            open_user_file(path)
                .and_then(|file| read_file_page_before(file, end))
                .map_err(RuntimeError::UserFileRead)
        })
        .await
    }

    /// Reads a bounded text page beginning at a requested one-based source line.
    ///
    /// The seek scans the file in buffered slices, so a citation into a large file is not kept
    /// in memory merely to locate its line.
    pub async fn read_user_confirmed_file_page_at_line(
        &self,
        project: Option<ProjectId>,
        path: std::path::PathBuf,
        first_line: usize,
    ) -> Result<UserConfirmedFilePage, RuntimeError> {
        let path = self.resolve_user_file_path(project, path).await?;
        self.blocking_call(move || {
            open_user_file(path)
                .and_then(|mut file| {
                    let offset = file_offset_for_line(&mut file, first_line)?;
                    read_file_page_from_file(file, offset)
                })
                .map_err(RuntimeError::UserFileRead)
        })
        .await
    }

    /// Returns a regular file's lightweight refresh identity without reading its contents.
    pub async fn user_confirmed_file_identity(
        &self,
        project: Option<ProjectId>,
        path: std::path::PathBuf,
    ) -> Result<UserConfirmedFileIdentity, RuntimeError> {
        let path = self.resolve_user_file_path(project, path).await?;
        self.blocking_call(move || {
            let identity = open_user_file(path).and_then(|file| {
                let metadata = file.metadata()?;
                if !metadata.is_file() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "not a regular file",
                    ));
                }
                Ok(file_identity(&metadata))
            });
            identity.map_err(RuntimeError::UserFileRead)
        })
        .await
    }
    pub async fn work_dismissals(
        &self,
        project: Option<ProjectId>,
        kind: WorkDismissalKind,
    ) -> Result<std::collections::HashSet<hull_core::WorkDismissalIdentity>, RuntimeError> {
        self.store_call(move |store| store.work_dismissals(project, kind))
            .await
    }

    pub async fn dismiss_delivered_through(
        &self,
        project: ProjectId,
        through: hull_core::Timestamp,
    ) -> Result<std::collections::HashSet<hull_core::WorkDismissalIdentity>, RuntimeError> {
        self.store_change(Some(project), None, move |store| {
            store.dismiss_delivered_through(project, through)
        })
        .await
    }

    /// Dismisses, or with `dismissed` false restores, exact Inbox or Delivered work revisions.
    pub async fn set_work_dismissals(
        &self,
        project: Option<ProjectId>,
        dismissals: std::collections::HashSet<hull_core::WorkDismissalIdentity>,
        kind: WorkDismissalKind,
        dismissed: bool,
    ) -> Result<(), RuntimeError> {
        self.store_change(project, None, move |store| {
            store.set_work_dismissals(project, &dismissals, kind, dismissed)
        })
        .await
    }

    pub async fn import_legacy_work_dismissals(
        &self,
        set_aside: std::collections::HashSet<hull_core::DecisionId>,
        cleared_results: std::collections::HashMap<hull_core::ProjectId, hull_core::ClearedResults>,
    ) -> Result<(), RuntimeError> {
        self.store_change(None, None, move |store| {
            store.import_legacy_work_dismissals(&set_aside, &cleared_results)
        })
        .await
    }

    /// Resolves a link for user confirmation without opening or inspecting the target file.
    /// Relative paths use the originating project's stored root, or the project folder their
    /// first component names; without a project they may start with a project's displayed name,
    /// which restricts lookup to that project. An unqualified link must identify one project
    /// folder. Absolute paths are unchanged.
    ///
    /// # Errors
    /// Returns the project error, or `UserFileRead` when a path without a project exists nowhere.
    pub async fn resolve_user_file_path(
        &self,
        project: Option<ProjectId>,
        path: std::path::PathBuf,
    ) -> Result<std::path::PathBuf, RuntimeError> {
        if let (Ok(rest), Some(home)) = (path.strip_prefix("~"), std::env::home_dir()) {
            Ok(home.join(rest))
        } else if path.is_absolute() {
            Ok(path)
        } else if let Some(project) = project {
            let folders = self.project_folders(project).await?;
            Ok(folders.resolve(folders.root(), &path))
        } else {
            let mut candidates = self
                .store_call(|store| store.all_named_project_folders())
                .await?;
            self.blocking_call(move || {
                let mut parts = path.components();
                let mut relative = path.as_path();
                if let Some(std::path::Component::Normal(prefix)) = parts.next()
                    && !parts.as_path().as_os_str().is_empty()
                    && let Some((project, _, _)) = candidates
                        .iter()
                        .find(|(_, name, _)| prefix == name.as_str())
                {
                    let project = *project;
                    if candidates
                        .iter()
                        .any(|(id, name, _)| prefix == name.as_str() && *id != project)
                    {
                        return Err(RuntimeError::UserFileRead(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "Several projects have this name. Use the full file path.",
                        )));
                    }
                    candidates.retain(|(id, _, _)| *id == project);
                    relative = parts.as_path();
                }
                let mut matches = candidates
                    .iter()
                    .map(|(_, _, folders)| folders.resolve(folders.root(), relative))
                    .filter(|candidate| candidate.exists());
                let Some(path) = matches.next() else {
                    return Err(RuntimeError::UserFileRead(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "no project folder contains this file",
                    )));
                };
                if matches.any(|candidate| candidate != path) {
                    return Err(RuntimeError::UserFileRead(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "Several project folders contain this file. Use the full file path.",
                    )));
                }
                Ok(path)
            })
            .await
        }
    }

    /// Where a path written in a chat message leads. The exact path wins. A relative path that
    /// is not there is looked for above the folder the message was written in, in the project's
    /// folders, seat worktrees and Git worktrees, then as the tail of one project file. Hull chat
    /// looks in every project. With nothing found this is the exact path, so a notice can name it.
    ///
    /// # Errors
    /// Returns a file error when several files match, or the storage error.
    pub async fn find_linked_file(
        &self,
        project: Option<ProjectId>,
        context: hull_core::MessagePathContext,
        path: std::path::PathBuf,
    ) -> Result<std::path::PathBuf, RuntimeError> {
        use std::path::{Component, PathBuf};
        if path.is_absolute() || path.starts_with("~") {
            return self.resolve_user_file_path(None, path).await;
        }
        let exact = context.folders.resolve(&context.working_directory, &path);
        // `..` is relative to one folder only.
        if exact.exists() || path.components().any(|part| part == Component::ParentDir) {
            return Ok(exact);
        }
        let Some(project) = project else {
            return match self.resolve_user_file_path(None, path).await {
                Err(RuntimeError::UserFileRead(error))
                    if error.kind() == std::io::ErrorKind::NotFound =>
                {
                    Ok(exact)
                }
                found => found,
            };
        };
        let mut checkouts = self
            .store_call(|store| store.all_named_project_folders())
            .await?;
        checkouts.retain(|(id, _, _)| *id == project);
        self.blocking_call(move || {
            let path: PathBuf = path
                .components()
                .filter(|part| *part != Component::CurDir)
                .collect();
            let folders = &context.folders;
            // Never above a project folder, where a same-named file is another project's.
            let above = context.working_directory.ancestors().filter(|directory| {
                folders
                    .folders()
                    .any(|folder| directory.starts_with(&folder.root))
            });
            if let Some(found) = above
                .chain(folders.folders().map(|folder| folder.root.as_path()))
                .map(|directory| directory.join(&path))
                .find(|candidate| candidate.exists())
            {
                return Ok(found);
            }
            let mut found: Vec<_> = checkouts
                .iter()
                .map(|(_, _, folders)| folders.resolve(folders.root(), &path))
                .chain(
                    folders
                        .folders()
                        .flat_map(|folder| git_worktrees(&folder.root))
                        .map(|worktree| worktree.join(&path)),
                )
                .filter(|candidate| candidate.exists())
                .collect();
            if found.is_empty() {
                for folder in folders.folders() {
                    // A partial scan cannot tell that a match is the only one.
                    if let Ok((root, files, false)) =
                        crate::project_search::project_files(&folder.root)
                    {
                        found.extend(
                            files
                                .iter()
                                .filter(|file| std::path::Path::new(file).ends_with(&path))
                                .map(|file| root.join(file)),
                        );
                    }
                }
            }
            // One file can be listed by two routes, such as a seat worktree Git also lists.
            found.sort_by_cached_key(|file| file.canonicalize().unwrap_or_else(|_| file.clone()));
            found.dedup_by_key(|file| file.canonicalize().unwrap_or_else(|_| file.clone()));
            match found.as_slice() {
                [] => Ok(exact),
                [only] => Ok(only.clone()),
                [first, second, ..] => Err(RuntimeError::UserFileRead(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "Several files match {}, such as {} and {}. Ask for the full path.",
                        path.display(),
                        first.display(),
                        second.display()
                    ),
                ))),
            }
        })
        .await
    }

    /// Every folder of a project, its registered root first.
    ///
    /// # Errors
    /// Returns the project error when it does not exist or the read fails.
    pub async fn project_folders(
        &self,
        project: ProjectId,
    ) -> Result<hull_core::ProjectFolders, RuntimeError> {
        self.store_call(move |store| store.project_folders(project))
            .await
    }

    /// The owning project, or None for Hull chat or a removed seat.
    ///
    /// # Errors
    /// Returns an error if the seat lookup fails.
    pub async fn seat_project(&self, seat: SeatId) -> Result<Option<ProjectId>, RuntimeError> {
        self.store_call(move |store| store.seat_project(seat)).await
    }

    /// The folder a project seat works in: its saved working directory, else the project root.
    ///
    /// # Errors
    /// Returns the project or seat error, or the context error when the folder is gone or leaves the root.
    pub async fn seat_working_directory(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<std::path::PathBuf, RuntimeError> {
        self.resolved_seat_working_directory(project, seat)
            .await
            .map(|(_, directory)| directory)
    }

    /// Lists the immediate entries of a user-selected directory without an entry limit.
    /// If a child's metadata is unavailable, leave it as a file row so opening it can report the error.
    ///
    /// # Errors
    /// Returns errors resolving, opening, or enumerating the directory itself.
    pub async fn list_user_directory(
        &self,
        project: Option<ProjectId>,
        path: std::path::PathBuf,
    ) -> Result<Vec<(std::path::PathBuf, bool)>, RuntimeError> {
        let path = self.resolve_user_file_path(project, path).await?;
        self.blocking_call(move || {
            let entries = std::fs::read_dir(path).and_then(|entries| {
                entries
                    .map(|entry| {
                        let entry = entry?;
                        let path = entry.path();
                        let is_directory =
                            std::fs::metadata(&path).is_ok_and(|metadata| metadata.is_dir());
                        Ok((path, is_directory))
                    })
                    .collect()
            });
            entries.map_err(RuntimeError::UserFileRead)
        })
        .await
    }

    /// Lists a project's files as root-relative paths, so the composer can mention one with `@`.
    /// Also returns the project root when the seat works in another folder: its file tools resolve
    /// relative paths there, so a mention must name the file absolutely. A project with several
    /// folders lists each folder's files under its name, which resolves from any working folder.
    ///
    /// # Errors
    /// Returns the project or seat error, or a file error when a folder is missing.
    pub async fn project_files(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<ProjectFileSuggestions, RuntimeError> {
        let (folders, working_directory) =
            self.resolved_seat_working_directory(project, seat).await?;
        self.blocking_call(move || {
            let mut suggestions = ProjectFileSuggestions::default();
            for folder in folders.folders() {
                let (root, paths, incomplete) = crate::project_search::project_files(&folder.root)
                    .map_err(|()| {
                        RuntimeError::UserFileRead(std::io::Error::new(
                            std::io::ErrorKind::NotFound,
                            format!("the project folder {} is missing", folder.root.display()),
                        ))
                    })?;
                suggestions.incomplete |= incomplete;
                if folders.is_multiple() {
                    let prefixed = paths
                        .into_iter()
                        .map(|path| format!("{}/{path}", folder.name));
                    suggestions.paths.extend(prefixed);
                } else {
                    suggestions.absolute_root = (working_directory != root).then_some(root);
                    suggestions.paths = paths;
                }
            }
            Ok(suggestions)
        })
        .await
    }

    /// Reads a local file after the user has confirmed the resolved path.
    ///
    /// # Errors
    /// Returns the project or filesystem error without a file-size limit.
    pub async fn read_user_confirmed_file(
        &self,
        project: Option<ProjectId>,
        path: std::path::PathBuf,
    ) -> Result<Vec<u8>, RuntimeError> {
        let path = self.resolve_user_file_path(project, path).await?;
        self.blocking_call(move || {
            use std::io::Read as _;
            let mut options = std::fs::OpenOptions::new();
            options.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.custom_flags(libc::O_NONBLOCK);
            }
            let read = || -> std::io::Result<Vec<u8>> {
                let mut file = options.open(path)?;
                if !file.metadata()?.is_file() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "not a regular file",
                    ));
                }
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes)?;
                Ok(bytes)
            };
            read().map_err(RuntimeError::UserFileRead)
        })
        .await
    }

    /// Reads one run by its exact ID without loading project history.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or Store cannot read or decode the run.
    pub async fn run_record(
        &self,
        project: Option<ProjectId>,
        run: RunId,
    ) -> Result<Option<hull_core::RunRecord>, RuntimeError> {
        self.store_call(move |store| store.run_record(project, run))
            .await
    }

    /// Reads a project's run state and its associated work, if the run exists.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or the run cannot be read.
    pub async fn work_run_status(
        &self,
        project: ProjectId,
        run: RunId,
    ) -> Result<Option<(Option<TaskId>, hull_core::RunState)>, RuntimeError> {
        self.store_call(move |store| {
            Ok(store
                .run_record(Some(project), run)?
                .map(|record| (record.context.task(), record.state)))
        })
        .await
    }

    /// Reads the latest run for each requested task from one bounded Store snapshot.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down, the task set is too large, or Store cannot
    /// read or decode the requested records.
    pub async fn latest_runs_for_tasks(
        &self,
        project: ProjectId,
        tasks: Vec<TaskId>,
    ) -> Result<Vec<(TaskId, RunId, hull_core::RunState)>, RuntimeError> {
        self.store_call(move |store| {
            Ok(store
                .latest_runs_for_tasks(project, &tasks)?
                .into_iter()
                .filter_map(|record| {
                    record
                        .context
                        .task()
                        .map(|task| (task, record.context.run, record.state))
                })
                .collect())
        })
        .await
    }

    /// Reads the latest run for one task without loading project history.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or Store cannot read or decode the run.
    pub async fn latest_run_for_task(
        &self,
        project: ProjectId,
        task: TaskId,
    ) -> Result<Option<(RunId, hull_core::RunState)>, RuntimeError> {
        self.store_call(move |store| {
            Ok(store
                .latest_run_for_task(project, task)?
                .map(|record| (record.context.run, record.state)))
        })
        .await
    }

    /// Returns the most recently inserted run for a seat in a project.
    ///
    /// This is a targeted lookup for consumers that need one run, not a replacement for the
    /// bounded startup snapshot or its recovery semantics.
    ///
    /// # Errors
    ///
    /// Returns a Runtime error if shutdown, Store worker admission, or the Store query fails.
    pub async fn latest_run_for_seat(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<Option<RunId>, RuntimeError> {
        self.store_call(move |store| store.latest_run_for_seat(project, seat))
            .await
    }

    /// Returns the newest running turn for a seat in its validated scope.
    ///
    /// # Errors
    /// Returns an error if the seat is outside the requested scope or the store cannot be read.
    pub async fn active_seat_run(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<Option<crate::RunAdmitted>, RuntimeError> {
        self.store_call(move |store| {
            let Some(run) = store.latest_run_for_seat(project, seat)? else {
                return Ok(None);
            };
            Ok(store
                .run_record(project, run)?
                .filter(|record| {
                    record.context.owner == seat && record.state == hull_core::RunState::Running
                })
                .map(|record| crate::RunAdmitted {
                    project,
                    task: record.context.task(),
                    run,
                    attempt: record.attempt,
                    owner: seat,
                }))
        })
        .await
    }

    /// Reads a bounded, coherent project roster through the blocking Store boundary.
    ///
    /// # Errors
    ///
    /// Returns a Store error if the project is absent or the requested limit is invalid, and a
    /// Runtime error if shutdown or Store worker admission prevents the read.
    pub async fn project_roster(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<ProjectRoster, RuntimeError> {
        self.project_roster_with_team_definition_issue(project, limit)
            .await
            .map(|(roster, _)| roster)
    }

    /// Reads the project roster and any safe team-file issue category for Project Home.
    ///
    /// # Errors
    /// Returns a Store error if the project is absent or the requested limit is invalid, and a
    /// Runtime error if shutdown or Store worker admission prevents the read.
    pub async fn project_roster_with_team_definition_issue(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<(ProjectRoster, Option<crate::ProjectTeamDefinitionIssueKind>), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let issue = match self.prepare_project_team_definition(project).await {
            Ok(_) => self
                .inner
                .project_team_definition_issues
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&project)
                .copied(),
            Err(RuntimeError::ProjectRootChanged) => {
                Some(crate::ProjectTeamDefinitionIssueKind::SyncWriteFailed)
            }
            Err(error) => return Err(error),
        };
        let roster = self.project_roster_internal(project, limit).await?;
        Ok((roster, issue))
    }

    pub(super) async fn project_roster_internal(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<ProjectRoster, RuntimeError> {
        self.store_call(move |store| store.project_roster(project, limit))
            .await
    }

    /// Reads the selected project's archive status without loading the project list.
    ///
    /// # Errors
    /// Returns an error if the project does not exist or the read fails.
    pub async fn project_is_archived(&self, project: ProjectId) -> Result<bool, RuntimeError> {
        self.store_call(move |store| store.project_is_archived(project))
            .await
    }

    /// File name an older database was moved to when Hull started with empty data.
    ///
    /// # Errors
    /// Returns an error if the Store worker is unavailable.
    pub async fn data_reset(&self) -> Result<Option<String>, RuntimeError> {
        self.store_call(|store| Ok(store.moved_aside_as().map(str::to_owned)))
            .await
    }

    /// Reads a bounded page of projects, ordered by active status and explicit order.
    ///
    /// # Errors
    ///
    /// Returns a Store error if the page limit or offset is invalid, and a Runtime error if
    /// shutdown or Store worker admission prevents the read.
    pub async fn list_projects(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListPage, RuntimeError> {
        self.store_call(move |store| store.list_projects(offset, limit))
            .await
    }

    /// Reads one bounded decision inbox page for the host-authorized local-user context.
    ///
    /// # Errors
    ///
    /// Returns a Store error for an invalid page/cursor or missing authorized project, and a
    /// Runtime error if shutdown or Store worker admission prevents the read.
    pub async fn decision_inbox_page(
        &self,
        context: &DecisionReadContext,
        filter: DecisionInboxFilter,
        after_id: Option<DecisionId>,
        limit: usize,
    ) -> Result<DecisionInboxPage, RuntimeError> {
        let projects = context.authorized_projects.clone();
        let include_host = context.include_host;
        self.store_call(move |store| {
            store.decision_inbox_page(&projects, include_host, filter, after_id, limit)
        })
        .await
    }

    /// Reads the next 100-entry inbox page for the authorized scope.
    ///
    /// # Errors
    /// Returns an error on an invalid cursor, a missing project, or failed read admission.
    pub async fn decision_inbox_feed_page(
        &self,
        context: &DecisionReadContext,
        filter: DecisionInboxFilter,
        after_id: Option<DecisionId>,
    ) -> Result<DecisionInboxPage, RuntimeError> {
        self.decision_inbox_page(context, filter, after_id, 100)
            .await
    }

    /// Reads every decision waiting on the user in the authorized scope, oldest first.
    /// # Errors
    /// Returns an error if any inbox page cannot be read.
    pub async fn decision_inbox_waiting(
        &self,
        context: &DecisionReadContext,
    ) -> Result<Vec<hull_core::DecisionSnapshot>, RuntimeError> {
        let mut after_id = None;
        let mut waiting = Vec::new();
        loop {
            let page = self
                .decision_inbox_feed_page(context, DecisionInboxFilter::WaitingOnYou, after_id)
                .await?;
            waiting.extend(page.decisions);
            after_id = page.next_after_id;
            if after_id.is_none() {
                return Ok(waiting);
            }
        }
    }

    /// Counts decisions waiting on the user in the authorized scope.
    /// # Errors
    /// Returns an error if any inbox page cannot be read.
    pub async fn decision_inbox_count(
        &self,
        context: &DecisionReadContext,
    ) -> Result<usize, RuntimeError> {
        Ok(self.decision_inbox_waiting(context).await?.len())
    }

    /// Reads the current decision and its recorded answer in a host-authorized project set.
    ///
    /// `Ok(None)` means the decision is missing or the project is outside the authorized set.
    /// Other Store, worker-admission, and shutdown failures remain errors so callers can keep the
    /// prior snapshot and report that its status is unknown.
    ///
    /// # Errors
    ///
    /// Returns a Runtime or Store error if the read cannot be completed.
    pub async fn get_decision(
        &self,
        context: &DecisionReadContext,
        project: impl Into<Option<ProjectId>>,
        decision: DecisionId,
    ) -> Result<Option<hull_core::DecisionRecord>, RuntimeError> {
        let projects = context.authorized_projects.clone();
        let include_host = context.include_host;
        let project = project.into();
        self.store_call(move |store| {
            match store.get_decision(
                hull_store::DecisionReadScope::new(&projects, include_host, project),
                decision,
            ) {
                Ok(record) => Ok(Some(record)),
                Err(StoreError::Decision(hull_store::DecisionErrorKind::NotFound)) => Ok(None),
                Err(error) => Err(error),
            }
        })
        .await
    }

    /// Reads up to 100 entries of decision history in the authorized scope.
    ///
    /// # Errors
    ///
    /// Returns a Store error for an invalid page/cursor, an unauthorized project, or a missing
    /// decision, and a Runtime error if shutdown or Store worker admission prevents the read.
    pub async fn decision_history_page(
        &self,
        context: &DecisionReadContext,
        project: impl Into<Option<ProjectId>>,
        decision: DecisionId,
        before_id: Option<u64>,
    ) -> Result<DecisionHistoryPage, RuntimeError> {
        let projects = context.authorized_projects.clone();
        let include_host = context.include_host;
        let project = project.into();
        self.store_call(move |store| {
            store.decision_history_page(&projects, include_host, project, decision, before_id, 100)
        })
        .await
    }

    /// Returns the coherent mission tree used by the project sidebar.
    /// Counts include only open decisions routed to the user at the returned project cursor.
    ///
    /// # Errors
    ///
    /// Returns a runtime error if the project is missing or its persisted snapshot cannot be read.
    pub async fn project_mission_snapshot(
        &self,
        project: ProjectId,
    ) -> Result<ProjectMissionSnapshot, RuntimeError> {
        self.store_call(move |store| store.project_mission_snapshot(project))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn page_identity_detects_replacement_and_missing_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("large.txt");
        std::fs::write(&path, "first").unwrap();
        set_fixed_mtime(&path);
        let original = read_file_page(path.clone(), 0).unwrap();
        // An edit of the same inode with a restored mtime still changes the identity.
        std::fs::write(&path, "again").unwrap();
        set_fixed_mtime(&path);
        let first = read_file_page(path.clone(), 0).unwrap();
        assert_eq!(original.identity.inode, first.identity.inode);
        assert_eq!(original.identity.modified, first.identity.modified);
        assert_ne!(original.identity, first.identity);
        let replacement_path = directory.path().join("replacement.txt");
        std::fs::write(&replacement_path, "other").unwrap();
        set_fixed_mtime(&replacement_path);
        std::fs::rename(&replacement_path, &path).unwrap();
        let replacement = read_file_page(path.clone(), 0).unwrap();
        assert_eq!(first.bytes.len(), replacement.bytes.len());
        assert_eq!(first.identity.modified, replacement.identity.modified);
        assert_ne!(first.identity, replacement.identity);
        std::fs::remove_file(&path).unwrap();
        assert!(read_file_page(path, 0).is_err());
    }

    #[test]
    fn cited_page_scans_without_retaining_the_prefix() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("large.txt");
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        let mut file = open_user_file(path.clone()).unwrap();
        assert_eq!(file_offset_for_line(&mut file, 3).unwrap(), 8);
        let page = read_file_page_from_file(file, 8).unwrap();
        assert_eq!(page.bytes, b"three\n");
        assert!(read_file_page_at_missing_line(path).is_err());
    }

    fn read_file_page_at_missing_line(path: std::path::PathBuf) -> std::io::Result<()> {
        let mut file = open_user_file(path)?;
        let _ = file_offset_for_line(&mut file, 5)?;
        Ok(())
    }

    #[cfg(unix)]
    fn set_fixed_mtime(path: &std::path::Path) {
        use std::os::unix::ffi::OsStrExt as _;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let time = libc::timeval {
            tv_sec: 1_700_000_000,
            tv_usec: 123_456,
        };
        // This test controls both temporary files and sets both access and modification times.
        assert_eq!(
            unsafe { libc::utimes(path.as_ptr(), [time, time].as_ptr()) },
            0
        );
    }
}
