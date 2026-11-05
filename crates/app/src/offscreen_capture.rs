//! Offscreen capture: plays a `scripts/ui-capture` scenario inside the app against a window that
//! is never shown, and writes each `shot` as a PNG read back from the renderer. Captures then
//! cannot be blocked by window placement, Spaces, focus or a locked screen.
//!
//! Built only with `--features offscreen-capture` and only honoured on capture runs
//! (`--capture-fixture` or a scratch `--data-dir`). Configured by environment:
//! `HULL_OFFSCREEN_SCENARIO` (scenario file), `HULL_OFFSCREEN_OUT` (output directory) and
//! `HULL_OFFSCREEN_SIZE` (`WxH` in points, default 1280x800).

use std::{
    fmt::Write as _,
    io::Write as _,
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, KeyDownEvent, KeyUpEvent, Keystroke,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput,
    Point, ScrollDelta, ScrollWheelEvent, Size, TouchPhase, Window, point, px, size,
};

/// Time for the first frame and Runtime load before the first step, as `capture.sh` waits.
const SETTLE: Duration = Duration::from_millis(1500);
/// Pause after each input step, matching `keys`.
const STEP: Duration = Duration::from_millis(120);
/// Pause before a shot so animations and async loads finish, matching `capture.sh`.
const BEFORE_SHOT: Duration = Duration::from_millis(400);

pub struct OffscreenCapture {
    steps: Vec<Step>,
    out: PathBuf,
    pub size: Size<Pixels>,
    loader: Option<crate::transcript::capture::LoaderCapture>,
}

#[derive(Debug, PartialEq)]
enum Step {
    Key(Keystroke),
    EnterHold,
    Text(String),
    Sleep(Duration),
    Move(Point<Pixels>),
    Click(Point<Pixels>),
    Scroll(Point<Pixels>, Point<Pixels>),
    /// Mouse down without the up, so a shot can show a row's pressed state.
    Press(Point<Pixels>),
    Release(Point<Pixels>),
    Shot(String),
    /// Five seconds of renderer samples, with measured durations for ffconcat playback.
    Record(String),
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
        let text = std::fs::read_to_string(&scenario).map_err(|error| {
            format!(
                "cannot read scenario {}: {error}",
                PathBuf::from(&scenario).display()
            )
        })?;
        let steps = parse_scenario(&text)?;
        std::fs::create_dir_all(&out)
            .map_err(|error| format!("cannot create {}: {error}", out.display()))?;
        let loader = crate::transcript::capture::LoaderCapture::from_env()?;
        Ok(Some(Self {
            steps,
            out,
            size,
            loader,
        }))
    }

    pub fn configure(&self, cx: &mut App) {
        if let Some(loader) = self.loader {
            cx.set_global(loader);
        }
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
        cx.background_executor().timer(SETTLE).await;
        // The hidden window starts from the owner's real cursor position, which would leave a
        // hover state wherever it happens to sit. Park the pointer outside the window instead.
        cx.update_window(window, |_, window, cx| {
            next_frame(window, cx);
            dispatch(&Step::Move(point(px(-1.), px(-1.))), window, cx);
        })
        .map_err(|error| error.to_string())?;
        for step in &self.steps {
            match step {
                Step::Sleep(duration) => cx.background_executor().timer(*duration).await,
                Step::Record(name) => self.record(name, window, cx).await?,
                Step::Shot(name) => {
                    cx.background_executor().timer(BEFORE_SHOT).await;
                    let path = self.out.join(format!("{name}.png"));
                    let image = cx
                        .update_window(window, |_, window, cx| {
                            repaint_before_read(window, cx);
                            window.render_to_image()
                        })
                        .map_err(|error| error.to_string())?
                        .map_err(|error| format!("render {name}: {error}"))?;
                    image
                        .save(&path)
                        .map_err(|error| format!("save {}: {error}", path.display()))?;
                    let _ = writeln!(std::io::stdout().lock(), "{}", path.display());
                }
                input => {
                    cx.update_window(window, |_, window, cx| {
                        // Dispatch runs against the last rendered frame, so bring it up to date.
                        next_frame(window, cx);
                        dispatch(input, window, cx);
                    })
                    .map_err(|error| error.to_string())?;
                    cx.background_executor().timer(STEP).await;
                }
            }
        }
        Ok(())
    }

    async fn record(
        &self,
        name: &str,
        window: AnyWindowHandle,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        let directory = self.out.join(name);
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        let start = Instant::now();
        let mut samples = Vec::new();
        while start.elapsed() < Duration::from_secs(5) {
            let sampled_at = start.elapsed();
            let image = cx
                .update_window(window, |_, window, cx| {
                    repaint_before_read(window, cx);
                    window.render_to_image()
                })
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())?;
            let filename = format!("frame-{:04}.png", samples.len());
            image
                .save(directory.join(&filename))
                .map_err(|error| error.to_string())?;
            samples.push((filename, sampled_at));
            let remaining = Duration::from_secs_f64(1.0 / 30.0)
                .saturating_sub(start.elapsed().saturating_sub(sampled_at));
            cx.background_executor().timer(remaining).await;
        }
        let end = start.elapsed();
        let mut manifest = String::from("ffconcat version 1.0\n");
        for (index, (filename, at)) in samples.iter().enumerate() {
            let next = samples.get(index + 1).map_or(end, |(_, at)| *at);
            let _ = writeln!(
                manifest,
                "file '{filename}'\nduration {:.6}",
                next.saturating_sub(*at).as_secs_f64()
            );
        }
        if let Some((filename, _)) = samples.last() {
            let _ = writeln!(manifest, "file '{filename}'");
        }
        let path = directory.join("frames.ffconcat");
        std::fs::write(&path, manifest).map_err(|error| error.to_string())?;
        let _ = writeln!(
            std::io::stdout().lock(),
            "{} ({} renderer samples, {:.3}s; not a native interaction recording)",
            path.display(),
            samples.len(),
            end.as_secs_f64()
        );
        Ok(())
    }
}

