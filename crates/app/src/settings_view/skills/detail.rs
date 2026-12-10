use super::render::{render_skill_toggle, skill_enabled_unavailable};
use super::*;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::theme::ActiveHullTheme as _;
use crate::theme::{BODY_SIZE, DETAIL_LABEL_WIDTH, META_SIZE, spacing};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{Disableable, h_flex, tooltip::Tooltip};
use gpui_kit::TestSupportExt as _;
use hull_runtime::skills::discovery::{
    GitHubSkillFileChange, GitHubSkillFileChangeKind, GitHubSkillInstallation,
};

impl SkillsView {
    pub(super) fn render_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(detail) = &self.detail else {
            return div().into_any_element();
        };
        let theme = cx.hull_theme();
        let reveal_enabled = matches!(detail.identity, SkillDefinitionIdentity::File { .. });
        let context = self.library_context.clone();
        let identity = detail.identity.clone();
        let revision = detail.revision.clone();
        let mode = detail.mode;
        let still_displayed = move |view: &SkillsView| {
            !context.is_cancelled()
                && view.detail.as_ref().is_some_and(|detail| {
                    detail.identity == identity
                        && detail.revision == revision
                        && detail.mode == mode
                })
        };
        let actions = self
            .render_detail_actions(reveal_enabled, still_displayed.clone(), cx)
            .into_any_element();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::MD))
            .child(crate::components::page_title(detail.name.clone()))
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .child(detail.description.clone()),
            )
            .child(self.render_detail_metadata(detail, actions, cx))
            .when(detail.mode == SkillDetailMode::Expanded, |page| {
                page.child(
                    crate::components::outlined_surface(div(), theme)
                        .w_full()
                        .rounded(px(crate::theme::CONTROL_RADIUS))
                        .p(px(spacing::MD))
                        .child(detail.body.clone()),
                )
            })
            .when(
                detail.can_delete && detail.mode != SkillDetailMode::ConfirmDelete,
                |page| {
                    let still_displayed = still_displayed.clone();
                    page.child(
                        action_button(
                            "delete-skill-definition",
                            ActionVariant::Destructive,
                            ActionSize::Default,
                        )
                        .label("Delete definition…")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if still_displayed(this) {
                                this.delete_definition(cx);
                            }
                        })),
                    )
                },
            )
            .when(detail.mode == SkillDetailMode::ConfirmDelete, |page| {
                page.child(render_delete_confirmation(
                    &detail.identity,
                    self.busy,
                    still_displayed.clone(),
                    cx,
                ))
            })
            .child(
                action_button(
                    "skills-detail-back",
                    ActionVariant::Default,
                    ActionSize::Default,
                )
                .label("Done")
                .on_click(cx.listener(move |this, _, _, cx| {
                    if still_displayed(this) {
                        this.detail = None;
                        cx.notify();
                    }
                })),
            )
            .into_any_element()
    }

    fn render_detail_metadata(
        &self,
        detail: &SkillDetail,
        actions: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let definition = self.snapshot.as_ref().and_then(|snapshot| {
            snapshot.definitions.iter().find(|definition| {
                definition.identity == detail.identity && definition.revision == detail.revision
            })
        });
        let status = definition.map_or(SkillDefinitionStatus::Indeterminate, |item| item.status);
        let enabled = definition.map(|item| {
            render_skill_toggle(
                item,
                self.busy,
                cx.weak_entity(),
                self.library_context.clone(),
                cx,
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(
                h_flex().justify_between().child("Enabled").child(
                    enabled.unwrap_or_else(|| {
                        skill_enabled_unavailable("skill-detail-unavailable", cx)
                    }),
                ),
            )
            .child(detail_row(
                "Status",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XXS))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(skill_status_text(status)),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(skill_status_explanation(status)),
                    ),
                theme,
            ))
            .child(detail_row(
                "Source",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::SM))
                    .child(self.render_detail_source(detail))
                    .child(actions),
                theme,
            ))
            .children(
                definition
                    .and_then(|item| item.github.as_ref())
                    .map(|github| self.render_detail_github(detail, github, cx)),
            )
    }

    fn render_detail_github(
        &self,
        detail: &SkillDetail,
        github: &GitHubSkillInstallation,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let installed = github
            .installed_at
            .to_zoned(jiff::tz::TimeZone::system())
            .strftime("%-d %b")
            .to_string();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(detail_row(
                "GitHub",
                div().min_w_0().truncate().child(format!(
                    "{}/{} · {}",
                    discover::safe_text(&github.repository.owner),
                    discover::safe_text(&github.repository.repo),
                    discover::safe_text(&github.skill_path),
                )),
                theme,
            ))
            .child(detail_row(
                "Revision",
                format!(
                    "{} · installed {installed}",
                    render::short_commit(&github.commit_sha)
                ),
                theme,
            ))
            .child(detail_row(
                "Updates",
                self.render_detail_updates(detail.identity.clone(), &github.commit_sha, cx),
                theme,
            ))
    }

    fn render_detail_updates(
        &self,
        identity: SkillDefinitionIdentity,
        installed_commit: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let installed = render::short_commit(installed_commit);
        let state = self.updates.get(&identity).cloned();
        let check = |label: &'static str, disabled: bool, cx: &mut Context<Self>| {
            let identity = identity.clone();
            action_button(
                "check-skill-update",
                ActionVariant::Default,
                ActionSize::Default,
            )
            .label(label)
            .disabled(disabled)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.check_for_update(identity.clone(), cx);
            }))
        };
        let (title, message, actions) = match state {
            None | Some(SkillUpdateState::Checking) => (
                div().child("Checking for updates…"),
                None,
                check("Check for updates", true, cx).into_any_element(),
            ),
            Some(SkillUpdateState::UpToDate) => (
                div().child("Up to date"),
                Some(format!(
                    "Checked just now. {installed} is the latest revision."
                )),
                check("Check for updates", false, cx).into_any_element(),
            ),
            Some(SkillUpdateState::Failed { title, reason }) => (
                div().text_color(theme.status_error).child(title),
                Some(format!(
                    "{} Your installed copy is unchanged.",
                    discover::safe_text(&reason)
                )),
                check("Try again", false, cx).into_any_element(),
            ),
            Some(SkillUpdateState::Updating(update)) => {
                return self.render_update_available(
                    &identity,
                    &installed,
                    &update,
                    (false, true),
                    cx,
                );
            }
            Some(SkillUpdateState::Available {
                update,
                show_changes,
            }) => {
                return self.render_update_available(
                    &identity,
                    &installed,
                    &update,
                    (show_changes, false),
                    cx,
                );
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::XXS))
            .child(title.font_weight(gpui::FontWeight::SEMIBOLD))
            .children(message.map(|message| {
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(message)
            }))
            .child(h_flex().pt(px(spacing::XS)).child(actions))
            .into_any_element()
    }

    fn render_update_available(
        &self,
        identity: &SkillDefinitionIdentity,
        installed: &str,
        update: &GitHubSkillUpdate,
        (show_changes, updating): (bool, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let latest = render::short_commit(update.commit_sha());
        let edited = !update.local_edits.is_empty();
        let (title, message) = if edited {
            (
                "Local changes",
                format!(
                    "You’ve edited {} here, so Hull won’t update this skill. Your copy is unchanged. {latest} is available upstream.",
                    edited_files(&update.local_edits)
                ),
            )
        } else {
            let count = update.changes.len();
            (
                "Update available",
                format!(
                    "{latest} is newer than {installed}. {count} {} changed.",
                    if count == 1 { "file" } else { "files" }
                ),
            )
        };
        let toggle_identity = identity.clone();
        let update_identity = identity.clone();
        let compare_url = update.compare_url();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::XXS))
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(message),
            )
            .child(
                h_flex()
                    .pt(px(spacing::XS))
                    .gap(px(spacing::XS))
                    .child(
                        action_button(
                            "review-skill-update",
                            ActionVariant::Default,
                            ActionSize::Default,
                        )
                        .label(if show_changes {
                            "Hide changes"
                        } else {
                            "Review changes"
                        })
                        .disabled(updating)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(SkillUpdateState::Available { show_changes, .. }) =
                                this.updates.get_mut(&toggle_identity)
                            {
                                *show_changes = !*show_changes;
                                cx.notify();
                            }
                        })),
                    )
                    .child(
                        action_button(
                            "update-skill",
                            ActionVariant::Primary,
                            ActionSize::Default,
                        )
                        .label(if updating { "Updating…" } else { "Update" })
                        .disabled(edited || updating)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_skill(update_identity.clone(), cx);
                        })),
                    ),
            )
            .when(edited, |block| {
                block.child(
                    div()
                        .pt(px(spacing::XS))
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(
                            "To take the update, delete this definition and add it again from Discover.",
                        ),
                )
            })
            .when(show_changes, |block| {
                block
                    .child(
                        div()
                            .pt(px(spacing::SM))
                            .flex()
                            .flex_col()
                            .children(update.changes.iter().map(|change| {
                                h_flex()
                                    .justify_between()
                                    .gap(px(spacing::SM))
                                    .py(px(spacing::XS))
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .child(discover::safe_text(&change.path)),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(META_SIZE))
                                            .text_color(theme.text_muted)
                                            .child(file_change_label(change)),
                                    )
                            })),
                    )
                    .child(
                        h_flex().pt(px(spacing::SM)).child(
                            action_button(
                                "open-skill-update-diff",
                                ActionVariant::Default,
                                ActionSize::Default,
                            )
                            .label("Open on GitHub")
                            .on_click(move |_, _, cx| cx.open_url(&compare_url)),
                        ),
                    )
            })
            .into_any_element()
    }

    fn render_detail_source(&self, detail: &SkillDetail) -> impl IntoElement {
        let scope = match &detail.identity {
            SkillDefinitionIdentity::BuiltIn { .. } => "Built in".to_owned(),
            SkillDefinitionIdentity::File { source_id, .. } => self
                .snapshot
                .as_ref()
                .and_then(|snapshot| {
                    snapshot
                        .sources
                        .iter()
                        .find(|source| &source.id == source_id)
                })
                .and_then(|source| source.scope)
                .map_or("Unavailable", |scope| match scope {
                    SkillSourceScope::User => "User",
                    SkillSourceScope::Project(_) => "Project",
                })
                .to_owned(),
        };
        let (source, full_source) = detail_source_label(&detail.identity);
        let source_label = format!("{scope} · {full_source}");
        let tooltip = source_label.clone();
        div()
            .id("skill-detail-source")
            .min_w_0()
            .truncate()
            .role(gpui::Role::Label)
            .aria_label(source_label)
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .child(format!("{scope} · {source}"))
            .test_support()
    }

    fn render_detail_actions(
        &self,
        reveal_enabled: bool,
        still_displayed: impl Fn(&SkillsView) -> bool + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view_current = still_displayed.clone();
        h_flex()
            .gap(px(spacing::XS))
            .child(
                action_button(
                    "view-skill-definition",
                    ActionVariant::Default,
                    ActionSize::Default,
                )
                .label("View definition")
                .on_click(cx.listener(move |this, _, _, cx| {
                    if view_current(this)
                        && let Some(detail) = &mut this.detail
                    {
                        detail.mode = SkillDetailMode::Expanded;
                        cx.notify();
                    }
                })),
            )
            .child(
                action_button(
                    "reveal-skill-definition",
                    ActionVariant::Default,
                    ActionSize::Default,
                )
                .label("Reveal in Finder")
                .disabled(!reveal_enabled || self.busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if still_displayed(this)
                        && let Some(detail) = &this.detail
                    {
                        this.reveal_definition(
                            detail.identity.clone(),
                            detail.revision.clone(),
                            cx,
                        );
                    }
                })),
            )
    }
}

