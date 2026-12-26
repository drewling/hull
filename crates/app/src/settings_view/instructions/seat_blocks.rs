//! What a seat receives: its system blocks in order, read only, then its tools.

use gpui::{Context, IntoElement as _, ParentElement as _, Styled as _, Task, div, prelude::*, px};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use hull_core::{ProjectId, SeatId};
use hull_runtime::{PromptContextLayer, PromptContextSnapshot, PromptLayerKind};

use super::{InstructionsView, MENU_MAX_HEIGHT, PICKER_WIDTH};
use crate::components::{
    ActionSize, ActionVariant, DisclosureChevron, action_button, instructions_error, link_action,
    select_trigger,
};
use crate::runtime_data::instructions::SeatChoice;
use crate::theme::{ActiveHullTheme as _, META_SIZE, SURFACE_RADIUS, spacing};

#[derive(Default)]
pub(super) struct SeatBlocks {
    pub(super) shown: bool,
    projects: Vec<(ProjectId, String)>,
    pub(super) choices: Vec<SeatChoice>,
    pub(super) seat: Option<SeatId>,
    pub(super) snapshot: Option<PromptContextSnapshot>,
    failed: bool,
    tools_open: bool,
    task: Option<Task<()>>,
}

impl SeatBlocks {
    /// Forgets what was read from the previous host.
    pub(super) fn clear(&mut self) {
        self.choices.clear();
        self.snapshot = None;
        self.failed = false;
        self.task = None;
    }

    fn chosen(&self) -> Option<&SeatChoice> {
        self.seat
            .and_then(|seat| self.choices.iter().find(|choice| choice.seat == seat))
            .or_else(|| self.choices.first())
    }
}

impl InstructionsView {
    pub(crate) fn set_projects(&mut self, projects: Vec<(ProjectId, String)>) {
        self.seats.projects = projects;
    }

