mod about;
mod assets;
mod away_footer;
#[cfg(any(test, feature = "offscreen-capture"))]
pub(crate) mod capture_fixtures;
mod components;
mod composer_pill;
mod decisions;
mod decisions_view;
mod fixtures;
#[cfg(test)]
mod focus_test_support;
mod focus_trap;
mod format;
mod hull_conversation;
mod hull_row;
mod hull_spinner;
mod keymap;
mod launch;
mod list_nav;
mod notices;
#[cfg(feature = "offscreen-capture")]
mod offscreen_capture;
mod palette;
mod panic_log;
mod project_home;
mod quit_warning;
mod routines_view;
mod seat_todo_view;
mod seat_view;
mod shell;
mod shortcuts_view;
mod sidebar;
mod theme;
mod transcript;
mod user_model_view;
mod voice_capture;
mod voice_controls;
mod voice_preferences;

use about::AboutWindow;
use gpui::{
    App, AppContext, Bounds, KeyBinding, Menu, MenuItem, PromptButton, PromptLevel, SystemMenuType,
    TitlebarOptions, Window, WindowBounds, WindowOptions, actions, point, px, size,
};
use launch::{AppLaunch, usage};
use quit_warning::QuitWarningState;
use shell::AppShell;
use theme::TITLEBAR_LIGHT_POSITION;

actions!(hull_app, [ShowAbout, Quit]);

const DEFAULT_LOG_FILTER: &str = "hull_runtime=info,hull_providers=info,hull_mcp=info,hull_app::shell::runtime_data::bootstrap::work_start_error=info";

// Loads dev credentials from the repository's `.env`; inherited values win. A missing or
// malformed `.env` is skipped because the app then runs on its saved sign-in.
// ponytail: the release build still looks for the repository next to the executable (audit P1-08).
unsafe fn load_dev_dotenv() {
    const ALLOWED: [&str; 3] = ["OPENROUTER_API_KEY", "EXA_API_KEY", "TAVILY_API_KEY"];
    let is_repository = |path: &std::path::Path| {
        path.join("Cargo.toml").is_file() && path.join("crates/runtime/Cargo.toml").is_file()
    };
    let from_executable = std::env::current_exe()
        .ok()
        .and_then(|path| path.canonicalize().ok())
        .and_then(|path| {
            path.ancestors()
                .find(|dir| is_repository(dir))
                .map(ToOwned::to_owned)
        });
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let Some(root) = from_executable.or_else(|| {
        manifest
            .ancestors()
            .find(|dir| is_repository(dir))
            .map(ToOwned::to_owned)
    }) else {
        return;
    };
    let Ok(file) = std::fs::File::open(root.join(".env")) else {
        return;
    };
    for (key, value) in dotenvy::from_read_iter(file).map_while(Result::ok) {
        if ALLOWED.contains(&key.as_str()) && std::env::var_os(&key).is_none() {
            // SAFETY: the caller guarantees no other thread touches the environment yet.
            unsafe { std::env::set_var(key, value) };
        }
    }
}

// Diagnostics go to stderr; a valid RUST_LOG wins over the default filter.
fn init_diagnostics() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(DEFAULT_LOG_FILTER));
    // A host that already installed a subscriber keeps it, so the result is ignored.
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE)
        .try_init();
}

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
    let skip_capture_dotenv = launch.data_dir.is_some()
        && std::env::var_os("HULL_CAPTURE_SKIP_DOTENV").is_some_and(|value| value == "1");
    if !skip_capture_dotenv {
        // SAFETY: runs first in main, before any thread can read the environment.
        unsafe { load_dev_dotenv() };
    }
    let panic_data_dir = launch
        .data_dir
        .clone()
        .or_else(|| launch::owner_data_dir().ok());
    panic_log::install(panic_data_dir.as_deref());
    init_diagnostics();
    // Fixture runs and scratch --data-dir runs (validated never to overlap owner data) are
    // capture runs, so HULL_APPEARANCE can grade dark mode on the release binary.
    #[cfg(any(test, feature = "offscreen-capture"))]
    let capture_run = launch.fixture.is_some() || launch.data_dir.is_some();
    #[cfg(not(any(test, feature = "offscreen-capture")))]
    let capture_run = launch.data_dir.is_some();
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
            cx.set_app_identity("com.hull.desktop.app", "Hull");
            gpui_kit::init(cx);
            install_app_commands(cx);
            cx.set_global(QuitWarningState::default());
            cx.set_global(voice_preferences::VoicePreferences::default());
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
            let window = match cx.open_window(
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
                    show,
                    ..Default::default()
                },
                move |window, cx| {
                    let shell = cx.new(|cx| AppShell::new(window, cx, window_launch));
                    install_quit_guard(window, cx);
                    shell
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

fn install_quit_guard(window: &mut Window, cx: &mut App) {
    window.on_window_should_close(cx, |window, cx| {
        if cx.windows().len() == 1 && cx.global::<QuitWarningState>().response_active() {
            show_quit_warning(window, cx);
            false
        } else {
            true
        }
    });
}

fn install_app_commands(cx: &mut App) {
    cx.set_global(keymap::KeymapState::load());
    cx.bind_keys(routines_view::editor_tab_bindings());
    cx.bind_keys([
        KeyBinding::new("tab", gpui::NoAction, Some("Inbox > Input")),
        KeyBinding::new("shift-tab", gpui::NoAction, Some("Inbox > Input")),
    ]);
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
    let bounds = Bounds::centered(None, size(px(420.), px(360.)), cx);
    if let Err(error) = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("About Hull".into()),
                ..Default::default()
            }),
            window_min_size: Some(size(px(420.), px(360.))),
            ..Default::default()
        },
        |window, cx| {
            install_quit_guard(window, cx);
            let appearance = theme::effective_appearance(window.appearance());
            cx.new(|_| AboutWindow::new(appearance))
        },
    ) {
        tracing::error!(%error, "failed to open About Hull window");
    }
}

