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

#[gpui::test]
async fn add_disabled_server_without_a_selected_project(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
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
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(1000.)));
    let view = slot.borrow().clone().unwrap();
    window
        .real_condition(
            &view,
            "host MCP settings loaded without a project",
            |view, _| view.servers.is_some(),
        )
        .await;
    click(window, "Add server");
    click(window, "Server name");
    window.simulate_input("scratch-example");
    click(window, "Command");
    window.simulate_input("/bin/echo");
    click(window, "Transport");
    click(window, "Streamable HTTP");
    click(window, "Endpoint URL");
    window.simulate_input("https://example.invalid/mcp");
    click(window, "Transport");
    click(window, "Stdio");
    click(window, "Working directory");
    window.simulate_input(root.path().to_str().unwrap());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| { item.visible() && item.label() == Some("Environment (optional)") })
        );
    });
    click(window, "Expand Advanced");
    click(window, "Arguments (optional)");
    window.simulate_input("[3]");
    click(window, "Working directory");
    click(window, "Collapse Advanced, check fields");
    click(window, "Expand Advanced, check fields");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.visible() && item.label() == Some("Enter a JSON array of strings.")
                })
        );
    });
    click(window, "Arguments (optional)");
    window.simulate_keystrokes("cmd-a");
    window.simulate_input("[\"safe\"]");
    click(window, "Environment (optional)");
    window.simulate_input("{\"private\":3}");
    click(window, "Working directory");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.visible()
                        && item.label() == Some("Enter a JSON object with string values.")
                })
        );
    });
    click(window, "Collapse Advanced, check fields");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.visible() && item.label() == Some("Expand Advanced, check fields")
                })
        );
    });
    click(window, "Expand Advanced, check fields");
    click(window, "Environment (optional)");
    window.simulate_keystrokes("cmd-a");
    window.simulate_input("{\"private\":\"value\"}");
    click(window, "Confirm add server");
    window
        .real_condition(&view, "new disabled host server", |view, _| {
            view.servers.as_ref().is_some_and(|servers| {
                servers
                    .iter()
                    .any(|server| server.name == "scratch-example" && !server.enabled)
            })
        })
        .await;
    assert_eq!(
        executor.block_on(runtime.host_mcp_servers()).unwrap().len(),
        1
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises conflict choices and guarded replacement through the mounted import dialog."
)]
async fn import_conflict_starts_skipped_and_requires_explicit_named_replacement(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("data");
    let project_root = root.path().join("project");
    std::fs::create_dir(&data_dir).unwrap();
    std::fs::create_dir(&project_root).unwrap();
    let host = br#"{"mcpServers":{"Context7":{"type":"http","url":"https://example.invalid/host","enabled":false}}}"#;
    let source = br#"{"mcpServers":{"Context7":{"type":"http","url":"https://example.invalid/project","enabled":false},"Docs":{"type":"http","url":"https://example.invalid/docs","enabled":false}}}"#;
    std::fs::write(data_dir.join("mcp.json"), host).unwrap();
    std::fs::write(project_root.join(".mcp.json"), source).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let environment = executor.block_on(crate::runtime_data::test_support::test_shell_environment(
        root.path(),
    ));
    let runtime = executor
        .block_on(open_project_free_host_runtime(&data_dir, environment))
        .unwrap()
        .runtime;
    let project = ProjectId::new();
    executor
        .block_on(runtime.create_project(project, "Import fixture".into(), project_root.clone()))
        .unwrap();
    executor
        .block_on(runtime.register_host_project_context(&data_dir, project))
        .unwrap();
    let preview = executor.block_on(runtime.preview_project_mcp_import(project));
    assert!(preview.is_ok(), "direct preview: {preview:?}");
    let data = RuntimeHostData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        HostProviderRouteSettings::default(),
    );
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| McpSettingsView::new(Some(data), false, window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(1000.)));
    let view = slot.borrow().clone().unwrap();
    window
        .real_condition(&view, "MCP settings load", |view, _| view.servers.is_some())
        .await;
    click(window, "Import from project");
    window
        .real_condition(&view, "import projects load", |view, _| {
            view.import_draft
                .as_ref()
                .is_some_and(|draft| !draft.projects.is_empty() && !view.busy)
        })
        .await;
    click(window, "Import fixture");
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(
            view.busy
                || view
                    .import_draft
                    .as_ref()
                    .is_some_and(|draft| draft.preview.is_some())
                || view.error.is_some(),
            "source click did not start preview; dialog canceled: {}",
            view.dialog_context.is_cancelled()
        );
    });
    window
        .real_condition(&view, "import preview settles", |view, _| {
            !view.busy
                && (view.error.is_some()
                    || view
                        .import_draft
                        .as_ref()
                        .is_some_and(|draft| draft.preview.is_some()))
        })
        .await;
    window.update(|_, cx| {
        assert!(
            view.read(cx).error.is_none(),
            "preview error: {:?}",
            view.read(cx).error
        )
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Resolve conflict for Context7: Skip"))
        );
        assert!(
            !items
                .iter()
                .any(|item| item.visible() && item.label() == Some("Replace existing"))
        );
        assert!(
            items.iter().any(
                |item| item.label() == Some("Import selected") && item.disabled() == Some(true)
            )
        );
    });
    click(window, "Import Docs");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Import selected")
                    && item.disabled() == Some(false))
        );
    });
    click(window, "Import Docs");
    click(window, "Resolve conflict for Context7: Skip");
    click(window, "Import under new name");
    click(window, "New server name");
    window.simulate_input("Renamed fixture");
    click(window, "Replace existing");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.visible() && item.label() == Some("New server name"))
        );
    });
    click(window, "Import selected");
    window.update(|window, cx| {
        let draft = view.read(cx).import_draft.as_ref().unwrap();
        assert!(draft.confirm_replace);
        assert_eq!(draft.preview.as_ref().unwrap().entries[0].name, "Context7");
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Confirm replacement"))
        );
    });
    assert!(
        window
            .debug_bounds("mcp-import-replace-confirmation")
            .is_some()
    );
    click(window, "Cancel");
    assert_eq!(std::fs::read(data_dir.join("mcp.json")).unwrap(), host);
    assert_eq!(
        std::fs::read(project_root.join(".mcp.json")).unwrap(),
        source
    );
}

