//! Offscreen capture: plays a `scripts/ui-capture` scenario inside the app against a window that
//! is never shown, and writes each `shot` as a PNG read back from the renderer. Captures then
//! cannot be blocked by window placement, Spaces, focus or a locked screen.
//!
//! Built only with `--features offscreen-capture` and only honoured on capture runs
//! (a scratch `--data-dir`). Configured by environment:
//! `HULL_OFFSCREEN_SCENARIO` (scenario file), `HULL_OFFSCREEN_OUT` (output directory) and
//! `HULL_OFFSCREEN_SIZE` (`WxH` in points, default 1280x800).

use std::{io::Write as _, path::PathBuf, time::Duration};

pub(crate) mod away;
pub(crate) mod voice;

pub(crate) fn is_marked_scratch(root: &std::path::Path) -> bool {
    let (Ok(scratch), Ok(data)) = (
        std::fs::canonicalize(std::env::temp_dir()),
        std::fs::canonicalize(root),
    ) else {
        return false;
    };
    let marked = std::fs::symlink_metadata(data.join(".hull-capture-scratch"))
        .is_ok_and(|metadata| metadata.is_file());
    let named = data
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("hull-shot."));
    data != scratch && data.starts_with(scratch) && marked && named
}

pub(crate) fn failed_image_runtime(
    tokio: &tokio::runtime::Runtime,
    root: &std::path::Path,
) -> Result<hull_runtime::OpenHostRuntime, crate::runtime_data::HostStartupError> {
    use hull_runtime::{
        ConfiguredRouteSummary, HostProviderRouteSettings, ProviderId, ProviderRegistration, Route,
        RouteId, Runtime, testing::ScriptedProvider,
    };
    if !is_marked_scratch(root) {
        return Err(crate::runtime_data::HostStartupIssue::DataDirectoryUnavailable.into());
    }
    let route = RouteId::from("capture-image-route");
    let provider = ProviderId::from("capture-image-provider");
    let adapter = ScriptedProvider::new(vec![vec![Err(
        hull_runtime::ProviderError::UnsupportedCapability,
    )]])
    .with_input_tokens(1024);
    let runtime = tokio
        .block_on(Runtime::open_with_providers(
            root,
            vec![Route::new(
                route.clone(),
                provider.clone(),
                "https://example.invalid/v1",
                "scripted-model",
                None,
            )],
            vec![ProviderRegistration {
                id: provider.clone(),
                name: "Capture".into(),
                adapter: std::sync::Arc::new(adapter),
            }],
        ))
        .map_err(|_| crate::runtime_data::HostStartupIssue::Runtime)?;
    let settings = HostProviderRouteSettings {
        default_route: Some(route.clone()),
        configured_routes: vec![route.clone()],
        route_summaries: vec![ConfiguredRouteSummary {
            id: route,
            provider_id: provider.as_str().to_owned(),
            credential_route: None,
            model: "scripted-model".into(),
            enabled: true,
            provider_name: "OpenAI-compatible",
            oauth_provider: None,
            allows_keyless: true,
            has_credential_metadata: false,
            supports_effort: false,
        }],
        ..Default::default()
    };
    runtime
        .set_initial_host_provider_route_settings(settings.clone())
        .map_err(|_| crate::runtime_data::HostStartupIssue::Runtime)?;
    tokio
        .block_on(runtime.pin_project_roots())
        .map_err(|_| crate::runtime_data::HostStartupIssue::ProjectRoot)?;
    Ok(hull_runtime::OpenHostRuntime {
        runtime,
        route_settings: settings,
        data_reset: None,
    })
}

use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, BorrowAppContext as _, KeyUpEvent, Keystroke,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput,
    ScrollDelta, ScrollEvent, Size, Window, point, px, size,
};

/// Time for the first frame and Runtime load before the first step, as `capture.sh` waits.
const SETTLE: Duration = Duration::from_millis(1500);
/// Pause after each input step, matching `keys`.
const STEP: Duration = Duration::from_millis(120);
/// Pause before a shot so animations and async loads finish, matching `capture.sh`.
const BEFORE_SHOT: Duration = Duration::from_millis(400);
const FRAME_INTERVAL: Duration = Duration::from_millis(16);

