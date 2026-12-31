mod about;
mod app_icon;
mod assets;
mod away;
mod command_origin;
mod components;
mod composer_pill;
mod content_region;
mod copy_feedback;
mod decisions;
mod decisions_view;
mod dialogs;
mod dictation;
mod focus_trap;
mod format;
mod hull_row;
mod hull_spinner;
mod hull_spinner_motion;
mod instructions_dialog;
mod interaction_motion;
#[cfg(target_os = "macos")]
mod keep_awake;
mod keymap;
mod launch;
mod list_nav;
#[cfg(target_os = "macos")]
mod menu_bar;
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
mod skill_install_notice;
mod startup_trace;
#[cfg(test)]
mod test_wait;
mod theme;
mod timing;
mod toast_stack;
mod transcript;
mod updater;
mod user_model_view;
mod view_model;
mod voice_controls;
mod voice_preferences;

use about::AboutWindow;
use gpui::{
    App, AppContext, AsyncApp, Bounds, KeyBinding, PromptButton, PromptLevel, Styled as _,
    TitlebarOptions, Window, WindowBounds, WindowOptions, actions, point, px, size,
};
use launch::{AppLaunch, usage};
use quit_warning::QuitWarningState;
use shell::AppShell;
#[cfg(unix)]
use std::{
    io::Read as _,
    os::fd::IntoRawFd as _,
    sync::atomic::{AtomicI32, Ordering},
};

actions!(
    hull_app,
    [
        ShowAbout,
        CheckForUpdates,
        InstallCli,
        Quit,
        HideApp,
        HideOtherApps,
        ShowAllApps,
        MinimizeWindow,
        ZoomWindow,
        ToggleFullScreen
    ]
);

/// Release tag the release workflow bakes in; a development build has none and never updates.
const RELEASE_VERSION: Option<&str> = option_env!("HULL_VERSION");
const MAIN_WINDOW_MIN_WIDTH: f32 = 760.0;
const TITLEBAR_LIGHT_POSITION: f32 = 14.0;
const DEFAULT_LOG_FILTER: &str =
    "hull_app=info,hull_runtime=info,hull_providers=info,hull_mcp=info,hull_startup=info";

// RUST_LOG filters both stderr and the timing-only macOS log.
fn init_diagnostics() {
    use tracing_subscriber::prelude::*;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(DEFAULT_LOG_FILTER));
    // A host that already installed a subscriber keeps it, so the result is ignored.
    let stderr = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE);
    tracing_subscriber::registry()
        .with(filter)
        .with(stderr)
        .with(timing::Timings)
        .try_init()
        .ok();
}

/// Write end of the pipe that asks a running app to quit; -1 until there is one.
#[cfg(unix)]
static SIGTERM_PIPE: AtomicI32 = AtomicI32::new(-1);
/// How long a SIGTERM quit may take before the process is ended anyway.
#[cfg(unix)]
const SIGTERM_QUIT_SECONDS: libc::c_uint = 10;

/// The first SIGTERM quits as ⌘Q does, so background commands stop with Hull. A second one, or
/// one before the app is running, ends the process.
#[cfg(unix)]
extern "C" fn report_sigterm(signal: libc::c_int) {
    const MESSAGE: &[u8] = b"hull: received SIGTERM\n";
    let quit = SIGTERM_PIPE.swap(-1, Ordering::Relaxed);
    // SAFETY: write and alarm are async-signal-safe and both buffers are static. errno is put
    // back because the interrupted code may not have read it yet.
    unsafe {
        let errno = *libc::__error();
        // Arm before waking the app so a save prompt can reliably cancel the deadline.
        if quit >= 0 {
            libc::alarm(SIGTERM_QUIT_SECONDS);
        }
        libc::write(libc::STDERR_FILENO, MESSAGE.as_ptr().cast(), MESSAGE.len());
        if quit >= 0 && libc::write(quit, MESSAGE.as_ptr().cast(), 1) == 1 {
            *libc::__error() = errno;
            return;
        }
    }
    end_process(signal);
}

