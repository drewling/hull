#![cfg_attr(
    all(windows, not(any(test, feature = "offscreen-capture"))),
    windows_subsystem = "windows"
)]

mod about;
mod assets;
mod away;
mod components;
mod composer_pill;
mod content_region;
mod decisions;
mod decisions_view;
mod dialogs;
mod dictation;
#[cfg(test)]
mod focus_test_support;
mod focus_trap;
mod format;
mod hull_row;
mod hull_spinner;
mod hull_spinner_grid;
mod hull_spinner_motion;
mod interaction_motion;
#[cfg(target_os = "macos")]
mod keep_awake;
#[cfg(windows)]
#[path = "keep_awake/windows.rs"]
mod keep_awake;
mod keymap;
mod launch;
mod list_nav;
mod menus;
mod model_catalog;
mod model_display;
mod model_picker;
mod notices;
#[cfg(test)]
mod notification_test_support;
#[cfg(feature = "offscreen-capture")]
mod offscreen_capture;
mod palette;
mod panic_log;
mod project_home;
#[cfg(any(target_os = "macos", windows))]
mod quick_entry;
mod quit_warning;
mod routines_view;
mod runtime_data;
mod seat_symbol;
mod seat_todo_view;
mod seat_view;
mod settings_view;
mod shell;
mod sidebar;
mod startup_trace;
#[cfg(test)]
mod test_wait;
mod theme;
mod toast_stack;
mod transcript;
mod updater;
mod user_model_view;
mod view_model;
mod voice_controls;
mod voice_preferences;
#[cfg(windows)]
mod window_placement;
#[cfg(windows)]
mod windows_sendto;

use about::AboutWindow;
use gpui::{
    App, AppContext, Bounds, KeyBinding, PromptButton, PromptLevel, Styled as _, TitlebarOptions,
    Window, WindowBounds, WindowOptions, actions, point, px, size,
};
use launch::{AppLaunch, usage};
use quit_warning::QuitWarningState;
use shell::AppShell;

actions!(hull_app, [ShowAbout, CheckForUpdates, InstallCli, Quit]);

/// Release tag the release workflow bakes in; a development build has none and never updates.
const RELEASE_VERSION: Option<&str> = option_env!("HULL_VERSION");
// Allow the narrower Windows Snap columns and the shorter quarter-screen zones.
const MAIN_WINDOW_MIN_WIDTH: f32 = if cfg!(windows) { 500.0 } else { 760.0 };
const MAIN_WINDOW_MIN_HEIGHT: f32 = if cfg!(windows) { 440.0 } else { 480.0 };
const TITLEBAR_LIGHT_POSITION: f32 = 14.0;
const DEFAULT_LOG_FILTER: &str =
    "hull_runtime=info,hull_providers=info,hull_mcp=info,hull_startup=info";

// Diagnostics go to stderr; a valid RUST_LOG wins over the default filter.
fn init_diagnostics() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(DEFAULT_LOG_FILTER));
    // A host that already installed a subscriber keeps it, so the result is ignored.
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE)
        .try_init()
        .ok();
}

#[cfg(unix)]
extern "C" fn report_sigterm(_: libc::c_int) {
    const MESSAGE: &[u8] = b"hull: received SIGTERM\n";
    // SAFETY: write, getpgrp, getpid, kill and _exit are async-signal-safe and the message is
    // static.
    unsafe {
        libc::write(libc::STDERR_FILENO, MESSAGE.as_ptr().cast(), MESSAGE.len());
        // MCP servers share a launched Hull's process group. A server stuck in a call ignores
        // the closed pipe, so end the whole group, Hull included, rather than orphan it.
        if libc::getpgrp() == libc::getpid() {
            libc::kill(0, libc::SIGKILL);
        }
        libc::_exit(128 + libc::SIGTERM);
    }
}

#[cfg(unix)]
fn init_startup_diagnostics() {
    // SAFETY: sigaction is initialized before installation; getpgrp/getppid only read process IDs.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = report_sigterm as *const () as libc::sighandler_t;
        libc::sigemptyset(&mut action.sa_mask);
        if libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) != 0 {
            eprintln!("hull: could not install SIGTERM handler");
        }
        eprintln!(
            "hull: start pid={} pgid={} ppid={}",
            std::process::id(),
            libc::getpgrp(),
            libc::getppid()
        );
    }
}

