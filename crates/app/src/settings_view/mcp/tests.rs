use super::*;
use crate::test_wait::RealCondition as _;
use std::{cell::RefCell, rc::Rc};

#[test]
fn server_names_drop_control_and_bidi_characters() {
    assert_eq!(safe_server_name(Some("MCP\u{202e}\nserver")), "MCPserver");
    assert_eq!(safe_server_name(None), "Unnamed server");
    assert_eq!(safe_server_name(Some(" \u{200e} ")), "Unnamed server");
}

#[cfg(unix)]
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
            !view.busy && view.task.is_none()
        })
        .await;
    // The draft is cleared once the dialog has finished leaving.
    window
        .executor()
        .advance_clock(*gpui_component::dialog::ANIMATION_DURATION);
    window
        .real_condition(&view, "draft cleared", |view, _| view.editor.is_none())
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
async fn a_url_server_saves_its_pre_registered_oauth_client(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("mcp.json"), b"{\"mcpServers\": {}}").unwrap();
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
    click(window, "Add server");
    click(window, "Server name");
    window.simulate_input("drive");
    click(window, "Server type");
    click(window, "URL");
    click(window, "Server URL");
    window.simulate_input("https://drivemcp.example/mcp");
    click(window, "OAuth client ID");
    window.simulate_input("client-1");
    click(window, "OAuth client secret");
    window.simulate_input("secret-1");
    click(window, "Confirm add server");
    window
        .real_condition(&view, "server saved", |view, _| {
            !view.busy && view.task.is_none()
        })
        .await;
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.path().join("mcp.json")).unwrap()).unwrap();
    assert_eq!(saved["mcpServers"]["drive"]["client_id"], "client-1");
    assert_eq!(saved["mcpServers"]["drive"]["client_secret"], "secret-1");
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn testing_a_server_shows_an_actionable_result_in_its_row(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let registry = serde_json::json!({"mcpServers":{"local":{"command":"hull-no-such-program","cwd":root.path(),"enabled":false}}});
    std::fs::write(
        root.path().join("mcp.json"),
        serde_json::to_vec(&registry).unwrap(),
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
    click(window, "Test local");
    window
        .real_condition(&view, "result shown", |view, _| {
            view.testing.is_none() && !view.test_results.is_empty()
        })
        .await;
    let shown = view.read_with(window, |view, _| view.test_results["local"].clone());
    assert_eq!(
        shown,
        (
            "Command not found: hull-no-such-program. Install it or fix the command.".to_owned(),
            true
        )
    );
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn server_row_actions_run_toggle_test_remove_without_sign_in(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let registry = serde_json::json!({"mcpServers":{"local":{"command":"hull-no-such-program","cwd":root.path(),"enabled":false}}});
    std::fs::write(
        root.path().join("mcp.json"),
        serde_json::to_vec(&registry).unwrap(),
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
    let (toggle, test, remove, sign_in) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let left = |label: &str| {
            items
                .iter()
                .find(|item| item.visible() && item.label() == Some(label))
                .map(|item| item.bounds().left())
        };
        (
            left("Enable local"),
            left("Test local"),
            left("Remove local"),
            left("Sign in to local"),
        )
    });
    let (toggle, test, remove) = (toggle.unwrap(), test.unwrap(), remove.unwrap());
    assert!(toggle < test && test < remove);
    assert!(sign_in.is_none());
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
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
