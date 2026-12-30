use crate::components::{
    ActionSize, ActionVariant, action_button, outlined_surface, scroll_region_y,
};
use crate::format::without_control_and_bidi;
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, Theme, spacing};
use crate::updater::{Phase, Updater, UpdaterGlobal, display_version};
use hull_runtime::update::{AvailableUpdate, DownloadProgress};
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSView, NSWindowButton};
#[cfg(target_os = "macos")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{path::PathBuf, sync::Arc};

use gpui::{
    Context, Div, Entity, FocusHandle, FontWeight, Image, ImageFormat, IntoElement, Render,
    ScrollHandle, SharedString, Window, canvas, div, img, prelude::*, px, relative, size,
};
use gpui_component::Disableable as _;

pub(crate) const ABOUT_WIDTH: f32 = 380.0;
const HERO_HEIGHT: f32 = 176.0;
const LOGO_SIZE: (f32, f32) = (146.0, 57.6);
const LOGO_TOP: f32 = 61.0;
#[cfg(target_os = "macos")]
const PILL_HEIGHT: f32 = 24.0;
/// Space between the pill's ends and the outer window buttons.
#[cfg(target_os = "macos")]
const PILL_PADDING: f64 = 6.0;
const NOTES_MAX_HEIGHT: f32 = 112.0;

#[cfg(windows)]
const CLI_LOCATION: &str = r"%LOCALAPPDATA%\Hull\bin\hull.exe";
#[cfg(not(windows))]
const CLI_LOCATION: &str = "~/.local/bin/hull";
#[cfg(windows)]
const CLI_DIRECTORY: &str = r"%LOCALAPPDATA%\Hull\bin";
#[cfg(not(windows))]
const CLI_DIRECTORY: &str = "~/.local/bin";

/// What the command line row knows about the user-level installation.
enum CommandLine {
    Checking,
    Missing,
    Installing,
    Installed { on_path: bool },
    Failed(SharedString),
}

pub(crate) struct AboutWindow {
    hero: Arc<Image>,
    logo: Arc<Image>,
    updater: Entity<Updater>,
    focus_handle: FocusHandle,
    notes_scroll: ScrollHandle,
    window_scroll: ScrollHandle,
    command_line: CommandLine,
    cli_task: Option<gpui::Task<()>>,
}

/// The pill behind the window buttons, sized from where this macOS version puts them.
#[cfg(target_os = "macos")]
fn controls_pill(window: &Window) -> Option<Div> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    // SAFETY: The window handle's NSView is live on the UI thread while GPUI renders it.
    let native = unsafe { handle.ns_view.cast::<NSView>().as_ref() }.window()?;
    let close = native.standardWindowButton(NSWindowButton::CloseButton)?;
    let zoom = native.standardWindowButton(NSWindowButton::ZoomButton)?;
    // SAFETY: The titlebar view holding the buttons is live as long as its window.
    let titlebar = unsafe { close.superview() }?.frame().size.height;
    let (first, last) = (close.frame(), zoom.frame());
    // AppKit measures in unzoomed points, up from the bottom of the titlebar.
    let points = |value: f64| px(value as f32 / window.zoom());
    let width = last.origin.x + last.size.width - first.origin.x + 2. * PILL_PADDING;
    let middle = titlebar - first.origin.y - first.size.height / 2.;
    Some(
        div()
            .absolute()
            .left(points(first.origin.x - PILL_PADDING))
            .top(points(middle - f64::from(PILL_HEIGHT) / 2.))
            .w(points(width))
            .h(points(f64::from(PILL_HEIGHT)))
            .rounded_full()
            .bg(gpui::rgba(crate::theme::WINDOW_CONTROLS_PILL)),
    )
}

#[cfg(not(target_os = "macos"))]
fn controls_pill(_: &Window) -> Option<Div> {
    None
}

/// The `hull` command bundled next to this app.
fn bundled_cli() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|app| {
            Some(
                app.parent()?
                    .join("hull")
                    .with_extension(std::env::consts::EXE_EXTENSION),
            )
        })
        .unwrap_or_default()
}

