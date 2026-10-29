//! Read-only project instruction preview. No model request or file write is admitted.

use super::{CliError, ProjectId, Runtime, SeatId};
use hull_core::{ContentHash, ProjectRelativePath};
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path};

const MAX_PREVIEW_BYTES: u64 = 64 * 1024;

#[must_use]
pub fn is_init_request(text: &str) -> bool {
    text.trim_start()
        .strip_prefix("/init")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

pub(super) async fn dispatch(
    runtime: &Runtime,
    project: ProjectId,
    seat: Option<SeatId>,
    text: &str,
) -> Result<Value, CliError> {
    if text.trim() != "/init" {
        return Err(CliError(
            "/init takes no arguments and only previews instructions; no instruction files are written".into(),
        ));
    }
    if let Some(seat) = seat {
        runtime
            .store_call(move |store| store.project_seat(project, seat))
            .await?;
    }
    let roster = runtime.project_roster(project, 1).await?;
    let root = roster.project.root.ok_or_else(|| {
        CliError(
            "/init requires a registered project root; no instruction files were written".into(),
        )
    })?;
    let name = roster.project.name;
    let (target, existing) = tokio::task::spawn_blocking(move || {
        let root = fs::canonicalize(root)
            .map_err(|error| CliError(format!("read project root: {error}")))?;
        let target = root.join("AGENTS.md");
        let existing = inspect_target(&root, &target)?;
        Ok::<_, CliError>((target, existing))
    })
    .await
    .map_err(|_| {
        CliError("instruction preview worker failed; no instruction files were written".into())
    })??;
    let exists = existing.is_some();
    let proposed = existing.unwrap_or_else(|| format!(
        "# Project instructions\n\nProject: {name}\n\n## Working agreements\n\n- Follow the project's existing conventions.\n- Verify changes with the project's documented checks.\n- Ask before destructive changes.\n"
    ));
    let state = if exists {
        "Existing instructions preserved verbatim"
    } else {
        "Starter proposal based only on the registered project name"
    };
    let answer = format!(
        "Instruction preview only\nTarget: {}\n{state}.\nNo instruction files were written. Fresh workspace bootstrap may create Hull identity/project metadata. Review and save manually if desired; apply is not implemented.\n\n{proposed}",
        target.display(),
    );
    let mut value = json!({
        "operation": "init_preview", "project": project, "seat": seat,
        "target": target, "target_exists": exists,
        "existing_hash": if exists { Some(ContentHash::sha256(proposed.as_bytes())) } else { None },
        "proposed_content": proposed, "instruction_written": false,
        "bootstrap_notice": "Fresh workspace bootstrap may create Hull identity/project metadata", "answer": answer,
    });
    value["events"] = json!([{
        "type": "command.init_preview", "project": project, "seat": seat,
        "target": value["target"], "target_exists": exists,
        "proposed_content": value["proposed_content"], "instruction_written": false,
        "bootstrap_notice": value["bootstrap_notice"], "answer": answer,
    }]);
    Ok(value)
}

fn inspect_target(root: &Path, target: &Path) -> Result<Option<String>, CliError> {
    match fs::symlink_metadata(target) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(CliError(format!("inspect {}: {error}", target.display()))),
        Ok(metadata) if !metadata.is_file() || metadata.file_type().is_symlink() => {
            return Err(CliError(format!(
                "{} must be a regular non-symlink file; no instruction files were written",
                target.display()
            )));
        }
        Ok(_) => {}
    }
    let relative = ProjectRelativePath::new("AGENTS.md".into())
        .map_err(|_| CliError("invalid instruction target".into()))?;
    let file = crate::project_file_read::open_project_file(root, &relative).map_err(|_| {
        CliError(format!(
            "cannot safely open {}; no instruction files were written",
            target.display()
        ))
    })?;
    let mut bytes = Vec::new();
    file.take(MAX_PREVIEW_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| CliError(format!("read {}: {error}", target.display())))?;
    if bytes.len() as u64 > MAX_PREVIEW_BYTES {
        return Err(CliError(format!(
            "{} exceeds the 64 KiB preview limit; inspect it directly, no instruction files were written",
            target.display()
        )));
    }
    String::from_utf8(bytes).map(Some).map_err(|_| {
        CliError(format!(
            "{} is not UTF-8; no instruction files were written",
            target.display()
        ))
    })
}
