use super::*;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::theme::ActiveHullTheme as _;
use crate::theme::{BODY_SIZE, META_SIZE, spacing};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, WindowExt as _,
    dialog::{DialogAction, DialogFooter},
    h_flex,
    input::Input,
};
use hull_runtime::skills::discovery::{
    GitHubSkillCandidate, GitHubSkillRepository, GitHubSkillRepositoryId, GitHubSkillScan,
    GitHubSkillScanIssue, GitHubSkillScanStatus,
};

const ADD_AND_SCAN_WIDTH: f32 = 132.0;

impl Render for DiscoverSkillsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.filter.read(cx).value().to_string();
        let candidates = self.filtered_candidates(&query);
        let no_sources = self
            .repositories
            .as_ref()
            .is_some_and(|repositories| repositories.sources.is_empty());
        let has_scans = !self.scans.is_empty();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::MD))
            .child(render_heading(self, cx))
            .child(render_toolbar(self, cx))
            .when_some(self.error.clone(), |page, error| {
                page.child(crate::components::error_message(
                    "discover-skills-error".into(),
                    error.into(),
                    cx,
                ))
            })
            .when(self.loading && self.repositories.is_none(), |page| {
                page.child(
                    crate::components::loading_state("Loading repositories…", cx)
                        .id("discover-repositories-loading")
                        .role(gpui::Role::Status)
                        .aria_label("Loading repositories…"),
                )
            })
            .when(!self.loading && self.repositories.is_none(), |page| {
                page.child("Connect Hull to discover skills.")
            })
            .when(no_sources, |page| {
                page.child(render_empty_repositories(self, cx))
            })
            .when(
                self.repositories.is_some() && !no_sources && !has_scans,
                |page| page.child(render_no_scans(cx)),
            )
            .when(has_scans, |page| {
                page.child(render_scan_statuses(self, window, cx))
                    .child(render_candidates(self, candidates, &self.scans, cx))
            })
            .into_any_element()
    }
}

fn render_heading(
    view: &DiscoverSkillsView,
    cx: &mut Context<DiscoverSkillsView>,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let weak = cx.weak_entity();
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(spacing::LG))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .child(
                    div()
                        .text_size(px(crate::theme::PAGE_TITLE_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("Discover skills"),
                )
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("Browse skills from the GitHub repositories you add."),
                ),
        )
        .child(
            action_button(
                "back-to-skills",
                ActionVariant::Outline,
                ActionSize::Default,
            )
            .label("Back to skills")
            .disabled(view.install_in_flight())
            .on_click(move |_, _, cx| {
                weak.update(cx, |view, cx| view.back_to_skills(cx)).ok();
            }),
        )
}

fn render_toolbar(
    view: &DiscoverSkillsView,
    cx: &mut Context<DiscoverSkillsView>,
) -> impl IntoElement {
    let can_manage = view.data.is_some() && !view.loading && view.repositories.is_some();
    let can_add = can_manage && !view.busy;
    const SEARCH_INLINE_WIDTH: f32 = 320.0;
    h_flex()
        .w_full()
        .mt(px(spacing::XXXS))
        .flex_wrap()
        .items_center()
        .gap(px(spacing::SM))
        .child(
            div()
                .flex_grow_1()
                .flex_basis(px(SEARCH_INLINE_WIDTH))
                .min_w_0()
                .max_w_full()
                .child(crate::components::search_input(
                    Input::new(&view.filter),
                    cx,
                )),
        )
        .child(
            h_flex()
                .flex_none()
                .max_w_full()
                .flex_wrap()
                .gap(px(spacing::SM))
                .child(render_manage_button(view, can_manage, cx))
                .child(render_add_dialog(view, can_add, cx)),
        )
}

