use super::*;
use crate::components::{
    ActionSize, ActionVariant, action_button, apply_action_variant, focus_reveal_region,
};
use crate::theme::ActiveHullTheme as _;
use crate::theme::{BODY_SIZE, META_SIZE, spacing};
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement, Render,
    StatefulInteractiveElement as _, Styled, WeakEntity, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{Disableable, Icon, IconName, button::Button, h_flex, input::Input};
use hull_runtime::SkillDefinitionView;

impl Render for SkillsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::toast_stack::ToastWindowExt as _;
        let content = if let Some(discover) = &self.discover {
            discover.clone().into_any_element()
        } else if self.detail.is_some() {
            self.render_detail(cx)
        } else {
            self.render_list(cx)
        };
        let host = self.data.clone();
        let project = self.project;
        let retry = self
            .toggle_retry
            .clone()
            .filter(|_| self.discover.is_none() && !window.has_toast::<SkillToggleToast>(cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(content)
            .children(retry.map(|failure| {
                crate::components::error_state(
                    "retry-skill-setting",
                    "Couldn’t save the skill setting.",
                    self.busy,
                    cx.listener(move |view, _, window, cx| {
                        if view.project == project
                            && view
                                .data
                                .as_ref()
                                .zip(host.as_ref())
                                .is_some_and(|(current, rendered)| current.same_host(rendered))
                            && view
                                .toggle_retry
                                .as_ref()
                                .is_some_and(|current| Rc::ptr_eq(current, &failure))
                        {
                            view.set_enabled(failure.target.clone(), failure.enabled, window, cx);
                        }
                    }),
                    cx,
                )
            }))
    }
}

impl SkillsView {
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
        let context = self.library_context.clone();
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
                        div()
                            .flex_1()
                            .child(crate::components::settings_search_input(
                                Input::new(&self.filter),
                                cx,
                            )),
                    )
                    .child(
                        action_button(
                            "discover-skills",
                            ActionVariant::Outline,
                            ActionSize::Default,
                        )
                        .label("Discover skills")
                        .w(px(140.0))
                        .disabled(self.data.is_none())
                        .tooltip("Browse skills from public GitHub repositories you add")
                        .on_click(cx.listener(
                            move |view, _, window, cx| {
                                if !context.is_cancelled()
                                    && view.data.is_some()
                                    && view.detail.is_none()
                                {
                                    view.open_discover(window, cx);
                                }
                            },
                        )),
                    ),
            )
            .child(render_skill_count(count, cx))
            .when_some(self.error.clone(), |page, error| {
                page.child(crate::components::error_message(
                    "skills-error".into(),
                    error.into(),
                    cx,
                ))
            })
            .when(self.loading && self.snapshot.is_none(), |page| {
                page.child(crate::components::loading_status(
                    "skills-library-loading",
                    "Loading skills…",
                    cx,
                ))
            })
            .when(!self.loading && self.snapshot.is_none(), |page| {
                page.child("Connect Hull to manage skills.")
            })
            .when(!complete && self.snapshot.is_some(), |page| {
                page.child(crate::components::error_message(
                    "skills-partial-scan".into(),
                    "Some skill folders could not be scanned. Results may be incomplete.".into(),
                    cx,
                ))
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
                .child(super::folders::render_folder_dialog(
                    self.library_context.clone(),
                    cx,
                )),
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
        skill_list(
            definitions
                .iter()
                .map(|definition| render_skill_row(self, definition, cx)),
            theme,
        )
        .into_any_element()
    }
}

pub(super) fn skill_list(
    rows: impl Iterator<Item = AnyElement>,
    theme: crate::theme::Theme,
) -> gpui::Div {
    crate::components::outlined_surface(div(), theme)
        .w_full()
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .overflow_hidden()
        .children(rows)
}

fn empty_skills_message(query: &str, complete: bool, count: usize) -> &'static str {
    if !complete && count == 0 {
        "No candidates were returned."
    } else if query.is_empty() {
        "No skills found. Add a folder in Manage skill folders to make its skills available."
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
                .id("skill-install-setting-message")
                .when_some(error, |message, error| {
                    message
                        .role(gpui::Role::Status)
                        .aria_label(error.to_owned())
                })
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
    let host = view.data.clone();
    let error = view.agent_install_error.clone();
    let retry = view.agent_install_retry;
    action_button(
        "github-skill-agent-install-check",
        ActionVariant::Outline,
        ActionSize::Default,
    )
    .label("Retry")
    .disabled(view.agent_install_busy)
    .on_click(cx.listener(move |view, _, _, cx| {
        if view.agent_install_busy
            || view.agent_install_read_task.is_some()
            || !view
                .agent_install_error
                .as_ref()
                .zip(error.as_ref())
                .is_some_and(|(current, rendered)| Rc::ptr_eq(current, rendered))
            || view.agent_install_retry != retry
            || !view
                .data
                .as_ref()
                .zip(host.as_ref())
                .is_some_and(|(current, rendered)| current.same_host(rendered))
        {
            return;
        }
        if let Some(enabled) = retry {
            view.set_agent_install_enabled(enabled, cx);
        } else {
            view.refresh_agent_install_setting(cx);
        }
    }))
    .into_any_element()
}

