//! The one list row: bordered lists (Needs you, Underway, Delivered, Missions, Files, the Away
//! briefing) and the flat Inbox list.

use crate::hull_row::HullRow;
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, SURFACE_RADIUS, spacing};
use gpui::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::tooltip::Tooltip;
use std::rc::Rc;

type RowClick = dyn Fn(&mut Window, &mut App) + 'static;

/// An optional icon, a title, one muted line and one muted detail on the right. Clicking the row is
/// its action; a row without one is inert.
pub(crate) struct ListRow {
    id: ElementId,
    label: SharedString,
    title: SharedString,
    subtitle: Option<SharedString>,
    icon: Option<AnyElement>,
    detail: Option<AnyElement>,
    action: Option<AnyElement>,
    action_pinned: bool,
    below: Option<AnyElement>,
    chevron: bool,
    focus: Option<FocusHandle>,
    on_click: Option<Rc<RowClick>>,
    tooltip: Option<SharedString>,
    question: bool,
    muted: bool,
    selected: bool,
}

/// The one waiting-question row (FigCraft `Inbox / Question row`), used by the Inbox, Project home
/// and the Away briefing: the question on up to two lines over who asked, its age at the right.
pub(crate) fn question_row(
    id: impl Into<ElementId>,
    question: &str,
    source: Option<String>,
    asked_at: hull_core::Timestamp,
) -> ListRow {
    let title = crate::decisions_view::join_question_punctuation(
        crate::components::plain_text(question).replace(['\r', '\n'], " "),
    );
    let label = source
        .as_ref()
        .map_or_else(|| title.clone(), |source| format!("{title}, {source}"));
    let mut row = ListRow::new(id, title)
        .label(label)
        .subtitle(source)
        .detail(crate::format::relative_age_since(asked_at));
    row.question = true;
    row
}

impl ListRow {
    pub(crate) fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        let title = title.into();
        Self {
            id: id.into(),
            label: title.clone(),
            title,
            subtitle: None,
            icon: None,
            detail: None,
            action: None,
            action_pinned: false,
            below: None,
            chevron: false,
            focus: None,
            on_click: None,
            tooltip: None,
            question: false,
            muted: false,
            selected: false,
        }
    }

    /// What the title's tooltip says instead of the title.
    pub(crate) fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// Quietens a title that no longer needs attention, such as an answered question.
    pub(crate) fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    pub(crate) fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// What assistive technology reads instead of the title.
    pub(crate) fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }

    pub(crate) fn subtitle(mut self, subtitle: Option<impl Into<SharedString>>) -> Self {
        self.subtitle = subtitle.map(Into::into);
        self
    }

    pub(crate) fn icon(mut self, icon: impl IntoElement) -> Self {
        self.icon = Some(icon.into_any_element());
        self
    }

    pub(crate) fn detail(mut self, detail: impl IntoElement) -> Self {
        self.detail = Some(detail.into_any_element());
        self
    }

    /// A second control on the row. It takes the detail's place on hover and keyboard focus.
    pub(crate) fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }

    /// A second control that always shows.
    pub(crate) fn pinned_action(mut self, action: impl IntoElement) -> Self {
        self.action_pinned = true;
        self.action(action)
    }

    /// What the row opens in place, under its own line.
    pub(crate) fn below(mut self, below: impl IntoElement) -> Self {
        self.below = Some(below.into_any_element());
        self
    }

    pub(crate) fn chevron(mut self) -> Self {
        self.chevron = true;
        self
    }

    /// The handle that selects this row; otherwise the list keeps one.
    pub(crate) fn focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    pub(crate) fn on_click(mut self, on_click: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(on_click));
        self
    }
}

/// Room an action takes at the right of its row.
const ACTION_SPACE: f32 = 28.0;

