//! Local slash-help dispatch. Discovery never expands or executes a command.

use super::{CliError, CommandId, Path, ProjectId, Runtime, RuntimeCommand, SeatId};
use crate::commands::{CommandKind, CommandRegistry, CommandScope};
use serde_json::{Value, json};
use std::{env, fs};

/// Recognizes the reserved help operation, not similarly named custom commands.
#[must_use]
pub fn is_help_request(text: &str) -> bool {
    text.trim_start()
        .strip_prefix("/help")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// Opens local command discovery without provider, credential, MCP or tool initialization.
/// A fresh workspace may gain its project record, but no seat, task or run is created.
///
/// # Errors
/// Returns an error if local workspace identity, Store ownership or project data is unavailable.
pub async fn open_help_runtime(data_dir: &Path) -> Result<(Runtime, ProjectId), CliError> {
    let data_dir = data_dir.to_path_buf();
    let (store, project, root, artifacts) = tokio::task::spawn_blocking(move || {
        fs::create_dir_all(&data_dir)
            .map_err(|error| CliError(format!("create data directory: {error}")))?;
        let project = super::load_or_create_project_id(&data_dir)?;
        let root = env::current_dir()
            .map_err(|error| CliError(format!("read current directory: {error}")))?;
        let store = hull_store::Store::open(data_dir.join("hull.sqlite")).map_err(|error| {
            if matches!(error, hull_store::StoreError::CoordinatorAlreadyRunning) {
                CliError(super::STORE_COORDINATOR_BUSY_MESSAGE.into())
            } else {
                CliError(format!("open local Hull Store: {error}"))
            }
        })?;
        Ok::<_, CliError>((store, project, root, data_dir.join("artifacts")))
    })
    .await
    .map_err(|_| CliError("open local help: blocking worker failed".into()))??;
    let runtime = Runtime::new(store, artifacts, Vec::new(), Vec::new())?;
    match runtime.project_roster(project, 1).await {
        Ok(_) => {}
        Err(crate::RuntimeError::Store(hull_store::StoreError::ProjectNotFound)) => {
            runtime
                .submit(RuntimeCommand::CreateProject {
                    command_id: CommandId::new(),
                    project,
                    name: "My workspace".into(),
                    root: Some(root),
                })
                .await?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok((runtime, project))
}

pub(super) async fn dispatch(
    runtime: &Runtime,
    project: ProjectId,
    seat: Option<SeatId>,
    text: &str,
) -> Result<Value, CliError> {
    if let Some(seat) = seat {
        runtime
            .store_call(move |store| store.project_seat(project, seat))
            .await?;
    }
    let home = env::var_os("HOME").map(std::path::PathBuf::from);
    let registry = runtime.command_registry(project, home.as_deref()).await?;
    let invocation = registry
        .parse(text)
        .map_err(|error| CliError(error.to_string()))?
        .ok_or_else(|| CliError("expected /help".into()))?;
    if invocation.entry.kind != CommandKind::BuiltIn || invocation.entry.name != "help" {
        return Err(CliError("expected the built-in /help operation".into()));
    }
    if !invocation.arguments.is_empty() {
        return Err(CliError(
            "/help takes no arguments; use /help to list commands".into(),
        ));
    }
    Ok(project_help(&registry, project, seat))
}

fn availability(kind: CommandKind, name: &str, has_seat: bool) -> (&'static str, &'static str) {
    match (kind, name, has_seat) {
        (CommandKind::BuiltIn, "help", _) => ("local", "Lists commands locally without a model"),
        (CommandKind::BuiltIn, "init", _) => (
            "preview",
            "Previews project AGENTS.md locally without writing files; apply is not implemented",
        ),
        (CommandKind::BuiltIn, "compact", _) => (
            "operation",
            "Requires an existing conversation and configured model; delivery controls apply",
        ),
        (CommandKind::BuiltIn, "undo", _) => (
            "operation",
            "Restores the latest retained project-file changes for the selected seat; conflicts are left untouched and shell effects are not undoable",
        ),
        (CommandKind::BuiltIn, "clear", true) => (
            "operation",
            "Marks this seat's transcript context as cleared without deleting saved history. No provider request is made",
        ),
        (CommandKind::BuiltIn, "model", true) => (
            "operation",
            "Changes this seat's model using one configured route ID",
        ),
        (CommandKind::BuiltIn, _, _) => (
            "unavailable",
            "Not implemented on this CLI slash-command surface",
        ),
        _ => (
            "prompt",
            "Expands into a model request when invoked; configuration, input validation and delivery controls apply",
        ),
    }
}

fn project_help(registry: &CommandRegistry, project: ProjectId, seat: Option<SeatId>) -> Value {
    let commands = registry.entries().iter().map(|entry| {
        let (availability, note) = availability(entry.kind, &entry.name, seat.is_some());
        json!({
            "name": entry.name,
            "description": entry.description,
            "kind": match entry.kind { CommandKind::BuiltIn => "built_in", CommandKind::Custom => "custom", CommandKind::Skill => "skill" },
            "scope": entry.scope.map(|scope| match scope { CommandScope::Project => "project", CommandScope::User => "user" }),
            "source": entry.source,
            "shadowed_sources": entry.shadowed_sources,
            "availability": availability,
            "note": note,
        })
    }).collect::<Vec<_>>();
    let diagnostics = registry.diagnostics().iter().map(|diagnostic| json!({
        "source": diagnostic.source,
        "message": diagnostic.message,
        "kind": match diagnostic.kind {
            crate::commands::CommandDiagnosticKind::Definition => "definition",
            crate::commands::CommandDiagnosticKind::IncompleteDiscovery => "incomplete_discovery",
        },
    })).collect::<Vec<_>>();
    let mut answer = String::from(
        "Hull CLI slash commands\nExamples: hull -p '/help' | hull seat SEAT_ID send '/help'\nThis lists local definitions, not model readiness or App support.\n",
    );
    for entry in registry.entries() {
        use std::fmt::Write as _;
        let (availability, note) = availability(entry.kind, &entry.name, seat.is_some());
        let _ = writeln!(
            answer,
            "/{} [{availability}]: {}. {note}",
            entry.name, entry.description
        );
        if let Some(source) = &entry.source {
            let _ = writeln!(answer, "  Source: {}", source.display());
        }
        for source in &entry.shadowed_sources {
            let _ = writeln!(answer, "  Shadowed source: {}", source.display());
        }
    }
    for diagnostic in registry.diagnostics() {
        use std::fmt::Write as _;
        let _ = writeln!(
            answer,
            "Warning ({}): {}",
            diagnostic.source.display(),
            diagnostic.message
        );
    }
    let mut value = json!({
        "operation": "help", "project": project, "seat": seat,
        "surface": if seat.is_some() { "cli_seat_send" } else { "cli_pipe" },
        "commands": commands, "diagnostics": diagnostics, "answer": answer,
    });
    value["events"] = json!([{"type": "command.help", "project": project, "seat": seat, "answer": answer, "commands": value["commands"], "diagnostics": value["diagnostics"]}]);
    value
}

#[cfg(test)]
mod tests {
    use super::availability;
    use crate::commands::CommandKind;

    #[test]
    fn model_and_clear_help_reflect_seat_requirements() {
        assert_eq!(
            availability(CommandKind::BuiltIn, "model", true).0,
            "operation"
        );
        assert_eq!(
            availability(CommandKind::BuiltIn, "model", false).0,
            "unavailable"
        );
        assert_eq!(
            availability(CommandKind::BuiltIn, "clear", true).0,
            "operation"
        );
        assert_eq!(
            availability(CommandKind::BuiltIn, "clear", false).0,
            "unavailable"
        );
        assert!(
            availability(CommandKind::BuiltIn, "clear", true)
                .1
                .contains("without deleting saved history")
        );
    }
}