fn render_empty_repositories(
    view: &DiscoverSkillsView,
    cx: &mut Context<DiscoverSkillsView>,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let suggestions = view
        .repositories
        .as_ref()
        .map_or_else(Vec::new, |repositories| repositories.suggestions.clone());
    let can_add = view.data.is_some() && !view.busy;
    let has_suggestions = !suggestions.is_empty();
    let rows = suggestions.iter().map(|suggestion| {
        render_suggestion(
            &suggestion.id,
            cx.weak_entity(),
            view.install_context.clone(),
            can_add,
            theme,
        )
    });
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::MD))
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("No repositories added"),
        )
        .child(
            div()
                .text_color(theme.text_muted)
                .child("Add a public GitHub repository to find skills."),
        )
        .when(has_suggestions, |empty| {
            empty
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child("Suggested repositories"),
                )
                .child(super::super::render::skill_list(rows, theme))
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Suggestions are added only when you choose Add and scan."),
                )
        })
        .into_any_element()
}

fn render_suggestion(
    id: &GitHubSkillRepositoryId,
    weak: WeakEntity<DiscoverSkillsView>,
    context: tokio_util::sync::CancellationToken,
    enabled: bool,
    theme: crate::theme::Theme,
) -> AnyElement {
    let label = format!("{}/{}", id.owner, id.repo);
    let click_id = id.clone();
    h_flex()
        .w_full()
        .items_center()
        .gap(px(spacing::MD))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .border_b_1()
        .border_color(theme.border)
        .child(div().flex_1().child(label))
        .child(
            action_button(
                format!("add-suggested-repository-{}-{}", id.owner, id.repo),
                ActionVariant::Outline,
                ActionSize::Default,
            )
            .label("Add and scan")
            .disabled(!enabled)
            .on_click(move |_, window, cx| {
                weak.update(cx, |view, cx| {
                    if enabled
                        && !context.is_cancelled()
                        && view.data.is_some()
                        && !view.busy
                        && view.repositories.as_ref().is_some_and(|repositories| {
                            repositories.sources.is_empty()
                                && repositories
                                    .suggestions
                                    .iter()
                                    .any(|item| item.id == click_id)
                        })
                    {
                        view.add_suggestion(&click_id, window, cx);
                    }
                })
                .ok();
            }),
        )
        .into_any_element()
}

fn render_no_scans(cx: &mut Context<DiscoverSkillsView>) -> impl IntoElement {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child("No scans yet"),
        )
        .child(
            div()
                .text_color(theme.text_muted)
                .child("Use Manage repositories to scan a repository when you are ready."),
        )
}

fn render_scan_statuses(
    view: &DiscoverSkillsView,
    window: &Window,
    cx: &Context<DiscoverSkillsView>,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let incomplete = view
        .scans
        .iter()
        .filter_map(|scan| match scan.status {
            GitHubSkillScanStatus::Complete => None,
            GitHubSkillScanStatus::Incomplete(issue) => Some((scan, issue)),
        })
        .collect::<Vec<_>>();
    if incomplete.is_empty() {
        return div().into_any_element();
    }
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .children(incomplete.into_iter().map(|(scan, issue)| {
            use crate::toast_stack::ToastWindowExt as _;
            let repository = scan.repository.id.clone();
            let context = view.install_context.clone();
            let key = format!("{}/{}", repository.owner, repository.repo);
            let show_retry =
                !window.has_toast1::<super::scan_feedback::PartialSkillScan>(key.clone(), cx);
            let message = format!(
                "{} scan incomplete: {} Returned candidates are available; more skills may exist.",
                repository_label(&scan.repository),
                scan_issue_text(issue),
            );
            div()
                .text_color(theme.status_waiting)
                .child(
                    div()
                        .id(format!("incomplete-scan-status-{key}"))
                        .role(gpui::Role::Status)
                        .aria_label(message.clone())
                        .child(message),
                )
                .when(show_retry, |row| {
                    row.child(
                        crate::components::action_button(
                            format!("retry-incomplete-scan-{key}"),
                            crate::components::ActionVariant::Outline,
                            crate::components::ActionSize::Small,
                        )
                        .label("Retry")
                        .disabled(view.busy)
                        .on_click(cx.listener(
                            move |view, _, window, cx| {
                                if !context.is_cancelled()
                                    && !view.busy
                                    && !window.has_toast1::<super::scan_feedback::PartialSkillScan>(
                                        key.clone(),
                                        cx,
                                    )
                                    && view.scans.iter().any(|scan| {
                                        scan.repository.id == repository
                                            && matches!(
                                                scan.status,
                                                GitHubSkillScanStatus::Incomplete(_)
                                            )
                                    })
                                {
                                    view.scan_repository(repository.clone(), window, cx);
                                }
                            },
                        )),
                    )
                })
        }))
        .into_any_element()
}

