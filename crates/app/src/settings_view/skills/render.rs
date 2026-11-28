use super::*;
use crate::components::focus_reveal_region;
use crate::theme::ActiveHullTheme as _;
use crate::theme::{BODY_SIZE, META_SIZE, spacing};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    WeakEntity, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::Input,
    tooltip::Tooltip,
};
use gpui_kit::TestSupportExt as _;
use hull_runtime::SkillDefinitionView;

impl Render for SkillsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(discover) = &self.discover {
            discover.clone().into_any_element()
        } else if self.detail.is_some() {
            self.render_detail(cx)
        } else {
            self.render_list(cx)
        }
    }
}

impl SkillsView {
    fn render_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(detail) = &self.detail else {
            return div().into_any_element();
        };
        let theme = cx.hull_theme();
        let definition = self.snapshot.as_ref().and_then(|snapshot| {
            snapshot.definitions.iter().find(|definition| {
                definition.identity == detail.identity && definition.revision == detail.revision
            })
        });
        let status = definition.map_or(SkillDefinitionStatus::Indeterminate, |item| item.status);
        let enabled = definition.map(|item| {
            render_skill_toggle(item, self.busy, cx.weak_entity(), cx).into_any_element()
        });
        let scope = definition.map_or_else(
            || "Unavailable".to_owned(),
            |item| skill_source_scope(self, item),
        );
        let (source, full_source) = detail_source_label(&detail.identity);
        let source_label = format!("{scope} · {full_source}");
        let tooltip = source_label.clone();
        let reveal_enabled = matches!(detail.identity, SkillDefinitionIdentity::File { .. });
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::MD))
            .child(
                div()
                    .text_size(px(crate::theme::PAGE_TITLE_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(detail.name.clone()),
            )
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .child(detail.description.clone()),
            )
            .child(
                h_flex()
                    .justify_between()
                    .child("Enabled")
                    .child(enabled.unwrap_or_else(|| {
                        crate::components::toggle("skill-detail-unavailable", false, true, cx)
                            .accessibility_label("Enabled status unavailable")
                            .into_any_element()
                    })),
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
            .child(
                h_flex()
                    .justify_between()
                    .gap(px(spacing::SM))
                    .child("Source")
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .role(gpui::Role::Label)
                            .aria_label(source_label)
                            .tooltip(move |window, cx| {
                                Tooltip::new(tooltip.clone()).build(window, cx)
                            })
                            .child(format!("{scope} · {source}"))
                            .test_support(),
                    ),
            )
            .child(self.render_detail_actions(reveal_enabled, cx))
            .when(detail.mode == SkillDetailMode::Expanded, |page| {
                page.child(
                    div()
                        .w_full()
                        .border_1()
                        .border_color(theme.border)
                        .rounded(px(crate::theme::CONTROL_RADIUS))
                        .p(px(spacing::MD))
                        .child(detail.body.clone()),
                )
            })
            .when(
                detail.can_delete && detail.mode != SkillDetailMode::ConfirmDelete,
                |page| {
                    page.child(
                        Button::new("delete-skill-definition")
                            .label("Delete definition…")
                            .on_click(cx.listener(|this, _, _, cx| this.delete_definition(cx))),
                    )
                },
            )
            .when(detail.mode == SkillDetailMode::ConfirmDelete, |page| {
                page.child(render_delete_confirmation(&detail.identity, self.busy, cx))
            })
            .child(
                Button::new("skills-detail-back")
                    .label("Done")
                    .map(crate::components::pill_button)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.detail = None;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn render_detail_actions(
        &self,
        reveal_enabled: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .gap(px(spacing::XS))
            .child(
                Button::new("view-skill-definition")
                    .label("View definition")
                    .outline()
                    .map(crate::components::pill_button)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(detail) = &mut this.detail {
                            detail.mode = SkillDetailMode::Expanded;
                        }
                        cx.notify();
                    })),
            )
            .child(
                Button::new("reveal-skill-definition")
                    .label("Reveal in Finder")
                    .outline()
                    .map(crate::components::pill_button)
                    .disabled(!reveal_enabled || self.busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(detail) = &this.detail {
                            this.reveal_definition(
                                detail.identity.clone(),
                                detail.revision.clone(),
                                cx,
                            );
                        }
                    })),
            )
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.filter.read(cx).value().to_lowercase();
        let rows = self.matching_skills(&query);
        let has_rows = !rows.is_empty();
        let count = self
            .snapshot
            .as_ref()
            .map_or(0, |snapshot| snapshot.definitions.len());
        let complete = self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.discovery_complete);
        let list = self.render_skill_list(&rows, cx);
        let theme = cx.hull_theme();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::MD))
            .child(render_page_heading(cx))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(
                        div().flex_1().child(
                            Input::new(&self.filter).prefix(
                                Icon::new(IconName::Search)
                                    .size(px(crate::theme::INLINE_ICON_SIZE))
                                    .text_color(theme.text_muted),
                            ),
                        ),
                    )
                    .child(
                        crate::components::pill_button(
                            Button::new("discover-skills")
                                .label("Discover skills")
                                .outline()
                                .small(),
                        )
                        .w(px(140.0))
                        .disabled(self.data.is_none())
                        .tooltip("Browse skills from public GitHub repositories you add")
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.open_discover(window, cx);
                        })),
                    ),
            )
            .child(render_skill_count(count, cx))
            .when_some(self.error.clone(), |page, error| {
                page.child(div().text_color(theme.status_error).child(error))
            })
            .when(self.loading && self.snapshot.is_none(), |page| {
                page.child(crate::components::loading_state("Loading skills…", cx))
            })
            .when(!self.loading && self.snapshot.is_none(), |page| {
                page.child("Connect Hull to manage skills.")
            })
            .when(!complete && self.snapshot.is_some(), |page| {
                page.child(
                    div().text_color(theme.status_error).child(
                        "Some skill folders could not be scanned. Results may be incomplete.",
                    ),
                )
            })
            .when(!has_rows && !self.busy && self.snapshot.is_some(), |page| {
                page.child(empty_skills_message(&query, complete, count))
            })
            .when(has_rows, |page| page.child(list))
            .child(
                focus_reveal_region(
                    self.scroll.clone(),
                    &self.folders_focus,
                    &self.folders_was_focused,
                )
                .child(super::folders::render_folder_dialog(self, cx)),
            )
            .child(
                focus_reveal_region(
                    self.scroll.clone(),
                    &self.install_focus,
                    &self.install_was_focused,
                )
                .child(render_agent_install_setting(self, cx)),
            )
            .into_any_element()
    }

    fn matching_skills(&self, query: &str) -> Vec<SkillDefinitionView> {
        self.snapshot
            .as_ref()
            .map(|snapshot| {
                snapshot
                    .definitions
                    .iter()
                    .filter(|definition| {
                        query.is_empty()
                            || definition.name.to_lowercase().contains(query)
                            || definition.description.to_lowercase().contains(query)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn render_skill_list(
        &self,
        definitions: &[SkillDefinitionView],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        div()
            .w_full()
            .rounded(px(crate::theme::CONTROL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .children(
                definitions
                    .iter()
                    .map(|definition| render_skill_row(self, definition, cx)),
            )
            .into_any_element()
    }
}

fn empty_skills_message(query: &str, complete: bool, count: usize) -> &'static str {
    if !complete && count == 0 {
        "No candidates were returned."
    } else if query.is_empty() {
        "No skills found. Add a folder to make its skills available."
    } else {
        "No skills match your search."
    }
}

fn render_page_heading(cx: &gpui::App) -> impl IntoElement {
    let theme = cx.hull_theme();
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(
            div()
                .text_size(px(crate::theme::PAGE_TITLE_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("Skills"),
        )
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .child("Give your agents reusable instructions and workflows."),
        )
}

fn render_agent_install_setting(view: &SkillsView, cx: &mut Context<SkillsView>) -> AnyElement {
    let theme = cx.hull_theme();
    let check = (view.agent_install_error.is_some() && view.data.is_some())
        .then(|| render_agent_install_check_button(view, cx));
    let switch = render_agent_install_switch(view, cx);
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(spacing::MD))
        .py(px(spacing::MD))
        .border_t_1()
        .border_color(theme.border)
        .child(render_agent_install_copy(
            view.agent_install_error.as_deref(),
            theme,
        ))
        .when_some(check, |row, button| row.child(button))
        .child(switch)
        .into_any_element()
}

fn render_agent_install_copy(error: Option<&str>, theme: crate::theme::Theme) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(spacing::XXS))
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("Allow Hull and teammates to install skills"),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(if error.is_some() {
                    theme.status_error
                } else {
                    theme.text_muted
                })
                .child(
                    error
                        .unwrap_or("Only from repositories you add, to an authorised destination.")
                        .to_owned(),
                ),
        )
}

fn render_agent_install_check_button(
    view: &SkillsView,
    cx: &mut Context<SkillsView>,
) -> AnyElement {
    Button::new("github-skill-agent-install-check")
        .label("Retry")
        .outline()
        .disabled(view.agent_install_busy)
        .on_click(cx.listener(|view, _, _, cx| {
            if let Some(enabled) = view.agent_install_retry {
                view.set_agent_install_enabled(enabled, cx);
            } else {
                view.refresh_agent_install_setting(cx);
            }
        }))
        .into_any_element()
}

fn render_agent_install_switch(view: &SkillsView, cx: &mut Context<SkillsView>) -> AnyElement {
    let weak = cx.weak_entity();
    crate::components::toggle(
        "github-skill-agent-install-enabled",
        view.agent_install_enabled.unwrap_or(false),
        view.data.is_none() || view.agent_install_enabled.is_none() || view.agent_install_busy,
        cx,
    )
    .accessibility_label("Allow Hull and teammates to install skills")
    .on_change(move |_, _, _, cx| {
        weak.update(cx, |view, cx| {
            if let Some(enabled) = view.agent_install_enabled {
                view.set_agent_install_enabled(!enabled, cx);
            }
        })
        .ok();
    })
    .into_any_element()
}

fn render_skill_count(count: usize, cx: &gpui::App) -> impl IntoElement {
    let theme = cx.hull_theme();
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child("Your skills"),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(format!("{count} skills")),
        )
}

fn render_skill_row(
    view: &SkillsView,
    definition: &SkillDefinitionView,
    cx: &mut Context<SkillsView>,
) -> AnyElement {
    let theme = cx.hull_theme();
    let scope = skill_source_scope(view, definition);
    let status_label = skill_definition_status(view, definition);
    let weak = cx.weak_entity();
    let primary = render_skill_primary(definition, &scope, &status_label, theme, weak.clone());
    let toggle = render_skill_toggle(definition, view.busy, weak, cx);
    let row = h_flex()
        .w_full()
        .items_center()
        .gap(px(spacing::MD))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .border_b_1()
        .border_color(theme.border)
        .child(skill_icon(theme))
        .child(primary)
        .child(toggle)
        .child(Icon::new(IconName::ChevronRight).size(px(crate::theme::ICON_SIZE_SM)))
        .into_any_element();
    if let Some((focus, was_focused)) = view.row_focus.get(&definition.identity) {
        focus_reveal_region(view.scroll.clone(), focus, was_focused)
            .child(row)
            .into_any_element()
    } else {
        row
    }
}

fn skill_icon(theme: crate::theme::Theme) -> impl IntoElement {
    div()
        .size(px(crate::theme::CONTROL_HEIGHT + spacing::SM))
        .flex_shrink_0()
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .bg(theme.surface)
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(gpui_kit::assets::IconName::Sparkles).size(px(crate::theme::ICON_SIZE)))
}

