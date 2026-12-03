use super::PROJECT_PAGE_SIZE;
use crate::{runtime_data::RuntimeProjectData, sidebar::Sidebar, test_wait::RealCondition as _};
use gpui::AppContext as _;
use hull_core::ProjectId;
use hull_runtime::{ShutdownMode, open_project_free_host_runtime};

#[gpui::test]
fn stale_project_context_action_does_not_dispatch(test_cx: &mut gpui::TestAppContext) {
    use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
    use crate::decisions::InboxCountState;
    use crate::sidebar::{Active, SeatList, SidebarEvent, SidebarProps, WideFocus};
    use gpui::{InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, px, size};
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    crate::theme::prepare_test_app_context(test_cx);
    let (_root_a, _runtime_a, _executor_a, data_a) =
        crate::runtime_data::test_support::local_project_fixture();
    let (_root_b, _runtime_b, _executor_b, data_b) =
        crate::runtime_data::test_support::local_project_fixture();
    let host_a = data_a.host_data();
    let host_b = data_b.host_data();
    let id = ProjectId::new();
    let project = hull_core::ProjectListItem {
        id,
        name: "Target".into(),
        root: "/tmp/sample".into(),
        created_at: hull_core::Timestamp::now(),
        order: 0,
        archived_at: None,
    };
    let holder = Rc::new(RefCell::new(None));
    let capture = holder.clone();
    let initial_host = host_a.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let sidebar = cx.new(|cx| {
            let mut sidebar = Sidebar::new(vec![project]);
            sidebar.data = Some(initial_host);
            sidebar.set_props(SidebarProps {
                project_name: String::new(),
                selected_project: None,
                active: Active::HullChat,
                selected_seat: None,
                rail_index: 0,
                keyboard_navigation: false,
                narrow_detail_focus: false,
                overlay: false,
                collapsed: false,
                wide_focus: WideFocus::Other,
                roster_focus: cx.focus_handle(),
                seats: SeatList::Ready(Vec::new()),
                no_seats: true,
                screen_loading: false,
                root_issue: None,
                needs_you: None,
                inbox: InboxCountState::Ready(0),
                chat_unread: false,
                away: AwayFooterState {
                    status: AwayFooterStatus::Present,
                    busy: false,
                    briefing: AwayBriefingState::Hidden,
                },
                command_busy: false,
                notice: None,
                switcher_active: false,
            });
            sidebar
        });
        *capture.borrow_mut() = Some(sidebar.clone());
        gpui_kit::base::Root::new(sidebar, window, cx)
    });
    let sidebar = holder.borrow().clone().unwrap();
    let renames = Rc::new(Cell::new(0));
    window.simulate_resize(size(px(1200.), px(600.)));
    window.update(|window, cx| {
        let count = renames.clone();
        window
            .subscribe(&sidebar, cx, move |_, event: &SidebarEvent, _, _| {
                if matches!(event, SidebarEvent::RenameProject(_)) {
                    count.set(count.get() + 1);
                }
            })
            .detach();
        window.draw(cx).clear(cx);
    });
    let row = window
        .debug_bounds("project-context-Target")
        .expect("target row");
    window.simulate_mouse_down(row.center(), MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(row.center(), MouseButton::Right, Modifiers::default());
    let rename = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Rename"))
            .expect("Rename")
            .bounds()
    });
    window.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                position: rename.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        sidebar.update(cx, |sidebar, _| sidebar.data = Some(host_b.clone()));
        window.dispatch_event(
            MouseUpEvent {
                position: rename.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
    });
    window.update(|_, _| {
        assert_eq!(
            renames.get(),
            0,
            "stale menu must not rename on a replacement host"
        )
    });
    window.update(|window, cx| {
        sidebar.update(cx, |sidebar, _| sidebar.data = Some(host_a.clone()));
        window.draw(cx).clear(cx);
    });
    window.simulate_mouse_down(row.center(), MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(row.center(), MouseButton::Right, Modifiers::default());
    let rename = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Rename"))
            .expect("fresh Rename")
            .bounds()
    });
    window.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                position: rename.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        sidebar.update(cx, |sidebar, _| {
            sidebar.props.as_mut().unwrap().command_busy = true
        });
        window.dispatch_event(
            MouseUpEvent {
                position: rename.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
    });
    window.update(|_, _| {
        assert_eq!(
            renames.get(),
            0,
            "stale action must not dispatch while busy"
        )
    });
    window.update(|window, cx| {
        sidebar.update(cx, |sidebar, _| {
            sidebar.props.as_mut().unwrap().command_busy = false
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_mouse_down(row.center(), MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(row.center(), MouseButton::Right, Modifiers::default());
    let rename = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Rename"))
            .expect("fresh Rename")
            .bounds()
    });
    window.simulate_click(rename.center(), Modifiers::default());
    window.update(|_, _| assert_eq!(renames.get(), 1, "current project action dispatches"));
}

#[gpui::test]
async fn project_context_menu_closes_when_runtime_reorders_its_row(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
    use crate::decisions::InboxCountState;
    use crate::sidebar::{Active, SeatList, SidebarProps, WideFocus};
    use gpui::{Modifiers, MouseButton, point, px, size};
    test_cx.executor().allow_parking();
    crate::theme::prepare_test_app_context(test_cx);
    let (root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let first = data.project();
    let target = ProjectId::new();
    let target_root = root.path().join("target");
    std::fs::create_dir(&target_root).unwrap();
    executor
        .block_on(runtime.create_project(target, "Context target".to_owned(), target_root))
        .unwrap();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let mut sidebar = Sidebar::new(Vec::new());
        sidebar.set_props(SidebarProps {
            project_name: String::new(),
            selected_project: None,
            active: Active::HullChat,
            selected_seat: None,
            rail_index: 0,
            keyboard_navigation: false,
            narrow_detail_focus: false,
            overlay: false,
            collapsed: false,
            wide_focus: WideFocus::Other,
            roster_focus: cx.focus_handle(),
            seats: SeatList::Ready(Vec::new()),
            no_seats: true,
            screen_loading: false,
            root_issue: None,
            needs_you: None,
            inbox: InboxCountState::Ready(0),
            chat_unread: false,
            away: AwayFooterState {
                status: AwayFooterStatus::Present,
                busy: false,
                briefing: AwayBriefingState::Hidden,
            },
            command_busy: false,
            notice: None,
            switcher_active: false,
        });
        let sidebar = cx.new(|_| sidebar);
        sidebar.update(cx, |sidebar, cx| sidebar.reload(data.host_data(), cx));
        *capture.borrow_mut() = Some(sidebar.clone());
        gpui_kit::base::Root::new(sidebar, window, cx)
    });
    let sidebar = slot.borrow().clone().unwrap();
    window.simulate_resize(size(px(1200.), px(600.)));
    window
        .real_condition(&sidebar, "initial scratch projects", |sidebar, _| {
            sidebar.projects().len() == 2 && !sidebar.loading
        })
        .await;
    let previous_focus = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.focus_next(cx);
        window.focused(cx).expect("a prior sidebar focus")
    });
    let before = window
        .debug_bounds("project-context-Context target")
        .expect("target project row");
    let press = point(before.center().x, before.center().y);
    window.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    let focused = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Rename")),
            "target context menu opens"
        );
        window.focused(cx).expect("menu focused")
    });
    executor
        .block_on(runtime.archive_project(first, true))
        .unwrap();
    window
        .real_condition(&sidebar, "first scratch project archived", |sidebar, _| {
            sidebar
                .projects()
                .first()
                .is_some_and(|project| project.id == target)
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let after = window
        .debug_bounds("project-context-Context target")
        .expect("target project remains visible");
    assert!(
        after.top() < before.top() && !after.contains(&press),
        "RuntimeChange moved target away from click: {before:?} to {after:?}"
    );
    window.update(|window, cx| {
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Rename")),
            "moved menu is invisible"
        );
        assert_ne!(
            window.focused(cx),
            Some(focused),
            "invisible menu must not keep stale focus"
        );
        assert!(
            window.focused(cx).is_some(),
            "dismissal retains a focus owner"
        );
    });
    let moved_press = point(after.center().x, after.center().y);
    window.simulate_mouse_down(moved_press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(moved_press, MouseButton::Right, Modifiers::default());
    let newer_focus = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Rename")),
            "moved target can reopen its own menu"
        );
        previous_focus.focus(window, cx);
        window.focused(cx).expect("newer focus")
    });
    executor
        .block_on(runtime.archive_project(target, true))
        .unwrap();
    window
        .real_condition(&sidebar, "target scratch project archived", |sidebar, _| {
            sidebar
                .projects()
                .iter()
                .any(|project| project.id == target && project.archived_at.is_some())
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let archived = window
        .debug_bounds("project-context-Context target")
        .expect("archived target row");
    assert!(
        !archived.contains(&moved_press),
        "second RuntimeChange moved the owner: {after:?} to {archived:?}"
    );
    window.update(|window, cx| {
        assert_eq!(
            window.focused(cx),
            Some(newer_focus),
            "dismissal preserves newer focus"
        );
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Rename")),
            "moved owner closes its menu"
        );
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn project_context_menu_does_not_return_after_its_row_is_clipped_by_resize(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
    use crate::decisions::InboxCountState;
    use crate::sidebar::{Active, SeatList, SidebarProps, WideFocus};
    use gpui::prelude::*;
    use gpui::{Modifiers, MouseButton, point, px, size};
    struct Harness {
        sidebar: gpui::Entity<Sidebar>,
        external: gpui::FocusHandle,
    }
    impl gpui::Render for Harness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::div()
                .size_full()
                .flex()
                .child(self.sidebar.clone())
                .child(
                    gpui::div()
                        .id("external-focus")
                        .track_focus(&self.external)
                        .size(px(40.)),
                )
        }
    }
    crate::theme::prepare_test_app_context(test_cx);
    let external = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = external.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let projects = (0..20)
            .map(|index| hull_core::ProjectListItem {
                id: ProjectId::new(),
                name: format!("Sample {index}"),
                root: "/tmp/sample".into(),
                created_at: hull_core::Timestamp::now(),
                order: index,
                archived_at: None,
            })
            .collect();
        let mut sidebar = Sidebar::new(projects);
        sidebar.set_props(SidebarProps {
            project_name: String::new(),
            selected_project: None,
            active: Active::HullChat,
            selected_seat: None,
            rail_index: 0,
            keyboard_navigation: false,
            narrow_detail_focus: false,
            overlay: false,
            collapsed: false,
            wide_focus: WideFocus::Other,
            roster_focus: cx.focus_handle(),
            seats: SeatList::Ready(Vec::new()),
            no_seats: true,
            screen_loading: false,
            root_issue: None,
            needs_you: None,
            inbox: InboxCountState::Ready(0),
            chat_unread: false,
            away: AwayFooterState {
                status: AwayFooterStatus::Present,
                busy: false,
                briefing: AwayBriefingState::Hidden,
            },
            command_busy: false,
            notice: None,
            switcher_active: false,
        });
        let sidebar = cx.new(|_| sidebar);
        let external = cx.focus_handle();
        *capture.borrow_mut() = Some(external.clone());
        let harness = cx.new(|_| Harness { sidebar, external });
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let external = external.borrow().clone().unwrap();
    window.simulate_resize(size(px(1200.), px(800.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let row = window
        .debug_bounds("project-context-Sample 12")
        .expect("project row");
    let press = point(row.center().x, row.center().y);
    window.simulate_resize(size(px(1200.), px(480.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let minimum_list = window
        .debug_bounds("sidebar-list")
        .expect("sidebar list at minimum height");
    assert!(
        row.top() >= minimum_list.bottom(),
        "row is fully clipped at minimum size: {row:?}, {minimum_list:?}"
    );
    let partial_height = px(480.) + row.center().y - minimum_list.bottom();
    window.simulate_resize(size(px(1200.), px(800.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Rename")),
            "project context menu opens"
        );
    });
    window.simulate_resize(size(px(1200.), partial_height));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Rename")),
            "partially visible row keeps context menu open"
        );
    });
    let partial = window
        .debug_bounds("sidebar-list")
        .expect("partially clipped list");
    assert!(
        row.top() < partial.bottom() && row.bottom() > partial.bottom(),
        "row is partly clipped: {row:?}, {partial:?}"
    );
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Rename")),
            "Escape still dismisses the partial menu"
        );
    });
    window.simulate_resize(size(px(1200.), px(800.)));
    window.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Rename")),
            "visible row reopens menu"
        );
        external.focus(window, cx);
    });
    window.simulate_resize(size(px(1200.), px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, _| {
        assert!(
            external.is_focused(window),
            "dismissal leaves newer external focus alone"
        )
    });
    window.update(|window, _| {
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Rename")),
            "menu is hidden while its row is clipped"
        )
    });
    window.simulate_resize(size(px(1200.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Rename")),
            "dismissed context menu must not return after expanding"
        );
    });
}