/// One label and value row of the detail sheet, with labels in a fixed column.
fn detail_row(
    label: &'static str,
    value: impl IntoElement,
    theme: crate::theme::Theme,
) -> impl IntoElement {
    h_flex()
        .items_start()
        .gap(px(spacing::SM))
        .child(
            div()
                .w(px(DETAIL_LABEL_WIDTH))
                .flex_shrink_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(value))
}

fn edited_files(paths: &[String]) -> String {
    let first = paths.first().map(|path| discover::safe_text(path));
    match (first, paths.len()) {
        (Some(first), 1) => first,
        (Some(first), 2) => format!("{first} and 1 other file"),
        (Some(first), count) => format!("{first} and {} other files", count - 1),
        (None, _) => "files".to_owned(),
    }
}

fn file_change_label(change: &GitHubSkillFileChange) -> String {
    match (change.kind, change.lines) {
        (GitHubSkillFileChangeKind::Added, _) => "Added".to_owned(),
        (GitHubSkillFileChangeKind::Removed, _) => "Removed".to_owned(),
        (GitHubSkillFileChangeKind::Modified, Some((added, removed))) => {
            format!("Modified · +{added} −{removed}")
        }
        (GitHubSkillFileChangeKind::Modified, None) => "Modified".to_owned(),
    }
}

