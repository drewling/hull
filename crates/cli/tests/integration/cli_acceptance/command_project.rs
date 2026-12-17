//! Which project a command uses, and that only a prompt starts one, with the app closed and open.

use super::cli_help::{add_project, command, durable_counts, fixture, succeeded};
use hull_core::{ProjectId, SeatId, TaskId};
use hull_runtime::{ProjectRuntimeContexts, Runtime, ShutdownMode};
use serde_json::Value;
use std::{fs, path::Path, process::Output, sync::Arc};
use tokio_util::sync::CancellationToken;

async fn hull(root: &Path, folder: &str, args: &[&str]) -> Output {
    let mut command = command(root);
    command
        .args(args)
        .current_dir(root.join(folder))
        .env("SHELL", "/bin/sh")
        .stdin(std::process::Stdio::null());
    tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap()
}

async fn project_of(root: &Path, folder: &str, args: &[&str]) -> Value {
    let output = hull(root, folder, args).await;
    serde_json::from_str::<Value>(succeeded(&output)).unwrap()["project"].clone()
}

/// The app's side of the CLI socket over the same data.
struct OpenApp {
    runtime: Runtime,
    stop: CancellationToken,
    server: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl OpenApp {
    async fn start(data: &Path) -> Self {
        let runtime = Runtime::open_local(data).await.unwrap();
        runtime.pin_project_roots().await.unwrap();
        let contexts = Arc::new(ProjectRuntimeContexts::new(
            Some(data.to_path_buf()),
            runtime.clone(),
        ));
        let stop = CancellationToken::new();
        let server = tokio::spawn(hull_cli::serve_cli(
            runtime.clone(),
            contexts,
            data.to_path_buf(),
            stop.clone(),
        ));
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !data.join("hull.sock").exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        Self {
            runtime,
            stop,
            server,
        }
    }

    async fn close(self) {
        self.stop.cancel();
        self.server.await.unwrap().unwrap();
        self.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_prompt_starts_a_project_and_commands_use_their_folders_project() {
    for app_open in [false, true] {
        let root = fixture();
        let root = root.path();
        let data = root.join("data");
        fs::remove_file(data.join("provider-routes.json")).unwrap();
        fs::create_dir_all(root.join("project/src")).unwrap();
        fs::create_dir_all(root.join("elsewhere")).unwrap();
        let app = if app_open {
            Some(OpenApp::start(&data).await)
        } else {
            None
        };
        let (seat, task) = (SeatId::new().to_string(), TaskId::new().to_string());

        let listed = hull(root, "project", &["projects", "--json"]).await;
        let listed: Value = serde_json::from_str(succeeded(&listed)).unwrap();
        assert_eq!(listed["projects"], serde_json::json!([]));
        for args in [
            &["status"][..],
            &["seats"],
            &["inbox"],
            &["seat", &seat, "transcript"],
            &["seat", &seat, "send", "/help"],
            &["seat", &seat, "send", "hello"],
            &["seat", &seat, "turn-limit", "7"],
            &["work", "list"],
            &["work", "status", &task],
            &["work", "accept", &task],
            &["work", "create", "Build it"],
            &["inbox", "answer", "decision", "option"],
            &["-p", "/help"],
            &["-p", "/init"],
        ] {
            let output = hull(root, "project", args).await;
            assert!(!output.status.success(), "{args:?}");
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(
                error.contains("No Hull project contains this folder"),
                "{args:?}, app open {app_open}: {error}"
            );
        }
        assert!(!data.join("project-id").exists());
        assert_eq!(durable_counts(root).0, 1, "only Hull's own seat");

        // A prompt starts one here. With no provider it then stops before any run.
        let prompt = hull(root, "elsewhere", &["-p", "hello"]).await;
        assert!(String::from_utf8_lossy(&prompt.stderr).contains("No provider route"));
        let started = project_of(root, "elsewhere", &["status", "--json"]).await;
        let saved = fs::read_to_string(data.join("project-id")).unwrap();
        assert_eq!(started, saved.trim());
        assert_eq!(
            project_of(root, "project", &["status", "--json"]).await,
            started
        );

        if let Some(app) = app {
            let added = ProjectId::new();
            app.runtime
                .create_project(added, "Added".into(), root.join("project"))
                .await
                .unwrap();
            assert_folder_project(root, added, &started).await;
            app.close().await;
        } else {
            let added = add_project(root, "project").await;
            assert_folder_project(root, added, &started).await;
        }
    }
}

async fn assert_folder_project(root: &Path, added: ProjectId, started: &Value) {
    let added = added.to_string();
    let before = durable_counts(root);
    for args in [&["status", "--json"][..], &["work", "list", "--json"]] {
        assert_eq!(project_of(root, "project/src", args).await, added);
        assert_eq!(project_of(root, "elsewhere", args).await, *started);
    }
    let named = ["work", "list", "--project", &added, "--json"];
    assert_eq!(project_of(root, "elsewhere", &named).await, added);
    assert_eq!(durable_counts(root), before);
}
