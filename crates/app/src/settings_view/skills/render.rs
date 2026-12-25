use super::*;
use crate::components::{
    ActionSize, ActionVariant, action_button, empty_state, focus_reveal_region, settings_page,
    settings_row, settings_row_text, settings_section,
};
use crate::hull_row::HullRow;
use crate::theme::ActiveHullTheme as _;
use crate::theme::{META_SIZE, spacing};
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement, Render,
    StatefulInteractiveElement as _, Styled, WeakEntity, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{Disableable, Icon, IconName, h_flex, input::Input};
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
        let count = self
            .snapshot
            .as_ref()
            .map_or(0, |snapshot| snapshot.definitions.len());
        let complete = self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.discovery_complete);
        let list = rows
            .iter()
            .map(|definition| render_skill_row(self, definition, cx))
            .collect::<Vec<_>>();
        let context = self.library_context.clone();
        let discover = action_button(
            "discover-skills",
            ActionVariant::Default,
            ActionSize::Default,
        )
        .label("Discover skills")
        .w(px(140.0))
        .disabled(self.data.is_none())
        .tooltip("Browse skills from public GitHub repositories you add")
        .on_click(cx.listener(move |view, _, window, cx| {
            if !context.is_cancelled() && view.data.is_some() && view.detail.is_none() {
                view.open_discover(window, cx);
            }
        }));
        let actions = h_flex()
            .gap(px(spacing::XS))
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
            .child(discover)
            .into_any_element();
        let theme = cx.hull_theme();
        let content = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::MD))
            .child(crate::components::settings_search_input(
                Input::new(&self.filter),
                cx,
            ))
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
                    "Some skill folders couldn’t be read, so this list may be incomplete.".into(),
                    cx,
                ))
            })
            .child(
                settings_section(
                    "Your skills",
                    None,
                    Some(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(format!("{count} skills"))
                            .into_any_element(),
                    ),
                    cx,
                )
                .when(
                    rows.is_empty() && !self.busy && self.snapshot.is_some(),
                    |list| {
                        if query.is_empty() {
                            list.child(empty_state(
                                gpui_kit::assets::IconName::Sparkles,
                                "No skills found",
                                "Add a folder in Manage skill folders to make its skills available.",
                                cx,
                            ))
                        } else {
                            list.child("No skills match your search.")
                        }
                    },
                )
                .children(list),
            )
            .child(
                focus_reveal_region(
                    self.scroll.clone(),
                    &self.install_focus,
                    &self.install_was_focused,
                )
                .child(render_agent_install_setting(self, cx)),
            );
        settings_page(
            "Skills",
            "Give your agents reusable instructions and workflows.",
            Some(actions),
            cx,
        )
        .child(content)
        .into_any_element()
    }

    fn matching_skills(&self, query: &str) -> Vec<SkillDefinitionView> {
        self.snapshot
            .as_ref()
            .map(|snapshot| {
                let mut rows = snapshot
                    .definitions
                    .iter()
                    .filter_map(|definition| {
                        crate::command_origin::command_score(
                            &definition.name,
                            &definition.description,
                            query,
                        )
                        .map(|score| (score, definition))
                    })
                    .collect::<Vec<_>>();
                rows.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
                rows.into_iter()
                    .map(|(_, definition)| definition.clone())
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn render_agent_install_setting(view: &SkillsView, cx: &mut Context<SkillsView>) -> AnyElement {
    let switch = render_agent_install_switch(view, cx);
    let row = settings_row(
        "Allow Hull and teammates to install skills",
        Some(
            div()
                .id("skill-install-setting-message")
                .child("Only from repositories you add, into your skill folders."),
        ),
        cx,
    )
    .child(switch);
    let Some(failure) = view.agent_install_error.clone() else {
        return row.into_any_element();
    };
    let host = view.data.clone();
    let retry_value = view.agent_install_retry;
    let weak = cx.weak_entity();
    row.child(div().w_full().child(crate::components::error_state(
        "skill-install-setting-retry",
        failure.to_string(),
        view.agent_install_busy || view.agent_install_read_task.is_some(),
        move |_, _, cx| {
            weak.update(cx, |view, cx| {
                view.retry_agent_install_setting(&failure, &host, retry_value, cx);
            })
            .ok();
        },
        cx,
    )))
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

fn render_skill_row(
    view: &SkillsView,
    definition: &SkillDefinitionView,
    cx: &mut Context<SkillsView>,
) -> AnyElement {
    let theme = cx.hull_theme();
    // The switch already says whether it is on, so the line only adds what the switch can't.
    let mut meta = skill_source_scope(view, definition);
    if let Some(note) = skill_definition_note(view, definition) {
        meta.push_str(" · ");
        meta.push_str(&note);
    }
    if definition.github.is_some()
        && matches!(
            view.updates.get(&definition.identity),
            Some(SkillUpdateState::Available { .. })
        )
    {
        meta.push_str(" · Update available");
    }
    let weak = cx.weak_entity();
    let open = open_skill_row(definition, (weak.clone(), view.library_context.clone()));
    let toggle = render_skill_toggle(
        definition,
        view.busy,
        weak,
        view.library_context.clone(),
        cx,
    );
    let row = open
        .child(skill_icon(theme))
        .child(settings_row_text(
            div().truncate().child(definition.name.clone()),
            [definition.description.clone(), meta]
                .into_iter()
                .map(|line| div().child(line)),
            cx,
        ))
        .child(
            div()
                .flex_shrink_0()
                // The switch's own clicks and keys must not also open the row.
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(|event, _, cx| {
                    if crate::components::is_plain_activation(event) {
                        cx.stop_propagation();
                    }
                })
                .child(toggle),
        )
        .child(Icon::new(IconName::ChevronRight).size(px(crate::theme::ICON_SIZE_SM)));
    // The hover fill reaches past the column so the text stays on the column edge.
    let row = div()
        .w_full()
        .border_b_1()
        .border_color(theme.border)
        .child(div().mx(px(-spacing::SM)).child(row))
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
        .child(Icon::new(gpui_kit::assets::IconName::Sparkles))
}

/// The whole row, which opens the skill's details.
fn open_skill_row(
    definition: &SkillDefinitionView,
    (weak, context): (WeakEntity<SkillsView>, tokio_util::sync::CancellationToken),
) -> HullRow {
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
    let from_github = definition.github.is_some();
    HullRow::new(format!("open-skill-{}-{}", definition.source_id.0, name))
        .accessibility_label(format!("View {name} skill details"))
        .focusable()
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .gap(px(spacing::MD))
        .items_center()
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
                    if from_github {
                        view.check_for_update(request.identity.clone(), cx);
                    }
                }
            })
            .ok();
        })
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

/// The seven-character abbreviation GitHub shows for a commit.
pub(super) fn short_commit(sha: &str) -> String {
    discover::safe_text(&sha.chars().take(7).collect::<String>())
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

fn skill_definition_note(view: &SkillsView, definition: &SkillDefinitionView) -> Option<String> {
    match definition.status {
        SkillDefinitionStatus::Active | SkillDefinitionStatus::Disabled => None,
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
                    SkillSourceScope::User => "your user folder",
                    SkillSourceScope::Project(_) => "this project",
                });
            Some(format!("Not used: {scope} has one with the same name"))
        }
        SkillDefinitionStatus::Indeterminate => Some("Status unknown".to_owned()),
    }
}
