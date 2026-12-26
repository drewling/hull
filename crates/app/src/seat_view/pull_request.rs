//! The seat's checkout: the header chips for its unfinished changes and its branch's GitHub pull
//! request, and the branch row Project files shows above the changes.

use gpui::{Context, IntoElement as _, div, prelude::*, px};
use hull_runtime::{PullRequest, PullRequestReview, PullRequestState};

use crate::theme::ActiveHullTheme as _;
use crate::theme::{ICON_SIZE, META_SIZE, spacing};

use super::SeatView;
use super::file_preview::{CheckoutRow, GitStep};

const TITLE_MAX_WIDTH: f32 = 200.0;
/// `Theme::seat_tones` is blue, teal, violet, orange, rose; a merged pull request takes violet.
const MERGED_TONE: usize = 2;

impl SeatView {
    /// Looks the seat's checkout up again, dropping whatever was shown and any lookup still
    /// running, so an answer for an earlier seat, branch or visit never replaces it.
    pub(super) fn refresh_checkout(&mut self, cx: &mut Context<Self>) {
        self.pull_request = None;
        self.pull_request_known = false;
        self.uncommitted = 0;
        self.checkout = None;
        self.sync_checkout_row(cx);
        self.look_up_uncommitted(cx);
        self.look_up_pull_request(cx);
        cx.notify();
    }