fn render_agent_install_switch(view: &SkillsView, cx: &mut Context<SkillsView>) -> AnyElement {
    let host = view.data.clone();
    let enabled = view.agent_install_enabled;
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
            if view.agent_install_busy
                || view.agent_install_read_task.is_some()
                || view.agent_install_enabled != enabled
                || !view
                    .data
                    .as_ref()
                    .zip(host.as_ref())
                    .is_some_and(|(current, rendered)| current.same_host(rendered))
            {
                return;
            }
            if let Some(enabled) = enabled {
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
    let primary = render_skill_primary(
        definition,
        &scope,
        &status_label,
        theme,
        (weak.clone(), view.library_context.clone()),
    );
    let toggle = render_skill_toggle(
        definition,
        view.busy,
        weak,
        view.library_context.clone(),
        cx,
    );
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

pub(super) fn skill_icon(theme: crate::theme::Theme) -> impl IntoElement {
    div()
        .size(px(crate::theme::CONTROL_HEIGHT + spacing::SM))
        .flex_shrink_0()
        .rounded(px(crate::theme::SURFACE_RADIUS))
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
    (weak, context): (WeakEntity<SkillsView>, tokio_util::sync::CancellationToken),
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
                .map(|button| apply_action_variant(button, ActionVariant::Ghost))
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
                    weak.update(cx, |view, cx| {
                        if !context.is_cancelled()
                            && view.detail.is_none()
                            && view.snapshot.as_ref().is_some_and(|snapshot| {
                                snapshot.definitions.iter().any(|definition| {
                                    definition.identity == request.identity
                                        && definition.revision == request.revision
                                })
                            })
                        {
                            view.read_definition(request.clone(), cx);
                        }
                    })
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

pub(super) fn render_skill_toggle(
    definition: &SkillDefinitionView,
    busy: bool,
    weak: WeakEntity<SkillsView>,
    context: tokio_util::sync::CancellationToken,
    cx: &gpui::App,
) -> AnyElement {
    let source_id = &definition.source_id.0;
    let name = &definition.name;
    let id = format!("skill-enabled-{source_id}-{name}");
    let enabled = match definition.status {
        SkillDefinitionStatus::Active | SkillDefinitionStatus::Shadowed => true,
        SkillDefinitionStatus::Disabled => false,
        SkillDefinitionStatus::Indeterminate => return skill_enabled_unavailable(id, cx),
    };
    let can_toggle = definition.can_disable && !busy;
    let identity = definition.identity.clone();
    let revision = definition.revision.clone();
    let status = definition.status;
    crate::components::toggle(id, enabled, !can_toggle, cx)
        .accessibility_label(format!(
            "{} {name}",
            if enabled { "Disable" } else { "Enable" }
        ))
        .on_change(move |_, _, window, cx| {
            let identity = identity.clone();
            let revision = revision.clone();
            weak.update(cx, |view, cx| {
                if !context.is_cancelled()
                    && !view.busy
                    && view.snapshot.as_ref().is_some_and(|snapshot| {
                        snapshot.definitions.iter().any(|current| {
                            current.identity == identity
                                && current.revision == revision
                                && current.status == status
                                && current.can_disable
                        })
                    })
                {
                    view.set_enabled((identity, revision), !enabled, window, cx);
                }
            })
            .ok();
        })
        .into_any_element()
}

pub(super) fn skill_enabled_unavailable(
    id: impl Into<gpui::ElementId>,
    cx: &gpui::App,
) -> AnyElement {
    div()
        .id(id)
        .role(gpui::Role::Label)
        .aria_label("Enabled status unavailable")
        .text_size(px(META_SIZE))
        .text_color(cx.hull_theme().text_muted)
        .child("Unavailable")
        .into_any_element()
}

pub(super) fn skill_source_scope(view: &SkillsView, definition: &SkillDefinitionView) -> String {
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