fn render_candidates(
    view: &DiscoverSkillsView,
    candidates: Vec<GitHubSkillCandidate>,
    scans: &[GitHubSkillScan],
    cx: &mut Context<DiscoverSkillsView>,
) -> AnyElement {
    let theme = cx.hull_theme();
    if candidates.is_empty() {
        let complete = scans
            .iter()
            .all(|scan| scan.status == GitHubSkillScanStatus::Complete);
        let message = if complete {
            "No skills found in scanned repositories."
        } else {
            "No candidates were returned. Results may be incomplete."
        };
        return div()
            .w_full()
            .text_color(theme.text_muted)
            .child(message)
            .into_any_element();
    }
    super::super::render::skill_list(
        candidates
            .into_iter()
            .map(|candidate| render_candidate(view, &candidate, theme, cx)),
        theme,
    )
    .into_any_element()
}

fn render_candidate(
    view: &DiscoverSkillsView,
    candidate: &GitHubSkillCandidate,
    theme: crate::theme::Theme,
    cx: &mut Context<DiscoverSkillsView>,
) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .gap(px(spacing::MD))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .border_b_1()
        .border_color(theme.border)
        .child(super::super::render::skill_icon(theme))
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
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(safe_text(&candidate.name)),
                )
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(safe_text(&candidate.description)),
                )
                .child(super::install::render_candidate_metadata(
                    candidate, theme, false,
                )),
        )
        .child(super::install::render_candidate_install_dialog(
            view, candidate, cx,
        ))
        .into_any_element()
}

fn render_add_dialog(
    view: &DiscoverSkillsView,
    enabled: bool,
    cx: &mut Context<DiscoverSkillsView>,
) -> impl IntoElement {
    let border = cx.hull_theme().border;
    let context = view.install_context.clone();
    action_button(
        "add-github-repository",
        ActionVariant::Outline,
        ActionSize::Default,
    )
    .label("Add repository")
    .when(enabled, |button| button.border_color(border))
    .disabled(!enabled)
    .on_click(cx.listener(move |view, _, window, cx| {
        if !context.is_cancelled()
            && view.data.is_some()
            && !view.loading
            && view.repositories.is_some()
            && !view.busy
        {
            view.open_add_repository_dialog(window, cx);
        }
    }))
}

impl DiscoverSkillsView {
    fn open_add_repository_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let input = self.repository_input.clone();
        let host = self.data.clone();
        let project = self.project;
        let context = self.install_context.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            let host = host.clone();
            let context = context.clone();
            let current = move |view: &DiscoverSkillsView| {
                !context.is_cancelled()
                    && view.project == project
                    && host.as_ref().is_some_and(|host| {
                        view.data.as_ref().is_some_and(|data| data.same_host(host))
                    })
                    && !view.loading
                    && view.repositories.is_some()
                    && !view.busy
            };
            let enabled = weak.upgrade().is_some_and(|view| current(view.read(cx)));
            let action_current = current.clone();
            let can_add = enabled && !input.read(cx).value().trim().is_empty();
            let action_input = input.clone();
            let action_weak = weak.clone();
            let content = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::MD))
                .child(
                    div()
                        .text_color(cx.hull_theme().text_muted)
                        .child("Add a public GitHub repository to scan for skills."),
                )
                .child(div().text_size(px(BODY_SIZE)).child("Repository"))
                .child(gpui::Styled::h(
                    Input::new(&input).w_full(),
                    px(crate::theme::CONTROL_HEIGHT),
                ))
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(cx.hull_theme().text_muted)
                        .child("For example, anthropics/skills"),
                );
            let cancel = crate::components::dialog_close_action("Cancel");
            let add = action_button(
                "confirm-add-github-repository",
                ActionVariant::Outline,
                ActionSize::Default,
            )
            .label("Add and scan")
            .w(px(ADD_AND_SCAN_WIDTH))
            .disabled(!can_add);
            dialog
                .title("Add repository")
                .width(px(crate::components::DIALOG_WIDTH))
                .child(content)
                .footer(
                    DialogFooter::new()
                        .child(cancel)
                        .child(DialogAction::new().child(add)),
                )
                .on_ok(move |_, window, cx| {
                    let repository = action_input.read(cx).value().trim().to_owned();
                    if repository.is_empty() || !enabled {
                        return false;
                    }
                    action_weak
                        .update(cx, |view, cx| {
                            if !action_current(view) {
                                return false;
                            }
                            view.add_and_scan(repository, window, cx);
                            true
                        })
                        .unwrap_or(false)
                })
        });
    }
}