fn quit(_: &Quit, cx: &mut App) {
    if !cx.global::<QuitWarningState>().response_active() {
        cx.quit();
        return;
    }

    let window = cx
        .active_window()
        .or_else(|| cx.windows().into_iter().next());
    if let Some(window) = window
        && let Err(error) = window.update(cx, |_, window, cx| show_quit_warning(window, cx))
    {
        tracing::warn!(%error, "could not show quit confirmation");
    }
}

fn show_quit_warning(window: &mut Window, cx: &mut App) {
    let state = cx.global::<QuitWarningState>().clone();
    if !state.begin_prompt() {
        return;
    }

    let answers = [PromptButton::cancel("Cancel"), PromptButton::new("Quit")];
    let response = window.prompt(
        PromptLevel::Warning,
        "Quitting will interrupt the active Hull chat response.",
        None,
        &answers,
        cx,
    );
    cx.spawn(async move |cx| {
        let answer = response.await;
        state.end_prompt();
        if answer == Ok(1) {
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{ShowAbout, install_quit_guard, show_about};
    use crate::quit_warning::QuitWarningState;
    use gpui::{
        AppContext, Context, Render, TestAppContext, VisualTestContext, Window, WindowOptions,
    };

    struct TestRoot;

    impl Render for TestRoot {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::div()
        }
    }

    fn open_guarded_window(cx: &mut TestAppContext) -> gpui::WindowHandle<TestRoot> {
        cx.update(|cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                install_quit_guard(window, cx);
                cx.new(|_| TestRoot)
            })
            .expect("test window should open")
        })
    }

    #[gpui::test]
    fn active_chat_response_does_not_guard_an_auxiliary_window_close(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let state = QuitWarningState::default();
        cx.update(|cx| cx.set_global(state.clone()));
        let main = open_guarded_window(cx);
        let about = cx.update(|cx| {
            show_about(&ShowAbout, cx);
            cx.windows()
                .into_iter()
                .last()
                .expect("About should open a window")
        });
        state.set_response_active(true);

        let mut about_context = VisualTestContext::from_window(about, cx);
        assert!(about_context.simulate_close());
        assert!(state.response_active());
        assert!(
            state.begin_prompt(),
            "an auxiliary close must not reserve the app-quit prompt"
        );
        state.end_prompt();
        let mut main_context = VisualTestContext::from_window(main.into(), cx);
        assert!(main_context.simulate_close());
    }

    #[gpui::test]
    fn active_chat_response_guards_the_last_window_close(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let state = QuitWarningState::default();
        cx.update(|cx| cx.set_global(state.clone()));
        let main = open_guarded_window(cx);
        state.set_response_active(true);

        let mut main_context = VisualTestContext::from_window(main.into(), cx);
        assert!(!main_context.simulate_close());
        assert!(state.response_active());
        assert!(
            !state.begin_prompt(),
            "the last-window close should reserve the warning prompt"
        );
        state.end_prompt();
        assert!(state.begin_prompt(), "a later quit attempt may warn again");
    }

    #[gpui::test]
    fn idle_last_window_close_proceeds_without_a_warning(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let state = QuitWarningState::default();
        cx.update(|cx| cx.set_global(state.clone()));
        let main = open_guarded_window(cx);

        let mut main_context = VisualTestContext::from_window(main.into(), cx);
        assert!(main_context.simulate_close());
        assert!(!state.response_active());
    }
}