#[cfg(windows)]
fn apply_windows_capture_dpi(window: &gpui::Window, dpi: u16) -> Result<(), String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::{
        Foundation::{HWND, RECT},
        UI::WindowsAndMessaging::{GetWindowRect, SendMessageW, WM_DPICHANGED},
    };

    let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return Err("Windows DPI capture expected a Win32 window".into());
    };
    let hwnd = handle.hwnd.get() as HWND;
    let mut rect = RECT::default();
    // This is the capture's own hidden HWND. Deliver synchronously so the suggested RECT
    // remains valid throughout the native handler. The fixture then sets its logical size.
    unsafe {
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let axes = usize::from(dpi);
        SendMessageW(
            hwnd,
            WM_DPICHANGED,
            axes | (axes << 16),
            &rect as *const RECT as isize,
        );
    }
    Ok(())
}

pub struct OffscreenCapture {
    steps: Vec<Step>,
    out: PathBuf,
    pub size: Size<Pixels>,
    pub scenario: CaptureScenario,
    #[cfg(windows)]
    windows_dpi: Option<u16>,
}

#[derive(Clone, Copy)]
pub(crate) enum ProjectHomeState {
    Loading,
    Error,
    MissingWithoutSavedPath,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct CaptureScenario {
    pub project_home: Option<ProjectHomeState>,
    pub project_open_busy: bool,
    pub project_picker_error: bool,
    pub failed_image: bool,
    pub failed_image_edit_seeded: bool,
    pub attachment_read_error: bool,
    pub attachment_basename: Option<&'static str>,
    pub away: Option<away::Scenario>,
    pub voice: Option<crate::voice_controls::VoiceControlState>,
    pub voice_elapsed_seconds: u64,
    pub voice_recording_draft: bool,
    pub voice_permission_denied: bool,
    pub appearance: crate::theme::AppearanceOverrides,
}

impl gpui::Global for CaptureScenario {}

#[cfg(test)]
#[test]
fn failed_image_capture_rejects_unmarked_data_before_opening_store() {
    let root = tempfile::Builder::new()
        .prefix("hull-shot.")
        .tempdir()
        .unwrap();
    let tokio = tokio::runtime::Runtime::new().unwrap();
    assert!(failed_image_runtime(&tokio, root.path()).is_err());
    assert!(!root.path().join("hull.sqlite").exists());
}

enum Step {
    Key(Keystroke),
    Text(String),
    Pointer {
        x: f32,
        y: f32,
        down: bool,
        up: bool,
    },
    Scroll {
        dx: f32,
        dy: f32,
    },
    Sleep(Duration),
    LogFocus,
    FailEffortSave,
    ClickControl(String),
    WaitForControl {
        label: String,
        focused: Option<bool>,
        value: Option<String>,
    },
    Shot(String),
}

impl OffscreenCapture {
    /// Reads the capture configuration, or `None` when `HULL_OFFSCREEN_SCENARIO` is unset.
    pub fn from_env() -> Result<Option<Self>, String> {
        let Some(scenario) = std::env::var_os("HULL_OFFSCREEN_SCENARIO") else {
            return Ok(None);
        };
        let out = std::env::var_os("HULL_OFFSCREEN_OUT")
            .map(PathBuf::from)
            .ok_or("HULL_OFFSCREEN_OUT is required with HULL_OFFSCREEN_SCENARIO")?;
        let size = parse_size(
            std::env::var("HULL_OFFSCREEN_SIZE")
                .as_deref()
                .unwrap_or("1280x800"),
        )?;
        #[cfg(windows)]
        let windows_dpi = match std::env::var("HULL_OFFSCREEN_WINDOWS_DPI") {
            Err(std::env::VarError::NotPresent) => None,
            value => Some(
                value
                    .ok()
                    .and_then(|value| value.parse::<u16>().ok())
                    .filter(|dpi| (96..=288).contains(dpi))
                    .ok_or("HULL_OFFSCREEN_WINDOWS_DPI must be between 96 and 288")?,
            ),
        };
        let text = std::fs::read_to_string(&scenario).map_err(|error| {
            format!(
                "cannot read scenario {}: {error}",
                PathBuf::from(&scenario).display()
            )
        })?;
        let steps = parse_scenario(&text)?;
        std::fs::create_dir_all(&out)
            .map_err(|error| format!("cannot create {}: {error}", out.display()))?;
        let project_home = match std::env::var("HULL_CAPTURE_PROJECT_HOME_STATE").as_deref() {
            Ok("loading") => Some(ProjectHomeState::Loading),
            Ok("error") => Some(ProjectHomeState::Error),
            Ok("missing-without-saved-path") => Some(ProjectHomeState::MissingWithoutSavedPath),
            _ => None,
        };
        let voice_capture = std::env::var("HULL_VOICE_CAPTURE");
        let attachment_capture = std::env::var("HULL_CAPTURE_ATTACHMENT_READ_ERROR");
        let scenario = CaptureScenario {
            project_home,
            project_open_busy: std::env::var("HULL_CAPTURE_PROJECT_OPEN_BUSY_NOTICE")
                .is_ok_and(|value| value == "1"),
            project_picker_error: std::env::var("HULL_CAPTURE_PROJECT_PICKER_ERROR")
                .is_ok_and(|value| value == "1"),
            failed_image: std::env::var("HULL_CAPTURE_FAILED_IMAGE")
                .is_ok_and(|value| value == "1"),
            failed_image_edit_seeded: std::env::var("HULL_CAPTURE_FAILED_IMAGE_EDIT_SEEDED")
                .is_ok_and(|value| value == "1"),
            attachment_read_error: matches!(attachment_capture.as_deref(), Ok("1")),
            attachment_basename: match attachment_capture.as_deref() {
                Ok("1") => Some("notes.md"),
                Ok("long-name") => Some("architecture-review-and-release-notes.md"),
                _ => None,
            },
            away: match std::env::var("HULL_AWAY_CAPTURE").as_deref() {
                Ok("loading") => Some(away::Scenario::Loading),
                Ok("failed") => Some(away::Scenario::Failed),
                Ok("partial") => Some(away::Scenario::Partial),
                _ => None,
            },
            voice: match voice_capture.as_deref() {
                Ok("ready" | "permission-denied") => {
                    Some(crate::voice_controls::VoiceControlState::Ready)
                }
                Ok("starting") => Some(crate::voice_controls::VoiceControlState::Starting),
                Ok("recording" | "recording-draft") => {
                    Some(crate::voice_controls::VoiceControlState::Recording)
                }
                Ok("transcribing") => Some(crate::voice_controls::VoiceControlState::Transcribing),
                _ => None,
            },
            voice_recording_draft: matches!(
                voice_capture.as_deref(),
                Ok("recording-draft" | "permission-denied")
            ),
            voice_permission_denied: voice_capture.as_deref() == Ok("permission-denied"),
            voice_elapsed_seconds: std::env::var("HULL_VOICE_CAPTURE_ELAPSED_SECONDS")
                .ok()
                .and_then(|value| value.parse().ok())
                .filter(|seconds: &u64| *seconds <= 3_600)
                .unwrap_or(7),
            appearance: crate::theme::AppearanceOverrides {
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
            },
        };
        Ok(Some(Self {
            steps,
            out,
            size,
            scenario,
            #[cfg(windows)]
            windows_dpi,
        }))
    }

