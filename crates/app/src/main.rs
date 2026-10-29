mod about;
mod assets;
mod components;
mod composer_pill;
mod decisions;
mod decisions_view;
mod fixtures;
#[cfg(test)]
mod focus_test_support;
mod focus_trap;
mod format;
mod hull_row;
mod keymap;
mod launch;
mod list_nav;
mod loader_demo;
mod loader_motion;
mod loader_one;
mod loader_two;
mod notices;
#[cfg(feature = "offscreen-capture")]
mod offscreen_capture;
mod palette;
mod project_home;
pub mod provider_usage;
mod routines_view;
mod seat_todo_view;
mod seat_view;
mod shell;
mod shortcuts_view;
mod sidebar;
mod theme;
mod transcript;
mod user_model_view;

use about::AboutWindow;
use gpui::{
    App, AppContext, Bounds, Context, Entity, IntoElement, KeyBinding, Menu, MenuItem,
    ParentElement, Render, Styled, SystemMenuType, TitlebarOptions, Window, WindowBounds,
    WindowOptions, actions, div, point, px, size,
};
use launch::{AppLaunch, LaunchMode, usage};
use shell::AppShell;
use theme::TITLEBAR_LIGHT_POSITION;

actions!(hull_app, [ShowAbout, Quit]);

enum AppRoot {
    App(Entity<AppShell>),
    LoaderDemo(Entity<loader_demo::LoaderDemo>),
}

impl Render for AppRoot {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        match self {
            Self::App(shell) => div().size_full().child(shell.clone()),
            Self::LoaderDemo(demo) => div().size_full().child(demo.clone()),
        }
    }
}

fn main() {
    hull_runtime::diagnostics::init();
    let (launch, mode) = match AppLaunch::parse_with_mode(std::env::args_os().skip(1)) {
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
    let capture_run = launch.fixture.is_some() || launch.data_dir.is_some();
    theme::set_capture_mode(capture_run);
    #[cfg(feature = "offscreen-capture")]
    let mut offscreen = match offscreen_capture::OffscreenCapture::from_env() {
        Ok(Some(_)) if !capture_run => {
            eprintln!("offscreen capture needs --capture-fixture or a scratch --data-dir");
            std::process::exit(2);
        }
        Ok(offscreen) => offscreen,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    gpui_kit::application()
        .with_assets(assets::AppAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            install_app_commands(cx);

            #[cfg_attr(not(feature = "offscreen-capture"), allow(unused_mut))]
            let mut window_size = size(px(1280.), px(800.));
            #[cfg_attr(not(feature = "offscreen-capture"), allow(unused_mut))]
            let mut show = true;
            #[cfg(feature = "offscreen-capture")]
            if let Some(offscreen) = &offscreen {
                window_size = offscreen.size;
                show = false;
            }
            let bounds = Bounds::centered(None, window_size, cx);
            let window_launch = launch.clone();
            let window_mode = mode;
            let window = match cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some(
                            match window_mode {
                                LaunchMode::App => "Hull",
                                LaunchMode::Loader2Demo => "Hull · Loader studies",
                            }
                            .into(),
                        ),
                        appears_transparent: true,
                        traffic_light_position: Some(point(
                            px(TITLEBAR_LIGHT_POSITION),
                            px(TITLEBAR_LIGHT_POSITION),
                        )),
                    }),
                    window_min_size: Some(size(px(760.), px(480.))),
                    show,
                    ..Default::default()
                },
                move |window, cx| {
                    cx.new(|cx| match window_mode {
                        LaunchMode::App => {
                            AppRoot::App(cx.new(|cx| AppShell::new(window, cx, window_launch)))
                        }
                        LaunchMode::Loader2Demo => {
                            AppRoot::LoaderDemo(cx.new(|_| loader_demo::LoaderDemo::new()))
                        }
                    })
                },
            ) {
                Ok(window) => window,
                Err(error) => {
                    tracing::error!(%error, "failed to open Hull window");
                    cx.quit();
                    return;
                }
            };
            #[cfg(feature = "offscreen-capture")]
            if let Some(offscreen) = offscreen.take() {
                offscreen.run(window.into(), cx);
            }
            let _ = window;
        });
}

fn install_app_commands(cx: &mut App) {
    cx.set_global(keymap::KeymapState::load());
    cx.bind_keys(routines_view::editor_tab_bindings());
    cx.bind_keys(transcript::undo_confirmation_tab_bindings());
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
}

fn show_about(_: &ShowAbout, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(420.), px(220.)), cx);
    if let Err(error) = cx.open_window(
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
    ) {
        tracing::error!(%error, "failed to open About Hull window");
    }
}

fn quit(_: &Quit, cx: &mut App) {
    cx.quit();
}
