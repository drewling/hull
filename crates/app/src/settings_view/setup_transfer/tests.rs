use super::*;
use crate::test_wait::RealCondition as _;
use gpui::AppContext as _;
use std::cell::RefCell;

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

fn visible_text(window: &mut gpui::VisualTestContext, text: &str) -> bool {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .any(|item| item.visible() && item.label() == Some(text))
    })
}

#[gpui::test]
async fn importing_shows_commands_off_and_adds_only_the_hook_turned_on(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("hull-setup.json");
    std::fs::write(
        &file,
        serde_json::to_vec(&serde_json::json!({
            "hull_setup": 1,
            "exported_at": "2026-12-09T12:00:00Z",
            "provider_routes": null,
            "shortcuts": {},
            "skill_folders": [],
            "skill_repositories": [],
            "hooks": [{ "event": "PreToolUse", "matcher": "Bash", "command": "echo check", "timeout_seconds": 60 }],
            "mcp_servers": { "docs": { "type": "http", "url": "https://docs.example.com/mcp", "headers": { "Authorization": "" } } },
        }))
        .unwrap(),
    )
    .unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            let mut view = SettingsView::new(window, cx);
            view.set_runtime_state(Some(data), false, cx);
            view.visible = true;
            view
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.update(|window, cx| view.update(cx, |view, cx| view.import_setup(window, cx)));
    window.simulate_path_prompt_response(|_| Some(vec![file.clone()]));
    window
        .real_condition(&view, "review opens", |view, _| view.setup_review.is_some())
        .await;
    // Each command shows with its own switch, off until turned on.
    assert!(visible_text(window, "Turn on echo check"));
    assert!(visible_text(window, "Turn on https://docs.example.com/mcp"));

    click(window, "Turn on echo check");
    click(window, "Import");
    window
        .real_condition(&view, "import finishes", |view, _| {
            view.setup_task.is_none()
        })
        .await;
    window
        .executor()
        .advance_clock(*gpui_component::dialog::ANIMATION_DURATION);
    window
        .real_condition(&view, "review closes", |view, _| {
            view.setup_review.is_none()
        })
        .await;
    let hooks = std::fs::read_to_string(root.path().join("hooks.json")).unwrap();
    assert!(hooks.contains("echo check"));
    let servers: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.path().join("mcp.json")).unwrap()).unwrap();
    assert_eq!(servers["mcpServers"]["docs"]["enabled"], false);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}
