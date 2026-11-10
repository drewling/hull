//! Real binary help coverage: no provider bootstrap or work admission.

use hull_cli as cli;
use hull_core::{CommandId, ProjectId, SeatId};
use hull_runtime::{RuntimeCommand, ShutdownMode};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;

pub(super) fn command(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hull"));
    command
        .current_dir(root.join("project"))
        .env("HULL_DATA_DIR", root.join("data"))
        .env("HOME", root.join("home"));
    command
}

pub(super) fn fixture() -> TempDir {
    let root = TempDir::new().unwrap();
    for directory in [
        "project/.agents/commands",
        "project/.claude/commands",
        "home/.agents/commands",
        "data",
    ] {
        fs::create_dir_all(root.path().join(directory)).unwrap();
    }
    // Invalid configs prove local help does not even initialize provider/MCP paths.
    fs::write(
        root.path().join("data/provider-routes.json"),
        "not provider config",
    )
    .unwrap();
    fs::write(
        root.path().join("data/provider-auth.json"),
        "not auth metadata",
    )
    .unwrap();
    fs::write(root.path().join("project/.mcp.json"), "not MCP config").unwrap();
    fs::write(
        root.path().join("project/.agents/commands/help.md"),
        "DO NOT EXECUTE SHADOW",
    )
    .unwrap();
    fs::write(
        root.path().join("project/.agents/commands/review.md"),
        "---\ndescription: Project review\n---\nSECRET BODY NOT HELP",
    )
    .unwrap();
    fs::write(
        root.path().join("home/.agents/commands/review.md"),
        "---\ndescription: Losing user review\n---\nother",
    )
    .unwrap();
    root
}

pub(super) fn succeeded(output: &Output) -> &str {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("Running one task"));
    std::str::from_utf8(&output.stdout).unwrap()
}

fn assert_seat_clear_help(value: &Value) {
    let commands = value["commands"].as_array().unwrap();
    let model = commands
        .iter()
        .find(|entry| entry["name"] == "model")
        .unwrap();
    assert_eq!(model["availability"], "operation");
    let clear = commands
        .iter()
        .find(|entry| entry["name"] == "clear")
        .unwrap();
    assert_eq!(clear["availability"], "operation");
    assert_eq!(
        clear["description"],
        "Clear the current conversation context without deleting saved history"
    );
    assert!(
        clear["note"]
            .as_str()
            .unwrap()
            .contains("without deleting saved history")
    );
    assert!(value["answer"].as_str().unwrap().contains(
        "/clear [operation]: Clear the current conversation context without deleting saved history"
    ));
}

pub(super) fn durable_counts(root: &Path) -> (i64, i64, i64, i64) {
    let connection = rusqlite::Connection::open(root.join("data/hull.sqlite")).unwrap();
    connection.query_row(
        "SELECT (SELECT count(*) FROM seats),(SELECT count(*) FROM tasks),(SELECT count(*) FROM runs),(SELECT count(*) FROM events)",
        [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).unwrap()
}

pub(super) fn assert_fixed_host_lead(root: &Path) {
    let connection = rusqlite::Connection::open(root.join("data/hull.sqlite")).unwrap();
    let (project_id, role): (Option<String>, String) = connection
        .query_row(
            "SELECT project_id, role FROM seats WHERE id=?1",
            [SeatId::HULL_LEAD.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("fresh store contains the fixed Hull lead seat");
    assert_eq!(project_id, None);
    assert_eq!(role, "lead");
}

#[test]
fn global_help_and_version_succeed_while_bare_voice_reports_usage() {
    let root = fixture();

    for argument in ["--help", "help"] {
        let output = command(root.path()).arg(argument).output().unwrap();
        assert!(
            output.status.success(),
            "{argument}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).starts_with("Usage: hull "));
        assert_eq!(output.stderr.as_slice(), b"");
    }

    let output = command(root.path()).arg("--version").output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        output.stdout,
        format!("hull {}\n", env!("CARGO_PKG_VERSION")).as_bytes()
    );
    assert_eq!(output.stderr.as_slice(), b"");

    let output = command(root.path()).arg("voice").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout.as_slice(), b"");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Usage: hull "));

    let output = command(root.path())
        .args(["voice", "--help"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout.as_slice(), b"");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Usage: hull "));
}

#[test]
fn voice_install_help_prints_subcommand_usage_without_installing_model() {
    let root = fixture();
    let output = command(root.path())
        .args(["voice", "install", "--help"])
        .output()
        .unwrap();

    let help = succeeded(&output);
    assert!(help.starts_with("Usage: hull voice install\n"));
    assert!(help.contains("Downloads and installs the Parakeet v3 int8 speech recognition model."));
    assert!(help.contains("The model is licensed under CC BY 4.0."));
    assert!(!root.path().join("data/artifacts").exists());
    assert!(!root.path().join("data/hull.sqlite").exists());
}

#[test]
fn slash_help_pipe_is_local_with_truthful_discovery_and_no_work_creation() {
    let root = fixture();
    let output = command(root.path())
        .args(["-p", "/help", "--output-format", "stream-json"])
        .output()
        .unwrap();
    let value: Value = serde_json::from_str(succeeded(&output)).unwrap();
    assert_eq!(value["type"], "command.help");
    assert!(value.get("run").is_none());
    let entries = value["commands"].as_array().unwrap();
    let help = entries
        .iter()
        .find(|entry| entry["name"] == "help")
        .unwrap();
    assert_eq!(help["kind"], "built_in");
    assert_eq!(help["availability"], "local");
    assert_eq!(help["shadowed_sources"].as_array().unwrap().len(), 1);
    for name in ["clear", "model"] {
        assert_eq!(
            entries.iter().find(|entry| entry["name"] == name).unwrap()["availability"],
            "unavailable"
        );
    }
    assert_eq!(
        entries
            .iter()
            .find(|entry| entry["name"] == "undo")
            .unwrap()["availability"],
        "operation"
    );
    let review = entries
        .iter()
        .find(|entry| entry["name"] == "review")
        .unwrap();
    assert_eq!(review["description"], "Project review");
    assert_eq!(review["scope"], "project");
    assert_eq!(review["shadowed_sources"].as_array().unwrap().len(), 1);
    assert_ne!(value["diagnostics"].as_array().unwrap().len(), 0);
    assert!(!succeeded(&output).contains("SECRET BODY NOT HELP"));
    let before = durable_counts(root.path());
    assert_eq!((before.0, before.1, before.2), (1, 0, 0));
    assert_fixed_host_lead(root.path());
    let plain = command(root.path()).args(["-p", "/help"]).output().unwrap();
    assert!(succeeded(&plain).starts_with("Hull CLI slash commands"));
    for entry in entries {
        for source in entry["shadowed_sources"].as_array().unwrap() {
            assert!(
                succeeded(&plain)
                    .contains(&format!("Shadowed source: {}", source.as_str().unwrap()))
            );
        }
    }
    let mut child = command(root.path())
        .arg("-p")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"/help\n").unwrap();
    assert!(succeeded(&child.wait_with_output().unwrap()).contains("/review [prompt]"));
    assert_eq!(durable_counts(root.path()), before);
    assert_eq!(
        fs::read_to_string(root.path().join("data/provider-auth.json")).unwrap(),
        "not auth metadata"
    );
}

#[test]
fn slash_help_rejects_corrupt_project_identity_without_fallback() {
    let root = fixture();
    fs::write(root.path().join("data/project-id"), "not a project id").unwrap();
    let output = command(root.path()).args(["-p", "/help"]).output().unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stdout, b"");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("saved workspace identity is invalid")
    );
    assert_eq!(
        fs::read_to_string(root.path().join("data/project-id")).unwrap(),
        "not a project id"
    );
    assert!(!root.path().join("data/hull.sqlite").exists());
}