fn main() {
    let launch_started_at = std::time::Instant::now();
    #[cfg(target_os = "macos")]
    // Agents keep working while Hull is hidden or covered. Without this activity App Nap
    // throttles Hull and the tool processes it runs, so MCP calls stall past their deadlines.
    // ponytail: held for the app's lifetime; scope it to active runs if idle energy matters.
    let _no_app_nap = objc2_foundation::NSProcessInfo::processInfo()
        .beginActivityWithOptions_reason(
            objc2_foundation::NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
            objc2_foundation::ns_string!("Agents run in the background"),
        );
    #[cfg(unix)]
    init_startup_diagnostics();
    let mut launch = match AppLaunch::parse(std::env::args_os().skip(1)) {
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
    #[cfg(windows)]
    if launch.install_managed {
        let installed = match hull_runtime::update::install_managed_windows_layout() {
            Ok(path) => path,
            Err(error) => {
                eprintln!("Hull installation failed: {error}");
                std::process::exit(2);
            }
        };
        if let Err(error) = windows_sendto::register(&installed, None) {
            eprintln!(
                "Hull installed, but the Explorer Send to action was not registered: {error}"
            );
        }
        let mut command = std::process::Command::new(installed);
        if let Some(data_dir) = &launch.data_dir {
            command.arg("--data-dir").arg(data_dir);
        }
        if let Err(error) = command.spawn() {
            eprintln!("Hull could not start after installation: {error}");
            std::process::exit(2);
        }
        return;
    }
    #[cfg(windows)]
    if let Some(action) = launch.sendto_action {
        let executable = std::env::current_exe().expect("Hull executable path");
        let result = match action {
            launch::SendToAction::Register => {
                windows_sendto::register(&executable, launch.data_dir.as_deref())
            }
            launch::SendToAction::Unregister => {
                windows_sendto::unregister(&executable, launch.data_dir.as_deref())
            }
        };
        if let Err(error) = result {
            eprintln!("Hull Explorer Send to action: {error}");
            std::process::exit(2);
        }
        return;
    }
    #[cfg(windows)]
    if let Some(request) = launch.quick_entry.clone() {
        let data_dir = launch
            .data_dir
            .clone()
            .map_or_else(hull_cli::default_data_dir, Ok);
        let data_dir = match data_dir {
            Ok(path) => path,
            Err(error) => {
                eprintln!("Hull data directory is unavailable: {error}");
                std::process::exit(2);
            }
        };
        let tokio = tokio::runtime::Runtime::new().expect("Quick Entry runtime");
        match tokio.block_on(hull_cli::open_quick_entry_in_app(&data_dir, request)) {
            Ok(Some(_)) => return,
            Ok(None) => {}
            Err(error) => {
                eprintln!("Hull Quick Entry could not reach the app: {error}");
                std::process::exit(2);
            }
        }
    }
    // Capture only the shell inputs Hull passes to child processes, once at startup.
    (launch.shell_path, launch.inherited_shell_environment) = hull_runtime::startup_shell_inputs();
    let panic_data_dir = launch
        .data_dir
        .clone()
        .or_else(|| launch::owner_data_dir().ok());
    panic_log::install(panic_data_dir.as_deref());
    init_diagnostics();
    #[cfg(feature = "offscreen-capture")]
    let capture_run = launch.data_dir.is_some();
    #[cfg(feature = "offscreen-capture")]
    let mut offscreen = match offscreen_capture::OffscreenCapture::from_env() {
        Ok(Some(_)) if !capture_run => {
            eprintln!("offscreen capture needs a scratch --data-dir");
            std::process::exit(2);
        }
        Ok(offscreen) => offscreen,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    #[cfg(feature = "offscreen-capture")]
    if offscreen
        .as_ref()
        .is_some_and(|capture| capture.scenario.attachment_basename.is_some())
        && !launch
            .data_dir
            .as_deref()
            .is_some_and(offscreen_capture::is_marked_scratch)
    {
        eprintln!("attachment capture requires marked scratch data");
        std::process::exit(2);
    }
    #[cfg(feature = "offscreen-capture")]
    let mut startup_trace = offscreen
        .is_none()
        .then(|| startup_trace::StartupTrace::new(launch_started_at));
    #[cfg(not(feature = "offscreen-capture"))]
    let mut startup_trace = Some(startup_trace::StartupTrace::new(launch_started_at));
    #[cfg(debug_assertions)]
    let appearance_overrides = theme::AppearanceOverrides {
        appearance: match std::env::var("HULL_APPEARANCE").as_deref() {
            Ok("dark") => Some(gpui::WindowAppearance::Dark),
            Ok("light") => Some(gpui::WindowAppearance::Light),
            _ => None,
        },
        increase_contrast: match std::env::var("HULL_INCREASE_CONTRAST").as_deref() {
            Ok("1") => Some(true),
            Ok("0") => Some(false),
            _ => None,
        },
    };
    #[cfg(not(debug_assertions))]
    let appearance_overrides = theme::AppearanceOverrides::default();
    gpui_kit::application()
        .with_assets(assets::AppAssets)
        .run(move |cx: &mut App| {
            cx.set_app_identity("com.hull.desktop.app", "Hull");
            gpui_kit::init(cx);
            #[cfg(windows)]
            cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
            #[cfg(target_os = "macos")]
            cx.set_global(gpui_component::dialog::DialogSurfaceOverlay(
                |id, amount| {
                    gpui::IntoElement::into_any_element(
                        composer_pill::control_glass::entrance_blur(id, amount),
                    )
                },
            ));
            cx.set_global(gpui_component::dialog::DialogCrossfade);
            content_region::ContentRegion::register(cx);
            toast_stack::ToastLayer::register(cx);
            #[cfg(target_os = "macos")]
            cx.set_reduce_motion(
                objc2_app_kit::NSWorkspace::sharedWorkspace()
                    .accessibilityDisplayShouldReduceMotion(),
            );
            if let Some(startup_trace) = startup_trace.take() {
                cx.set_global(startup_trace);
            }
            install_app_commands(cx, launch.data_dir.as_deref());
            #[cfg(windows)]
            quick_entry::install(cx, launch.quick_entry.clone());
            #[cfg(target_os = "macos")]
            quick_entry::install(cx, None);
            cx.set_global(QuitWarningState::default());
            let updater = cx.new(|_| updater::Updater::new(RELEASE_VERSION));
            cx.set_global(updater::UpdaterGlobal(updater));
            cx.set_global(voice_preferences::VoicePreferences::load(
                launch.data_dir.as_deref(),
            ));
            #[cfg(any(target_os = "macos", windows))]
            keep_awake::start(cx);
            #[cfg(any(target_os = "macos", windows))]
            quick_entry::sync_hotkey(cx);
            cx.set_global(appearance_overrides);
            #[cfg(feature = "offscreen-capture")]
            if let Some(capture) = &offscreen {
                cx.set_global(capture.scenario.appearance);
                cx.set_global(capture.scenario);
            }
            theme::Theme::set_active(
                theme::effective_appearance(cx.window_appearance(), cx),
                shell::current_increase_contrast(cx),
                cx,
            );
            #[cfg_attr(
                not(feature = "offscreen-capture"),
                expect(
                    unused_mut,
                    reason = "The offscreen-capture feature updates the initial window size."
                )
            )]
            let mut window_size = size(px(1280.), px(800.));
            #[cfg_attr(
                not(feature = "offscreen-capture"),
                expect(
                    unused_mut,
                    reason = "The offscreen-capture feature hides the initial window."
                )
            )]
            let mut show = true;
            #[cfg(feature = "offscreen-capture")]
            if let Some(offscreen) = &offscreen {
                window_size = offscreen.size;
                show = false;
            }
            eprintln!("hull: opening window");
            let opening = open_main_window(launch.clone(), window_size, show, cx);
            #[cfg(feature = "offscreen-capture")]
            if let Some(offscreen) = offscreen.take() {
                cx.spawn(async move |cx| {
                    if let Some((window, _shell)) = opening.await {
                        cx.update(|cx| offscreen.run(window, cx));
                    }
                })
                .detach();
                return;
            }
            opening.detach();
        });
}

