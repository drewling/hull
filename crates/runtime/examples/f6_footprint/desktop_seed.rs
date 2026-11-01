use hull_core::{CommandId, ProjectId};
use hull_runtime::{RuntimeCommand, ShutdownMode, open_project_free_host_runtime};
use std::{
    env,
    error::Error,
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
};

pub(super) async fn seed(args: &[String]) -> Result<(), Box<dyn Error>> {
    let data_dir = option_path(args, "--data-dir")?;
    let project_root = option_path(args, "--project-root")?;
    let scratch_root = env::var_os("JCODE_SCRATCH_DIR")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".jcode/scratch")))
        .ok_or("scratch root is unavailable")?
        .canonicalize()?;
    let data_dir = data_dir.canonicalize()?;
    let project_root = project_root.canonicalize()?;
    if !is_isolated_child(&data_dir, &scratch_root)
        || !is_isolated_child(&project_root, &scratch_root)
    {
        return Err(
            "desktop seed paths must be existing children of the Jcode scratch directory".into(),
        );
    }
    if !data_dir.is_dir() || !project_root.is_dir() || data_dir.join("hull.sqlite").exists() {
        return Err("desktop seed requires empty, existing data and project directories".into());
    }

    let project = ProjectId::new();
    let project_id_path = data_dir.join("project-id");
    let mut project_id_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&project_id_path)?;
    writeln!(project_id_file, "{}", project.as_uuid())?;
    project_id_file.sync_all()?;

    let opened = open_project_free_host_runtime(&data_dir).await?;
    let runtime = opened.runtime;
    let result = runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Desktop footprint fixture".to_owned(),
            root: Some(project_root.clone()),
        })
        .await;
    if let Err(error) = result {
        let _ = runtime.shutdown(ShutdownMode::Drain).await;
        return Err(error.into());
    }
    let roster = runtime.project_roster(project, 1).await?;
    if roster.project.root.as_deref() != Some(project_root.as_path()) || !roster.seats.is_empty() {
        let _ = runtime.shutdown(ShutdownMode::Drain).await;
        return Err("desktop seed project root or empty roster did not verify".into());
    }
    runtime.shutdown(ShutdownMode::Drain).await?;
    println!(
        "project_id={}\nproject_root={}",
        project,
        project_root.display()
    );
    Ok(())
}

fn option_path(args: &[String], name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let mut values = args.iter().filter(|arg| arg.as_str() == name);
    if values.next().is_none() {
        return Err(format!("missing {name}").into());
    }
    let index = args
        .iter()
        .position(|arg| arg == name)
        .ok_or("option index missing")?;
    let value = args
        .get(index + 1)
        .ok_or_else(|| format!("{name} requires a path"))?;
    if value.starts_with('-') {
        return Err(format!("{name} requires a path").into());
    }
    Ok(PathBuf::from(value))
}

fn is_isolated_child(path: &Path, scratch_root: &Path) -> bool {
    path != scratch_root && path.starts_with(scratch_root)
}
