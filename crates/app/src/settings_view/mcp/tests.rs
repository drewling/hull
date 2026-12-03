use super::*;
use crate::test_wait::RealCondition as _;
use hull_core::ProjectId;
use hull_runtime::{HostProviderRouteSettings, open_project_free_host_runtime};
use std::{cell::RefCell, rc::Rc};

#[test]
fn server_names_drop_control_and_bidi_characters() {
    assert_eq!(safe_server_name(Some("MCP\u{202e}\nserver")), "MCPserver");
    assert_eq!(safe_server_name(None), "Unnamed server");
    assert_eq!(safe_server_name(Some(" \u{200e} ")), "Unnamed server");
}

#[test]
fn editing_json_creates_private_file_and_rejects_symlinks_without_overwriting() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("mcp.json");
    actions::prepare_mcp_json(&path).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"{\"mcpServers\": {}}\n");
    std::fs::write(&path, b"existing configuration").unwrap();
    actions::prepare_mcp_json(&path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"existing configuration");
    let target = root.path().join("target.json");
    std::fs::write(&target, b"do not change").unwrap();
    std::fs::remove_file(&path).unwrap();
    symlink(&target, &path).unwrap();
    assert!(actions::prepare_mcp_json(&path).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"do not change");
}

#[gpui::test]
async fn adding_a_basic_server_preserves_existing_configuration(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let original = serde_json::json!({"mcpServers":{"existing":{"type":"http","url":"https://example.invalid/mcp","headers":{"X-Test":"secret"},"enabled":false}}});
    std::fs::write(
        root.path().join("mcp.json"),
        serde_json::to_vec(&original).unwrap(),
    )
    .unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| McpSettingsView::new(Some(data), false, window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window
        .real_condition(&view, "server list loads", |view, _| view.servers.is_some())
        .await;
    click(window, "Edit in mcp.json");
    let (question, destination) = window.pending_prompt().unwrap();
    assert_eq!(question, "Open MCP configuration in its default app?");
    assert_eq!(destination, root.path().join("mcp.json").to_str().unwrap());
    window.simulate_prompt_answer("Cancel");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(
            &std::fs::read(root.path().join("mcp.json")).unwrap()
        )
        .unwrap(),
        original
    );
    click(window, "Add server");
    click(window, "Server name");
    window.simulate_input("new-server");
    click(window, "Server command");
    window.simulate_input("/bin/echo");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(!items.iter().any(|item| {
            item.visible()
                && item.label().is_some_and(|label| {
                    label.contains("Advanced") || label.contains("Environment")
                })
        }));
    });
    click(window, "Confirm add server");
    window
        .real_condition(&view, "server saved", |view, _| {
            view.editor.is_none() && !view.busy
        })
        .await;
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.path().join("mcp.json")).unwrap()).unwrap();
    assert_eq!(
        saved["mcpServers"]["existing"],
        original["mcpServers"]["existing"]
    );
    assert_eq!(saved["mcpServers"]["new-server"]["command"], "/bin/echo");
    assert_eq!(saved["mcpServers"]["new-server"]["enabled"], false);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn read_failure_retry_does_not_replay_a_previous_server_action(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let registry = root.path().join("mcp.json");
    let original =
        br#"{"mcpServers":{"scratch":{"type":"stdio","command":"/bin/echo","enabled":false}}}"#;
    std::fs::write(&registry, original).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let environment = executor.block_on(crate::runtime_data::test_support::test_shell_environment(
        root.path(),
    ));
    let runtime = executor
        .block_on(open_project_free_host_runtime(root.path(), environment))
        .unwrap()
        .runtime;
    let data = RuntimeHostData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        ProjectId::new(),
        HostProviderRouteSettings::default(),
    );
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| McpSettingsView::new(Some(data), false, window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window
        .real_condition(&view, "initial MCP server", |view, _| {
            view.servers
                .as_ref()
                .is_some_and(|servers| servers.len() == 1)
        })
        .await;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let server = view.servers.as_ref().unwrap()[0].clone();
            view.set_active(true, cx);
            view.set_error("Couldn’t update MCP server.");
            view.pending_action = Some(actions::PendingAction::Remove(server));
            std::fs::write(&registry, b"{").unwrap();
            view.refresh(cx);
        });
    });
    window
        .real_condition(&view, "MCP read failure", |view, _| {
            view.read_error.is_some()
        })
        .await;
    std::fs::write(&registry, original).unwrap();
    click(window, "Retry");
    window
        .real_condition(&view, "MCP read retry", |view, _| {
            view.read_error.is_none() && view.task.is_none()
        })
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.pending_action.is_none());
        assert_eq!(view.servers.as_ref().unwrap().len(), 1);
    });
    assert_eq!(std::fs::read(&registry).unwrap(), original);

    std::fs::write(&registry, b"{").unwrap();
    window.update(|_, cx| view.update(cx, |view, cx| view.refresh(cx)));
    window
        .real_condition(&view, "another MCP read failure", |view, _| {
            view.read_error.is_some()
        })
        .await;
    click(window, "Dismiss");
    window.update(|_, cx| assert!(view.read(cx).read_dismissed));
    std::fs::write(&registry, original).unwrap();
    click(window, "Reload MCP servers");
    window
        .real_condition(&view, "manual MCP reload", |view, _| {
            view.read_error.is_none() && view.task.is_none()
        })
        .await;
    assert_eq!(std::fs::read(&registry).unwrap(), original);
}

fn click(window: &mut gpui::VisualTestContext, label: &str) {
    let bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some(label))
            .unwrap_or_else(|| panic!("missing visible control {label}"))
            .bounds()
    });
    window.simulate_click(bounds.center(), gpui::Modifiers::default());
}