fn sidebar_material_enabled(_window: &Window) -> bool {
    // Offscreen captures cannot render the native material; show the solid surface FigCraft draws.
    #[cfg(all(feature = "offscreen-capture", not(windows)))]
    {
        false
    }
    #[cfg(all(target_os = "macos", not(feature = "offscreen-capture")))]
    {
        !objc2_app_kit::NSWorkspace::sharedWorkspace()
            .accessibilityDisplayShouldReduceTransparency()
    }
    #[cfg(windows)]
    {
        matches!(
            _window.background_appearance(),
            gpui::WindowBackgroundAppearance::Blurred
        )
    }
    #[cfg(all(
        not(any(windows, target_os = "macos")),
        not(feature = "offscreen-capture")
    ))]
    {
        false
    }
}

fn configure_sidebar_material(window: &mut Window, cx: &mut App) {
    let enabled = sidebar_material_enabled(window);
    #[cfg(not(windows))]
    window.set_background_appearance(if enabled {
        gpui::WindowBackgroundAppearance::Blurred
    } else {
        gpui::WindowBackgroundAppearance::Opaque
    });
    if let Some(root) = window.root::<gpui_kit::base::Root>().flatten() {
        root.update(cx, |root, cx| {
            root.style().background = enabled.then(|| gpui::transparent_black().into());
            cx.notify();
        });
    }
}