fn render_manage_button(
    view: &DiscoverSkillsView,
    enabled: bool,
    cx: &Context<DiscoverSkillsView>,
) -> impl IntoElement {
    let weak = cx.weak_entity();
    let context = view.install_context.clone();
    action_button(
        "manage-github-repositories",
        ActionVariant::Outline,
        ActionSize::Default,
    )
    .label("Manage repositories")
    .disabled(!enabled)
    .on_click(move |_, window, cx| {
        if context.is_cancelled()
            || !weak.upgrade().is_some_and(|view| {
                let view = view.read(cx);
                view.data.is_some() && !view.loading && view.repositories.is_some()
            })
        {
            return;
        }
        let weak = weak.clone();
        let context = context.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            let theme = cx.hull_theme();
            let current = !context.is_cancelled();
            let rows = weak
                .upgrade()
                .filter(|_| current)
                .map_or_else(Vec::new, |view| {
                    let view = view.read(cx);
                    view.repositories
                        .iter()
                        .flat_map(|repositories| &repositories.sources)
                        .map(|source| render_repository_row(source, view, weak.clone(), theme))
                        .collect::<Vec<_>>()
                });
            let empty = rows.is_empty();
            dialog
                .title("Repositories")
                .width(px(crate::components::STANDARD_DIALOG_WIDTH))
                .close_button(false)
                .child(
                    div()
                        .text_color(theme.text_muted)
                        .child("Skills are discovered from repositories you add."),
                )
                .when(current && empty, |dialog| {
                    dialog.child("No repositories added yet.")
                })
                .when(!current, |dialog| {
                    dialog.child("Reopen repositories for the current project.")
                })
                .children(rows)
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Removing a repository stops future scans. Installed skills stay."),
                )
                .footer(DialogFooter::new().child(crate::components::dialog_close_action("Done")))
        });
    })
}

