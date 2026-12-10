use super::*;
use crate::test_wait::RealCondition as _;
use hull_runtime::testing::tool_calls_turn;
use hull_runtime::{DeliverSeatMessageInput, SeatMessageExecution, ToolRegistration};
use std::time::Duration;

/// `login` resets HOME, so the shell reads the machine user's real startup files. CI runners are
/// throttled launch agents, where those files took over 20 seconds to load.
const SHELL_WAIT: Duration = Duration::from_secs(60);

/// Each seat moves to its own folder with its tool, as an agent would.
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

fn screen(view: &SeatView, cx: &gpui::App) -> Vec<String> {
    view.terminal
        .as_ref()
        .map(|terminal| {
            let text = terminal.session.read(cx).text();
            text.lines().map(str::to_owned).collect()
        })
        .unwrap_or_default()
}

/// Pastes a command that prints the shell's folder and waits for the printed line.
async fn shell_folder(
    window: &mut gpui::VisualTestContext,
    view: &Entity<SeatView>,
    folder: &std::path::Path,
) {
    window
        .real_condition_for(view, SHELL_WAIT, "Terminal opens", |view, _| {
            view.terminal.is_some()
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.write_to_clipboard(gpui::ClipboardItem::new_string(
        "printf 'cwd=%s\\n' \"$(pwd -P)\"".to_owned(),
    ));
    window.simulate_keystrokes("cmd-v enter");
    let expected = format!("cwd={}", folder.display());
    window
        .real_condition_for(
            view,
            SHELL_WAIT,
            "the shell prints its folder",
            |view, cx| screen(view, cx).join("").contains(&expected),
        )
        .await;
}

/// Open Terminal starts a shell in the open seat's own folder. Tab and Escape reach the shell
/// rather than the app, and switching seats closes the panel.
#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Two seats, their folder moves, and one shell per seat form the scenario."
)]
async fn terminal_opens_a_shell_in_each_seats_folder(test_cx: &mut gpui::TestAppContext) {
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
        tool_calls_turn(&[(
            "cd-web",
            "project.set_working_directory",
            serde_json::json!({"path": "apps/web"}),
        )]),
        text_turn("Working in apps/web."),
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
    let seats = [hull_core::SeatId::new(), hull_core::SeatId::new()];
    for (seat, name) in seats.into_iter().zip(["API", "Web"]) {
        executor
            .block_on(runtime.create_seat(project, seat, name.into(), "worker".into()))
            .unwrap();
    }
    let folders = ["apps/api", "apps/web"].map(|folder| {
        std::fs::create_dir_all(root.path().join(folder)).unwrap();
        std::fs::canonicalize(root.path().join(folder)).unwrap()
    });
    for seat in seats {
        move_seat(&runtime, &executor, project, seat);
    }
    let seat_views = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats;
    let seat_view = |seat| {
        seat_views
            .iter()
            .find(|view| view.seat == seat)
            .unwrap()
            .clone()
    };
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Terminal",
        root.path().to_path_buf(),
    );
    let target = |seat| SeatViewTarget {
        project: Some(project),
        seat,
    };
    let (view, window) =
        catalog::mount_catalog_view(test_cx, data.clone(), target(seats[0]), seat_view(seats[0]));

    window.update(|window, cx| view.update(cx, |view, cx| view.open_terminal(window, cx)));
    shell_folder(window, &view, &folders[0]).await;

    window.write_to_clipboard(gpui::ClipboardItem::new_string(
        "printf 'ready\\n'; cat -t".to_owned(),
    ));
    window.simulate_keystrokes("cmd-v enter");
    window
        .real_condition_for(&view, SHELL_WAIT, "cat is reading keys", |view, cx| {
            screen(view, cx).iter().any(|line| line == "ready")
        })
        .await;
    window.simulate_keystrokes("tab escape enter");
    window
        .real_condition_for(&view, SHELL_WAIT, "Tab and Escape reach cat", |view, cx| {
            screen(view, cx).iter().any(|line| line == "^I^[")
        })
        .await;

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(
                data.host_data(),
                target(seats[1]),
                Some((data.clone(), seat_view(seats[1]))),
                window,
                cx,
            )
            .unwrap();
            assert!(view.terminal.is_none(), "switching seats closes Terminal");
            view.open_terminal(window, cx);
        });
    });
    shell_folder(window, &view, &folders[1]).await;

    window.update(|_, cx| view.update(cx, |view, _| view.terminal = None));
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