    /// Plays the scenario on `window`, then quits. Exits 1 on the first failed step.
    pub fn run(self, window: AnyWindowHandle, cx: &mut App) {
        cx.spawn(async move |cx: &mut AsyncApp| {
            if let Err(error) = self.play(window, cx).await {
                eprintln!("offscreen capture: {error}");
                std::process::exit(1);
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    }

    async fn play(&self, window: AnyWindowHandle, cx: &mut AsyncApp) -> Result<(), String> {
        // Windows substitutes a display-sized default when the requested launch bounds do not fit
        // the work area. A hidden fixture can use the intended logical client size after creation.
        #[cfg(windows)]
        {
            if let Some(dpi) = self.windows_dpi {
                cx.update_window(window, |_, window, _| {
                    apply_windows_capture_dpi(window, dpi)
                })
                .map_err(|error| error.to_string())??;
            }
            cx.update_window(window, |_, window, _| window.resize(self.size))
                .map_err(|error| error.to_string())?;
        }
        cx.background_executor().timer(SETTLE).await;
        #[cfg(windows)]
        if let Some(dpi) = self.windows_dpi {
            let scale = cx
                .update_window(window, |_, window, _| window.scale_factor())
                .map_err(|error| error.to_string())?;
            if scale != f32::from(dpi) / 96.0 {
                return Err(format!(
                    "requested Windows DPI {dpi}, renderer reported scale {scale}"
                ));
            }
        }
        // The hidden window starts from the owner's real cursor position, which would leave a
        // hover state wherever it happens to sit. Park the pointer outside the window instead.
        cx.update_window(window, |_, window, cx| {
            #[cfg(windows)]
            eprintln!(
                "offscreen capture: requested {:?}, viewport {:?}, scale {}",
                self.size,
                window.viewport_size(),
                window.scale_factor(),
            );
            next_frame(window, cx);
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: point(px(-1.), px(-1.)),
                    ..Default::default()
                }),
                cx,
            );
        })
        .map_err(|error| error.to_string())?;
        for step in &self.steps {
            match step {
                Step::Sleep(duration) => advance_frames_for(window, cx, *duration).await?,
                Step::FailEffortSave => {
                    let root = std::env::var_os("HULL_CAPTURE_DATA_DIR")
                        .and_then(|path| std::fs::canonicalize(path).ok())
                        .filter(|root| is_marked_scratch(root))
                        .ok_or("effort failure requires marked capture scratch data")?;
                    let route_file = root.join("provider-routes.json");
                    let metadata = std::fs::symlink_metadata(&route_file)
                        .map_err(|error| format!("cannot inspect scratch routes: {error}"))?;
                    if !metadata.is_file() {
                        return Err("scratch routes must be a regular file".into());
                    }
                    let replacement =
                        root.join(format!(".capture-routes-{}", uuid::Uuid::now_v7()));
                    let mut file = std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&replacement)
                        .map_err(|error| format!("cannot create scratch routes: {error}"))?;
                    file.write_all(b"{")
                        .map_err(|error| format!("cannot write scratch routes: {error}"))?;
                    std::fs::rename(&replacement, route_file)
                        .map_err(|error| format!("cannot replace scratch routes: {error}"))?;
                }
                Step::LogFocus => {
                    cx.update_window(window, |_, window, cx| {
                        next_frame(window, cx);
                        let focused: Vec<_> = gpui_kit::base::test_support::snapshots(window)
                            .into_iter()
                            .filter(|item| item.focused() == Some(true))
                            .take(32)
                            .map(|item| {
                                (
                                    item.role(),
                                    item.label()
                                        .map(|label| label.chars().take(256).collect::<String>()),
                                    item.visible(),
                                    item.bounds(),
                                )
                            })
                            .collect();
                        eprintln!(
                            "offscreen focus: handle={:?} tracked={focused:?}",
                            window.focused(cx)
                        );
                    })
                    .map_err(|error| error.to_string())?;
                }
                Step::WaitForControl {
                    label,
                    focused,
                    value,
                } => {
                    wait_for_control(window, cx, label, *focused, value.as_deref()).await?;
                }
                Step::ClickControl(label) => {
                    wait_for_control(window, cx, label, Some(false), None).await?;
                    cx.update_window(window, |_, window, cx| {
                        next_frame(window, cx);
                        let snapshots = gpui_kit::base::test_support::snapshots(window);
                        let mut matches = snapshots.iter().filter(|item| {
                            item.role() == Some(gpui::Role::Button)
                                && item.visible()
                                && item.label() == Some(label)
                                && item.disabled() != Some(true)
                        });
                        let Some(item) = matches.next() else {
                            return Err(format!("button {label:?} disappeared"));
                        };
                        if matches.next().is_some() {
                            return Err(format!("button {label:?} is ambiguous"));
                        }
                        let position = item.bounds().center();
                        dispatch(
                            &Step::Pointer {
                                x: position.x.into(),
                                y: position.y.into(),
                                down: true,
                                up: true,
                            },
                            window,
                            cx,
                        );
                        Ok(())
                    })
                    .map_err(|error| error.to_string())??;
                    advance_frames_for(window, cx, STEP).await?;
                }
                Step::Shot(name) => {
                    advance_frames_for(window, cx, BEFORE_SHOT).await?;
                    let path = self.out.join(format!("{name}.png"));
                    let image = cx
                        .update_window(window, |_, window, cx| {
                            window.refresh();
                            next_frame(window, cx);
                            window.render_to_image()
                        })
                        .map_err(|error| error.to_string())?
                        .map_err(|error| format!("render {name}: {error}"))?;
                    image
                        .save(&path)
                        .map_err(|error| format!("save {}: {error}", path.display()))?;
                    if writeln!(std::io::stdout().lock(), "{}", path.display()).is_err() {
                        tracing::warn!("Could not report capture path");
                    }
                }
                input => {
                    cx.update_window(window, |_, window, cx| {
                        // Dispatch runs against the last rendered frame, so bring it up to date.
                        next_frame(window, cx);
                        dispatch(input, window, cx);
                    })
                    .map_err(|error| error.to_string())?;
                    advance_frames_for(window, cx, STEP).await?;
                }
            }
        }
        Ok(())
    }
}