    /// Reads the seats and what the chosen one receives, while that view is shown.
    pub(super) fn load_seats(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone().filter(|_| self.seats.shown) else {
            return;
        };
        self.seats.failed = false;
        let (projects, seat) = (self.seats.projects.clone(), self.seats.seat);
        self.seats.task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let choices = data.seat_choices(projects).await?;
                let chosen = choices
                    .iter()
                    .find(|choice| Some(choice.seat) == seat)
                    .or_else(|| choices.first())
                    .map(|choice| (choice.project, choice.seat));
                let snapshot = match chosen {
                    Some((project, seat)) => Some(data.prompt_context(project, seat).await?),
                    None => None,
                };
                Ok::<_, crate::runtime_data::instructions::InstructionsError>((choices, snapshot))
            }
            .await;
            this.update(cx, |this, cx| {
                this.seats.task = None;
                match result {
                    Ok((choices, snapshot)) => {
                        this.seats.choices = choices;
                        this.seats.snapshot = snapshot;
                    }
                    Err(_) => this.seats.failed = true,
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn choose_seat(&mut self, seat: SeatId, cx: &mut Context<Self>) {
        self.seats.seat = Some(seat);
        self.seats.snapshot = None;
        self.load_seats(cx);
    }

    /// The seat's own instructions dialog; the blocks are read again once it closes.
    fn edit_role(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let (Some(data), Some(choice)) = (self.data.clone(), self.seats.chosen()) else {
            return;
        };
        let Some(project) = choice.project else {
            return;
        };
        let dialog = crate::seat_view::instructions::open(
            data,
            (project, choice.seat, &choice.name),
            window,
            cx,
        );
        cx.observe_release(&dialog, |this, _, cx| this.load_seats(cx))
            .detach();
    }

    fn seat_picker(&self, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let chosen = self.seats.chosen();
        let label = chosen.map_or_else(String::new, |choice| choice.label.clone());
        let selected = chosen.map(|choice| choice.seat);
        let choices = self
            .seats
            .choices
            .iter()
            .map(|choice| (choice.seat, choice.label.clone()))
            .collect::<Vec<_>>();
        let view = cx.weak_entity();
        select_trigger("seat-prompt-picker", choices.is_empty(), cx)
            .label(label.clone())
            .w(px(PICKER_WIDTH))
            .accessibility_label(format!("Seat: {label}"))
            .dropdown_menu(move |menu, _, _| {
                let menu = menu
                    .min_w(px(PICKER_WIDTH))
                    .max_h(px(MENU_MAX_HEIGHT))
                    .scrollable(true);
                choices.iter().fold(menu, |menu, (seat, label)| {
                    let (view, seat) = (view.clone(), *seat);
                    menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(Some(seat) == selected)
                            .on_click(move |_, _, cx| {
                                view.update(cx, |view, cx| view.choose_seat(seat, cx)).ok();
                            }),
                    )
                })
            })
    }

    fn block(&self, index: usize, layer: &PromptContextLayer, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let title = match (layer.prompt, &layer.source) {
            (Some(id), _) => self
                .prompt(id)
                .map_or_else(String::new, |prompt| prompt.title.to_owned()),
            (None, Some(path)) => path.display().to_string(),
            (None, None) => "Role".to_owned(),
        };
        let edit = layer.prompt.is_some() || layer.kind == PromptLayerKind::SeatRole;
        let prompt = layer.prompt;
        let header = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(spacing::XS))
            .child(div().flex_1().min_w_0().truncate().child(title.clone()))
            .children(edit.then(|| {
                link_action(("edit-block", index), "Edit")
                    .accessibility_label(format!("Edit {title}"))
                    .on_click(cx.listener(move |this, _, window, cx| match prompt {
                        Some(id) => {
                            this.seats.shown = false;
                            this.select(id, window, cx);
                        }
                        None => this.edit_role(window, cx),
                    }))
            }));
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XXS))
            .child(header)
            .child(
                div()
                    .w_full()
                    .p(px(spacing::SM))
                    .rounded(px(SURFACE_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .text_color(theme.text_muted)
                    .child(layer.content.trim_end().to_owned()),
            )
    }

    fn tools(&self, snapshot: &PromptContextSnapshot, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let open = self.seats.tools_open;
        let title = format!(
            "Tools ({})  ·  fixed, Hull reads their calls",
            snapshot.tools.len()
        );
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(spacing::XS))
            .child(
                action_button("seat-tools", ActionVariant::Plain, ActionSize::Small)
                    .accessibility_label(title.clone())
                    .child(DisclosureChevron::new(
                        "seat-tools-chevron",
                        open,
                        META_SIZE,
                    ))
                    .child(title)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.seats.tools_open = !this.seats.tools_open;
                        cx.notify();
                    })),
            )
            .when(open, |list| {
                list.children(snapshot.tools.iter().map(|tool| {
                    let description = tool.schema["description"].as_str().unwrap_or_default();
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .child(tool.name.clone())
                        .child(
                            div()
                                .text_color(theme.text_muted)
                                .child(description.to_owned()),
                        )
                }))
            })
    }

    pub(super) fn render_seat(&self, cx: &mut Context<Self>) -> gpui::Div {
        let body = div()
            .w_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(spacing::MD))
            .child(self.seat_picker(cx));
        if self.seats.failed {
            let retry = action_button(
                "retry-seat-prompt",
                ActionVariant::Default,
                ActionSize::Default,
            )
            .label("Retry")
            .on_click(cx.listener(|this, _, _, cx| this.load_seats(cx)))
            .into_any_element();
            return body.child(instructions_error(
                "seat-prompt-error",
                "Couldn’t read what this seat receives.",
                Some(retry),
                cx,
            ));
        }
        let Some(snapshot) = &self.seats.snapshot else {
            return body;
        };
        let blocks = snapshot
            .layers
            .iter()
            .enumerate()
            .map(|(index, layer)| self.block(index, layer, cx))
            .collect::<Vec<_>>();
        body.children(blocks).child(self.tools(snapshot, cx))
    }
}
