mod about;
mod assets;
mod composer_pill;
mod control_bar;
mod decisions;
mod decisions_view;
mod fixtures;
#[cfg(test)]
mod focus_test_support;
mod launch;
mod notices;
mod palette;
mod project_home;
pub mod provider_usage;
mod routines_view;
mod seat_view;
mod shell;
mod sidebar;
mod terminal;
mod theme;
mod transcript;
mod user_model_view;
mod voice_draft;

use about::AboutWindow;
use gpui::WeakEntity;
use gpui::{
    App, AppContext, Bounds, KeyBinding, Menu, MenuItem, SystemMenuType, TitlebarOptions,
    WindowBounds, WindowOptions, actions, point, px, size,
};
use launch::{AppLaunch, usage};
use shell::AppShell;
use std::{cell::RefCell, rc::Rc};
use theme::TITLEBAR_LIGHT_POSITION;

actions!(hull_app, [ShowAbout, Quit]);

fn main() {
    let launch = match AppLaunch::parse(std::env::args_os().skip(1)) {
        Ok(launch) => launch,
        Err(error) if error == usage() => {
            println!("{error}");
            return;
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    // Fixture runs and scratch --data-dir runs (validated never to overlap owner data) are
    // capture runs, so HULL_APPEARANCE can grade dark mode on the release binary.
    theme::set_capture_mode(launch.fixture.is_some() || launch.data_dir.is_some());
    gpui_kit::application()
        .with_assets(assets::AppAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            cx.bind_keys(routines_view::editor_tab_bindings());
            cx.bind_keys(shell::global_shortcut_bindings());
            let shell_probe: Rc<RefCell<Option<WeakEntity<AppShell>>>> = Rc::default();
            let shell_probe_for_interceptor = shell_probe.clone();
            cx.intercept_keystrokes(move |event, window, cx| {
                if event.keystroke.key.eq_ignore_ascii_case("k")
                    && event.keystroke.modifiers.platform
                {
                    let (focused_handle, composer_editor_handle) = shell_probe_for_interceptor
                        .borrow()
                        .as_ref()
                        .and_then(WeakEntity::upgrade)
                        .map_or_else(
                            || ("none".to_owned(), "none".to_owned()),
                            |shell| shell.read(cx).debug_focus_handles(window, cx),
                        );
                    let shell_contains = shell_probe_for_interceptor
                        .borrow()
                        .as_ref()
                        .and_then(WeakEntity::upgrade)
                        .is_some_and(|shell| shell.read(cx).debug_contains_focused(window, cx));
                    eprintln!(
                        "CMDK PRE focused={focused} shell_contains={shell_contains} focused_handle={focused_handle} composer_editor_handle={composer_editor_handle}"
                    );
                }
            })
            .detach();
            cx.on_action(show_about);
            cx.on_action(quit);
            cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
            cx.set_menus(vec![Menu {
                name: "Hull".into(),
                items: vec![
                    MenuItem::action("About Hull", ShowAbout),
                    MenuItem::separator(),
                    MenuItem::os_submenu("Services", SystemMenuType::Services),
                    MenuItem::separator(),
                    MenuItem::action("Quit Hull", Quit),
                ],
                disabled: false,
            }]);
            cx.on_window_closed(|cx, _window_id| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            let window_launch = launch.clone();
            let shell_probe_for_window = shell_probe.clone();
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Hull".into()),
                        appears_transparent: true,
                        traffic_light_position: Some(point(
                            px(TITLEBAR_LIGHT_POSITION),
                            px(TITLEBAR_LIGHT_POSITION),
                        )),
                    }),
                    window_min_size: Some(size(px(760.), px(480.))),
                    ..Default::default()
                },
                move |window, cx| {
                    let shell = cx.new(|cx| AppShell::new(window, cx, window_launch));
                    *shell_probe_for_window.borrow_mut() = Some(shell.downgrade());
                    shell
                },
            )
            .expect("open Hull window");
        });
}

fn show_about(_: &ShowAbout, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(420.), px(220.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("About Hull".into()),
                ..Default::default()
            }),
            window_min_size: Some(size(px(420.), px(220.))),
            ..Default::default()
        },
        |window, cx| {
            let appearance = theme::effective_appearance(window.appearance());
            cx.new(|_| AboutWindow::new(appearance))
        },
    )
    .expect("open About Hull window");
}

fn quit(_: &Quit, cx: &mut App) {
    cx.quit();
}
