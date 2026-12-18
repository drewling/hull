use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use hull_core::{
    Actor, ContentBlock, CreateSeatInput, Message, ProjectId, Role, RunId, Scope, SeatId, TaskId,
    Timestamp,
};
use hull_providers::RouteId;
use hull_runtime::{
    HostProviderRouteSettings, Runtime, SeatMessageExecution, ShutdownMode, ToolRegistration,
    WakeDispatchInput,
    testing::{ScriptedProvider, Turn, text_turn, tool_calls_turn, tool_turn},
};
use hull_store::Store;
use serde_json::json;

fn git(directory: &Path, arguments: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {arguments:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn texts(message: &Message) -> String {
    message
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// Each worker reads the shared file, edits it, runs a check in its checkout and hands off to
/// the lead. Beta commits its change; Alpha leaves it uncommitted.
fn worker_turn(name: &str, step: usize) -> Turn {
    let check = if name == "beta" {
        "git commit -qam beta && cat notes.txt && git branch --show-current"
    } else {
        "cat notes.txt && git branch --show-current"
    };
    match step {
        0 => tool_turn(
            "read",
            "project.read_file",
            json!({"path": "repo/notes.txt"}),
        ),
        1 => tool_turn(
            "edit",
            "project.edit",
            json!({"path": "repo/notes.txt", "old_string": "base", "new_string": name}),
        ),
        2 => tool_turn("check", "shell", json!({"command": check})),
        3 => tool_turn(
            "handoff",
            "send_message",
            json!({"to": "Lead", "text": "Edited notes.txt"}),
        ),
        _ => text_turn("done"),
    }
}

fn team_script(seats: Arc<Mutex<Vec<SeatId>>>) -> ScriptedProvider {
    ScriptedProvider::new(Vec::new()).with_responder(move |_, messages| {
        let system: String = messages
            .iter()
            .filter(|message| message.role() == Role::System)
            .map(texts)
            .collect();
        let step = messages
            .iter()
            .flat_map(Message::content)
            .filter(|block| matches!(block, ContentBlock::ToolResult(_)))
            .count();
        for name in ["alpha", "beta"] {
            if system.contains(&format!("ROLE-{name}")) {
                return worker_turn(name, step);
            }
        }
        let last = messages.last().map(texts).unwrap_or_default();
        if last.contains("Set up the team") {
            let seat = |name: &str| {
                json!({"name": name, "role_prompt": format!("ROLE-{}", name.to_lowercase()),
                       "instructions": "Edit notes.txt", "checkout": "worktree"})
            };
            return tool_calls_turn(&[
                ("alpha", "project.create_seat", seat("Alpha")),
                ("beta", "project.create_seat", seat("Beta")),
            ]);
        }
        if last.contains("Remove the team") {
            let seats = seats.lock().unwrap().clone();
            return tool_calls_turn(&[
                (
                    "remove-alpha",
                    "project.remove_seat",
                    json!({"seat": seats[0]}),
                ),
                (
                    "remove-beta",
                    "project.remove_seat",
                    json!({"seat": seats[1]}),
                ),
            ]);
        }
        text_turn("noted")
    })
}

async fn lead_request(runtime: &Runtime, project: ProjectId, lead: SeatId, text: &str) {
    let task = TaskId::new();
    runtime
        .create_task(project, task, text.into(), lead)
        .await
        .unwrap();
    runtime
        .send_to_seat_with_cancellation(
            hull_runtime::DeliverSeatMessageInput {
                seat: lead,
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route: RouteId::from("team"),
                    max_output_tokens: Some(512),
                },
                message: Message::from_text(Role::User, text),
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .completion
        .await
        .unwrap()
        .unwrap();
}

/// Gives a worker its first assignment, which carries its held brief, and runs it to completion.
async fn run_worker(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    lead_request(runtime, project, seat, "Edit notes.txt").await;
}

async fn open_retained_listing_runtime(
    data: &Path,
    project: ProjectId,
    route: RouteId,
    provider: Arc<ScriptedProvider>,
) -> Runtime {
    let (routes, providers) = crate::scripted_registry(route, "worktrees", "scripted", provider);
    let runtime = Runtime::open_with_tools(
        data,
        routes,
        providers,
        vec![ToolRegistration::project_list_retained_worktrees(project)],
        Some(
            hull_runtime::capture_login_shell_environment(
                Path::new("/bin/sh"),
                vec![("HOME".into(), data.as_os_str().to_owned())],
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap(),
        ),
    )
    .await
    .unwrap();
    runtime.pin_project_roots().await.unwrap();
    runtime
}

#[tokio::test]
async fn seats_with_worktrees_edit_the_same_file_apart_and_keep_their_work() {
    check_worktree_cleanup(Before::KeepWork).await;
}

#[tokio::test]
async fn removal_keeps_a_seat_branch_and_removes_a_clean_merged_worktree() {
    check_worktree_cleanup(Before::Branch).await;
}

#[tokio::test]
async fn removal_keeps_an_ignored_file_in_an_otherwise_clean_worktree() {
    check_worktree_cleanup(Before::BranchAndIgnoredFile).await;
}

/// What the seats' worktrees hold when the lead removes the team.
#[derive(Clone, Copy, PartialEq)]
enum Before {
    /// Alpha's uncommitted edit and Beta's unmerged commit.
    KeepWork,
    /// Alpha on its own branch; Beta clean at the project's commit.
    Branch,
    /// As `Branch`, but Beta also holds an ignored file.
    BranchAndIgnoredFile,
}

async fn check_worktree_cleanup(before: Before) {
    let data = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let root = checkout.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.email", "test@example.invalid"]);
    git(&root, &["config", "user.name", "Test"]);
    std::fs::write(root.join("notes.txt"), "base\n").unwrap();
    std::fs::write(root.join(".gitignore"), "local.env\n").unwrap();
    git(&root, &["add", "notes.txt", ".gitignore"]);
    git(&root, &["commit", "-qm", "base"]);
    // The user's edit in progress, which no seat may touch.
    std::fs::write(root.join("notes.txt"), "user draft\n").unwrap();

    let (project, lead) = (ProjectId::new(), SeatId::new());
    let store = Store::open(data.path().join("hull.sqlite")).unwrap();
    store.create_project(project, "Team", &root).unwrap();
    store.ensure_project_lead(project, lead, None).unwrap();
    drop(store);
    let seats = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(team_script(seats.clone()));
    let (routes, providers) =
        crate::scripted_registry("team", "scripted", "scripted", provider.clone());
    let runtime = Runtime::open_with_tools(
        data.path(),
        routes,
        providers,
        vec![
            ToolRegistration::project_file_read(project, &root),
            ToolRegistration::project_edit(project, &root),
            ToolRegistration::project_shell(project),
            ToolRegistration::project_send_message(project),
        ],
        Some(
            hull_runtime::capture_login_shell_environment(
                Path::new("/bin/sh"),
                vec![("HOME".into(), data.path().as_os_str().to_owned())],
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap(),
        ),
    )
    .await
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("team")),
            configured_routes: vec![RouteId::from("team")],
            route_summaries: Vec::new(),
            request_defaults: Vec::new(),
            provider_config_unavailable: false,
        })
        .unwrap();
    runtime.pin_project_roots().await.unwrap();

    let extra = checkout.path().join("docs");
    std::fs::create_dir(&extra).unwrap();
    runtime.add_project_folder(project, extra).await.unwrap();
    lead_request(&runtime, project, lead, "Set up the team").await;
    let roster = runtime.project_roster(project, 10).await.unwrap();
    let seat = |name: &str| {
        roster
            .seats
            .iter()
            .find(|seat| seat.name == name)
            .unwrap()
            .id
    };
    let (alpha, beta) = (seat("Alpha"), seat("Beta"));
    *seats.lock().unwrap() = vec![alpha, beta];

    run_worker(&runtime, project, alpha).await;
    run_worker(&runtime, project, beta).await;

    let folder = |seat| runtime.seat_working_directory(project, seat);
    let (alpha_folder, beta_folder): (PathBuf, PathBuf) =
        (folder(alpha).await.unwrap(), folder(beta).await.unwrap());
    for (folder, name) in [(&alpha_folder, "alpha"), (&beta_folder, "beta")] {
        assert!(!folder.starts_with(&root), "{}", folder.display());
        assert_eq!(
            std::fs::read_to_string(folder.join("notes.txt")).unwrap(),
            format!("{name}\n")
        );
    }
    assert_eq!(
        std::fs::read_to_string(root.join("notes.txt")).unwrap(),
        "user draft\n"
    );
    // Hull's own team export (`.hull/team.toml`) is the only untracked file it writes there.
    assert_eq!(
        git(&root, &["status", "--porcelain", "--untracked-files=no"]),
        " M notes.txt\n"
    );

    // Each check ran in its own checkout and saw its own change, with no branch made for it.
    let branch = |folder: &Path| git(folder, &["branch", "--show-current"]).trim().to_owned();
    assert_eq!(
        (branch(&alpha_folder), branch(&beta_folder)),
        (String::new(), String::new())
    );
    provider.requests(|requests| {
        for name in ["alpha", "beta"] {
            let checked = requests.iter().any(|request| {
                let seen = format!("{:?}", request.messages);
                // The shell output is JSON inside the debug text, so its newline is escaped twice.
                seen.contains(&format!("{name}\\\\n")) && seen.contains("base")
            });
            assert!(checked, "{name} did not see its own change");
        }
    });

    // Both handoffs reach the lead naming the checkout and folder.
    let handoff = |folder: &Path| format!("working on a detached HEAD in {}", folder.display());
    let handed_off = |requests: &[hull_runtime::testing::RecordedRequest]| {
        let seen: String = requests
            .iter()
            .map(|request| format!("{:?}", request.messages))
            .collect();
        seen.contains(&handoff(&alpha_folder)) && seen.contains(&handoff(&beta_folder))
    };
    for wake in runtime
        .pending_wakes_due(project, Timestamp::now(), 10)
        .await
        .unwrap()
    {
        runtime
            .dispatch_wake(WakeDispatchInput {
                project: Some(project),
                wake,
                route: Some(RouteId::from("team")),
                effort: None,
                max_output_tokens: None,
            })
            .await
            .unwrap();
    }
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !provider.requests(handed_off) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the lead received both handoffs");
    assert_eq!(
        git(&root, &["branch", "--format=%(refname:short)"]),
        "main\n"
    );

    if before != Before::KeepWork {
        git(&alpha_folder, &["switch", "-qc", "owner-branch"]);
        git(&alpha_folder, &["restore", "notes.txt"]);
        git(&beta_folder, &["switch", "-q", "--detach", "main"]);
    }
    if before == Before::BranchAndIgnoredFile {
        std::fs::write(beta_folder.join("local.env"), "only copy\n").unwrap();
    }
    // Removal keeps Alpha's uncommitted edit or branch and Beta's unmerged commit, and removes
    // Beta's clean worktree once it is back at the project's commit.
    lead_request(&runtime, project, lead, "Remove the team").await;
    match before {
        Before::KeepWork => {
            assert_eq!(
                std::fs::read_to_string(alpha_folder.join("notes.txt")).unwrap(),
                "alpha\n"
            );
            assert_eq!(git(&beta_folder, &["log", "-1", "--format=%s"]), "beta\n");
        }
        Before::Branch => {
            assert_eq!(branch(&alpha_folder), "owner-branch");
            assert!(!beta_folder.exists());
        }
        Before::BranchAndIgnoredFile => {
            assert_eq!(branch(&alpha_folder), "owner-branch");
            assert_eq!(
                std::fs::read_to_string(beta_folder.join("local.env")).unwrap(),
                "only copy\n"
            );
        }
    }
    assert!(!git(&root, &["branch", "--list", "hull/*"]).contains("hull/"));
    assert_eq!(
        std::fs::read_to_string(root.join("notes.txt")).unwrap(),
        "user draft\n"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn retained_worktrees_survive_restart_and_listing_only_reads_them() {
    let data = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let data_path = data.path().canonicalize().unwrap();
    let root = checkout.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.email", "test@example.invalid"]);
    git(&root, &["config", "user.name", "Test"]);
    std::fs::write(root.join("notes.txt"), "base\n").unwrap();
    std::fs::write(root.join(".gitignore"), "local.env\n").unwrap();
    git(&root, &["add", "notes.txt", ".gitignore"]);
    git(&root, &["commit", "-qm", "base"]);

    let project = ProjectId::new();
    let owned = data_path.join("worktrees").join(project.to_string());
    std::fs::create_dir_all(&owned).unwrap();
    let active = owned.join("active");
    let dirty = owned.join("dirty");
    let ignored = owned.join("ignored");
    let unique = owned.join("unique");
    let stale = owned.join("stale");
    let unrelated = checkout.path().canonicalize().unwrap().join("unrelated");
    for path in [&active, &dirty, &ignored, &unique, &stale, &unrelated] {
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                path.to_str().unwrap(),
                "HEAD",
            ],
        );
    }
    std::fs::write(dirty.join("notes.txt"), "dirty\n").unwrap();
    std::fs::write(dirty.join("untracked.txt"), "kept\n").unwrap();
    std::fs::write(ignored.join("local.env"), "kept\n").unwrap();
    std::fs::write(unique.join("notes.txt"), "unique\n").unwrap();
    git(&unique, &["commit", "-aqm", "unique"]);
    std::fs::remove_dir_all(&stale).unwrap();

    let seat = SeatId::new();
    let store = Store::open(data.path().join("hull.sqlite")).unwrap();
    store.create_project(project, "Team", &root).unwrap();
    store
        .create_seat_configured(CreateSeatInput {
            project,
            seat,
            name: "Active".into(),
            role: "worker".into(),
            icon: None,
            role_prompt: None,
            actor: Actor::User,
            initial_model: None,
            checkout: Some(active.clone()),
            first_brief: None,
        })
        .unwrap();
    drop(store);

    let before = git(&root, &["worktree", "list", "--porcelain"]);
    assert!(before.contains("prunable"));
    let dirty_before = git(&dirty, &["status", "--porcelain"]);
    let unique_before = git(&unique, &["rev-parse", "HEAD"]);
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("retained", "project.list_retained_worktrees", json!({})),
        text_turn("Listed"),
    ]));
    let route = RouteId::from("team");
    let runtime =
        open_retained_listing_runtime(&data_path, project, route.clone(), provider.clone()).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let runtime = open_retained_listing_runtime(&data_path, project, route, provider.clone()).await;
    lead_request(&runtime, project, seat, "List retained worktrees").await;
    provider.requests(|requests| {
        let result = requests
            .last()
            .unwrap()
            .messages
            .iter()
            .flat_map(Message::content)
            .find_map(|block| match block {
                ContentBlock::ToolResult(result) => match result.outcome() {
                    hull_core::ToolOutcome::Success { content } => {
                        content.iter().find_map(|block| {
                            if let ContentBlock::Text { text } = block {
                                Some(text.as_str())
                            } else {
                                None
                            }
                        })
                    }
                    _ => None,
                },
                _ => None,
            })
            .expect("retained worktree result");
        for path in [&active, &dirty, &ignored, &unique] {
            assert!(
                result.contains(&path.display().to_string()),
                "missing {}",
                path.display()
            );
        }
        assert!(!result.contains(&unrelated.display().to_string()));
        assert!(!result.contains(&stale.display().to_string()));
        assert!(result.contains("active seat Active"));
        assert!(result.contains("local uncommitted, untracked, or ignored files"));
        assert!(result.contains("commits the project's current commit lacks"));
    });
    assert_eq!(git(&root, &["worktree", "list", "--porcelain"]), before);
    assert_eq!(git(&dirty, &["status", "--porcelain"]), dirty_before);
    assert_eq!(git(&unique, &["rev-parse", "HEAD"]), unique_before);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