    /// Replaces the shown pull request once the new answer arrives. A finished turn may have
    /// switched branches or opened one.
    pub(super) fn look_up_pull_request(&mut self, cx: &mut Context<Self>) {
        self.pull_request_task = None;
        // Until this answers, a pull request may exist that the last answer did not know.
        self.pull_request_known = false;
        self.sync_checkout_row(cx);
        if let (Some(project), true) = (self.target.project, self.active) {
            let (data, seat) = (self.data.clone(), self.target.seat);
            self.pull_request_task = Some(cx.spawn(async move |this, cx| {
                let lookup = data.seat_pull_request(project, seat).await;
                this.update(cx, |this, cx| {
                    this.pull_request_known = lookup.is_ok();
                    this.pull_request = lookup.ok().flatten();
                    this.sync_checkout_row(cx);
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    /// Counts the files Git reports as changed in the seat's folders. It shows nothing rather
    /// than a partial count when a folder cannot be read.
    pub(super) fn look_up_uncommitted(&mut self, cx: &mut Context<Self>) {
        self.uncommitted_task = None;
        if let (Some(project), true) = (self.target.project, self.active) {
            let (data, seat) = (self.data.clone(), self.target.seat);
            self.uncommitted_task = Some(cx.spawn(async move |this, cx| {
                let paths = async {
                    let folders = data.seat_folders((project, seat)).await?;
                    // One file can sit under two of the project's folders.
                    let mut paths = std::collections::BTreeSet::new();
                    for folder in folders.folders() {
                        let changes = data.git_file_changes(folder.root.clone()).await?;
                        paths.extend(
                            changes
                                .into_iter()
                                .map(|change| folder.root.join(change.path)),
                        );
                    }
                    Ok::<_, String>(paths)
                };
                let paths = paths
                    .await
                    .inspect_err(|error| tracing::debug!(%error, "no change count to show"));
                let checkout = data.seat_git_checkout(project, seat).await;
                this.update(cx, |this, cx| {
                    this.uncommitted = paths.map_or(0, |paths| paths.len());
                    this.checkout = checkout;
                    this.sync_checkout_row(cx);
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    /// Hands Project files the branch and the one Git step that comes next.
    pub(super) fn sync_checkout_row(&mut self, cx: &mut Context<Self>) {
        let idle = self.active_run().is_none() && !self.composer_sending;
        let row = self.checkout.as_ref().map(|checkout| {
            let no_pull_request = self.pull_request_known && self.pull_request.is_none();
            let step = next_step(checkout, no_pull_request).filter(|_| idle);
            CheckoutRow {
                branch: crate::format::without_control_and_bidi(&checkout.branch).into(),
                unpushed: checkout.unpushed,
                step,
            }
        });
        self.file_preview
            .update(cx, |preview, cx| preview.set_checkout(row, cx));
    }

    pub(super) fn render_uncommitted(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let unpushed = self
            .checkout
            .as_ref()
            .map_or(0, |checkout| checkout.unpushed);
        let (label, tooltip) = match (self.uncommitted, unpushed) {
            (0, 0) => return None,
            (0, count) => (format!("{count} to push"), "Show unpushed commits"),
            (1, _) => ("1 change".to_owned(), "Show uncommitted changes"),
            (count, _) => (format!("{count} changes"), "Show uncommitted changes"),
        };
        let theme = cx.hull_theme();
        Some(
            crate::components::action_button(
                "seat-changes",
                crate::components::ActionVariant::Plain,
                crate::components::ActionSize::Small,
            )
            .flex_shrink_0()
            .accessibility_label(format!("{tooltip}: {label}"))
            .tooltip(tooltip)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .px(px(spacing::XS))
                    .child(
                        gpui::svg()
                            .path("seat/git-compare.svg")
                            .size(px(ICON_SIZE))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(META_SIZE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(label),
                    ),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                // Closing the panel returns focus to the Project files button. An open panel
                // hides that button and already holds focus.
                if !this.file_preview.read(cx).is_open() {
                    this.files_focus.focus(window, cx);
                }
                // Changes made outside Hull are only seen when asked for.
                this.look_up_uncommitted(cx);
                this.file_preview
                    .update(cx, |preview, cx| preview.open_changes(window, cx));
            }))
            .into_any_element(),
        )
    }

    pub(super) fn render_pull_request(
        &self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let pull_request = self.pull_request.as_ref()?;
        let theme = cx.hull_theme();
        // A narrow header keeps its room for the seat name; the tooltip still has the title.
        let narrow = window.bounds().size.width < px(crate::theme::NARROW_WINDOW_BREAKPOINT);
        let label = |text: String, color| {
            div()
                .flex_none()
                .text_size(px(META_SIZE))
                .text_color(color)
                .child(text)
        };
        let title = crate::format::without_control_and_bidi(&pull_request.title);
        let (tone, state) = match pull_request.state {
            PullRequestState::Open => (theme.status_running, "Open"),
            PullRequestState::Draft => (theme.text_faint, "Draft"),
            PullRequestState::Merged => {
                (crate::seat_symbol::seat_tone(&theme, MERGED_TONE), "Merged")
            }
            PullRequestState::Closed => (theme.status_error, "Closed"),
        };
        let attention = if pull_request.checks.failed > 0 {
            Some("Checks failing")
        } else if pull_request.review == Some(PullRequestReview::ChangesRequested) {
            Some("Changes requested")
        } else {
            None
        };
        let description = describe(pull_request, &title, state);
        let url = pull_request.url.clone();
        Some(
            crate::components::action_button(
                "seat-pull-request",
                crate::components::ActionVariant::Plain,
                crate::components::ActionSize::Small,
            )
            .flex_shrink_0()
            .accessibility_label(format!("Open pull request on GitHub: {description}"))
            .tooltip(format!("Open on GitHub: {description}"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .px(px(spacing::XS))
                    .child(
                        gpui::svg()
                            .path("seat/git-pull-request.svg")
                            .size(px(ICON_SIZE))
                            .flex_none()
                            .text_color(tone),
                    )
                    .child(
                        label(format!("#{}", pull_request.number), theme.text)
                            .font_weight(gpui::FontWeight::MEDIUM),
                    )
                    .children((!narrow).then(|| {
                        div()
                            .debug_selector(|| "seat-pull-request-title".into())
                            .max_w(px(TITLE_MAX_WIDTH))
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(title)
                    }))
                    .child(label(state.to_owned(), theme.text_muted))
                    .children(attention.map(|text| label(text.to_owned(), theme.status_error))),
            )
            .on_click(move |_, _, cx| {
                crate::transcript::links::open_browser(url.clone(), cx);
            })
            .into_any_element(),
        )
    }
}

fn next_step(checkout: &hull_runtime::GitCheckout, no_pull_request: bool) -> Option<GitStep> {
    // Unknown is not clean: offer nothing over work Git could not read.
    if checkout.uncommitted? {
        Some(GitStep::Commit)
    } else if checkout.unpushed > 0 {
        Some(GitStep::Push)
    } else {
        (checkout.ahead_of_default && no_pull_request).then_some(GitStep::OpenPullRequest)
    }
}

/// One line for the tooltip and the accessible name: title, branch, state, review and checks.
fn describe(pull_request: &PullRequest, title: &str, state: &str) -> String {
    let mut text = format!(
        "#{} {title}. Branch {}. {state}.",
        pull_request.number,
        crate::format::without_control_and_bidi(&pull_request.branch),
    );
    match pull_request.review {
        Some(PullRequestReview::Approved) => text.push_str(" Approved."),
        Some(PullRequestReview::ChangesRequested) => text.push_str(" Changes requested."),
        Some(PullRequestReview::ReviewRequired) => text.push_str(" Review required."),
        None => {}
    }
    let checks = pull_request.checks;
    let counts: Vec<String> = [
        (checks.failed, "failed"),
        (checks.pending, "pending"),
        (checks.passed, "passed"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, word)| format!("{count} {word}"))
    .collect();
    if !counts.is_empty() {
        text.push_str(&format!(" Checks: {}.", counts.join(", ")));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_one_step_at_a_time_from_commit_to_pull_request() {
        let mut checkout = hull_runtime::GitCheckout {
            branch: "work".into(),
            uncommitted: Some(true),
            unpushed: 1,
            ahead_of_default: true,
        };
        assert_eq!(next_step(&checkout, true), Some(GitStep::Commit));
        checkout.uncommitted = None;
        assert_eq!(next_step(&checkout, true), None);
        checkout.uncommitted = Some(false);
        assert_eq!(next_step(&checkout, true), Some(GitStep::Push));
        checkout.unpushed = 0;
        assert_eq!(next_step(&checkout, true), Some(GitStep::OpenPullRequest));
        assert_eq!(next_step(&checkout, false), None);
        checkout.ahead_of_default = false;
        assert_eq!(next_step(&checkout, true), None);
    }
}