#[cfg(unix)]
extern "C" fn end_process(_: libc::c_int) {
    // SAFETY: getpgrp, getpid, kill and _exit are async-signal-safe.
    unsafe {
        // MCP servers share a launched Hull's process group. A server stuck in a call ignores
        // the closed pipe, so end the whole group, Hull included, rather than orphan it.
        if libc::getpgrp() == libc::getpid() {
            libc::kill(0, libc::SIGKILL);
        }
        libc::_exit(128 + libc::SIGTERM);
    }
}

/// A quit that stops to ask the user waits for the answer. A second SIGTERM still ends Hull.
#[cfg(unix)]
fn cancel_sigterm_deadline() {
    // SAFETY: alarm(0) only clears this process's pending alarm.
    unsafe { libc::alarm(0) };
}

/// Start graceful shutdown on the app thread after a SIGTERM.
#[cfg(unix)]
fn quit_on_sigterm(cx: &mut App) {
    let Ok((mut reader, writer)) = std::io::pipe() else {
        tracing::warn!("SIGTERM will end Hull without stopping its work");
        return;
    };
    let (send, receive) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        if reader.read_exact(&mut [0]).is_ok() {
            send.send(()).ok(); // the app is already gone
        }
    });
    SIGTERM_PIPE.store(writer.into_raw_fd(), Ordering::Relaxed);
    cx.spawn(async move |cx| {
        if receive.await.is_ok() {
            cx.update(|cx| {
                if cx.global::<QuitWarningState>().saving_prompt_open {
                    cancel_sigterm_deadline();
                } else {
                    begin_graceful_quit(cx);
                }
            });
        }
    })
    .detach();
}

