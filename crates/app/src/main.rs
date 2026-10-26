mod about;
mod assets;
mod components;
mod composer_pill;
mod control_bar;
mod decisions;
mod decisions_view;
mod fixtures;
#[cfg(test)]
mod focus_test_support;
mod focus_trap;
mod hull_row;
mod keymap;
mod launch;
mod notices;
mod palette;
mod project_home;
pub mod provider_usage;
mod routines_view;
mod seat_todo_view;
mod seat_view;
mod shell;
mod shortcuts_view;
mod sidebar;
mod terminal;
mod theme;
mod transcript;
mod user_model_view;
mod voice_draft;

use about::AboutWindow;
use gpui::{
    App, AppContext, Bounds, KeyBinding, Menu, MenuItem, SystemMenuType, TitlebarOptions,
    WindowBounds, WindowOptions, actions, point, px, size,
};
use launch::{AppLaunch, usage};
use shell::AppShell;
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
            cx.set_global(keymap::KeymapState::load());
            cx.bind_keys(routines_view::editor_tab_bindings());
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
                move |window, cx| cx.new(|cx| AppShell::new(window, cx, window_launch)),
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
