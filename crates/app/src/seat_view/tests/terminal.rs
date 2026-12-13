use super::*;
use crate::test_wait::RealCondition as _;
use hull_runtime::testing::tool_calls_turn;
use hull_runtime::{DeliverSeatMessageInput, SeatMessageExecution, ToolRegistration};
use std::time::Duration;

/// `scripts/test` keeps the shell off the user's startup files, but CI runners are throttled.
const SHELL_WAIT: Duration = Duration::from_secs(20);

/// The seat moves to its own folder with its tool, as an agent would.
fn move_seat(
    runtime: &Runtime,
    executor: &tokio::runtime::Runtime,
    project: hull_core::ProjectId,
    seat: hull_core::SeatId,
) {
    let task = hull_core::TaskId::new();
    executor
        .block_on(runtime.create_task(project, task, "Work in a folder".into(), seat))
        .unwrap();
    let result = executor
        .block_on(runtime.send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat,
                message: hull_core::Message::new(
                    hull_core::MessageId::new(),
                    hull_core::Role::User,
                    vec![hull_core::ContentBlock::Text {
                        text: "Move to your folder.".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::of_project(project), task)),
                    route: RouteId::from("terminal-route"),
                    max_output_tokens: Some(256),
                },
            },
            tokio_util::sync::CancellationToken::new(),
        ))
        .unwrap();
    executor.block_on(result.wait_for_completion()).unwrap();
}

/// Waits for the shell to write `expected` to `file`: its output reaches the test without
/// reading the grid.
async fn wait_for_file(
    window: &mut gpui::VisualTestContext,
    view: &Entity<SeatView>,
    file: &std::path::Path,
    expected: &str,
) {
    window
        .real_condition_for(view, SHELL_WAIT, "the shell writes a file", |_, _| {
            std::fs::read_to_string(file).is_ok_and(|text| text == expected)
        })
        .await;
}

/// Pastes a command into the shell that prints its folder to a file, and waits for it.
async fn shell_folder(
    window: &mut gpui::VisualTestContext,
    view: &Entity<SeatView>,
    out: &std::path::Path,
    folder: &std::path::Path,
) {
    window
        .real_condition_for(view, SHELL_WAIT, "Terminal opens", |view, _| {
            view.terminal.is_some()
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.write_to_clipboard(gpui::ClipboardItem::new_string(format!(
        "pwd -P > '{}'",
        out.display()
    )));
    window.simulate_keystrokes("cmd-v enter");
    wait_for_file(window, view, out, &format!("{}\n", folder.display())).await;
}

/// Open Terminal starts a shell in the open seat's own folder. Tab and Escape reach the shell
/// rather than the app, and Control-Tab hands focus back to the composer.
#[gpui::test]
async fn terminal_opens_a_shell_in_the_seats_folder(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let project = hull_core::ProjectId::new();
    let provider_id = ProviderId::from("terminal-provider");
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[(
            "cd-api",
            "project.set_working_directory",
            serde_json::json!({"path": "apps/api"}),
        )]),
        text_turn("Working in apps/api."),
    ]));
    let runtime = executor
        .block_on(Runtime::open_with_tools(
            root.path(),
            vec![Route::new(
                RouteId::from("terminal-route"),
                provider_id.clone(),
                "https://example.invalid/v1",
                "fixture-model",
                None,
            )],
            vec![ProviderRegistration {
                id: provider_id,
                name: "Scripted".into(),
                adapter: provider,
            }],
            vec![ToolRegistration::project_set_working_directory(project)],
            None,
        ))
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(RouteId::from("terminal-route")),
            configured_routes: vec![RouteId::from("terminal-route")],
            ..Default::default()
        })
        .unwrap();
    executor
        .block_on(runtime.create_project(project, "Terminal".into(), root.path().to_owned()))
        .unwrap();
    let seat = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_seat(project, seat, "API".into(), "worker".into()))
        .unwrap();
    std::fs::create_dir_all(root.path().join("apps/api")).unwrap();
    let folder = std::fs::canonicalize(root.path().join("apps/api")).unwrap();
    move_seat(&runtime, &executor, project, seat);
    let seat_view = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .into_iter()
        .find(|view| view.seat == seat)
        .unwrap();
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Terminal",
        root.path().to_path_buf(),
    );
    let target = SeatViewTarget {
        project: Some(project),
        seat,
    };
    let (view, window) = catalog::mount_catalog_view(test_cx, data, target, seat_view);

    window.update(|window, cx| view.update(cx, |view, cx| view.open_terminal(window, cx)));
    let (cwd, keys, ready) = (
        root.path().join("cwd.txt"),
        root.path().join("keys.txt"),
        root.path().join("ready.txt"),
    );
    shell_folder(window, &view, &cwd, &folder).await;

    window.write_to_clipboard(gpui::ClipboardItem::new_string(format!(
        "printf ready > '{}'; cat -t > '{}'",
        ready.display(),
        keys.display()
    )));
    window.simulate_keystrokes("cmd-v enter");
    wait_for_file(window, &view, &ready, "ready").await;
    // Tab and Escape reach cat, and Control-D ends it so it writes what it read.
    window.simulate_keystrokes("tab escape enter ctrl-d");
    wait_for_file(window, &view, &keys, "^I^[\n").await;

    // What the shell prints is what the grid exposes to VoiceOver. The quotes keep the typed
    // command from matching the printed line.
    window.write_to_clipboard(gpui::ClipboardItem::new_string("echo vis''ible".to_owned()));
    window.simulate_keystrokes("cmd-v enter");
    let deadline = std::time::Instant::now() + SHELL_WAIT;
    while !window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .any(|item| {
                item.role() == Some(gpui::Role::Terminal)
                    && item
                        .value()
                        .is_some_and(|text| text.lines().any(|line| line == "visible"))
            })
    }) {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for the printed line in the grid"
        );
        window.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }

    // Control-Tab leaves the grid for the composer.
    window.simulate_keystrokes("ctrl-tab");
    window.update(|window, cx| {
        let composer = view.read(cx).editor.read(cx).focus_handle(cx);
        assert!(
            composer.is_focused(window),
            "Control-Tab focuses the composer"
        );
    });

    // Closing the last tab with Command-W, then ending a shell with `exit`, each drop the panel
    // and return focus to the composer.
    for end in ["cmd-w", "exit"] {
        window.update(|window, cx| view.update(cx, |view, cx| view.open_terminal(window, cx)));
        window
            .real_condition_for(&view, SHELL_WAIT, "Terminal opens", |view, _| {
                view.terminal.is_some()
            })
            .await;
        window.update(|window, cx| window.draw(cx).clear(cx));
        if end == "exit" {
            window.write_to_clipboard(gpui::ClipboardItem::new_string("exit".to_owned()));
            window.simulate_keystrokes("cmd-v enter");
        } else {
            window.simulate_keystrokes(end);
        }
        window
            .real_condition_for(&view, SHELL_WAIT, "the terminal panel closes", |view, _| {
                view.terminal.is_none()
            })
            .await;
        window.update(|window, cx| {
            let composer = view.read(cx).editor.read(cx).focus_handle(cx);
            assert!(
                composer.is_focused(window),
                "{end} returns focus to the composer"
            );
        });
    }

    window.update(|_, cx| view.update(cx, |view, _| view.terminal = None));
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