/// Stands in for the platform frame loop, which never runs for a hidden window: first the
/// `on_next_frame` callbacks, then a draw.
fn next_frame(window: &mut Window, cx: &mut App) {
    window.simulate_next_frame(cx);
    window.draw(cx).clear(cx);
}

/// Mark the hidden window dirty and synchronously draw before reading its rendered scene.
fn repaint_before_read(window: &mut Window, cx: &mut App) {
    window.refresh();
    next_frame(window, cx);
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
        Step::EnterHold => {
            for is_held in [false, true, true, true, true, true, true] {
                window.dispatch_event(
                    PlatformInput::KeyDown(KeyDownEvent {
                        keystroke: Keystroke {
                            modifiers: Modifiers::none(),
                            key: "enter".into(),
                            key_char: None,
                        },
                        is_held,
                        prefer_character_input: false,
                    }),
                    cx,
                );
            }
        }
        Step::Text(text) => {
            for ch in text.chars() {
                window.dispatch_keystroke(char_keystroke(ch), cx);
            }
        }
        Step::Move(position) => {
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: *position,
                    ..Default::default()
                }),
                cx,
            );
        }
        Step::Click(position) => {
            mouse_down(window, *position, cx);
            mouse_up(window, *position, cx);
        }
        Step::Scroll(position, delta) => {
            // GPUI routes wheel events to the hitbox under the current cursor, not only the
            // position carried by ScrollWheelEvent. Move there first so offscreen captures
            // exercise the same scroll container as a real pointer wheel.
            dispatch(&Step::Move(*position), window, cx);
            window.dispatch_event(
                PlatformInput::ScrollWheel(ScrollWheelEvent {
                    position: *position,
                    delta: ScrollDelta::Pixels(*delta),
                    modifiers: Modifiers::none(),
                    touch_phase: TouchPhase::Moved,
                }),
                cx,
            );
            dispatch(&Step::Move(point(px(-1.), px(-1.))), window, cx);
        }
        Step::Press(position) => mouse_down(window, *position, cx),
        Step::Release(position) => mouse_up(window, *position, cx),
        Step::Sleep(_) | Step::Shot(_) | Step::Record(_) => {}
    }
}

fn mouse_down(window: &mut Window, position: Point<Pixels>, cx: &mut App) {
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
}

