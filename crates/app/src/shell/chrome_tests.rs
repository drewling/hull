use super::*;
use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, point, size};

fn fixture(window: &mut Window, cx: &mut Context<AppShell>) -> AppShell {
    let launch = crate::launch::AppLaunch {
        data_dir: Some(tempfile::tempdir().unwrap().keep()),
        shell_path: None,
        inherited_shell_environment: Vec::new(),
        fixture: Some(crate::view_model::fixture_snapshot(
            crate::view_model::CaptureState::Populated,
        )),
    };
    AppShell::new(window, cx, launch)
}

#[test]
fn sidebar_width_clamps_to_bounds_and_leaves_content_room() {
    assert_eq!(super::chrome::clamped_sidebar_width(100., 1280.), 220.);
    assert_eq!(super::chrome::clamped_sidebar_width(500., 1280.), 360.);
    assert_eq!(super::chrome::clamped_sidebar_width(500., 760.), 280.);
}

#[gpui::test]
fn sidebar_toggle_preserves_keyboard_focus_and_button_restores_its_focus(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        let focus = shell.read(cx).main_content_focus.clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("cmd-\\");
    window.update(|window, cx| {
        assert_eq!(
            shell.read(cx).ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Hidden
        );
        assert!(shell.read(cx).main_content_focus.is_focused(window));
        window.draw(cx).clear(cx);
    });
    let toggle = window.debug_bounds("sidebar-toggle").unwrap();
    window.simulate_click(toggle.center(), Modifiers::default());
    window.update(|window, cx| {
        assert_eq!(
            shell.read(cx).ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Visible
        );
        assert!(shell.read(cx).sidebar_toggle_focus.is_focused(window));
    });
    window.simulate_keystrokes("cmd-\\");
    window.update(|window, cx| {
        let shell = shell.read(cx);
        assert_eq!(
            shell.ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Hidden
        );
        assert!(shell.sidebar_toggle_focus.is_focused(window));
        assert!(
            !shell.ui.roster.keyboard_navigation_active,
            "toggle must not paint a roster focus ring"
        );
    });
    window.simulate_keystrokes("space");
    window.update(|window, cx| {
        let shell = shell.read(cx);
        assert_eq!(
            shell.ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Visible
        );
        assert!(shell.sidebar_toggle_focus.is_focused(window));
    });
}

#[gpui::test]
fn sidebar_toggle_exposes_accessible_name_and_shortcut_tooltip(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|snapshot| snapshot.label() == Some("Hide sidebar"))
        );
        assert_eq!(
            super::chrome::sidebar_toggle_tooltip("Hide sidebar", cx.try_global::<KeymapState>()),
            "Hide sidebar (⌘\\)"
        );
    });
    let toggle = window.debug_bounds("sidebar-toggle").unwrap();
    window.simulate_click(toggle.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some("Show sidebar"))
        );
        assert_eq!(
            super::chrome::sidebar_toggle_tooltip("Show sidebar", cx.try_global::<KeymapState>()),
            "Show sidebar (⌘\\)"
        );
        assert!(shell.read(cx).sidebar_toggle_focus.is_focused(window));
    });
}

#[gpui::test]
fn shortcut_hands_off_focus_from_the_hiding_sidebar(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    for _ in 0..24 {
        let found = window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            shell
                .read(cx)
                .sidebar_region_focus
                .contains_focused(window, cx)
        });
        if found {
            break;
        }
    }
    window.update(|window, cx| {
        assert!(
            shell
                .read(cx)
                .sidebar_region_focus
                .contains_focused(window, cx),
            "sidebar descendant owns focus"
        )
    });
    window.simulate_keystrokes("cmd-\\");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let shell = shell.read(cx);
        assert_eq!(
            shell.ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Hidden
        );
        assert!(shell.main_content_focus.is_focused(window));
    });
}

#[gpui::test]
fn shortcut_hands_off_focus_from_the_project_switcher(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    let switcher = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| {
                snapshot
                    .label()
                    .is_some_and(|label| label.starts_with("Project switcher"))
            })
            .expect("project switcher")
            .bounds()
    });
    window.simulate_click(switcher.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        assert!(
            shell
                .read(cx)
                .sidebar_switcher_focus
                .contains_focused(window, cx)
        )
    });
    window.simulate_keystrokes("cmd-\\");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let shell = shell.read(cx);
        assert_eq!(
            shell.ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Hidden
        );
        assert!(shell.main_content_focus.is_focused(window));
    });
}

#[gpui::test]
fn narrow_sidebar_toggle_opens_overlay_and_escape_closes_it(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(760.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let toggle = window.debug_bounds("sidebar-toggle").unwrap();
    window.simulate_click(toggle.center(), Modifiers::default());
    window.update(|_, cx| assert!(shell.read(cx).ui.roster.sidebar_overlay));
    window.simulate_keystrokes("escape");
    window.update(|_, cx| assert!(!shell.read(cx).ui.roster.sidebar_overlay));
}

fn drag_sidebar(window: &mut gpui::VisualTestContext, intermediate: f32, target: f32) {
    let edge = window.debug_bounds("sidebar-resize").unwrap().center();
    window.simulate_mouse_down(edge, MouseButton::Left, Modifiers::default());
    window.simulate_mouse_move(
        point(px(intermediate), edge.y),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    window.simulate_mouse_move(
        point(px(target), edge.y),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    window.simulate_mouse_up(
        point(px(target), edge.y),
        MouseButton::Left,
        Modifiers::default(),
    );
}

#[gpui::test]
fn shortcut_hands_off_focus_from_narrow_overlay(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(760.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let toggle = window.debug_bounds("sidebar-toggle").unwrap();
    window.simulate_click(toggle.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    for _ in 0..24 {
        window.simulate_keystrokes("tab");
        if window.update(|window, cx| {
            shell
                .read(cx)
                .overlay_focus_handle
                .contains_focused(window, cx)
        }) {
            break;
        }
    }
    window.update(|window, cx| {
        assert!(
            shell
                .read(cx)
                .overlay_focus_handle
                .contains_focused(window, cx),
            "overlay descendant owns focus"
        )
    });
    window.simulate_keystrokes("cmd-\\");
    window.update(|window, cx| {
        let shell = shell.read(cx);
        assert!(!shell.ui.roster.sidebar_overlay);
        assert!(shell.main_content_focus.is_focused(window));
    });
}

#[gpui::test]
fn sidebar_drag_clamps_and_double_click_resets_width(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    drag_sidebar(window, 280., 500.);
    window.update(|window, cx| {
        assert_eq!(
            shell.read(cx).sidebar_width,
            crate::theme::SIDEBAR_MAX_WIDTH
        );
        window.draw(cx).clear(cx);
    });
    drag_sidebar(window, 330., 120.);
    window.update(|window, cx| {
        assert_eq!(
            shell.read(cx).sidebar_width,
            crate::theme::SIDEBAR_MIN_WIDTH
        );
        window.draw(cx).clear(cx);
    });
    let edge = window.debug_bounds("sidebar-resize").unwrap().center();
    window.simulate_event(MouseDownEvent {
        position: edge,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    window.simulate_event(MouseUpEvent {
        position: edge,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
    });
    window.update(|_, cx| assert_eq!(shell.read(cx).sidebar_width, SIDEBAR_WIDTH));
}