/// `scroll` is the page's, so a row focused by keyboard is scrolled into view.
pub(crate) fn row_list(
    rows: Vec<ListRow>,
    scroll: Option<&ScrollHandle>,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Div {
    let count = rows.len();
    let mut list = crate::components::raised_surface(cx.hull_theme())
        .w_full()
        .flex()
        .flex_col();
    for (index, row) in rows.into_iter().enumerate() {
        list = list.child(render_row(row, index, Some(count), scroll, window, cx));
    }
    list
}

/// A row of a list with no surface of its own, which moves its selection itself: only a row given
/// a focus handle is a tab stop.
pub(crate) fn flat_row(
    row: ListRow,
    index: usize,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    render_row(row, index, None, None, window, cx)
}

/// `count` is the number of rows in the bordered surface around this one, if there is one.
fn render_row(
    row: ListRow,
    index: usize,
    count: Option<usize>,
    scroll: Option<&ScrollHandle>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.hull_theme();
    let group = SharedString::from(format!("list-row-{}", row.id));
    let focus = row.on_click.is_some().then(|| {
        row.focus.clone().or_else(|| {
            count.map(|_| {
                window
                    .use_keyed_state(format!("{group}-focus"), cx, |_, cx| {
                        cx.focus_handle().tab_stop(true)
                    })
                    .read(cx)
                    .clone()
            })
        })
    });
    let focus = focus.flatten();
    let wrapper_focus = window
        .use_keyed_state(format!("{group}-within"), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone();
    let has_action = row.action.is_some();
    let pinned = row.action_pinned;
    let action_shown = has_action
        && (pinned
            || window.last_input_was_keyboard() && wrapper_focus.contains_focused(window, cx));
    // The list's border sits outside the rows, so their corners are one pixel tighter.
    let radius = px(SURFACE_RADIUS - 1.0);
    let tooltip = row.tooltip.unwrap_or_else(|| row.title.clone());
    let mut hull_row = HullRow::new(row.id)
        .accessibility_label(row.label)
        .w_full()
        .items_center()
        .gap(px(spacing::SM))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .selected(row.selected)
        .when(count.is_some() && index == 0, |row| {
            row.rounded_tl(radius).rounded_tr(radius)
        })
        .when(count == Some(index + 1) && row.below.is_none(), |row| {
            row.rounded_bl(radius).rounded_br(radius)
        })
        .children(row.icon.map(|icon| div().flex_none().child(icon)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(spacing::XXXS))
                .child(
                    div()
                        .id(SharedString::from(format!("{group}-title")))
                        .map(|title| {
                            if row.question {
                                title
                                    .line_clamp(2)
                                    .text_ellipsis()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                            } else {
                                title.truncate()
                            }
                        })
                        .when(row.muted, |title| title.text_color(theme.text_muted))
                        .text_size(px(BODY_SIZE))
                        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                        .child(row.title),
                )
                .children(row.subtitle.map(|subtitle| {
                    div()
                        .truncate()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(subtitle)
                })),
        )
        .children(row.detail.map(|detail| {
            div()
                .flex_none()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .when(pinned, |detail| detail.mr(px(ACTION_SPACE)))
                // Only paint changes on hover, so the swapped-in action moves nothing.
                .when(has_action && !pinned, |detail| {
                    let detail = detail.min_w(px(ACTION_SPACE)).flex().justify_end();
                    if action_shown {
                        detail.opacity(0.)
                    } else {
                        detail.group_hover(group.clone(), |style| style.opacity(0.))
                    }
                })
                .child(detail)
        }))
        .when(row.chevron, |element| {
            element.child(
                gpui_component::Icon::new(gpui_component::IconName::ChevronRight)
                    .text_color(theme.text_muted),
            )
        });
    if let Some(on_click) = row.on_click {
        // A selected row keeps the selected fill under the pointer.
        hull_row = hull_row
            .when(!row.selected, |row| row.hover_background(theme.hover))
            .cursor_pointer()
            .on_click(move |_: &ClickEvent, window, cx| on_click(window, cx));
    } else {
        hull_row = hull_row.interaction_feedback(false);
    }
    let was_focused = window
        .use_keyed_state(format!("{group}-reveal"), cx, |_, _| {
            Rc::<std::cell::Cell<bool>>::default()
        })
        .read(cx)
        .clone();
    let reveal = scroll.cloned().zip(focus.clone());
    if let Some(focus) = &focus {
        hull_row = hull_row.track_focus(focus);
    }
    div()
        .group(group.clone())
        .when(has_action, |row| row.track_focus(&wrapper_focus))
        .w_full()
        .when(index > 0, |row| row.border_t_1().border_color(theme.border))
        .when_some(reveal, |row, (scroll, focus)| {
            gpui_component::ElementExt::on_prepaint(
                row,
                crate::components::reveal_focused(scroll, focus, was_focused),
            )
        })
        .child(
            div()
                .relative()
                .w_full()
                .child(hull_row)
                .children(row.action.map(|action| {
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right(px(spacing::SM))
                        .flex()
                        .items_center()
                        .when(!action_shown, |action| {
                            action
                                .opacity(0.)
                                .group_hover(group, |style| style.opacity(1.))
                        })
                        // The row lies underneath, so a press on the action must not click it too.
                        .child(
                            div()
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(action),
                        )
                })),
        )
        .children(row.below)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{ListRow, row_list};
    use crate::components::{ActionSize, ActionVariant, action_button};
    use gpui::{Context, InteractiveElement as _, IntoElement, Render, Window};
    use std::{cell::Cell, rc::Rc};

    #[derive(Default)]
    struct Host {
        opened: Rc<Cell<usize>>,
        acted: Rc<Cell<usize>>,
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (opened, acted) = (self.opened.clone(), self.acted.clone());
            let action = action_button("act", ActionVariant::Quiet, ActionSize::Small)
                .label("Clear")
                .debug_selector(|| "act".into())
                .on_click(move |_, _, _| acted.set(acted.get() + 1));
            let row = ListRow::new("row", "Result")
                .action(action)
                .on_click(move |_, _| opened.set(opened.get() + 1));
            row_list(vec![row], None, window, cx)
        }
    }

    /// The action lies over its row. Opening the row too stole the focus the action had moved.
    #[gpui::test]
    fn clicking_a_rows_action_does_not_also_click_the_row(cx: &mut gpui::TestAppContext) {
        cx.update(crate::theme::init_test_app);
        let (host, window) = cx.add_window_view(|_, _| Host::default());
        let action = window.debug_bounds("act").expect("the action is drawn");
        window.simulate_click(action.center(), gpui::Modifiers::default());
        window.update(|_, cx| {
            let host = host.read(cx);
            assert_eq!((host.acted.get(), host.opened.get()), (1, 0));
        });
    }
}