fn skill_status_text(status: SkillDefinitionStatus) -> &'static str {
    match status {
        SkillDefinitionStatus::Active => "Active",
        SkillDefinitionStatus::Shadowed => "Shadowed",
        SkillDefinitionStatus::Disabled => "Disabled",
        SkillDefinitionStatus::Indeterminate => "Status unknown",
    }
}

fn skill_status_explanation(status: SkillDefinitionStatus) -> &'static str {
    match status {
        SkillDefinitionStatus::Active => "This definition is used for this skill.",
        SkillDefinitionStatus::Shadowed => "Another definition is used for this skill.",
        SkillDefinitionStatus::Disabled => "This definition is disabled.",
        SkillDefinitionStatus::Indeterminate => {
            "The status of this definition could not be determined."
        }
    }
}

fn detail_source_label(identity: &SkillDefinitionIdentity) -> (String, String) {
    match identity {
        SkillDefinitionIdentity::File { canonical_path, .. } => {
            let full = discover::safe_path_text(canonical_path);
            let tail = folders::display_folder_path(std::path::Path::new(&full), false);
            (format!("…/{tail}"), full)
        }
        SkillDefinitionIdentity::BuiltIn { key } => {
            (discover::safe_text(key), discover::safe_text(key))
        }
    }
}