impl AboutWindow {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let updater = cx.global::<UpdaterGlobal>().0.clone();
        cx.observe(&updater, |_, _, cx| cx.notify()).detach();
        // Tab reaches the buttons only once something in the window holds focus.
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let mut this = Self {
            hero: Arc::new(Image::from_bytes(
                ImageFormat::Webp,
                include_bytes!("../../../assets/icon/about-hero.webp").to_vec(),
            )),
            logo: Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                include_bytes!("../../../assets/icon/about-logo.svg").to_vec(),
            )),
            updater,
            focus_handle,
            notes_scroll: ScrollHandle::new(),
            window_scroll: ScrollHandle::new(),
            command_line: CommandLine::Missing,
            cli_task: None,
        };
        this.find_cli(cx);
        this
    }

    /// Shows an existing install rather than offering it again.
    fn find_cli(&mut self, cx: &mut Context<Self>) {
        let Some(host) = cx.try_global::<crate::shell::RuntimeHostGlobal>() else {
            return;
        };
        let bundled = bundled_cli();
        let find = host
            .0
            .data()
            .executor()
            .spawn(async move { hull_cli::installed_cli(&bundled).await });
        self.command_line = CommandLine::Checking;
        self.cli_task = Some(cx.spawn(async move |this, cx| {
            let found = find
                .await
                .inspect_err(|error| tracing::warn!(%error, "hull command check failed"))
                .ok()
                .flatten();
            // The window may already be closed.
            this.update(cx, |this, cx| {
                this.command_line =
                    found.map_or(CommandLine::Missing, |installed| CommandLine::Installed {
                        on_path: installed.on_path,
                    });
                cx.notify();
            })
            .ok();
        }));
    }

    /// Installs the `hull` command bundled next to this app.
    pub(crate) fn install_cli(&mut self, cx: &mut Context<Self>) {
        let Some(host) = cx.try_global::<crate::shell::RuntimeHostGlobal>() else {
            self.command_line = CommandLine::Failed("Hull is still starting.".into());
            cx.notify();
            return;
        };
        let bundled = bundled_cli();
        let install = host
            .0
            .data()
            .executor()
            .spawn(async move { hull_cli::install_cli(&bundled).await });
        self.command_line = CommandLine::Installing;
        self.cli_task = Some(cx.spawn(async move |this, cx| {
            let result = match install.await {
                Ok(Ok(installed)) => CommandLine::Installed {
                    on_path: installed.on_path,
                },
                Ok(Err(error)) => CommandLine::Failed(format!("Couldn’t install: {error}").into()),
                Err(error) => CommandLine::Failed(format!("Couldn’t install: {error}").into()),
            };
            // The window may already be closed.
            this.update(cx, |this, cx| {
                this.command_line = result;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn render_cli(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let (detail, color) = match &self.command_line {
            CommandLine::Installed { on_path: true } => (
                format!("Installed at {CLI_LOCATION}").into(),
                theme.text_muted,
            ),
            CommandLine::Installed { on_path: false } => (
                format!("Installed at {CLI_LOCATION}. Add {CLI_DIRECTORY} to your PATH.").into(),
                theme.text_muted,
            ),
            CommandLine::Failed(error) => (error.clone(), theme.status_error),
            _ => (
                SharedString::from("Use Hull from Terminal"),
                theme.text_muted,
            ),
        };
        let installing = matches!(self.command_line, CommandLine::Installing);
        let offer = !matches!(
            self.command_line,
            CommandLine::Checking | CommandLine::Installed { .. }
        );
        let button = offer.then(|| {
            div().debug_selector(|| "about-install".into()).child(
                action_button("install-cli", ActionVariant::Default, ActionSize::Small)
                    .label(if installing {
                        "Installing…"
                    } else {
                        "Install"
                    })
                    .disabled(installing)
                    .on_click(cx.listener(|this, _, _, cx| this.install_cli(cx))),
            )
        });
        row(theme, "Command line".into(), Some((detail, color))).children(button)
    }

    /// The update row, then the release notes and data warning of a found release.
    fn render_updates(&self, theme: Theme, cx: &mut Context<Self>) -> Vec<Div> {
        let updater = self.updater.read(cx);
        let Some(current) = updater.current() else {
            let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
            let detail = Some(("Development build".into(), theme.text_muted));
            return vec![
                row(theme, version.into(), detail).debug_selector(|| "about-updates".into()),
            ];
        };
        let current = display_version(current);
        let phase = updater.phase();
        let found = updater.update();
        let progress = updater.progress();
        let (title, detail, button) = update_row_words(current, phase, found, progress, theme);
        let entity = self.updater.clone();
        let release_page = found
            .filter(|found| phase == Phase::Available && !updater.installs(found))
            .map(|found| found.release_page().to_owned());
        let button = button.map(|(label, enabled)| {
            let variant = if phase == Phase::Available {
                ActionVariant::Primary
            } else {
                ActionVariant::Default
            };
            let label = if release_page.is_some() {
                "Open release"
            } else {
                label
            };
            div().debug_selector(|| "about-update-action".into()).child(
                action_button("update-action", variant, ActionSize::Small)
                    .label(label)
                    .disabled(!enabled)
                    .on_click(move |_, _, cx| {
                        if let Some(url) = &release_page {
                            cx.open_url(url);
                            return;
                        }
                        entity.update(cx, |updater, cx| {
                            if updater.phase() == Phase::Available {
                                updater.install(cx);
                            } else {
                                updater.check_now(cx);
                            }
                        });
                    }),
            )
        });
        let detail = detail.map(|(text, color)| (text.into(), color));
        let summary = row(theme, title.into(), detail).children(button);

        // The bar and the failure reason sit under the row's text, across the group.
        let bar = download_caption(progress)
            .0
            .filter(|_| phase == Phase::Downloading && progress.received > 0)
            .map(|fraction| {
                div()
                    .h(px(spacing::XXS))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(theme.border)
                    .child(div().h_full().w(relative(fraction)).bg(theme.accent))
            });
        let reason = updater
            .error()
            .filter(|_| phase == Phase::Failed)
            .map(|reason| {
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(reason.to_owned())
            });
        let below = bar.is_some() || reason.is_some();
        let mut sections = vec![
            div()
                .debug_selector(|| "about-updates".into())
                .child(summary)
                .when(below, |section| {
                    section.child(
                        div()
                            .px(px(spacing::SM))
                            .pb(px(spacing::SM))
                            .children(bar)
                            .children(reason),
                    )
                }),
        ];
        if let Some(found) = found.filter(|_| phase != Phase::Failed) {
            sections.extend(self.render_notes(found, theme));
        }
        sections
    }

    /// The release notes in their own scroll area, then the data warning when it applies.
    fn render_notes(&self, found: &AvailableUpdate, theme: Theme) -> Vec<Div> {
        // One block per version, newest first; a single version shows just its bullets.
        let multiple = found.notes.len() > 1;
        let notes = div()
            .w_full()
            .max_h(px(NOTES_MAX_HEIGHT))
            .px(px(spacing::SM))
            .py(px(spacing::COMPACT))
            .flex()
            .flex_col()
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .children(found.notes.iter().flat_map(|entry| {
                let heading = multiple.then(|| {
                    let version = entry.version.trim_start_matches('v');
                    div()
                        .mt(px(spacing::XS))
                        .text_color(theme.text)
                        .child(without_control_and_bidi(version))
                });
                heading.into_iter().chain(
                    plain_notes(&entry.notes)
                        .into_iter()
                        .map(|line| div().child(line)),
                )
            }));
        let notes = div().bg(theme.surface).child(scroll_region_y(
            "update-notes",
            &self.notes_scroll,
            notes,
        ));
        let warning = found.resets_data.then(|| {
            div()
                .px(px(spacing::SM))
                .py(px(spacing::COMPACT))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(
                    "This update starts with fresh data. Hull keeps your current data as a backup.",
                )
        });
        std::iter::once(notes).chain(warning).collect()
    }
}

/// The update row's title, the line under it, and its button's label and whether it is enabled.
type UpdateRowWords = (
    String,
    Option<(String, gpui::Rgba)>,
    Option<(&'static str, bool)>,
);

fn update_row_words(
    current: &str,
    phase: Phase,
    found: Option<&AvailableUpdate>,
    progress: DownloadProgress,
    theme: Theme,
) -> UpdateRowWords {
    let version = || format!("Version {current}");
    let kept = || Some((format!("{current} is still installed"), theme.status_error));
    let muted = |text: &str| Some((text.to_owned(), theme.text_muted));
    let new = found.map(|found| display_version(&found.version));
    let available = |new: &str| format!("{new} is available");
    let check = "Check for updates";
    let update = "Update and restart";
    match (phase, new) {
        (Phase::Idle, _) => (version(), None, Some((check, true))),
        (Phase::Checking, _) => (
            version(),
            muted("Checking for updates…"),
            Some((check, false)),
        ),
        (Phase::UpToDate, _) => (version(), muted("Up to date"), Some((check, true))),
        (Phase::Failed, None) => (
            "Couldn’t check for updates".into(),
            kept(),
            Some(("Try again", true)),
        ),
        (Phase::Failed, Some(_)) => ("Couldn’t update".into(), kept(), Some(("Try again", true))),
        (Phase::Available, Some(new)) => (
            available(new),
            muted(&format!("You have {current}")),
            Some((update, true)),
        ),
        (Phase::Downloading, Some(new)) => (
            format!("Downloading {new}"),
            (progress.received > 0).then(|| (download_caption(progress).1, theme.text_muted)),
            None,
        ),
        (Phase::WaitingForAgents, Some(new)) => (
            available(new),
            muted("Waiting for agents to finish…"),
            Some((update, false)),
        ),
        (Phase::Installing, Some(new)) => {
            (available(new), muted("Restarting…"), Some((update, false)))
        }
        (_, None) => (version(), None, None),
    }
}

/// One row of the group: text on the left, and whatever the caller adds on the right.
fn row(theme: Theme, title: SharedString, detail: Option<(SharedString, gpui::Rgba)>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(spacing::SM))
        .p(px(spacing::SM))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(spacing::XXXS))
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(title),
                )
                .children(detail.map(|(text, color)| {
                    div().text_size(px(META_SIZE)).text_color(color).child(text)
                })),
        )
}

/// The bar's fill and the caption for the archive download. Without a known size there is no
/// fill, only the bytes so far.
fn download_caption(progress: DownloadProgress) -> (Option<f32>, String) {
    let megabytes = |bytes: u64| format!("{:.1}", bytes as f64 / 1_000_000.0);
    match progress.total.filter(|total| *total > 0) {
        Some(total) => {
            let fraction = (progress.received as f32 / total as f32).clamp(0., 1.);
            let caption = format!(
                "{:.0}% · {} of {} MB",
                fraction * 100.,
                megabytes(progress.received),
                megabytes(total)
            );
            (Some(fraction), caption)
        }
        None => (
            None,
            format!("{} MB downloaded", megabytes(progress.received)),
        ),
    }
}

/// The release's change list as plain bullets. The install preamble, headings, links line and
/// data-reset note are dropped; the reset has its own line below the notes.
fn plain_notes(notes: &str) -> Vec<SharedString> {
    notes
        .lines()
        .map(without_control_and_bidi)
        .filter_map(|line| {
            let line = line.trim();
            let item = line
                .strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))?;
            let item = item.trim().replace("**", "");
            (!item.is_empty()).then(|| SharedString::from(format!("• {item}")))
        })
        .collect()
}

