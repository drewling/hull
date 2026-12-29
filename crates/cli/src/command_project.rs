//! Which project a command works on. The running app and a standalone CLI both decide it here.

use super::{
    CliCommand, CliError, PROJECT_LIST_LIMIT, Path, PathBuf, ProjectId, Runtime, is_help_request,
    is_init_request, parse_id,
    runtime_setup::{load_or_create_project_id, with_data_dir},
};
use hull_core::{ProjectCreationOutcome, ProjectFolders};

/// What a command does with its project.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ProjectUse {
    /// Only reads, so it never creates a project, a seat or the saved project ID.
    Read,
    /// Changes or runs work in a project that already exists.
    Change,
    /// Runs a prompt, starting a project in the folder when there is none.
    Prompt,
}

impl ProjectUse {
    pub(super) fn of(command: &CliCommand) -> Self {
        match command {
            CliCommand::Pipe {
                prompt: Some(text), ..
            }
            | CliCommand::SeatSend { text, .. }
                if is_help_request(text) || is_init_request(text) =>
            {
                Self::Read
            }
            CliCommand::Pipe { .. } => Self::Prompt,
            CliCommand::Status
            | CliCommand::Seats { .. }
            | CliCommand::SeatTranscript { .. }
            | CliCommand::Projects { .. }
            | CliCommand::WorkList { .. }
            | CliCommand::WorkStatus { .. }
            | CliCommand::Inbox => Self::Read,
            CliCommand::Run { .. }
            | CliCommand::SeatSend { .. }
            | CliCommand::WorkCreate { .. }
            | CliCommand::WorkAccept { .. }
            | CliCommand::InboxAnswer { .. }
            | CliCommand::Mcp
            | CliCommand::VoiceInstall
            | CliCommand::Auth(_) => Self::Change,
            #[cfg(windows)]
            CliCommand::ProfileAclMigrate { .. } => Self::Change,
        }
    }
}

/// Finds the command's project: the one it names, else the innermost open project containing
/// `folder`, else the `saved` one an earlier prompt started. Only a prompt creates a missing one.
pub(super) async fn command_project(
    runtime: &Runtime,
    data_dir: &Path,
    saved: Option<ProjectId>,
    command: &CliCommand,
    folder: PathBuf,
) -> Result<Option<ProjectId>, CliError> {
    let mut projects = Vec::new();
    let mut next = Some(0);
    while let Some(offset) = next {
        let page = runtime.list_projects(offset, PROJECT_LIST_LIMIT).await?;
        projects.extend(page.projects);
        next = page.next_offset;
    }
    if let CliCommand::WorkCreate { project, .. }
    | CliCommand::WorkList { project, .. }
    | CliCommand::WorkAccept { project, .. }
    | CliCommand::WorkStatus { project, .. } = command
        && let Some(named) = project
    {
        let named = parse_id::<ProjectId>(named, "project")?;
        return if projects.iter().any(|project| project.id == named) {
            Ok(Some(named))
        } else {
            Err(CliError("project was not found".into()))
        };
    }
    // Windows stores canonical project roots, while a terminal usually reports a drive-letter
    // cwd without the verbatim prefix. Keep the original spelling for older saved paths.
    #[cfg(windows)]
    let canonical_folder = hull_runtime::canonical_project_root(folder.clone())
        .await
        .ok();
    #[cfg(windows)]
    let folder_paths = [Some(folder.as_path()), canonical_folder.as_deref()];
    #[cfg(unix)]
    let folder_paths = [Some(folder.as_path())];
    let containing = projects
        .iter()
        .filter(|project| project.archived_at.is_none())
        .filter_map(|project| {
            let folders = ProjectFolders::new(project.root.clone(), project.added_folders.clone());
            let depth = folder_paths
                .iter()
                .flatten()
                .filter_map(|path| folders.containing(path))
                .map(|folder| folder.root.components().count())
                .max()?;
            Some((depth, project.id))
        })
        .max_by_key(|(depth, _)| *depth)
        .map(|(_, project)| project);
    let found = containing
        .or_else(|| saved.filter(|saved| projects.iter().any(|project| project.id == *saved)));
    if found.is_some() || ProjectUse::of(command) != ProjectUse::Prompt {
        return Ok(found);
    }
    let id = with_data_dir(data_dir, load_or_create_project_id).await?;
    let (ProjectCreationOutcome::Created(project) | ProjectCreationOutcome::AlreadyExists(project)) =
        runtime
            .create_project(id, "My workspace".into(), folder)
            .await?;
    Ok(Some(project))
}

/// The project of a command that cannot run without one.
///
/// # Errors
/// Returns an error that says how to get a project when there is none.
pub fn require_project(project: Option<ProjectId>) -> Result<ProjectId, CliError> {
    project.ok_or_else(|| {
        CliError(
            "No Hull project contains this folder. Add the folder in Hull, or run `hull -p PROMPT` here to start one."
                .into(),
        )
    })
}