#[gpui::test]
fn sidebar_scroll_cannot_page_a_new_host_or_offset(test_cx: &mut gpui::TestAppContext) {
    use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
    use crate::decisions::InboxCountState;
    use crate::sidebar::{Active, SeatList, SidebarProps, WideFocus};
    use gpui::{px, size};
    use std::{cell::RefCell, rc::Rc};
    crate::theme::prepare_test_app_context(test_cx);
    let (_root_a, _runtime_a, _executor_a, data_a) =
        crate::runtime_data::test_support::local_project_fixture();
    let (_root_b, _runtime_b, _executor_b, data_b) =
        crate::runtime_data::test_support::local_project_fixture();
    let host_a = data_a.host_data();
    let host_b = data_b.host_data();
    let id = ProjectId::new();
    let project = hull_core::ProjectListItem {
        id,
        name: "Target".into(),
        root: "/tmp/sample".into(),
        created_at: hull_core::Timestamp::now(),
        order: 0,
        archived_at: None,
    };
    let holder = Rc::new(RefCell::new(None));
    let capture = holder.clone();
    let initial_host = host_a.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let sidebar = cx.new(|cx| {
            let mut sidebar = Sidebar::new(vec![project]);
            sidebar.data = Some(initial_host);
            sidebar.next_offset = Some(4);
            sidebar.set_props(SidebarProps {
                project_name: String::new(),
                selected_project: None,
                active: Active::HullChat,
                selected_seat: None,
                rail_index: 0,
                keyboard_navigation: false,
                narrow_detail_focus: false,
                overlay: false,
                collapsed: false,
                wide_focus: WideFocus::Other,
                roster_focus: cx.focus_handle(),
                seats: SeatList::Ready(Vec::new()),
                no_seats: true,
                screen_loading: false,
                root_issue: None,
                needs_you: None,
                inbox: InboxCountState::Ready(0),
                chat_unread: false,
                away: AwayFooterState {
                    status: AwayFooterStatus::Present,
                    busy: false,
                    briefing: AwayBriefingState::Hidden,
                },
                command_busy: false,
                notice: None,
                switcher_active: false,
            });
            sidebar
        });
        *capture.borrow_mut() = Some(sidebar.clone());
        gpui_kit::base::Root::new(sidebar, window, cx)
    });
    let sidebar = holder.borrow().clone().unwrap();
    window.simulate_resize(size(px(1200.), px(600.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.update(|window, cx| {
        sidebar.update(cx, |sidebar, _| sidebar.next_offset = Some(8));
        window.simulate_next_frame(cx);
        assert!(
            sidebar.read(cx).loading_offset.is_none(),
            "stale scroll callback must not request a replacement offset"
        );
    });
    window.update(|window, cx| {
        sidebar.update(cx, |sidebar, _| sidebar.next_offset = Some(4));
        window.draw(cx).clear(cx);
        sidebar.update(cx, |sidebar, _| sidebar.data = Some(host_b.clone()));
        window.simulate_next_frame(cx);
        assert!(
            sidebar.read(cx).loading_offset.is_none(),
            "stale scroll callback must not request a replacement host"
        );
    });
    window.update(|window, cx| {
        sidebar.update(cx, |sidebar, _| sidebar.data = Some(host_a.clone()));
        window.draw(cx).clear(cx);
        sidebar.update(cx, |sidebar, _| {
            sidebar.props.as_mut().unwrap().command_busy = true
        });
        window.simulate_next_frame(cx);
        assert!(
            sidebar.read(cx).loading_offset.is_none(),
            "a newly busy command must suppress paging"
        );
    });
    window.update(|window, cx| {
        sidebar.update(cx, |sidebar, _| {
            sidebar.props.as_mut().unwrap().command_busy = false
        });
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        assert_eq!(
            sidebar.read(cx).loading_offset,
            Some(4),
            "near-end scrolling requests the current page"
        );
    });
}

#[gpui::test]
fn sidebar_project_failure_requires_explicit_toast_retry(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::ToastWindowExt as _;
    use std::{cell::RefCell, rc::Rc};
    crate::theme::prepare_test_app_context(test_cx);
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|_| {
            let mut sidebar = Sidebar::new(Vec::new());
            sidebar.data = Some(data.host_data());
            sidebar.error = true;
            sidebar.failed_offset = Some(4);
            sidebar.project_failure = Some(Rc::new(()));
            sidebar
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let sidebar = slot.borrow().as_ref().unwrap().clone();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert_eq!(window.toasts(cx).len(), 1);
        assert!(sidebar.read(cx).loading_offset.is_none());
    });
    let retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .unwrap()
            .bounds()
            .center()
    });
    window.update(|_, cx| {
        sidebar.update(cx, |sidebar, _| sidebar.project_failure = Some(Rc::new(())))
    });
    window.simulate_click(retry, gpui::Modifiers::default());
    window.update(|window, cx| {
        assert!(
            sidebar.read(cx).loading_offset.is_none(),
            "stale Retry must not load a replacement failure"
        );
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(retry, gpui::Modifiers::default());
    window.update(|_, cx| assert_eq!(sidebar.read(cx).loading_offset, Some(4)));
}

#[gpui::test]
fn empty_project_sidebar_has_one_empty_state_and_a_named_add_control(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
    use crate::decisions::InboxCountState;
    use crate::sidebar::{Active, SeatList, SidebarProps, WideFocus};
    crate::theme::prepare_test_app_context(test_cx);
    let (_sidebar, window) = test_cx.add_window_view(|_, cx| {
        let mut sidebar = Sidebar::new(Vec::new());
        sidebar.set_props(SidebarProps {
            project_name: String::new(),
            selected_project: None,
            active: Active::HullChat,
            selected_seat: None,
            rail_index: 0,
            keyboard_navigation: false,
            narrow_detail_focus: false,
            overlay: false,
            collapsed: false,
            wide_focus: WideFocus::Other,
            roster_focus: cx.focus_handle(),
            seats: SeatList::Ready(Vec::new()),
            no_seats: true,
            screen_loading: false,
            root_issue: None,
            needs_you: None,
            inbox: InboxCountState::Ready(0),
            chat_unread: false,
            away: AwayFooterState {
                status: AwayFooterStatus::Present,
                busy: false,
                briefing: AwayBriefingState::Hidden,
            },
            command_busy: false,
            notice: None,
            switcher_active: false,
        });
        sidebar
    });
    window.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| {
            item.visible()
                && item.role() == Some(gpui::Role::Label)
                && item.label() == Some("No projects yet")
        }));
        assert!(
            !snapshots
                .iter()
                .any(|item| { item.visible() && item.label() == Some("No seats yet") }),
            "an empty project list should not repeat the seat-empty message"
        );
        assert!(snapshots.iter().any(|item| {
            item.role() == Some(gpui::Role::Button) && item.label() == Some("Add project")
        }));
    });
}