fn render_repository_row(
    repository: &GitHubSkillRepository,
    view: &DiscoverSkillsView,
    weak: WeakEntity<DiscoverSkillsView>,
    theme: crate::theme::Theme,
) -> AnyElement {
    let id = repository.id.clone();
    let remove_id = id.clone();
    let host = view.data.clone();
    let project = view.project;
    let context = view.install_context.clone();
    let current = move |view: &DiscoverSkillsView, id: &GitHubSkillRepositoryId| {
        !context.is_cancelled()
            && !view.busy
            && view.project == project
            && host
                .as_ref()
                .is_some_and(|host| view.data.as_ref().is_some_and(|data| data.same_host(host)))
            && view.repositories.as_ref().is_some_and(|repositories| {
                repositories.sources.iter().any(|source| &source.id == id)
            })
    };
    let scan_current = current.clone();
    let scan_status = view
        .scans
        .iter()
        .find(|scan| scan.repository.id == id)
        .map(scan_status_text)
        .unwrap_or_else(|| "Not scanned".to_owned());
    let scan_weak = weak.clone();
    let remove_weak = weak;
    h_flex()
        .w_full()
        .items_center()
        .gap(px(spacing::SM))
        .px(px(spacing::SM))
        .py(px(spacing::SM))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(spacing::XXXS))
                .child(format!("{}/{}", id.owner, id.repo))
                .child(div().text_size(px(META_SIZE)).child(scan_status)),
        )
        .child(
            action_button(
                format!("scan-github-repository-{}-{}", id.owner, id.repo),
                ActionVariant::Icon,
                ActionSize::Small,
            )
            .icon(gpui_kit::assets::IconName::RefreshCw)
            .accessibility_label("Scan")
            .tooltip(format!("Scan {}", repository_label(repository)))
            .disabled(view.busy)
            .on_click(move |_, window, cx| {
                let id = id.clone();
                scan_weak
                    .update(cx, |view, cx| {
                        if scan_current(view, &id) {
                            view.scan_repository(id, window, cx);
                        }
                    })
                    .ok();
            }),
        )
        .child(
            action_button(
                format!(
                    "remove-github-repository-{}-{}",
                    remove_id.owner, remove_id.repo
                ),
                ActionVariant::Icon,
                ActionSize::Small,
            )
            .icon(gpui_kit::assets::IconName::CircleMinus)
            .accessibility_label("Remove")
            .tooltip(format!("Remove {}", repository_label(repository)))
            .disabled(view.busy)
            .on_click(move |_, _, cx| {
                let id = remove_id.clone();
                remove_weak
                    .update(cx, |view, cx| {
                        if current(view, &id) {
                            view.remove_repository(id, cx);
                        }
                    })
                    .ok();
            }),
        )
        .into_any_element()
}

fn repository_label(repository: &GitHubSkillRepository) -> String {
    format!("{}/{}", repository.id.owner, repository.id.repo)
}

fn scan_status_text(scan: &GitHubSkillScan) -> String {
    match scan.status {
        GitHubSkillScanStatus::Complete => format!("Complete · {} skills", scan.candidates.len()),
        GitHubSkillScanStatus::Incomplete(issue) => format!(
            "Incomplete · {} returned · {}",
            scan.candidates.len(),
            scan_issue_text(issue)
        ),
    }
}

fn scan_issue_text(issue: GitHubSkillScanIssue) -> &'static str {
    match issue {
        GitHubSkillScanIssue::SourceNotAdded => "repository is no longer registered.",
        GitHubSkillScanIssue::NotFoundOrUnavailable => {
            "repository was not found or is unavailable."
        }
        GitHubSkillScanIssue::AccessDenied => "GitHub denied access.",
        GitHubSkillScanIssue::RateLimited => "GitHub rate-limited the request; try again later.",
        GitHubSkillScanIssue::ServiceUnavailable => "GitHub is temporarily unavailable.",
        GitHubSkillScanIssue::NetworkUnavailable => "the network is unavailable.",
        GitHubSkillScanIssue::RequestTimedOut => "the GitHub request timed out.",
        GitHubSkillScanIssue::InvalidResponse => "GitHub returned an invalid response.",
        GitHubSkillScanIssue::ResponseTooLarge => "the response exceeded the scan limit.",
        GitHubSkillScanIssue::TreeTruncated => "the repository file tree was truncated.",
        GitHubSkillScanIssue::SkillEntryLimitExceeded => "the skill entry limit was reached.",
        GitHubSkillScanIssue::MetadataLimitExceeded => "the metadata size limit was reached.",
        GitHubSkillScanIssue::UnsafeRepositoryPath => "an unsafe repository path was found.",
        GitHubSkillScanIssue::SkillDefinitionInvalid => "a skill definition was invalid.",
        GitHubSkillScanIssue::UnsafePackage => "a candidate package contains unsafe paths.",
        GitHubSkillScanIssue::PackageLimitExceeded => "a candidate package exceeded size limits.",
        GitHubSkillScanIssue::BlobMismatch => "a candidate changed during scanning.",
    }
}