async fn advance_frames_for(
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
    duration: Duration,
) -> Result<(), String> {
    let start = std::time::Instant::now();
    loop {
        cx.update_window(window, |_, window, cx| next_frame(window, cx))
            .map_err(|error| error.to_string())?;
        let Some(remaining) = duration.checked_sub(start.elapsed()) else {
            return Ok(());
        };
        cx.background_executor()
            .timer(remaining.min(FRAME_INTERVAL))
            .await;
    }
}

async fn wait_for_control(
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
    label: &str,
    focused: Option<bool>,
    value: Option<&str>,
) -> Result<(), String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let found = cx
            .update_window(window, |_, window, cx| {
                next_frame(window, cx);
                let snapshots = gpui_kit::base::test_support::snapshots(window);
                snapshots.iter().any(|item| {
                    (focused.is_none() || item.role() == Some(gpui::Role::Button))
                        && item.visible()
                        && item.label() == Some(label)
                        && (focused.is_none() || item.disabled() != Some(true))
                        && value.is_none_or(|value| item.value() == Some(value))
                        && (focused != Some(true)
                            || item.focused() == Some(true)
                            || snapshots.iter().any(|wrapper| {
                                // Composer buttons can delegate Tab focus to an observed wrapper.
                                let scope = wrapper.path();
                                wrapper.visible()
                                    && matches!(scope.last(), Some(gpui::ElementId::FocusHandle(_)))
                                    && item.path().len() > scope.len()
                                    && item.path().starts_with(scope)
                                    && wrapper.focused() == Some(true)
                            }))
                })
            })
            .map_err(|error| error.to_string())?;
        if found {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            if let Some(value) = value {
                return Err(format!(
                    "timed out waiting for input {label:?} with value {value:?}"
                ));
            }
            let condition = if focused == Some(true) {
                "focused button"
            } else if focused.is_some() {
                "rendered button"
            } else {
                "visible item"
            };
            return Err(format!("timed out waiting for {condition} {label:?}"));
        }
        advance_frames_for(window, cx, STEP).await?;
    }
}