fn render_skill_primary(
    definition: &SkillDefinitionView,
    scope: &str,
    status_label: &str,
    theme: crate::theme::Theme,
    weak: WeakEntity<SkillsView>,
) -> impl IntoElement {
    let name = definition.name.clone();
    let description = definition.description.clone();
    let request = SkillDetail {
        identity: definition.identity.clone(),
        revision: definition.revision.clone(),
        name: name.clone(),
        description: description.clone(),
        body: String::new(),
        can_delete: definition.can_delete,
        mode: SkillDetailMode::Summary,
    };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            Button::new(format!("open-skill-{}-{}", definition.source_id.0, name))
                .accessibility_label(format!("View {name} skill details"))
                .ghost()
                .w_full()
                .px_0()
                .child(
                    h_flex().w_full().items_center().child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(name.clone()),
                    ),
                )
                .on_click(move |_, _, cx| {
                    weak.update(cx, |view, cx| view.read_definition(request.clone(), cx))
                        .ok();
                }),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(description),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(format!("{scope} · {status_label}")),
        )
}

fn render_skill_toggle(
    definition: &SkillDefinitionView,
    busy: bool,
    weak: WeakEntity<SkillsView>,
    cx: &gpui::App,
) -> impl IntoElement {
    let source_id = &definition.source_id.0;
    let name = &definition.name;
    let enabled = definition.status != SkillDefinitionStatus::Disabled;
    let can_toggle = definition.can_disable
        && definition.status != SkillDefinitionStatus::Indeterminate
        && !busy;
    let identity = definition.identity.clone();
    let revision = definition.revision.clone();
    crate::components::toggle(
        format!("skill-enabled-{source_id}-{name}"),
        enabled,
        !can_toggle,
        cx,
    )
    .accessibility_label(format!(
        "{} {name}",
        if enabled { "Disable" } else { "Enable" }
    ))
    .on_change(move |_, _, _, cx| {
        let identity = identity.clone();
        let revision = revision.clone();
        weak.update(cx, |view, cx| {
            view.set_enabled(identity, revision, !enabled, cx)
        })
        .ok();
    })
}