#[tokio::test]
async fn slash_help_seat_requires_project_ownership_without_model_configuration() {
    let root = fixture();
    // Bootstrap through the real binary so the durable project root is the fixture, not test cwd.
    succeeded(&command(root.path()).args(["-p", "/help"]).output().unwrap());
    let (runtime, project) = cli::open_help_runtime(&root.path().join("data"))
        .await
        .unwrap();
    let foreign_project = ProjectId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project: foreign_project,
            name: "Other".into(),
            root: std::env::temp_dir(),
        })
        .await
        .unwrap();
    let seat = SeatId::new();
    let foreign_seat = SeatId::new();
    for (project, seat) in [(project, seat), (foreign_project, foreign_seat)] {
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "Worker seat".into(),
                role: "worker".into(),
            })
            .await
            .unwrap();
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let before = durable_counts(root.path());
    let seat = seat.to_string();
    let output = command(root.path())
        .args(["seat", &seat, "send", "/help", "--json"])
        .output()
        .unwrap();
    let value: Value = serde_json::from_str(succeeded(&output)).unwrap();
    assert_eq!(value["operation"], "help");
    assert_eq!(value["seat"], seat);
    assert_seat_clear_help(&value);
    assert!(value.get("run").is_none());
    let preview = command(root.path())
        .args(["seat", &seat, "send", "/init", "--json"])
        .output()
        .unwrap();
    let preview: Value = serde_json::from_str(succeeded(&preview)).unwrap();
    assert_eq!(preview["operation"], "init_preview");
    assert_eq!(preview["instruction_written"], false);
    let undo = command(root.path())
        .args(["seat", &seat, "send", "/undo", "--json"])
        .output()
        .unwrap();
    let undo: Value = serde_json::from_str(succeeded(&undo)).unwrap();
    assert_eq!(undo["seat"], seat);
    assert_eq!(
        undo["message"],
        "No retained project file changes are available to undo. Shell side effects are not undoable."
    );
    let invalid_undo = command(root.path())
        .args(["seat", &seat, "send", "/undo extra"])
        .output()
        .unwrap();
    assert!(!invalid_undo.status.success());
    assert_eq!(invalid_undo.stdout, b"");
    for seat in [
        foreign_seat.to_string(),
        SeatId::new().to_string(),
        "invalid-seat".into(),
    ] {
        for operation in ["/help", "/init"] {
            let output = command(root.path())
                .args(["seat", &seat, "send", operation, "--json"])
                .output()
                .unwrap();
            assert!(!output.status.success());
            assert_eq!(output.stdout, b"");
        }
    }
    for prompt in ["/help unexpected", "/help 'unterminated", "/init --apply"] {
        let output = command(root.path())
            .args(["seat", &seat, "send", prompt])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(output.stdout, b"");
    }
    assert!(!cli::is_help_request("/helpful"));
    assert_eq!(durable_counts(root.path()), before);
}