/// Stands in for the platform frame loop, which never runs for a hidden window: first the
/// `on_next_frame` callbacks, then a draw.
fn next_frame(window: &mut Window, cx: &mut App) {
    window.simulate_next_frame(cx);
    window.draw(cx).clear(cx);
}

fn dispatch(step: &Step, window: &mut Window, cx: &mut App) {
    match step {
        Step::Key(keystroke) => {
            window.dispatch_keystroke(keystroke.clone(), cx);
            // A real key press ends with a release, and gpui fires a focused element's
            // keyboard click (Enter or Space on a button) on that release.
            window.dispatch_event(
                PlatformInput::KeyUp(KeyUpEvent {
                    keystroke: keystroke.clone(),
                }),
                cx,
            );
        }
        Step::Pointer { x, y, down, up } => {
            let position = point(px(*x), px(*y));
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    ..Default::default()
                }),
                cx,
            );
            if *down {
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Left,
                        position,
                        ..Default::default()
                    }),
                    cx,
                );
            }
            if *up {
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        ..Default::default()
                    }),
                    cx,
                );
            }
        }
        Step::Scroll { dx, dy } => {
            window.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position: window.mouse_position(),
                    delta: ScrollDelta::Pixels(point(px(*dx), px(*dy))),
                    ..Default::default()
                }),
                cx,
            );
        }
        Step::Text(text) => {
            for ch in text.chars() {
                window.dispatch_keystroke(char_keystroke(ch), cx);
            }
        }
        Step::Sleep(_)
        | Step::LogFocus
        | Step::FailEffortSave
        | Step::ClickControl(_)
        | Step::WaitForControl { .. }
        | Step::Shot(_) => {}
    }
}