fn mouse_up(window: &mut Window, position: Point<Pixels>, cx: &mut App) {
    window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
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
        .filter(|(w, h)| *w > 0.0 && *h > 0.0)
        .ok_or_else(|| format!("HULL_OFFSCREEN_SIZE must be WxH, got {value:?}"))?;
    Ok(size(px(width), px(height)))
}

/// Parses the same scenario grammar `capture.sh` and `keys` accept. Pointer coordinates are
/// window points here, since the window has no screen position.
fn parse_scenario(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let at = |error: String| format!("scenario line {}: {error}", index + 1);
        if let Some(name) = line.strip_prefix("shot ") {
            steps.push(Step::Shot(name.trim().to_owned()));
            continue;
        }
        if let Some(name) = line.strip_prefix("record ") {
            steps.push(Step::Record(name.trim().to_owned()));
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

type PointerStep = fn(Point<Pixels>) -> Step;

fn parse_token(token: &str) -> Result<Step, String> {
    if let Some(text) = token.strip_prefix("text:") {
        return Ok(Step::Text(text.replace('_', " ")));
    }
    if let Some(ms) = token.strip_prefix("sleep:") {
        let ms = ms
            .parse()
            .map_err(|_| format!("invalid sleep token {token}"))?;
        return Ok(Step::Sleep(Duration::from_millis(ms)));
    }
    if token == "enterhold" {
        return Ok(Step::EnterHold);
    }
    if let Some(coords) = token.strip_prefix("scroll:") {
        let values = coords
            .split(',')
            .map(str::parse::<f32>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| format!("invalid scroll token {token}"))?;
        if let [x, y, delta_x, delta_y] = values.as_slice() {
            return Ok(Step::Scroll(
                point(px(*x), px(*y)),
                point(px(*delta_x), px(*delta_y)),
            ));
        }
        return Err(format!("invalid scroll token {token}"));
    }
    let pointer_steps: [(&str, PointerStep); 4] = [
        ("move:", Step::Move),
        ("click:", Step::Click),
        ("press:", Step::Press),
        ("release:", Step::Release),
    ];
    for (prefix, step) in pointer_steps {
        if let Some(coords) = token.strip_prefix(prefix) {
            let position = coords
                .split_once(',')
                .and_then(|(x, y)| Some(point(px(x.parse().ok()?), px(y.parse().ok()?))))
                .ok_or_else(|| format!("invalid pointer token {token}"))?;
            return Ok(step(position));
        }
    }
    let (modifiers, key) = if let Some(key) = token.strip_prefix("cmdshift+") {
        ("cmd-shift-", key)
    } else if let Some(key) = token.strip_prefix("cmd+") {
        ("cmd-", key)
    } else if let Some(key) = token.strip_prefix("shift+") {
        ("shift-", key)
    } else {
        ("", token)
    };
    let key = match key {
        "esc" => "escape",
        "bs" => "backspace",
        "pgdn" => "pagedown",
        "pgup" => "pageup",
        key => key,
    };
    Keystroke::parse(&format!("{modifiers}{key}"))
        .map(Step::Key)
        .map_err(|_| format!("unknown token {token}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenario_grammar_matches_the_keys_tool() {
        let steps = parse_scenario(
            "# comment\ncmd+k down\ntext:fix login bug\nshot palette\nsleep:50 esc cmdshift+v\nclick:10,20\nscroll:20,30,0,240\n",
        )
        .unwrap();
        assert_eq!(steps.len(), 9);
        assert_eq!(steps[0], Step::Key(Keystroke::parse("cmd-k").unwrap()));
        assert_eq!(steps[2], Step::Text("fix login bug".into()));
        assert_eq!(steps[3], Step::Shot("palette".into()));
        assert_eq!(steps[5], Step::Key(Keystroke::parse("escape").unwrap()));
        assert_eq!(
            steps[6],
            Step::Key(Keystroke::parse("cmd-shift-v").unwrap())
        );
        assert_eq!(steps[7], Step::Click(point(px(10.), px(20.))));
        assert_eq!(
            steps[8],
            Step::Scroll(point(px(20.), px(30.)), point(px(0.), px(240.)))
        );
        assert!(parse_scenario("sleep:soon").is_err());
        assert_eq!(
            parse_scenario("record loader-SIMULATED").unwrap(),
            vec![Step::Record("loader-SIMULATED".into())]
        );
    }
}