#[gpui::test]
async fn editing_http_hides_absent_stdio_fields_but_keeps_endpoint_on_switch(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_reduce_motion(true));
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("mcp.json"), br#"{"mcpServers":{"scratch":{"type":"http","url":"https://example.invalid/mcp","headers":{"Fixture":"synthetic"},"enabled":false}}}"#).unwrap();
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
        runtime,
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
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(1000.)));
    let view = slot.borrow().clone().unwrap();
    window
        .real_condition(&view, "HTTP server loaded", |view, _| {
            view.servers
                .as_ref()
                .is_some_and(|servers| servers.len() == 1)
        })
        .await;
    click(window, "Edit scratch");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.visible() && item.label() == Some("Replace Endpoint URL"))
        );
        assert!(
            !items
                .iter()
                .any(|item| item.visible() && item.label() == Some("Replace Command"))
        );
        assert!(!items.iter().any(|item| {
            item.visible() && item.label() == Some("Clear before changing transport")
        }));
        assert!(
            !items.iter().any(|item| {
                item.visible() && item.label() == Some("Clear Headers (JSON object)")
            })
        );
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Save server") && item.disabled() == Some(true))
        );
    });
    click(window, "Expand Advanced, configured");
    click(window, "Clear Headers (JSON object)");
    click(window, "Undo clear Headers (JSON object)");
    click(window, "Collapse Advanced, configured");
    click(window, "Expand Advanced, configured");
    click(window, "Replace Endpoint URL");
    click(window, "Endpoint URL");
    window.simulate_input("https://draft.invalid/mcp");
    click(window, "Cancel replace Endpoint URL");
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let endpoint = &view.editor.as_ref().unwrap().endpoint;
            assert!(endpoint.mode == super::editor::FieldMode::Preserve);
            assert_eq!(endpoint.input.read(cx).value(), "https://draft.invalid/mcp");
        });
    });
    click(window, "Enable server for all seats");
    window.update(|_, cx| {
        view.update(cx, |view, _| assert!(view.editor.as_ref().unwrap().enabled));
    });
    click(window, "Enable server for all seats");
    window.update(|_, cx| {
        view.update(cx, |view, _| {
            assert!(!view.editor.as_ref().unwrap().enabled)
        });
    });
    click(window, "Server name");
    window.simulate_keystrokes("cmd-a");
    window.simulate_input("renamed");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Save server") && item.disabled() != Some(true))
        );
    });
    window.simulate_keystrokes("cmd-a");
    window.simulate_input("scratch");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Save server") && item.disabled() == Some(true))
        );
    });
    click(window, "Transport");
    click(window, "Stdio");
    window
        .real_condition(&view, "stdio transport selected", |view, _| {
            view.editor
                .as_ref()
                .is_some_and(|editor| editor.transport == hull_runtime::HostMcpTransport::Stdio)
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(items.iter().any(|item| {
            item.visible() && item.label() == Some("Clear before changing transport")
        }));
        assert!(
            items
                .iter()
                .any(|item| item.visible() && item.label() == Some("Clear Endpoint URL")),
            "configured endpoint must remain visible and clearable after switching"
        );
        assert!(
            items
                .iter()
                .any(|item| item.visible() && item.label() == Some("Command"))
        );
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Save server") && item.disabled() == Some(true))
        );
    });
    click(window, "Command");
    window.update(|_, cx| {
        let command = &view.read(cx).editor.as_ref().unwrap().command;
        assert!(command.mode == super::editor::FieldMode::Preserve);
    });
    window.simulate_input("draft");
    window.simulate_keystrokes("cmd-a");
    window.simulate_keystrokes("backspace");
    window.update(|_, cx| {
        let command = &view.read(cx).editor.as_ref().unwrap().command;
        assert!(command.mode == super::editor::FieldMode::Preserve);
    });
    click(window, "Transport");
    click(window, "Streamable HTTP");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Save server") && item.disabled() == Some(true))
        );
    });
    click(window, "Transport");
    click(window, "Stdio");
    click(window, "Command");
    window.simulate_input("/bin/echo");
    click(window, "Transport");
    click(window, "Streamable HTTP");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.visible() && item.label() == Some("Clear Command"))
        );
    });
    click(window, "Clear Command");
    window.update(|_, cx| {
        view.update(cx, |view, _| {
            let command = &view.editor.as_ref().unwrap().command;
            assert!(command.mode == super::editor::FieldMode::Clear);
        });
    });
    click(window, "Undo clear Command");
    click(window, "Transport");
    click(window, "Stdio");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let editor = view.editor.as_ref().unwrap();
            assert!(editor.command.mode == super::editor::FieldMode::Replace);
            assert_eq!(editor.command.input.read(cx).value(), "/bin/echo");
        });
        window.draw(cx).clear(cx);
    });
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