fn open_main_window(
    launch: AppLaunch,
    window_size: gpui::Size<gpui::Pixels>,
    show: bool,
    cx: &mut App,
) -> gpui::Task<Option<(gpui::AnyWindowHandle, gpui::Entity<AppShell>)>> {
    let min_size = size(px(MAIN_WINDOW_MIN_WIDTH), px(MAIN_WINDOW_MIN_HEIGHT));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            window_size,
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("Hull".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(
                px(TITLEBAR_LIGHT_POSITION),
                px(TITLEBAR_LIGHT_POSITION),
            )),
        }),
        window_min_size: Some(min_size),
        window_background: if cfg!(windows) && show {
            gpui::WindowBackgroundAppearance::Blurred
        } else {
            gpui::WindowBackgroundAppearance::Opaque
        },
        show,
        ..Default::default()
    };
    #[cfg(windows)]
    let placement_path = show.then(|| window_placement::path(&launch)).flatten();
    #[cfg(windows)]
    let options = window_placement::restore(options, placement_path.as_deref(), min_size, cx);
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        let shell = cx.new(|cx| AppShell::new(window, cx, launch));
        install_quit_guard(window, cx);
        shell
    });
    cx.spawn(async move |cx| match opening.await {
        Ok((window, shell)) => {
            #[cfg(windows)]
            if let Some(path) = placement_path {
                cx.update(|cx| cx.set_global(window_placement::MainWindow { window, path }));
            }
            // Wake the platform frame source while startup waits for the runtime.
            if let Err(error) = cx.update(|cx| {
                window.update(cx, |_, window, cx| {
                    configure_sidebar_material(window, cx);
                    window.on_next_frame(|_, _| {});
                })
            }) {
                tracing::debug!(%error, "initial Hull window closed before its first frame");
            }
            Some((window, shell))
        }
        Err(error) => {
            tracing::error!(%error, "failed to open Hull window");
            cx.update(|cx| cx.quit());
            None
        }
    })
}

fn install_quit_guard(window: &mut Window, cx: &mut App) {
    window.on_window_should_close(cx, |window, cx| {
        if cx.windows().len() == 1 && cx.global::<QuitWarningState>().response_active() {
            show_quit_warning(window, cx);
            false
        } else if cx.windows().len() == 1 {
            begin_graceful_quit(cx);
            false
        } else {
            #[cfg(windows)]
            window_placement::save_if_main(window, cx);
            true
        }
    });
}

fn install_app_commands(cx: &mut App, data_dir: Option<&std::path::Path>) {
    cx.set_global(keymap::KeymapState::load(data_dir));
    cx.bind_keys(seat_view::command_footer_bindings());
    cx.bind_keys(seat_view::file_preview::file_divider_bindings());
    cx.bind_keys(seat_view::team_tile_bindings());
    cx.bind_keys(seat_view::terminal_bindings());
    cx.bind_keys(seat_view::file_preview::file_tree_bindings());
    cx.bind_keys(seat_view::file_preview::pdf_viewer_bindings());
    cx.bind_keys(routines_view::editor_tab_bindings());
    cx.bind_keys(components::error_row_bindings());
    cx.bind_keys(transcript::navigator_bindings());
    cx.bind_keys(transcript::code_scroll_bindings());
    cx.bind_keys(sidebar::switcher_bindings());
    cx.bind_keys(shell::overlay_bindings());
    cx.bind_keys(shell::open_folder_bindings());
    cx.bind_keys(decisions_view::tab_bindings());
    cx.bind_keys(settings_view::tab_bindings());
    cx.bind_keys([KeyBinding::new(
        "escape",
        decisions_view::CloseInboxDetail,
        Some("Inbox && detail_open == true && !Input"),
    )]);
    cx.on_action(show_about);
    cx.on_action(check_for_updates);
    cx.on_action(install_cli);
    cx.on_action(quit);
    cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
    menus::install(cx);
    cx.on_window_closed(|cx, _window_id| {
        if cx.windows().is_empty() {
            begin_graceful_quit(cx);
        }
    })
    .detach();
}