#[gpui::test]
fn old_switcher_dismissal_does_not_close_reopened_menu(test_cx: &mut gpui::TestAppContext) {
    use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
    use crate::decisions::InboxCountState;
    use crate::sidebar::{Active, SeatList, SidebarProps, WideFocus};
    use gpui::{Modifiers, ParentElement as _, Styled as _, px, size};
    struct Root {
        sidebar: gpui::Entity<Sidebar>,
        focus: gpui::FocusHandle,
    }
    impl gpui::Render for Root {
        fn render(
            &mut self,
            window: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            let switcher = self.sidebar.update(cx, |sidebar, cx| {
                sidebar.titlebar_switcher(259., &self.focus, window, cx)
            });
            gpui::div().size_full().child(switcher)
        }
    }
    crate::theme::prepare_test_app_context(test_cx);
    let holder = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = holder.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let sidebar = cx.new(|cx| {
            let mut sidebar = Sidebar::new(Vec::new());
            sidebar.set_props(SidebarProps {
                project_name: String::new(),
                selected_project: None,
                active: Active::HullChat,
                selected_seat: None,
                rail_index: 0,
                keyboard_navigation: false,
                narrow_detail_focus: false,
                overlay: false,
                collapsed: false,
                wide_focus: WideFocus::Other,
                roster_focus: cx.focus_handle(),
                seats: SeatList::Ready(Vec::new()),
                no_seats: true,
                screen_loading: false,
                root_issue: None,
                needs_you: None,
                inbox: InboxCountState::Ready(0),
                chat_unread: false,
                away: AwayFooterState {
                    status: AwayFooterStatus::Present,
                    busy: false,
                    briefing: AwayBriefingState::Hidden,
                },
                command_busy: false,
                notice: None,
                switcher_active: false,
            });
            sidebar
        });
        *capture.borrow_mut() = Some(sidebar.clone());
        let root = cx.new(|cx| Root {
            sidebar,
            focus: cx.focus_handle(),
        });
        gpui_kit::base::Root::new(root, window, cx)
    });
    let sidebar = holder.borrow().clone().unwrap();
    window.simulate_resize(size(px(1200.), px(800.)));
    let trigger = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Project switcher"))
            })
            .expect("switcher trigger")
            .bounds()
    });
    window.simulate_click(trigger.center(), Modifiers::default());
    let old = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        sidebar
            .read(cx)
            .switcher_menu
            .borrow()
            .clone()
            .expect("first switcher")
    });
    window.simulate_click(trigger.center(), Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(trigger.center(), Modifiers::default());
    let (new, focus) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        (
            sidebar
                .read(cx)
                .switcher_menu
                .borrow()
                .clone()
                .expect("reopened switcher"),
            window.focused(cx),
        )
    });
    assert_ne!(old.entity_id(), new.entity_id());
    window.update(|_, cx| old.update(cx, |_, cx| cx.emit(gpui::DismissEvent)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            sidebar.read(cx).switcher_open,
            "old dismissal must not close reopened switcher"
        );
        assert_eq!(
            sidebar
                .read(cx)
                .switcher_menu
                .borrow()
                .as_ref()
                .map(|menu| menu.entity_id()),
            Some(new.entity_id())
        );
        assert_eq!(
            window.focused(cx),
            focus,
            "old dismissal must not steal current focus"
        );
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !sidebar.read(cx).switcher_open,
            "fresh Escape closes the switcher"
        );
    });
    window.simulate_click(trigger.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(sidebar.read(cx).switcher_open);
    });
    window.simulate_click(gpui::point(px(1000.), px(700.)), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !sidebar.read(cx).switcher_open,
            "outside click closes the switcher"
        );
    });
}

