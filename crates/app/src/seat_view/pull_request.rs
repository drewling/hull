//! The header chip for the GitHub pull request of the branch the seat's checkout is on.

use gpui::{Context, IntoElement as _, div, prelude::*, px};
use hull_runtime::{PullRequest, PullRequestLookup, PullRequestReview, PullRequestState};

use crate::theme::ActiveHullTheme as _;
use crate::theme::{INLINE_ICON_SIZE, META_SIZE, spacing};

use super::SeatView;

const TITLE_MAX_WIDTH: f32 = 200.0;
/// `Theme::seat_tones` is blue, teal, violet, orange, rose; a merged pull request takes violet.
const MERGED_TONE: usize = 2;

impl SeatView {
    /// Looks the pull request up again for this seat, dropping whatever was shown and any lookup
    /// still running, so an answer for an earlier seat, branch or visit never replaces it.
    pub(super) fn refresh_pull_request(&mut self, cx: &mut Context<Self>) {
        self.pull_request = None;
        self.look_up_pull_request(cx);
        cx.notify();
    }

    /// Replaces the shown pull request once the new answer arrives. A finished turn may have
    /// switched branches or opened one.
    pub(super) fn look_up_pull_request(&mut self, cx: &mut Context<Self>) {
        self.pull_request_task = None;
        if let (Some(project), true) = (self.target.project, self.active) {
            let (data, seat) = (self.data.clone(), self.target.seat);
            self.pull_request_task = Some(cx.spawn(async move |this, cx| {
                let lookup = data.seat_pull_request(project, seat).await;
                this.update(cx, |this, cx| {
                    this.pull_request = Some(lookup);
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    pub(super) fn render_pull_request(
        &self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let theme = cx.hull_theme();
        // A narrow header keeps its room for the seat name; the tooltip still has the title.
        let narrow = window.bounds().size.width < px(crate::theme::NARROW_WINDOW_BREAKPOINT);
        let icon = |tone| {
            gpui::svg()
                .path("seat/git-pull-request.svg")
                .size(px(INLINE_ICON_SIZE))
                .flex_none()
                .text_color(tone)
        };
        let label = |text: String, color| {
            div()
                .flex_none()
                .text_size(px(META_SIZE))
                .text_color(color)
                .child(text)
        };
        let row = || {
            div()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .px(px(spacing::XS))
        };
        match self.pull_request.as_ref()? {
            PullRequestLookup::Found(pull_request) => {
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
                        crate::components::ActionVariant::Quiet,
                        crate::components::ActionSize::Small,
                    )
                    .flex_shrink_0()
                    .accessibility_label(format!("Open pull request on GitHub: {description}"))
                    .tooltip(format!("Open on GitHub: {description}"))
                    .child(
                        row()
                            .child(icon(tone))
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
                            .children(
                                attention.map(|text| label(text.to_owned(), theme.status_error)),
                            ),
                    )
                    .on_click(move |_, _, cx| {
                        crate::transcript::links::open_browser(url.clone(), cx);
                    })
                    .into_any_element(),
                )
            }
            PullRequestLookup::NoPullRequest => Some(
                row()
                    .flex_none()
                    .child(icon(theme.text_faint))
                    .child(label("No pull request".into(), theme.text_muted))
                    .into_any_element(),
            ),
            PullRequestLookup::Unavailable(reason) => {
                let reason = crate::format::without_control_and_bidi(reason);
                Some(
                    crate::components::action_button(
                        "seat-pull-request",
                        crate::components::ActionVariant::Quiet,
                        crate::components::ActionSize::Small,
                    )
                    .flex_shrink_0()
                    .accessibility_label(format!(
                        "GitHub unavailable. {reason} Check pull request again"
                    ))
                    .tooltip(format!("{reason} Click to check again."))
                    .child(
                        row()
                            .child(icon(theme.text_faint))
                            .child(label("GitHub unavailable".into(), theme.text_muted)),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_pull_request(cx)))
                    .into_any_element(),
                )
            }
            PullRequestLookup::NotApplicable => None,
        }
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
    use crate::seat_view::{
        SeatView, SeatViewTarget,
        tests::{SeatViewFocusHarness, catalog::scripted_model_fixture},
    };
    use gpui::{px, size};
    use hull_runtime::PullRequestLookup;

    /// Without a login shell the lookup answers Unavailable, which is enough to see the chip come
    /// and go: it clears at once on a seat change and shows only the new seat's answer.
    #[gpui::test]
    fn switching_seats_clears_the_pull_request_until_the_new_answer(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        cx.update(crate::theme::init_test_app);
        let root = tempfile::tempdir().unwrap();
        let executor = tokio::runtime::Runtime::new().unwrap();
        let provider = std::sync::Arc::new(hull_runtime::testing::ScriptedProvider::new(vec![]));
        let (runtime, data, target, seat, _) =
            scripted_model_fixture(root.path(), &executor, provider);
        let other = SeatViewTarget {
            seat: hull_core::SeatId::new(),
            ..target
        };
        let project = target.project.unwrap();
        executor
            .block_on(runtime.create_seat(project, other.seat, "Other".into(), "other".into()))
            .unwrap();
        let other_seat = executor
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap()
            .seats
            .into_iter()
            .find(|seat| seat.seat == other.seat)
            .unwrap();
        let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
            view: SeatView::new(
                data.host_data(),
                target,
                Some((data.clone(), seat)),
                window,
                cx,
            )
            .unwrap(),
        });
        window.simulate_resize(size(px(1000.), px(700.)));
        let view = window.update(|_, cx| harness.read(cx).view.clone());
        let answered = |window: &mut gpui::VisualTestContext| {
            // The lookup runs on the Tokio host, so poll until it has answered.
            for _ in 0..500 {
                window.run_until_parked();
                if view.read_with(window, |view, _| view.pull_request.is_some()) {
                    return;
                }
                std::thread::yield_now();
            }
            panic!("the pull request lookup never answered");
        };
        assert!(view.read_with(window, |view, _| view.pull_request.is_none()));
        answered(window);
        assert!(matches!(
            view.read_with(window, |view, _| view.pull_request.clone()),
            Some(PullRequestLookup::Unavailable(_))
        ));

        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.set_target(
                    data.host_data(),
                    other,
                    Some((data.clone(), other_seat)),
                    window,
                    cx,
                )
                .unwrap();
            })
        });
        assert!(view.read_with(window, |view, _| view.pull_request.is_none()));
        answered(window);

        view.update(window, |view, cx| {
            view.pull_request = Some(PullRequestLookup::Found(hull_runtime::PullRequest {
                number: 7,
                title: "A long pull request title that fills its space".into(),
                branch: "feat/seven".into(),
                url: "https://github.com/example/repo/pull/7".into(),
                state: hull_runtime::PullRequestState::Open,
                review: None,
                checks: hull_runtime::PullRequestChecks::default(),
            }));
            cx.notify();
        });
        for (width, titled) in [(1000., true), (760., false)] {
            window.simulate_resize(size(px(width), px(700.)));
            window.run_until_parked();
            assert_eq!(
                window.debug_bounds("seat-pull-request-title").is_some(),
                titled,
                "a {width} pt window leaves the title to the tooltip when narrow"
            );
        }
    }
}