const ABOUT_WINDOW_SIZE: (f32, f32) = (440.0, 520.0);

fn show_about(_: &ShowAbout, cx: &mut App) {
    open_about(cx).detach();
}

fn open_about(cx: &mut App) -> gpui::Task<Option<gpui::WindowHandle<AboutWindow>>> {
    let about_size = size(px(ABOUT_WINDOW_SIZE.0), px(ABOUT_WINDOW_SIZE.1));
    #[cfg(all(windows, feature = "offscreen-capture"))]
    let about_size = if updater::about_reference_phase().is_some() {
        size(px(420.), px(640.))
    } else {
        about_size
    };
    let bounds = Bounds::centered(None, about_size, cx);
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("About Hull".into()),
                ..Default::default()
            }),
            window_min_size: Some(about_size),
            ..Default::default()
        },
        |window, cx| {
            install_quit_guard(window, cx);
            cx.new(AboutWindow::new)
        },
    );
    cx.spawn(async move |_| {
        opening
            .await
            .inspect_err(|error| tracing::error!(%error, "failed to open About Hull window"))
            .ok()
    })
}

fn install_cli(_: &InstallCli, cx: &mut App) {
    let opening = open_about(cx);
    cx.spawn(async move |cx| {
        if let Some(about) = opening.await {
            cx.update(|cx| about.update(cx, |about, _, cx| about.install_cli(cx)).ok());
        }
    })
    .detach();
}

fn check_for_updates(_: &CheckForUpdates, cx: &mut App) {
    show_about(&ShowAbout, cx);
    let updater = cx.global::<updater::UpdaterGlobal>().0.clone();
    updater.update(cx, |updater, cx| updater.check_now(cx));
}

fn quit(_: &Quit, cx: &mut App) {
    if !cx.global::<QuitWarningState>().response_active() {
        begin_graceful_quit(cx);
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

fn begin_graceful_quit(cx: &mut App) {
    let state = cx.global::<QuitWarningState>().clone();
    if !state.begin_shutdown() {
        return;
    }
    let host = cx
        .try_global::<shell::RuntimeHostGlobal>()
        .map(|host| host.0.clone());
    cx.spawn(async move |cx| {
        #[cfg(windows)]
        cx.update(window_placement::save_before_quit);
        if let Some(host) = host {
            host.shutdown_and_drain().await;
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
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
            cx.update(begin_graceful_quit);
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::install_quit_guard;
    use crate::quit_warning::QuitWarningState;
    use gpui::{
        AppContext, Context, Render, TestAppContext, VisualTestContext, Window, WindowOptions,
    };

    #[cfg(unix)]
    #[test]
    fn startup_sigterm_handler_reports_and_exits() {
        const CHILD: &str = "HULL_STARTUP_SIGTERM_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            super::init_startup_diagnostics();
            // SAFETY: this sends SIGTERM only to the exact subprocess started by this test.
            unsafe { libc::raise(libc::SIGTERM) };
            std::process::exit(1);
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::startup_sigterm_handler_reports_and_exits",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(143));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("hull: start pid="));
        assert!(stderr.contains("hull: received SIGTERM"));
    }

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
        let opening = cx.update(|cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                install_quit_guard(window, cx);
                cx.new(|_| TestRoot)
            })
        });
        cx.foreground_executor()
            .block_test(opening)
            .expect("test window should open")
    }

    #[gpui::test]
    fn active_chat_response_guards_the_last_window_close(cx: &mut TestAppContext) {
        cx.update(crate::theme::init_test_app);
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
}