fn render_delete_confirmation(
    identity: &SkillDefinitionIdentity,
    busy: bool,
    still_displayed: impl Fn(&SkillsView) -> bool + Clone + 'static,
    cx: &mut Context<SkillsView>,
) -> impl IntoElement {
    let confirm_current = still_displayed.clone();
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child(
            "Delete only this SKILL.md definition? Other files in the folder will stay in place.",
        )
        .child({
            let path = detail_source_label(identity).1;
            div()
                .id("skill-delete-path")
                .role(gpui::Role::Label)
                .aria_label(path.clone())
                .child(path)
                .test_support()
        })
        .child(
            h_flex()
                .gap(px(spacing::XS))
                .child(
                    action_button(
                        "confirm-delete-skill",
                        ActionVariant::Destructive,
                        ActionSize::Default,
                    )
                    .label("Delete definition")
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if confirm_current(this) {
                            this.delete_definition(cx);
                        }
                    })),
                )
                .child(
                    action_button(
                        "cancel-delete-skill",
                        ActionVariant::Default,
                        ActionSize::Default,
                    )
                    .label("Cancel")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if still_displayed(this)
                            && let Some(detail) = &mut this.detail
                        {
                            detail.mode = SkillDetailMode::Summary;
                            cx.notify();
                        }
                    })),
                ),
        )
}
