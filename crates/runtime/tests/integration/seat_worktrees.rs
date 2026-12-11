use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId, Timestamp,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    HostProviderRouteSettings, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    ToolRegistration, WakeDispatchInput,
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
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text { text: text.into() }],
                ),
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

/// Runs a worker's first instructions to completion.
async fn run_worker(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    let wakes = runtime
        .pending_wakes_due(project, Timestamp::now(), 10)
        .await
        .unwrap();
    let wake = wakes
        .into_iter()
        .find(|wake| matches!(wake.target, hull_core::WakeTarget::Project { seat: target, .. } if target == seat))
        .unwrap();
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

#[tokio::test]
async fn seats_with_worktrees_edit_the_same_file_apart_and_keep_their_work() {
    check_worktree_cleanup(false).await;
}

#[tokio::test]
async fn removal_keeps_switched_and_detached_worktrees() {
    check_worktree_cleanup(true).await;
}

#[expect(
    clippy::too_many_lines,
    reason = "One journey: create, edit in parallel, hand off and clean up two worktree seats."
)]
async fn check_worktree_cleanup(change_branches: bool) {
    let data = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let root = checkout.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.email", "test@example.invalid"]);
    git(&root, &["config", "user.name", "Test"]);
    std::fs::write(root.join("notes.txt"), "base\n").unwrap();
    git(&root, &["add", "notes.txt"]);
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
    let runtime = Runtime::open_with_tools(
        data.path(),
        vec![Route::new(
            RouteId::from("team"),
            ProviderId::from("scripted"),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("scripted"),
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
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

    // Each check ran in its own checkout and saw its own change on its own branch.
    let branch = |folder: &Path| git(folder, &["branch", "--show-current"]).trim().to_owned();
    let (alpha_branch, beta_branch) = (branch(&alpha_folder), branch(&beta_folder));
    assert!(alpha_branch.starts_with("hull/alpha-"), "{alpha_branch}");
    provider.requests(|requests| {
        for (name, branch) in [("alpha", &alpha_branch), ("beta", &beta_branch)] {
            let checked = requests.iter().any(|request| {
                let seen = format!("{:?}", request.messages);
                // The shell output is JSON inside the debug text, so its newline is escaped twice.
                seen.contains(&format!("{name}\\\\n{branch}")) && seen.contains("base")
            });
            assert!(checked, "{name} did not see its own change");
        }
    });

    // Both handoffs reach the lead naming the branch and folder.
    let handoff =
        |branch: &str, folder: &Path| format!("working on branch {branch} in {}", folder.display());
    let handed_off = |requests: &[hull_runtime::testing::RecordedRequest]| {
        let seen: String = requests
            .iter()
            .map(|request| format!("{:?}", request.messages))
            .collect();
        seen.contains(&handoff(&alpha_branch, &alpha_folder))
            && seen.contains(&handoff(&beta_branch, &beta_folder))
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
    assert!(
        provider.requests(handed_off),
        "the lead received both handoffs"
    );
    let branches = git(&root, &["branch", "--list", "hull/*"]);
    assert!(branches.contains(&alpha_branch) && branches.contains(&beta_branch));

    // Beta's upstream already includes its change but the project branch does not.
    git(&root, &["branch", "handoff", &beta_branch]);
    git(
        &root,
        &["branch", "--set-upstream-to=handoff", &beta_branch],
    );
    if change_branches {
        git(&alpha_folder, &["switch", "-qc", "owner-branch"]);
        git(&alpha_folder, &["restore", "notes.txt"]);
        git(&beta_folder, &["switch", "-q", "--detach"]);
        git(
            &beta_folder,
            &["commit", "--allow-empty", "-qm", "detached work"],
        );
    }
    // Removing the seats keeps Alpha's uncommitted edit and Beta's unmerged commit.
    lead_request(&runtime, project, lead, "Remove the team").await;
    if change_branches {
        assert_eq!(branch(&alpha_folder), "owner-branch");
        assert_eq!(
            git(&beta_folder, &["log", "-1", "--format=%s"]),
            "detached work\n"
        );
    } else {
        assert_eq!(
            std::fs::read_to_string(alpha_folder.join("notes.txt")).unwrap(),
            "alpha\n"
        );
        assert!(!beta_folder.exists());
    }
    let branches = git(&root, &["branch", "--list", "hull/*"]);
    assert!(branches.contains(&alpha_branch) && branches.contains(&beta_branch));
    assert_eq!(
        git(&root, &["show", &format!("{beta_branch}:notes.txt")]),
        "beta\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("notes.txt")).unwrap(),
        "user draft\n"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