fn char_keystroke(ch: char) -> Keystroke {
    let key = if ch == ' ' {
        "space".to_owned()
    } else {
        ch.to_lowercase().collect()
    };
    Keystroke {
        modifiers: Modifiers {
            shift: ch.is_uppercase(),
            ..Modifiers::none()
        },
        key,
        key_char: Some(ch.to_string()),
    }
}

fn parse_size(value: &str) -> Result<Size<Pixels>, String> {
    let (width, height) = value
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))
        .filter(|(w, h)| w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0)
        .ok_or_else(|| format!("HULL_OFFSCREEN_SIZE must be WxH, got {value:?}"))?;
    Ok(size(px(width), px(height)))
}

/// Parses the keyboard and screenshot steps used by the checked-in capture scenarios.
fn parse_scenario(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let at = |error: String| format!("scenario line {}: {error}", index + 1);
        if let Some(label) = line.strip_prefix("click-button ") {
            steps.push(Step::ClickControl(label.trim().to_owned()));
            continue;
        }
        if let Some((
            command @ ("wait-for-button" | "wait-for-focused-button" | "wait-for-visible"),
            label,
        )) = line.split_once(' ')
        {
            steps.push(Step::WaitForControl {
                label: label.trim().to_owned(),
                focused: (command != "wait-for-visible")
                    .then_some(command == "wait-for-focused-button"),
                value: None,
            });
            continue;
        }
        if let Some(input) = line.strip_prefix("wait-for-input-value ") {
            let (label, value) = input
                .split_once(" = ")
                .ok_or_else(|| at("expected input label = value".to_owned()))?;
            steps.push(Step::WaitForControl {
                label: label.to_owned(),
                focused: None,
                value: Some(value.to_owned()),
            });
            continue;
        }
        let (command, arguments) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        if command == "scroll" {
            let invalid = || at("expected scroll <dx> <dy> with finite pixel deltas".to_owned());
            let mut parts = arguments.split_whitespace();
            let mut next_delta = || {
                parts
                    .next()?
                    .parse::<f32>()
                    .ok()
                    .filter(|value| value.is_finite())
            };
            let dx = next_delta().ok_or_else(invalid)?;
            let dy = next_delta().ok_or_else(invalid)?;
            if parts.next().is_some() {
                return Err(invalid());
            }
            steps.push(Step::Scroll { dx, dy });
            continue;
        }
        if let Some(name) = line.strip_prefix("shot ") {
            steps.push(Step::Shot(name.trim().to_owned()));
            continue;
        }
        // `keys` joins a multi-word `text:` line back into one string.
        if line.starts_with("text:") {
            steps.push(parse_token(line).map_err(at)?);
            continue;
        }
        for token in line.split_whitespace() {
            steps.push(parse_token(token).map_err(at)?);
        }
    }
    Ok(steps)
}