#[gpui::test]
fn stale_project_row_does_not_dispatch(test_cx: &mut gpui::TestAppContext) {
    use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
    use crate::decisions::InboxCountState;
    use crate::sidebar::{Active, SeatList, SidebarEvent, SidebarProps, WideFocus};
    use gpui::{InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, px, size};
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    crate::theme::prepare_test_app_context(test_cx);
    let (_root_a, _runtime_a, _executor_a, data_a) =
        crate::runtime_data::test_support::local_project_fixture();
    let (_root_b, _runtime_b, _executor_b, data_b) =
        crate::runtime_data::test_support::local_project_fixture();
    let host_a = data_a.host_data();
    let host_b = data_b.host_data();
    let id = ProjectId::new();
    let project = hull_core::ProjectListItem {
        id,
        name: "Target".into(),
        root: "/tmp/sample".into(),
        created_at: hull_core::Timestamp::now(),
        order: 0,
        archived_at: None,
    };
    let holder = Rc::new(RefCell::new(None));
    let capture = holder.clone();
    let initial_host = host_a.clone();
    let original_project = project.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let sidebar = cx.new(|cx| {
            let mut sidebar = Sidebar::new(vec![project]);
            sidebar.data = Some(initial_host);
            sidebar.set_props(SidebarProps {
                project_name: String::new(),
                selected_project: None,
                active: Active::HullChat,
                selected_seat: None,
                rail_index: 0,
                keyboard_navigation: false,
                narrow_detail_focus: false,
                overlay: false,
                collapsed: false,
                wide_focus: WideFocus::Other,
                roster_focus: cx.focus_handle(),
                seats: SeatList::Ready(Vec::new()),
                no_seats: true,
                screen_loading: false,
                root_issue: None,
                needs_you: None,
                inbox: InboxCountState::Ready(0),
                chat_unread: false,
                away: AwayFooterState {
                    status: AwayFooterStatus::Present,
                    busy: false,
                    briefing: AwayBriefingState::Hidden,
                },
                command_busy: false,
                notice: None,
                switcher_active: false,
            });
            sidebar
        });
        *capture.borrow_mut() = Some(sidebar.clone());
        gpui_kit::base::Root::new(sidebar, window, cx)
    });
    let sidebar = holder.borrow().clone().unwrap();
    let opens = Rc::new(Cell::new(0));
    let renames = Rc::new(Cell::new(0));
    window.simulate_resize(size(px(1200.), px(600.)));
    window.update(|window, cx| {
        let open_count = opens.clone();
        let rename_count = renames.clone();
        window
            .subscribe(
                &sidebar,
                cx,
                move |_, event: &SidebarEvent, _, _| match event {
                    SidebarEvent::OpenProject { .. } => open_count.set(open_count.get() + 1),
                    SidebarEvent::RenameProject(_) => rename_count.set(rename_count.get() + 1),
                    _ => {}
                },
            )
            .detach();
        window.draw(cx).clear(cx);
    });
    let row = window
        .debug_bounds("project-context-Target")
        .expect("target row");
    window.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                position: row.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        sidebar.update(cx, |sidebar, _| sidebar.data = Some(host_b.clone()));
        window.dispatch_event(
            MouseUpEvent {
                position: row.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
    });
    window.update(|_, _| {
        assert_eq!(
            opens.get(),
            0,
            "stale row must not open on a replacement host"
        )
    });
    window.update(|window, cx| {
        sidebar.update(cx, |sidebar, _| sidebar.data = Some(host_a.clone()));
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                position: row.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 2,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        sidebar.update(cx, |sidebar, _| sidebar.projects.clear());
        window.dispatch_event(
            MouseUpEvent {
                position: row.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 2,
            }
            .to_platform_input(),
            cx,
        );
    });
    window.update(|_, _| assert_eq!(renames.get(), 0, "removed row must not rename"));
    window.update(|window, cx| {
        sidebar.update(cx, |sidebar, _| {
            sidebar.projects.push(original_project.clone())
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_click(row.center(), Modifiers::default());
    window.update(|_, _| assert_eq!(opens.get(), 1, "current row opens"));
    window.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                position: row.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 2,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        window.dispatch_event(
            MouseUpEvent {
                position: row.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 2,
            }
            .to_platform_input(),
            cx,
        );
    });
    window.update(|_, _| assert_eq!(renames.get(), 1, "current row double click renames"));
}

#[gpui::test]
async fn reloading_projects_replaces_an_in_flight_page_from_the_previous_host(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    crate::theme::prepare_test_app_context(test_cx);
    let (_previous_root, _previous_runtime, _previous_executor, previous) =
        crate::runtime_data::test_support::local_project_fixture();
    let (_root, _runtime, _executor, current) =
        crate::runtime_data::test_support::local_project_fixture();
    let (sidebar, window) = test_cx.add_window_view(|_, _| Sidebar::new(Vec::new()));
    use crate::runtime_data::test_support::occupy_read_slots;
    let previous_reads = occupy_read_slots(&previous, window).await;
    let current_reads = occupy_read_slots(&current, window).await;
    window
        .update(|_, cx| sidebar.update(cx, |sidebar, cx| sidebar.reload(previous.host_data(), cx)));
    window.run_until_parked();
    window.update(|_, cx| {
        sidebar.update(cx, |sidebar, cx| {
            assert!(sidebar.loading && sidebar.projects().is_empty());
            sidebar.reload(current.host_data(), cx);
        });
    });
    drop(current_reads);
    window
        .real_condition(
            &sidebar,
            "project list from the current host",
            |sidebar, _| {
                sidebar
                    .projects()
                    .iter()
                    .any(|project| project.id == current.project())
            },
        )
        .await;
    drop(previous_reads);
    window.run_until_parked();
    window.update(|_, cx| {
        let projects = sidebar.read(cx).projects();
        assert!(
            projects
                .iter()
                .any(|project| project.id == current.project())
        );
        assert!(
            projects
                .iter()
                .all(|project| project.id != previous.project())
        );
    });
}

#[gpui::test]
fn sidebar_add_rechecks_live_project_command_busy(test_cx: &mut gpui::TestAppContext) {
    use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
    use crate::decisions::InboxCountState;
    use crate::sidebar::{Active, SeatList, SidebarEvent, SidebarProps, WideFocus};
    use gpui::{InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, px, size};
    use std::{cell::Cell, rc::Rc};
    crate::theme::prepare_test_app_context(test_cx);
    let (sidebar, window) = test_cx.add_window_view(|_, cx| {
        let mut sidebar = Sidebar::new(Vec::new());
        sidebar.set_props(SidebarProps {
            project_name: String::new(),
            selected_project: None,
            active: Active::HullChat,
            selected_seat: None,
            rail_index: 0,
            keyboard_navigation: false,
            narrow_detail_focus: false,
            overlay: false,
            collapsed: false,
            wide_focus: WideFocus::Other,
            roster_focus: cx.focus_handle(),
            seats: SeatList::Ready(Vec::new()),
            no_seats: true,
            screen_loading: false,
            root_issue: None,
            needs_you: None,
            inbox: InboxCountState::Ready(0),
            chat_unread: false,
            away: AwayFooterState {
                status: AwayFooterStatus::Present,
                busy: false,
                briefing: AwayBriefingState::Hidden,
            },
            command_busy: false,
            notice: None,
            switcher_active: false,
        });
        sidebar
    });
    let adds = Rc::new(Cell::new(0));
    window.simulate_resize(size(px(1200.), px(800.)));
    let row = window.update(|window, cx| {
        let count = adds.clone();
        window
            .subscribe(&sidebar, cx, move |_, event: &SidebarEvent, _, _| {
                if matches!(event, SidebarEvent::AddProject) {
                    count.set(count.get() + 1);
                }
            })
            .detach();
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Add project"))
            .expect("Add project")
            .bounds()
    });
    window.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                position: row.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        sidebar.update(cx, |sidebar, _| {
            sidebar.props.as_mut().unwrap().command_busy = true
        });
        window.dispatch_event(
            MouseUpEvent {
                position: row.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
    });
    window.update(|_, _| assert_eq!(adds.get(), 0, "stale Add must not dispatch while busy"));
    window.update(|window, cx| {
        sidebar.update(cx, |sidebar, _| {
            sidebar.props.as_mut().unwrap().command_busy = false
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_click(row.center(), Modifiers::default());
    window.update(|_, _| assert_eq!(adds.get(), 1, "fresh Add dispatches"));
}

#[gpui::test]
async fn change_during_initial_page_load_refreshes_without_a_timer(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    crate::theme::prepare_test_app_context(test_cx);
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let (sidebar, window) = test_cx.add_window_view(|_, _| Sidebar::new(Vec::new()));
    let held = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    window.update(|_, cx| sidebar.update(cx, |sidebar, cx| sidebar.reload(data.host_data(), cx)));
    let added = ProjectId::new();
    executor
        .block_on(runtime.create_project(
            added,
            "Added while loading".to_owned(),
            std::env::temp_dir(),
        ))
        .expect("project is created");
    window
        .condition(&sidebar, |sidebar, _| sidebar.refreshing)
        .await;
    drop(held);
    window
        .condition(&sidebar, |sidebar, _| {
            !sidebar.loading && sidebar.projects().iter().any(|project| project.id == added)
        })
        .await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains");
}

#[gpui::test]
async fn projects_created_and_renamed_elsewhere_refresh_the_paged_list(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("executor starts");
    let selected = ProjectId::new();
    let environment = executor.block_on(crate::runtime_data::test_support::test_shell_environment(
        root.path(),
    ));
    let runtime = executor
        .block_on(open_project_free_host_runtime(root.path(), environment))
        .expect("Runtime starts")
        .runtime;
    for index in 0..=PROJECT_PAGE_SIZE {
        let project = if index == 0 {
            selected
        } else {
            ProjectId::new()
        };
        let project_root = root.path().join(project.as_uuid().to_string());
        std::fs::create_dir(&project_root).expect("fixture project directory");
        let name = if index == 0 {
            "Selected project".to_owned()
        } else {
            format!("Other project {:03}", index - 1)
        };
        executor
            .block_on(runtime.create_project(project, name, project_root))
            .expect("fixture project is persisted");
    }
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        selected,
        "Selected project",
    );
    let sidebar = test_cx.new(|_| Sidebar::new(Vec::new()));
    sidebar.update(test_cx, |sidebar, cx| sidebar.reload(data.host_data(), cx));
    test_cx
        .condition(&sidebar, |sidebar, _| {
            sidebar.projects().len() == PROJECT_PAGE_SIZE
        })
        .await;
    executor
        .block_on(runtime.create_project(
            ProjectId::new(),
            "Created elsewhere".to_owned(),
            std::env::temp_dir(),
        ))
        .expect("project is created outside the sidebar");
    executor
        .block_on(runtime.rename_project(selected, "Renamed elsewhere".to_owned()))
        .expect("project is renamed outside the sidebar");
    test_cx
        .condition(&sidebar, |sidebar, _| {
            sidebar
                .projects()
                .iter()
                .any(|project| project.id == selected && project.name == "Renamed elsewhere")
        })
        .await;
    sidebar.read_with(test_cx, |sidebar, _| {
        assert_eq!(sidebar.projects().len(), PROJECT_PAGE_SIZE);
        assert_eq!(sidebar.next_offset, Some(PROJECT_PAGE_SIZE));
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains");
}
