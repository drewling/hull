use crate::components::{ActionSize, ActionVariant, action_button, scroll_region_y};
use crate::format::without_control_and_bidi;
use crate::theme::ActiveHullTheme as _;
use crate::updater::{Phase, Updater, UpdaterGlobal, display_version};
use hull_runtime::update::DownloadProgress;
use std::sync::Arc;

use crate::theme::{META_SIZE, TITLE_SIZE, spacing};
use gpui::{
    Context, Entity, FontWeight, Image, ImageFormat, IntoElement, Render, ScrollHandle,
    SharedString, Window, div, img, prelude::*, px, relative,
};
use gpui_component::Disableable as _;

const NOTES_MAX_HEIGHT: f32 = 112.0;
const UPDATE_COLUMN_WIDTH: f32 = 340.0;
const PROGRESS_BAR_WIDTH: f32 = 260.0;

pub(crate) struct AboutWindow {
    icon: Arc<Image>,
    updater: Entity<Updater>,
    notes_scroll: ScrollHandle,
    window_scroll: ScrollHandle,
    /// The last Install hull command result: where it went, or why it failed.
    cli_install: Option<Result<SharedString, SharedString>>,
    cli_task: Option<gpui::Task<()>>,
}

impl AboutWindow {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let updater = cx.global::<UpdaterGlobal>().0.clone();
        cx.observe(&updater, |_, _, cx| cx.notify()).detach();
        Self {
            icon: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../../../assets/icon/about.png").to_vec(),
            )),
            updater,
            notes_scroll: ScrollHandle::new(),
            window_scroll: ScrollHandle::new(),
            cli_install: None,
            cli_task: None,
        }
    }

    /// Links the `hull` command bundled next to this app into `~/.local/bin`.
    pub(crate) fn install_cli(&mut self, cx: &mut Context<Self>) {
        let Some(host) = cx.try_global::<crate::shell::RuntimeHostGlobal>() else {
            self.cli_install = Some(Err("Hull is still starting.".into()));
            cx.notify();
            return;
        };
        let bundled = std::env::current_exe()
            .ok()
            .and_then(|app| Some(app.parent()?.join("hull")))
            .unwrap_or_default();
        let install = host
            .0
            .data()
            .executor()
            .spawn(async move { hull_cli::install_cli(&bundled).await });
        self.cli_install = None;
        self.cli_task = Some(cx.spawn(async move |this, cx| {
            let result = match install.await {
                Ok(Ok(installed)) if installed.on_path => {
                    Ok("Installed at ~/.local/bin/hull".into())
                }
                Ok(Ok(_)) => {
                    Ok("Installed at ~/.local/bin/hull. Add ~/.local/bin to your PATH.".into())
                }
                Ok(Err(error)) => Err(format!("Couldn’t install: {error}").into()),
                Err(error) => Err(format!("Couldn’t install: {error}").into()),
            };
            // The window may already be closed.
            this.update(cx, |this, cx| {
                this.cli_task = None;
                this.cli_install = Some(result);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn render_cli(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let result = self.cli_install.clone().map(|result| match result {
            Ok(text) => (text, theme.text_muted),
            Err(text) => (text, theme.status_error),
        });
        div()
            .debug_selector(|| "about-cli".into())
            .w(px(UPDATE_COLUMN_WIDTH))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(spacing::XS))
            .mt(px(spacing::SM))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Command line"),
                    )
                    .child(
                        action_button("install-cli", ActionVariant::Default, ActionSize::Default)
                            .label(if self.cli_task.is_some() {
                                "Installing…"
                            } else {
                                "Install hull command"
                            })
                            .disabled(self.cli_task.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.install_cli(cx))),
                    ),
            )
            .children(result.map(|(text, color)| {
                div()
                    .text_size(px(META_SIZE))
                    .text_color(color)
                    .text_center()
                    .child(text)
            }))
    }

    fn render_updates(&self, current: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let updater = self.updater.read(cx);
        let phase = updater.phase();
        let found = updater.update();
        let progress = updater.progress();
        let error = updater.error().filter(|_| phase == Phase::Failed);
        let status: Option<(String, gpui::Rgba)> = match (phase, found) {
            (Phase::Checking, _) => Some(("Checking for updates…".into(), theme.text)),
            (Phase::UpToDate, _) => Some(("Hull is up to date.".into(), theme.text)),
            (Phase::Failed, None) => {
                Some(("Couldn’t check for updates.".into(), theme.status_error))
            }
            (Phase::Failed, Some(_)) => Some((
                format!(
                    "Couldn’t update. Hull {} is still installed.",
                    display_version(current)
                ),
                theme.status_error,
            )),
            (Phase::Downloading, Some(found)) => Some((
                format!("Downloading Hull {}", display_version(&found.version)),
                theme.text,
            )),
            (_, Some(found)) => Some((
                format!("Hull {} is available", display_version(&found.version)),
                theme.text,
            )),
            _ => None,
        };
        let (label, enabled) = match phase {
            Phase::Idle | Phase::UpToDate => ("Check for updates", true),
            Phase::Checking => ("Check for updates", false),
            Phase::Available => ("Update and restart", true),
            Phase::Downloading => ("Downloading…", false),
            Phase::WaitingForAgents => ("Waiting for agents to finish…", false),
            Phase::Installing => ("Restarting…", false),
            Phase::Failed => ("Try again", true),
        };
        let updater = self.updater.clone();
        let downloading = phase == Phase::Downloading;
        let (variant, size) = if downloading {
            (ActionVariant::Primary, ActionSize::Small)
        } else if phase == Phase::Available {
            (ActionVariant::Primary, ActionSize::Default)
        } else {
            (ActionVariant::Default, ActionSize::Default)
        };
        let button = action_button("update-action", variant, size)
            .label(label)
            .disabled(!enabled)
            .on_click(move |_, _, cx| {
                updater.update(cx, |updater, cx| {
                    if updater.phase() == Phase::Available {
                        updater.install(cx);
                    } else {
                        updater.check_now(cx);
                    }
                });
            });
        div()
            .debug_selector(|| "about-updates".into())
            .w(px(UPDATE_COLUMN_WIDTH))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(spacing::SM))
            .mt(px(spacing::SM))
            .children(status.map(|(text, color)| {
                div()
                    .text_size(px(crate::theme::BODY_SIZE))
                    .text_color(color)
                    .child(text)
            }))
            .children(error.map(|reason| {
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .text_center()
                    .child(reason.to_owned())
            }))
            .children(found.filter(|_| phase != Phase::Failed).map(|found| {
                // One block per version, newest first; a single version shows just its bullets.
                let multiple = found.notes.len() > 1;
                let sections: Vec<_> = found
                    .notes
                    .iter()
                    .map(|entry| {
                        let heading = multiple.then(|| entry.version.trim_start_matches('v').to_owned());
                        (heading, plain_notes(&entry.notes))
                    })
                    .collect();
                let notes = div()
                    .w_full()
                    .max_h(px(NOTES_MAX_HEIGHT))
                    .p(px(spacing::XS))
                    .flex()
                    .flex_col()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .children(sections.into_iter().flat_map(|(heading, lines)| {
                        heading
                            .map(|heading| {
                                div()
                                    .mt(px(spacing::XS))
                                    .text_color(theme.text)
                                    .child(without_control_and_bidi(&heading))
                            })
                            .into_iter()
                            .chain(lines.into_iter().map(|line| div().child(line)))
                    }));
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(
                        crate::components::outlined_surface(div(), theme)
                            .w_full()
                            .rounded(px(crate::theme::CONTROL_RADIUS))
                            .child(scroll_region_y("update-notes", &self.notes_scroll, notes)),
                    )
                    .children(found.resets_data.then(|| {
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .text_center()
                            .child(
                                "This update starts with fresh data. Hull keeps your current data as a backup.",
                            )
                    }))
            }))
            .child(button)
            .children(
                (downloading && progress.received > 0).then(|| download_progress(progress, &theme)),
            )
    }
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

fn download_progress(progress: DownloadProgress, theme: &crate::theme::Theme) -> impl IntoElement {
    let (fraction, caption) = download_caption(progress);
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(spacing::XS))
        .children(fraction.map(|fraction| {
            div()
                .w(px(PROGRESS_BAR_WIDTH))
                .h(px(4.))
                .rounded_full()
                .overflow_hidden()
                .bg(theme.border)
                .child(div().h_full().w(relative(fraction)).bg(theme.accent))
        }))
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(caption),
        )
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let release = self.updater.read(cx).current();
        // Centered while everything fits; scrolls when release notes, the backup notice and
        // download progress outgrow the window.
        let column = div()
            .size_full()
            .py(px(spacing::LG))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(img(self.icon.clone()).w(px(88.)).h(px(88.)))
            .child(
                div()
                    .text_size(px(TITLE_SIZE + 7.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.hull_theme().text)
                    .child("Hull"),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(cx.hull_theme().text_muted)
                    .child("Coordinate AI agent teams in one native workspace."),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(cx.hull_theme().text_faint)
                    .child(format!(
                        "Version {}",
                        release.map_or(env!("CARGO_PKG_VERSION"), display_version)
                    )),
            )
            .children(release.map(|current| self.render_updates(current, cx)))
            .child(self.render_cli(cx));
        div()
            .size_full()
            .bg(cx.hull_theme().bg)
            .child(scroll_region_y("about", &self.window_scroll, column))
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

    fn open_about(release: Option<&'static str>, cx: &mut TestAppContext) -> VisualTestContext {
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            let updater = cx.new(|_| Updater::new(release));
            cx.set_global(UpdaterGlobal(updater));
        });
        let opening =
            cx.update(|cx| cx.open_window(Default::default(), |_, cx| cx.new(AboutWindow::new)));
        let window = cx
            .foreground_executor()
            .block_test(opening)
            .expect("About window opens");
        let window = VisualTestContext::from_window(window.into(), cx);
        window.run_until_parked();
        window
    }

    #[gpui::test]
    fn release_builds_offer_update_checks_and_development_builds_do_not(cx: &mut TestAppContext) {
        let mut release = open_about(Some("v0.1.0-alpha.5"), cx);
        assert!(release.debug_bounds("about-updates").is_some());
        let mut development = open_about(None, cx);
        assert!(development.debug_bounds("about-updates").is_none());
    }

    #[gpui::test]
    fn a_short_window_scrolls_to_the_command_line_with_padding_beneath(cx: &mut TestAppContext) {
        use gpui::{Modifiers, ScrollDelta, ScrollEvent, point, size};
        let mut window = open_about(Some("v0.1.0-alpha.5"), cx);
        let height = px(260.);
        window.simulate_resize(size(px(440.), height));
        window.run_until_parked();
        let before = window.debug_bounds("about-cli").expect("command line row");
        assert!(
            before.bottom() > height,
            "the column overflows a short window"
        );
        window.simulate_event(ScrollEvent {
            position: point(px(220.), px(130.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-10000.))),
            modifiers: Modifiers::default(),
            ..Default::default()
        });
        window.run_until_parked();
        let after = window.debug_bounds("about-cli").expect("command line row");
        assert_eq!(after.bottom(), height - px(spacing::LG));
    }
}