#[cfg(unix)]
fn init_startup_diagnostics() {
    // SAFETY: sigaction is initialized before installation; getpgrp/getppid only read process IDs.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = report_sigterm as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        let mut deadline = action;
        deadline.sa_sigaction = end_process as *const () as libc::sighandler_t;
        if libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) != 0
            || libc::sigaction(libc::SIGALRM, &deadline, std::ptr::null_mut()) != 0
        {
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
        if let Err(error) = quick_entry::register_sendto(&installed, launch.data_dir.as_deref()) {
            eprintln!("Hull Explorer Send to registration failed: {error}");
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
        let executable = match std::env::current_exe() {
            Ok(path) => path,
            Err(error) => {
                eprintln!("Hull executable path is unavailable: {error}");
                std::process::exit(2);
            }
        };
        let executable =
            hull_runtime::update::windows_transaction::managed_launcher_for_running_install()
                .unwrap_or(executable);
        let result = match action {
            launch::SendToAction::Register => {
                quick_entry::register_sendto(&executable, launch.data_dir.as_deref())
            }
            launch::SendToAction::Unregister => {
                quick_entry::unregister_sendto(&executable, launch.data_dir.as_deref())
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
    // Capture only the native shell inputs Hull passes to child processes.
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
    let application = gpui_kit::application();
    // Hiding the window alone still puts a second app in the Dock during a capture.
    #[cfg(all(target_os = "macos", feature = "offscreen-capture"))]
    let application = if offscreen.is_some() {
        application.with_windowing(gpui::WindowingRequest::Headless)
    } else {
        application
    };
    application
        .with_assets(assets::AppAssets)
        .run(move |cx: &mut App| {
            #[cfg(target_os = "macos")]
            timing::watch_frames();
            cx.set_app_identity("com.hull.desktop.app", "Hull");
            gpui_kit::init(cx);
            #[cfg(target_os = "macos")]
            cx.set_global(gpui_component::dialog::DialogSurfaceOverlay(
                |id, amount| {
                    gpui::IntoElement::into_any_element(
                        composer_pill::control_glass::entrance_blur(
                            id,
                            amount,
                            composer_pill::control_glass::ENTRANCE_BLUR_RADIUS,
                        ),
                    )
                },
            ));
            cx.set_global(gpui_component::dialog::DialogCrossfade);
            cx.set_global(gpui_component::menu::PopupMenuSurface(|id, color| {
                gpui::IntoElement::into_any_element(composer_pill::control_glass::underlay(
                    id,
                    theme::MENU_RADIUS,
                    color,
                    false,
                    0.,
                ))
            }));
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
            quick_entry::install_with_request(cx, launch.quick_entry.clone());
            #[cfg(target_os = "macos")]
            quick_entry::install(cx);
            cx.set_global(QuitWarningState::default());
            #[cfg(unix)]
            quit_on_sigterm(cx);
            let updater = cx.new(|_| updater::Updater::new(RELEASE_VERSION));
            cx.set_global(updater::UpdaterGlobal(updater));
            cx.set_global(voice_preferences::VoicePreferences::load(
                launch.data_dir.as_deref(),
            ));
            // A missing icon is logged; the bundled one stays.
            #[cfg(target_os = "macos")]
            app_icon::apply(cx.global::<voice_preferences::VoicePreferences>().app_icon);
            #[cfg(target_os = "macos")]
            {
                keep_awake::start(cx);
                menu_bar::start(cx);
            }
            quick_entry::sync_hotkey(cx);
            cx.set_global(appearance_overrides);
            #[cfg(feature = "offscreen-capture")]
            if let Some(capture) = &offscreen {
                cx.set_global(capture.scenario.appearance);
                cx.set_global(capture.scenario);
            }
            shell::apply_theme(cx.window_appearance(), cx);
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

fn configure_sidebar_material(window: &mut Window, cx: &mut App) {
    use theme::ActiveHullTheme as _;
    let enabled = cx.hull_theme().sidebar_material();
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
    let bounds = Bounds::centered(None, window_size, cx);
    let opening = gpui_kit::open_window(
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
            window_min_size: Some(size(px(MAIN_WINDOW_MIN_WIDTH), px(480.))),
            show,
            ..Default::default()
        },
        cx,
        move |window, cx| {
            let shell = cx.new(|cx| AppShell::new(window, cx, launch));
            install_quit_guard(window, cx);
            shell
        },
    );
    cx.spawn(async move |cx| match opening.await {
        Ok((window, shell)) => {
            // Wake the platform frame source while startup waits for the runtime.
            if let Err(error) = cx.update(|cx| {
                window.update(cx, |_, window, cx| {
                    configure_sidebar_material(window, cx);
                    #[cfg(windows)]
                    if !app_icon::apply(cx.global::<voice_preferences::VoicePreferences>().app_icon)
                    {
                        tracing::error!("saved Windows app icon artwork is missing");
                    }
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
        if cx.windows().len() == 1 && has_outstanding_work(cx) {
            show_quit_warning(window, cx);
            false
        } else if cx.windows().len() == 1 {
            begin_graceful_quit(cx);
            false
        } else {
            true
        }
    });
}

fn install_app_commands(cx: &mut App, data_dir: Option<&std::path::Path>) {
    cx.set_global(keymap::KeymapState::load(data_dir));
    cx.bind_keys(seat_view::command_footer_bindings());
    cx.bind_keys(components::horizontal_divider_bindings());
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
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOtherApps, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAllApps, cx| cx.unhide_other_apps());
    cx.on_action(|_: &MinimizeWindow, cx| active_window_do(cx, Window::minimize_window));
    cx.on_action(|_: &ZoomWindow, cx| active_window_do(cx, Window::zoom_window));
    cx.on_action(|_: &ToggleFullScreen, cx| active_window_do(cx, Window::toggle_fullscreen));
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("cmd-alt-h", HideOtherApps, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
    ]);
    menus::install(cx);
    cx.on_window_closed(|cx, _window_id| {
        if cx.windows().is_empty() {
            begin_graceful_quit(cx);
        }
    })
    .detach();
}

fn active_window_do(cx: &mut App, action: fn(&Window)) {
    if let Some(window) = cx.active_window() {
        window.update(cx, |_, window, _| action(window)).ok(); // the window may be closing
    }
}

fn show_about(_: &ShowAbout, cx: &mut App) {
    open_about(cx).detach();
}

/// Brings the open About window forward, or opens one. There is never a second.
fn open_about(cx: &mut App) -> gpui::Task<Option<gpui::Entity<AboutWindow>>> {
    // Looked up from a task: the action may come from the About window itself, which cannot be
    // reached while it is being updated.
    cx.spawn(async move |cx| {
        if let Some(about) = cx.update(focus_about) {
            return Some(about);
        }
        cx.update(open_about_window).await
    })
}

fn focus_about(cx: &mut App) -> Option<gpui::Entity<AboutWindow>> {
    cx.windows().into_iter().find_map(|window| {
        window
            .update(cx, |root, window, cx| {
                let root = root.downcast::<gpui_kit::base::Root>().ok()?;
                let about = root
                    .read(cx)
                    .view()
                    .clone()
                    .downcast::<AboutWindow>()
                    .ok()?;
                window.activate_window();
                Some(about)
            })
            .ok()
            .flatten()
    })
}

fn open_about_window(cx: &mut App) -> gpui::Task<Option<gpui::Entity<AboutWindow>>> {
    // A starting height only: the window fits its content once it is laid out.
    let bounds = Bounds::centered(None, size(px(about::ABOUT_WIDTH), px(324.)), cx);
    let opening = gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                // Not drawn over the artwork, but still the window's accessible title.
                title: Some("About Hull".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(
                    px(TITLEBAR_LIGHT_POSITION),
                    px(TITLEBAR_LIGHT_POSITION),
                )),
            }),
            is_resizable: false,
            ..Default::default()
        },
        cx,
        |window, cx| {
            install_quit_guard(window, cx);
            cx.new(|cx| AboutWindow::new(window, cx))
        },
    );
    cx.spawn(async move |_| {
        opening
            .await
            .inspect_err(|error| tracing::error!(%error, "failed to open About Hull window"))
            .ok()
            .map(|(_, about)| about)
    })
}

fn install_cli(_: &InstallCli, cx: &mut App) {
    let opening = open_about(cx);
    cx.spawn(async move |cx| {
        if let Some(about) = opening.await {
            cx.update(|cx| about.update(cx, |about, cx| about.install_cli(cx)));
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
    let state = cx.global::<QuitWarningState>().clone();
    let active_response = has_outstanding_work(cx);
    if !active_response && state.is_second_press() {
        begin_graceful_quit(cx);
        return;
    }

    // The action may be dispatched from this window while it is already being updated.
    cx.defer(move |cx| {
        let window = cx
            .active_window()
            .or_else(|| cx.windows().into_iter().next());
        if let Some(window) = window
            && let Err(error) = window.update(cx, |_, window, cx| {
                if active_response {
                    show_quit_warning(window, cx);
                } else {
                    use crate::toast_stack::ToastWindowExt as _;
                    window.push_toast(
                        toast_stack::Notice::default()
                            .id::<QuitWarningState>()
                            .message("Press ⌘Q again to quit Hull"),
                        cx,
                    );
                }
            })
        {
            tracing::warn!(%error, "could not show quit confirmation");
        }
    });
}

fn has_outstanding_work(cx: &App) -> bool {
    cx.try_global::<shell::RuntimeHostGlobal>()
        .is_some_and(|host| {
            let runtime = &host.0.data().runtime;
            runtime.has_outstanding_work() || runtime.has_running_commands()
        })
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
        // Draft saves use Runtime's Store. It must happen before shutdown takes that Store away.
        save_drafts_before_quit(cx).await;
        if let Some(host) = host
            && let Err(error) = host
                .shutdown(hull_runtime::ShutdownMode::CancelActive)
                .await
        {
            let answer = prompt_save_failure(
                cx,
                "Finished background command results couldn’t be saved.",
                &error.to_string(),
                &[
                    PromptButton::cancel("Cancel quit"),
                    PromptButton::new("Retry saving results"),
                    PromptButton::new("Quit and lose results"),
                ],
            )
            .await;
            state.cancel_shutdown();
            match answer {
                Some(1) => cx.update(begin_graceful_quit),
                Some(2) => save_drafts_and_quit(cx).await,
                _ => {}
            }
            return;
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Lets the user retry a draft save before its caller completes quitting.
async fn save_drafts_before_quit(cx: &mut AsyncApp) {
    let host = cx.update(|cx| {
        cx.try_global::<shell::RuntimeHostGlobal>()
            .map(|host| host.0.data())
    });
    while let Some(host) = host.as_ref() {
        let Err(error) = host.save_queued_composer_drafts().await else {
            break;
        };
        tracing::warn!(%error, "failed to save seat composer drafts before exit");
        let answer = prompt_save_failure(
            cx,
            "Hull couldn’t save your draft.",
            &error,
            &[
                PromptButton::new("Retry save"),
                PromptButton::new("Quit anyway"),
            ],
        )
        .await;
        if answer != Some(0) {
            break;
        }
    }
}

async fn prompt_save_failure(
    cx: &mut AsyncApp,
    message: &str,
    detail: &str,
    buttons: &[PromptButton],
) -> Option<usize> {
    let response = cx.update(|cx| {
        let window = cx
            .active_window()
            .or_else(|| cx.windows().first().copied())?;
        let response = window
            .update(cx, |_, window, cx| {
                window.prompt(PromptLevel::Warning, message, Some(detail), buttons, cx)
            })
            .ok()?;
        cx.global_mut::<QuitWarningState>().saving_prompt_open = true;
        #[cfg(unix)]
        cancel_sigterm_deadline();
        Some(response)
    });
    let Some(response) = response else {
        tracing::warn!("could not show save failure prompt before exit");
        return None;
    };
    let answer = response.await;
    cx.update(|cx| cx.global_mut::<QuitWarningState>().saving_prompt_open = false);
    answer
        .inspect_err(|error| tracing::warn!(%error, "save failure prompt closed"))
        .ok()
}

pub(crate) async fn save_drafts_and_quit(cx: &mut AsyncApp) {
    save_drafts_before_quit(cx).await;
    cx.update(|cx| cx.quit());
}

fn show_quit_warning(window: &mut Window, cx: &mut App) {
    let state = cx.global::<QuitWarningState>().clone();
    if !state.begin_prompt() {
        return;
    }

    let answers = [PromptButton::cancel("Cancel"), PromptButton::new("Quit")];
    let response = window.prompt(
        PromptLevel::Warning,
        "Quitting will interrupt active work.",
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
    fn closing_the_last_window_starts_graceful_shutdown(cx: &mut TestAppContext) {
        cx.update(crate::theme::init_test_app);
        let state = QuitWarningState::default();
        cx.update(|cx| cx.set_global(state.clone()));
        let main = open_guarded_window(cx);
        let mut main_context = VisualTestContext::from_window(main.into(), cx);
        assert!(!main_context.simulate_close());
        assert!(!state.begin_shutdown(), "shutdown has already started");
    }

    #[gpui::test]
    fn choosing_about_again_brings_the_open_window_forward(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            let updater = cx.new(|_| crate::updater::Updater::new(None));
            cx.set_global(crate::updater::UpdaterGlobal(updater));
            cx.on_action(super::show_about);
        });
        let opening = cx.update(super::open_about);
        let about = cx.foreground_executor().block_test(opening);
        let about_window = cx.windows()[0];
        // From the About window itself, then from another window in front of it.
        for other_in_front in [false, true] {
            let front = if other_in_front {
                open_guarded_window(cx).into()
            } else {
                about_window
            };
            let mut front = VisualTestContext::from_window(front, cx);
            front.update(|window, cx| {
                window.activate_window();
                window.dispatch_action(Box::new(super::ShowAbout), cx);
            });
            front.run_until_parked();
            assert_eq!(cx.windows().len(), 1 + usize::from(other_in_front));
            assert_eq!(cx.update(|cx| cx.active_window()), Some(about_window));
        }
        let opening = cx.update(super::open_about);
        assert_eq!(cx.foreground_executor().block_test(opening), about);
    }

    #[gpui::test]
    fn quit_from_a_window_shows_the_confirmation(cx: &mut TestAppContext) {
        use crate::toast_stack::ToastWindowExt as _;

        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(QuitWarningState::default());
            cx.on_action(super::quit);
        });
        let (_, window) = cx.add_window_view(|window, cx| {
            let view = cx.new(|_| TestRoot);
            gpui_kit::base::Root::new(view, window, cx)
        });
        window.update(|window, cx| window.dispatch_action(Box::new(super::Quit), cx));
        window.run_until_parked();
        window.update(|window, cx| assert!(window.has_toast::<QuitWarningState>(cx)));
    }

    // A target the filter leaves out is dropped without a word: stall and frame lines were.
    #[test]
    fn the_default_log_filter_keeps_the_apps_own_timing_lines() {
        use tracing_subscriber::prelude::*;
        let filter = tracing_subscriber::EnvFilter::new(super::DEFAULT_LOG_FILTER);
        tracing::subscriber::with_default(tracing_subscriber::registry().with(filter), || {
            assert!(tracing::enabled!(tracing::Level::INFO));
        });
    }
}