fn parse_token(token: &str) -> Result<Step, String> {
    if token == "log-focus" {
        return Ok(Step::LogFocus);
    }
    if token == "fail-effort-save" {
        return Ok(Step::FailEffortSave);
    }
    if let Some(text) = token.strip_prefix("text:") {
        return Ok(Step::Text(text.replace('_', " ")));
    }
    if let Some((action @ ("click" | "hover" | "down" | "up"), coordinates)) = token.split_once(':')
    {
        let (x, y) = coordinates
            .split_once(',')
            .ok_or_else(|| format!("invalid pointer token {token}"))?;
        let parse_coordinate = |value: &str| {
            value
                .parse::<f32>()
                .ok()
                .filter(|value| value.is_finite() && *value >= 0.0)
                .ok_or_else(|| format!("invalid pointer token {token}"))
        };
        return Ok(Step::Pointer {
            x: parse_coordinate(x)?,
            y: parse_coordinate(y)?,
            down: action == "click" || action == "down",
            up: action == "click" || action == "up",
        });
    }
    if let Some(ms) = token.strip_prefix("sleep:") {
        let ms = ms
            .parse()
            .map_err(|_| format!("invalid sleep token {token}"))?;
        return Ok(Step::Sleep(Duration::from_millis(ms)));
    }
    let (modifiers, key) = if let Some(key) = token.strip_prefix("cmd+") {
        // Existing scenarios use cmd+ for the native primary shortcut modifier.
        ("secondary-", key)
    } else {
        ("", token)
    };
    let key = match key {
        "esc" => "escape",
        key => key,
    };
    crate::keymap::parse_chord(&format!("{modifiers}{key}"))
        .map(Step::Key)
        .map_err(|_| format!("unknown token {token}"))
}

impl CaptureScenario {
    pub(crate) fn hold_project_home_loading(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|scenario| {
            matches!(scenario.project_home, Some(ProjectHomeState::Loading))
        })
    }

    pub(crate) fn project_home_outcome(
        mut outcome: crate::runtime_data::ProjectHomeLoadOutcome,
        cx: &App,
    ) -> crate::runtime_data::ProjectHomeLoadOutcome {
        if cx.try_global::<Self>().is_some_and(|scenario| {
            matches!(
                scenario.project_home,
                Some(ProjectHomeState::MissingWithoutSavedPath)
            )
        }) {
            // Normal folder health comes from a roster that also carries the saved path.
            outcome.roster = Err(crate::runtime_data::ProjectLoadError::ExecutorStopped);
            outcome.folder_issue = Some(crate::runtime_data::ProjectRecoveryIssue::MissingRoot);
            outcome.folder_health_confirmed = false;
        }
        outcome
    }

    pub(crate) fn initialize_project_home(
        model: Option<&mut crate::project_home::ProjectHomeModel>,
        cx: &mut App,
    ) {
        use crate::project_home::{ProjectHomeModel, ProjectHomeSection};
        use crate::runtime_data::ProjectLoadError;
        let Some(model) = model else { return };
        if cx.try_global::<Self>().is_none_or(|scenario| {
            matches!(
                scenario.project_home,
                Some(ProjectHomeState::MissingWithoutSavedPath)
            )
        }) {
            return;
        }
        let state = cx.update_global::<Self, _>(|scenario, _| scenario.project_home.take());
        let Some(state) = state else { return };
        *model = ProjectHomeModel::new(model.selection, model.fallback_name.clone());
        if matches!(state, ProjectHomeState::Error) {
            model.active_work = ProjectHomeSection::Failed(ProjectLoadError::ExecutorStopped);
        }
    }
}