fn skill_source_scope(view: &SkillsView, definition: &SkillDefinitionView) -> String {
    view.snapshot
        .as_ref()
        .and_then(|snapshot| {
            snapshot
                .sources
                .iter()
                .find(|source| source.id == definition.source_id)
        })
        .and_then(|source| source.scope)
        .map_or_else(
            || "Built in".to_owned(),
            |scope| match scope {
                SkillSourceScope::User => "User".to_owned(),
                SkillSourceScope::Project(_) => "Project".to_owned(),
            },
        )
}

fn skill_definition_status(view: &SkillsView, definition: &SkillDefinitionView) -> String {
    match definition.status {
        SkillDefinitionStatus::Active => "Enabled · Active".to_owned(),
        SkillDefinitionStatus::Shadowed => {
            let scope = definition
                .shadowed_by
                .as_ref()
                .and_then(|source_id| {
                    view.snapshot
                        .as_ref()?
                        .sources
                        .iter()
                        .find(|source| &source.id == source_id)
                })
                .and_then(|source| source.scope)
                .map_or("another folder", |scope| match scope {
                    SkillSourceScope::User => "user folder",
                    SkillSourceScope::Project(_) => "project",
                });
            format!("Enabled · Shadowed by {scope}")
        }
        SkillDefinitionStatus::Disabled => "Disabled".to_owned(),
        SkillDefinitionStatus::Indeterminate => "Status unknown".to_owned(),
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
    cx: &mut Context<SkillsView>,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child(
            "Delete only this SKILL.md definition? Other files in the folder will stay in place.",
        )
        .child(detail_source_label(identity).1)
        .child(
            h_flex()
                .gap(px(spacing::XS))
                .child(
                    Button::new("confirm-delete-skill")
                        .label("Delete definition")
                        .map(crate::components::pill_button)
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.delete_definition(cx))),
                )
                .child(
                    Button::new("cancel-delete-skill")
                        .label("Cancel")
                        .map(crate::components::pill_button)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(detail) = &mut this.detail {
                                detail.mode = SkillDetailMode::Summary;
                            }
                            cx.notify();
                        })),
                ),
        )
}