impl Render for AboutWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let mut sections = self.render_updates(theme, cx);
        sections.push(
            div()
                .debug_selector(|| "about-cli".into())
                .child(self.render_cli(theme, cx)),
        );
        let group = outlined_surface(div(), theme).flex().flex_col().children(
            sections.into_iter().enumerate().map(|(index, section)| {
                section.when(index > 0, |section| {
                    section.border_t_1().border_color(theme.border)
                })
            }),
        );
        let hero = div()
            .relative()
            .h(px(HERO_HEIGHT))
            .child(img(self.hero.clone()).size_full())
            .child(
                img(self.logo.clone())
                    .absolute()
                    .top(px(LOGO_TOP))
                    .left(px((ABOUT_WIDTH - LOGO_SIZE.0) / 2.))
                    .w(px(LOGO_SIZE.0))
                    .h(px(LOGO_SIZE.1)),
            );
        let content = div()
            .relative()
            .flex_none()
            .child(hero)
            .child(div().p(px(spacing::MD)).child(group))
            // The window fits its content, up to the screen's height; past that it scrolls.
            .child(
                canvas(
                    |bounds, window, cx| {
                        let screen = window
                            .display(cx)
                            .map(|display| display.visible_bounds().size.height);
                        let height = screen
                            .map_or(bounds.size.height, |screen| bounds.size.height.min(screen));
                        if (window.viewport_size().height - height).abs() > px(0.5) {
                            window.resize(size(px(ABOUT_WIDTH), height));
                        }
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            );
        div()
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .bg(theme.bg)
            .child(scroll_region_y(
                "about",
                &self.window_scroll,
                div().size_full().flex().flex_col().child(content),
            ))
            // Keeps the window controls easy to see over the artwork; takes no clicks.
            .children(controls_pill(window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    #[test]
    fn notes_keep_only_the_change_list_without_hidden_characters() {
        let notes = "Signed, not notarized: read [Using Hull](https://x).\n\n### Fixed\n\n- Faster\u{202e} start\n* **Bold** fix\n\n> [!IMPORTANT]\n> Data resets.\n\n**All changes:** https://x";
        assert_eq!(plain_notes(notes), ["• Faster start", "• Bold fix"]);
    }

    #[test]
    fn download_caption_reports_percent_when_the_size_is_known() {
        let known = DownloadProgress {
            received: 12_400_000,
            total: Some(29_600_000),
        };
        assert_eq!(download_caption(known).1, "42% · 12.4 of 29.6 MB");
        let unknown = DownloadProgress {
            received: 12_400_000,
            total: None,
        };
        assert_eq!(
            download_caption(unknown),
            (None, "12.4 MB downloaded".into())
        );
    }

    fn open_about(
        release: Option<&'static str>,
        cx: &mut TestAppContext,
    ) -> (Entity<AboutWindow>, VisualTestContext) {
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            let updater = cx.new(|_| Updater::new(release));
            cx.set_global(UpdaterGlobal(updater));
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(Default::default(), cx, |window, cx| {
                cx.new(|cx| AboutWindow::new(window, cx))
            })
        });
        let (window, about) = cx
            .foreground_executor()
            .block_test(opening)
            .expect("About window opens");
        let window = VisualTestContext::from_window(window, cx);
        window.run_until_parked();
        (about, window)
    }

    #[gpui::test]
    fn the_window_fits_its_rows_and_only_release_builds_offer_update_checks(
        cx: &mut TestAppContext,
    ) {
        for release in [Some("v0.1.0-alpha.5"), None] {
            let (_, mut window) = open_about(release, cx);
            assert_eq!(
                window.debug_bounds("about-update-action").is_some(),
                release.is_some()
            );
            let last = window.debug_bounds("about-cli").expect("command line row");
            let height = window.update(|window, _| window.bounds().size.height);
            // The group's padding and border are all that is left beneath the last row.
            assert_eq!(height, last.bottom() + px(spacing::MD + 1.));
        }
    }

    #[gpui::test]
    fn tab_reaches_both_buttons(cx: &mut TestAppContext) {
        let (about, mut window) = open_about(Some("v0.1.0-alpha.5"), cx);
        // Buttons activate when the key comes back up.
        let tab_then_enter = |window: &mut VisualTestContext| {
            window.simulate_keystrokes("tab");
            let keystroke = gpui::Keystroke::parse("enter").expect("a key");
            window.simulate_event(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            window.simulate_event(gpui::KeyUpEvent { keystroke });
        };
        tab_then_enter(&mut window);
        window.update(|_, cx| {
            let updater = &cx.global::<UpdaterGlobal>().0;
            // Without a runtime host, a check that starts reports the startup error.
            assert_eq!(updater.read(cx).phase(), Phase::Failed);
        });
        tab_then_enter(&mut window);
        about.read_with(&window, |about, _| {
            assert!(matches!(about.command_line, CommandLine::Failed(_)));
        });
    }
}
