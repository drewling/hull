use super::render::{render_skill_toggle, skill_enabled_unavailable};
use super::*;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::theme::ActiveHullTheme as _;
use crate::theme::{BODY_SIZE, META_SIZE, spacing};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{Disableable, h_flex, tooltip::Tooltip};
use gpui_kit::TestSupportExt as _;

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
            .child(self.render_detail_metadata(detail, cx))
            .child(self.render_detail_actions(reveal_enabled, still_displayed.clone(), cx))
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
            .child(
                h_flex()
                    .justify_between()
                    .child("Status")
                    .child(skill_status_text(status)),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(skill_status_explanation(status)),
            )
            .child(self.render_detail_source(detail))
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
        h_flex()
            .justify_between()
            .gap(px(spacing::SM))
            .child("Source")
            .child(
                div()
                    .id("skill-detail-source")
                    .min_w_0()
                    .truncate()
                    .role(gpui::Role::Label)
                    .aria_label(source_label)
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                    .child(format!("{scope} · {source}"))
                    .test_support(),
            )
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
                .label(if cfg!(target_os = "macos") {
                    "Reveal in Finder"
                } else {
                    "Show in file manager"
                })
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

fn display_skill_path(path: &std::path::Path) -> String {
    #[cfg(windows)]
    if let Some(display) = crate::components::friendly_windows_path(path) {
        return discover::safe_text(&display);
    }
    discover::safe_path_text(path)
}

#[cfg(all(test, windows))]
#[test]
fn skill_path_displays_native_drive_and_share_names() {
    use std::path::Path;

    for (internal, display) in [
        (
            r"\\?\C:\Skills\review\SKILL.md",
            r"C:\Skills\review\SKILL.md",
        ),
        (
            r"\\?\UNC\files\team\review\SKILL.md",
            r"\\files\team\review\SKILL.md",
        ),
        (
            "\\\\?\\UNC\\fi\u{202e}les\\team\\review\\SKILL.md",
            r"\\files\team\review\SKILL.md",
        ),
    ] {
        assert_eq!(display_skill_path(Path::new(internal)), display);
    }
}

fn detail_source_label(identity: &SkillDefinitionIdentity) -> (String, String) {
    match identity {
        SkillDefinitionIdentity::File { canonical_path, .. } => {
            let full = display_skill_path(canonical_path);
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
