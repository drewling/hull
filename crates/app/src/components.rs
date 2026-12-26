use crate::theme::ActiveHullTheme as _;
use gpui::{App, ClickEvent, ElementId, FontWeight, IntoElement, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, ElementExt as _, FocusableExt as _, Sizable, StyledExt as _,
    button::{Button, ButtonVariants},
    h_flex,
    input::Input,
};
use std::rc::Rc;

/// Shared maximum width for chat-aligned surfaces.
pub(crate) const CHAT_COLUMN_MAX_WIDTH: f32 = 720.0;
/// Narrowest the chat pane may be squeezed by a side panel: the full column plus the composer's
/// horizontal padding, so the composer only narrows when the window itself does.
pub(crate) const CHAT_PANE_MIN_WIDTH: f32 = CHAT_COLUMN_MAX_WIDTH + 2. * crate::theme::spacing::LG;
/// Shared width for confirm and small-form dialogs.
pub(crate) const DIALOG_WIDTH: f32 = 420.0;
pub(crate) const DIALOG_SECONDARY_ACTION_WIDTH: f32 = 68.0;
/// Shared width for standard dialogs.
pub(crate) const STANDARD_DIALOG_WIDTH: f32 = 504.0;
pub(crate) const DIALOG_CONTENT_GAP: f32 = 20.0;
pub(crate) const FOCUS_REVEAL_INSET: f32 = crate::theme::spacing::XXS;

/// Horizontal inset every dialog uses; the footer separator reaches back over it.
pub(crate) const DIALOG_INSET: f32 = 24.0;

/// A dialog footer with FigCraft's full-width separator above the actions.
/// The one rule for activating a focused control from the keyboard: a plain, first Return or
/// Space press. Held keys, text composition and modified chords (Command-Return and the like) belong elsewhere.
pub(crate) fn is_plain_activation(event: &gpui::KeyDownEvent) -> bool {
    !event.is_held
        && !event.prefer_character_input
        && !event.keystroke.modifiers.modified()
        && ["enter", "return", "space"]
            .iter()
            .any(|key| event.keystroke.key.eq_ignore_ascii_case(key))
}

pub(crate) fn dialog_footer(cx: &gpui::App) -> gpui_component::dialog::DialogFooter {
    use gpui::{ParentElement as _, Styled as _};
    gpui_component::dialog::DialogFooter::new()
        .relative()
        .pt(px(DIALOG_INSET - 1.))
        .pb(px(DIALOG_INSET))
        .child(
            div()
                .absolute()
                .top_0()
                .left(px(-DIALOG_INSET))
                .right(px(-DIALOG_INSET))
                .h(px(1.))
                .bg(cx.hull_theme().border),
        )
}

type DefaultRun = Rc<dyn Fn(&mut Window, &mut App)>;

/// A form dialog's default action. Return and the primary button run the same closure under the
/// same enabled state, so the two cannot drift apart. The closure closes the dialog itself.
#[derive(Clone)]
pub(crate) struct DefaultAction {
    enabled: bool,
    run: DefaultRun,
}

impl DefaultAction {
    pub(crate) fn new(enabled: bool, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            enabled,
            run: Rc::new(run),
        }
    }

    /// The primary button, disabled exactly when Return does nothing.
    pub(crate) fn button(&self, id: impl Into<ElementId>) -> Button {
        let run = self.run.clone();
        action_button(id, ActionVariant::Primary, ActionSize::Default)
            .disabled(!self.enabled)
            .on_click(move |_, window, app| run(window, app))
    }

    /// The dialog's `on_ok` handler. It never closes the dialog itself.
    pub(crate) fn confirm(&self) -> impl Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static {
        let (enabled, run) = (self.enabled, self.run.clone());
        move |_, window, app| {
            if enabled {
                run(window, app);
            }
            false
        }
    }
}

pub(crate) fn dialog_close_action(label: &'static str, disabled: bool) -> gpui::Div {
    // `DialogClose` fills its parent, so this box keeps a lone Done or Cancel its own size and at
    // the footer's end edge.
    div().flex_none().child(
        gpui_component::dialog::DialogClose::new().trigger(move |button| {
            style_action_button(
                button.label(label),
                ActionVariant::Default,
                ActionSize::Default,
            )
            .w(px(DIALOG_SECONDARY_ACTION_WIDTH))
            .disabled(disabled)
        }),
    )
}

pub(crate) fn welcome_card<T: gpui::Styled + gpui::StatefulInteractiveElement>(
    button: T,
    theme: crate::theme::Theme,
    keyboard_focused: bool,
) -> T {
    let (hover_fill, hover_border) = theme.accent_hover();
    outlined_surface(button, theme)
        .h(px(crate::theme::WELCOME_CARD_HEIGHT))
        .flex_1()
        .justify_start()
        .px(px(crate::theme::WELCOME_CARD_PADDING))
        .bg(theme.bg)
        .text_color(theme.text)
        .text_size(px(crate::theme::BODY_SIZE))
        .hover(move |style| {
            let style = style.bg(hover_fill).border_color(hover_border);
            if keyboard_focused {
                style.shadow(vec![crate::theme::outer_focus_shadow(theme.focus)])
            } else if theme.dark {
                style
            } else {
                style.shadow(vec![
                    gpui::BoxShadow::new(px(0.), px(3.), theme.accent.opacity(36. / 255.).into())
                        .blur_radius(px(10.)),
                ])
            }
        })
        .active(move |style| {
            let style = style.bg(theme.selected).border_color(theme.border);
            if keyboard_focused {
                style
            } else {
                style.shadow_none()
            }
        })
        .focus_visible(move |style| {
            style.shadow(vec![crate::theme::outer_focus_shadow(theme.focus)])
        })
}

pub(crate) fn outlined_surface<T: gpui::Styled>(surface: T, theme: crate::theme::Theme) -> T {
    surface
        .rounded(px(crate::theme::SURFACE_RADIUS))
        .border_1()
        .border_color(theme.border)
}

pub(crate) fn raised_surface(theme: crate::theme::Theme) -> gpui::Div {
    outlined_surface(div(), theme).bg(theme.raised)
}

/// Code larger than this is shown as plain text so highlighting stays cheap on the UI thread.
pub(crate) const MAX_CODE_BLOCK_HIGHLIGHT_BYTES: usize = 16 * 1024;

/// A vertical scroll region with a scrollbar over a caller-owned handle, laid out like
/// `overflow_y_scrollbar()` (which keeps its handle private). `content` carries the
/// caller's size and children.
pub(crate) fn scroll_region_y(
    id: &'static str,
    handle: &gpui::ScrollHandle,
    mut content: gpui::Div,
) -> impl IntoElement {
    use gpui::{Overflow, PointRefinement, StyleRefinement};
    use gpui_component::scroll::{Scrollbar, ScrollbarAxis};
    let style = content.style();
    let root_style = StyleRefinement {
        size: style.size.clone(),
        min_size: style.min_size.clone(),
        max_size: style.max_size.clone(),
        flex_grow: style.flex_grow,
        flex_shrink: style.flex_shrink,
        flex_basis: style.flex_basis,
        align_self: style.align_self,
        overflow: PointRefinement {
            x: None,
            y: Some(Overflow::Hidden),
        },
        ..Default::default()
    };
    // The wrapper holds the maximum height; left on the content it would stop it overflowing.
    content.style().max_size.height = None;
    let content = content
        .id((gpui::ElementId::from(id), "content"))
        .flex_none()
        .h_auto()
        .min_h_full();
    let area = div()
        .id((gpui::ElementId::from(id), "area"))
        .size_full()
        .flex()
        .flex_col()
        .track_scroll(handle)
        .overflow_y_scroll()
        .child(content);
    div()
        .id(id)
        .size_full()
        .refine_style(&root_style)
        .relative()
        .flex()
        .flex_col()
        .child(gpui_kit::base::ScrollBounce::new(
            (gpui::ElementId::from(id), "bounce"),
            handle,
            area,
        ))
        .child(
            div().absolute().inset_0().child(
                Scrollbar::new(handle)
                    .id((gpui::ElementId::from(id), "scrollbar"))
                    .axis(ScrollbarAxis::Vertical)
                    .viewport_from_layout(),
            ),
        )
}

/// Scrolls only as far as needed to bring `bounds` inside the viewport with `inset` to spare.
fn reveal_scroll_bounds(
    scroll: &gpui::ScrollHandle,
    bounds: gpui::Bounds<gpui::Pixels>,
    inset: gpui::Pixels,
) -> bool {
    let viewport = scroll.bounds();
    let delta = if bounds.top() < viewport.top() + inset {
        viewport.top() + inset - bounds.top()
    } else if bounds.bottom() > viewport.bottom() - inset {
        viewport.bottom() - inset - bounds.bottom()
    } else {
        px(0.)
    };
    let mut offset = scroll.offset();
    let next_y = (offset.y + delta).clamp(-scroll.max_offset().y, px(0.));
    if next_y == offset.y {
        return false;
    }
    offset.y = next_y;
    scroll.set_offset(offset);
    true
}

pub(crate) enum RevealScroll {
    Container(gpui::ScrollHandle),
    BelowToast(gpui::ScrollHandle),
    List(gpui::ListState),
}

impl From<gpui::ScrollHandle> for RevealScroll {
    fn from(scroll: gpui::ScrollHandle) -> Self {
        Self::Container(scroll)
    }
}

impl From<gpui::ListState> for RevealScroll {
    fn from(list: gpui::ListState) -> Self {
        Self::List(list)
    }
}

pub(crate) fn focus_reveal_region(
    scroll: impl Into<RevealScroll> + 'static,
    focus: &gpui::FocusHandle,
    was_focused: &std::rc::Rc<std::cell::Cell<bool>>,
) -> gpui::Div {
    div()
        .track_focus(focus)
        .on_prepaint(reveal_focused(scroll, focus.clone(), was_focused.clone()))
}

pub(crate) fn reveal_focused(
    scroll: impl Into<RevealScroll>,
    focus: gpui::FocusHandle,
    was_focused: std::rc::Rc<std::cell::Cell<bool>>,
) -> impl FnOnce(gpui::Bounds<gpui::Pixels>, &mut gpui::Window, &mut gpui::App) {
    let scroll = scroll.into();
    move |bounds, window, cx| {
        let focused = focus.contains_focused(window, cx);
        let viewport = match &scroll {
            RevealScroll::Container(scroll) | RevealScroll::BelowToast(scroll) => scroll.bounds(),
            RevealScroll::List(_) => {
                if !was_focused.replace(focused) && focused {
                    // The list holds its layout borrow while its children prepaint.
                    window.defer(cx, move |window, cx| {
                        if focus.contains_focused(window, cx) {
                            reveal_bounds(scroll, bounds, window, cx);
                        }
                    });
                }
                return;
            }
        };
        let fully_clipped = bounds.bottom() <= viewport.top() || bounds.top() >= viewport.bottom();
        // Nested scroll regions can track the same focus with distinct reveal state.
        let newly_clipped_by_resize = window.with_global_id(
            gpui::ElementId::named_usize(
                "focus-reveal-viewport",
                std::rc::Rc::as_ptr(&was_focused) as usize,
            ),
            |id, window| {
                window.with_element_state(
                    id,
                    |previous: Option<(gpui::Size<gpui::Pixels>, bool)>, _| {
                        let newly_clipped = previous.is_some_and(|(size, was_clipped)| {
                            !was_clipped
                                && fully_clipped
                                && (viewport.size.height < size.height
                                    || viewport.size.width < size.width)
                        });
                        (newly_clipped, (viewport.size, fully_clipped))
                    },
                )
            },
        );
        let was_focused = was_focused.replace(focused);
        if !focused || (was_focused && !newly_clipped_by_resize) {
            return;
        }
        reveal_bounds(scroll, bounds, window, cx);
    }
}

pub(crate) fn popup_fallback_scroll(
    panel: gpui::Stateful<gpui::Div>,
    fallback: &(gpui::ScrollHandle, std::rc::Rc<std::cell::Cell<bool>>),
) -> gpui::Stateful<gpui::Div> {
    panel.when(fallback.1.get(), |panel| {
        panel.overflow_y_scroll().track_scroll(&fallback.0)
    })
}

pub(crate) fn wheel_moved_scroll(
    scroll: &gpui::ScrollHandle,
    fallback: &(gpui::ScrollHandle, std::rc::Rc<std::cell::Cell<bool>>),
    event: &gpui::ScrollEvent,
    window: &gpui::Window,
) -> bool {
    let scroll = if fallback.1.get() {
        &fallback.0
    } else {
        scroll
    };
    let offset = scroll.offset().y;
    let max = scroll.max_offset().y;
    let delta = event.delta.pixel_delta(window.line_height());
    let delta = if delta.y == px(0.) { delta.x } else { delta.y };
    // GPUI applies the wheel delta before clamping on the next layout.
    scroll.bounds().contains(&event.position)
        && offset.clamp(-max, px(0.)) != (offset - delta).clamp(-max, px(0.))
}

pub(crate) fn reveal_keyboard_highlight(
    scroll: gpui::ScrollHandle,
    active: std::rc::Rc<std::cell::Cell<bool>>,
    highlighted: bool,
    pending: std::rc::Rc<std::cell::Cell<bool>>,
) -> impl FnOnce(gpui::Bounds<gpui::Pixels>, &mut gpui::Window, &mut gpui::App) {
    move |bounds, window, cx| {
        if active.get() && highlighted && window.last_input_was_keyboard() && pending.replace(false)
        {
            reveal_bounds(scroll.into(), bounds, window, cx);
        }
    }
}

fn reveal_bounds(
    scroll: RevealScroll,
    mut bounds: gpui::Bounds<gpui::Pixels>,
    window: &gpui::Window,
    cx: &mut gpui::App,
) {
    use crate::toast_stack::ToastWindowExt as _;
    let below_toast = matches!(&scroll, RevealScroll::BelowToast(_));
    let viewport = match &scroll {
        RevealScroll::Container(scroll) | RevealScroll::BelowToast(scroll) => {
            let viewport = scroll.bounds();
            if below_toast
                && let Some(shelf) = window.toast_shelf_bounds(cx)
                && shelf.left() < bounds.right()
                && shelf.right() > bounds.left()
                && shelf.top() > viewport.top()
                && shelf.bottom() < viewport.bottom()
            {
                let clearance = (shelf.bottom() - viewport.top() + px(crate::theme::spacing::SM))
                    .max(px(FOCUS_REVEAL_INSET))
                    - px(FOCUS_REVEAL_INSET);
                bounds.origin.y -= clearance;
                bounds.size.height += clearance;
            }
            if reveal_scroll_bounds(scroll, bounds, px(FOCUS_REVEAL_INSET)) {
                cx.refresh_windows();
            }
            return;
        }
        RevealScroll::List(list) => list.viewport_bounds(),
    };
    let inset = px(FOCUS_REVEAL_INSET);
    let delta = if bounds.top() < viewport.top() + inset {
        viewport.top() + inset - bounds.top()
    } else if bounds.bottom() > viewport.bottom() - inset {
        viewport.bottom() - inset - bounds.bottom()
    } else {
        px(0.)
    };
    if delta != px(0.) {
        if let RevealScroll::List(list) = scroll {
            list.scroll_by(-delta);
        }
        cx.refresh_windows();
    }
}

mod button_style;
mod copy_button;
mod disclosure;
mod instructions_editor;
mod list_state;
mod menu_style;
mod resize_divider;
mod row_list;
mod segmented;
mod settings;
mod toggle;
pub(crate) use disclosure::{DisclosureChevron, DisclosureReveal, DisclosureState, enter_progress};
pub(crate) use instructions_editor::{instructions_error, instructions_textarea};
pub(crate) use toggle::{checkbox, compact_toggle, toggle};

pub(crate) use button_style::native_glass;
use button_style::{SolidTone, glass, solid};
pub(crate) use copy_button::copy_button;
pub(crate) use list_state::{
    empty_state, error_message, error_row, error_row_bindings, error_state,
    error_state_with_button, loading_state, loading_status, muted_note,
};
pub(crate) use menu_style::MenuStyle;
pub(crate) use resize_divider::{
    ResizeLeft, ResizeRight, horizontal_divider_bindings, resize_divider,
};
pub(crate) use row_list::{ListRow, flat_row, question_row, row_list};
pub(crate) use segmented::{segmented_control, segmented_track};
pub(crate) use settings::{
    settings_group, settings_page, settings_row, settings_row_box, settings_row_shell,
    settings_row_text, settings_section, settings_tile,
};

pub(crate) fn text_input_state(
    input: Input,
    disabled: bool,
    invalid: bool,
    cx: &gpui::App,
) -> Input {
    let theme = cx.hull_theme();
    gpui::Styled::h(input, px(crate::theme::CONTROL_HEIGHT))
        .disabled(disabled)
        .when(disabled, |input| {
            input.bg(theme.disabled_surface.opacity(0.6))
        })
        .when(invalid && !disabled, |input| {
            input.border_color(theme.status_error)
        })
}

pub(crate) fn search_input(input: Input, cx: &gpui::App) -> Input {
    input.prefix(
        gpui_component::Icon::new(gpui_component::IconName::Search)
            .text_color(cx.hull_theme().text_muted),
    )
}

pub(crate) fn settings_search_input(input: Input, cx: &gpui::App) -> Input {
    gpui::Styled::h(search_input(input, cx), px(crate::theme::CONTROL_HEIGHT))
}

pub(crate) fn select_trigger(
    id: impl Into<gpui::ElementId>,
    disabled: bool,
    cx: &gpui::App,
) -> Button {
    let theme = cx.hull_theme();
    action_button(id, ActionVariant::Default, ActionSize::Default)
        .dropdown_caret(true)
        .focus_ring(false)
        .when(!disabled, |button| {
            button.focus_visible(move |style| {
                style.shadow(vec![crate::theme::outer_focus_shadow(theme.focus)])
            })
        })
}

/// The button treatments of FigCraft `Atoms > Button`, plus the composer's glass selector. Links
/// come from [`link_action`].
#[derive(Clone, Copy)]
pub(crate) enum ActionVariant {
    /// The one main action on a screen: accent pill.
    Primary,
    /// Every other standalone action, labelled or icon: raised fill and a border, in glass at
    /// regular size. Compact ones repeat on rows, where a glass view each would cost scrolling.
    Default,
    /// Danger pill.
    Destructive,
    /// Icon-only, round and unfilled, for controls repeated on rows and compact bars.
    Quiet,
    /// The composer's few compact chips: Default in glass.
    Selector,
    /// Only a segment of [`segmented_control`], whose track is its surface. Anything else that
    /// acts as a button uses another treatment.
    Plain,
}

/// The height of an action, and whether it is a round icon button. Quiet is always round.
#[derive(Clone, Copy)]
pub(crate) enum ActionSize {
    Small,
    Default,
    SmallIcon,
    Icon,
}

/// The Retry button of an error toast.
pub(crate) fn toast_retry(id: impl Into<gpui::ElementId>) -> Button {
    action_button(id, ActionVariant::Default, ActionSize::Default)
        .label("Retry")
        .flex_shrink_0()
}

pub(crate) fn action_button(
    id: impl Into<gpui::ElementId>,
    variant: ActionVariant,
    size: ActionSize,
) -> Button {
    style_action_button(Button::new(id), variant, size)
}

/// Agent text for a preview or a question: no fences, headings, code marks or bold marks. Code keeps
/// its exact characters, and a mark that could be literal, such as a path's `**`, stays.
pub(crate) fn plain_text(text: &str) -> String {
    let mut fenced = false;
    let mut lines = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed
            .strip_prefix("```")
            .is_some_and(|language| !language.contains(|c: char| c == '`' || c.is_whitespace()))
        {
            fenced = !fenced;
        } else if fenced {
            lines.push(line.to_owned());
        } else {
            let heading = trimmed.trim_start_matches('#');
            lines.push(plain_line(
                if heading.len() < trimmed.len() && heading.starts_with(' ') {
                    heading.trim_start()
                } else {
                    line
                },
            ));
        }
    }
    lines.join("\n")
}

fn plain_line(mut rest: &str) -> String {
    // Code is settled first, so nothing inside it can be taken for a bold mark.
    let mut chars: Vec<(char, bool)> = Vec::new();
    while let Some(start) = rest.find('`') {
        let (text, code) = rest.split_at(start);
        if let Some(text) = text.strip_suffix('\\') {
            // An escaped backtick is only a character.
            chars.extend(text.chars().chain(['`']).map(|c| (c, false)));
            rest = &code[1..];
            continue;
        }
        chars.extend(text.chars().map(|c| (c, false)));
        let (marks, after) = code.split_at(code.len() - code.trim_start_matches('`').len());
        let end = after.match_indices(marks).map(|(end, _)| end).find(|&end| {
            !after[..end].ends_with('`') && !after[end + marks.len()..].starts_with('`')
        });
        let (literal, next) = end.map_or((marks, after), |end| {
            (&after[..end], &after[end + marks.len()..])
        });
        chars.extend(literal.chars().map(|c| (c, true)));
        rest = next;
    }
    chars.extend(rest.chars().map(|c| (c, false)));

    let at = |index: usize| chars.get(index).map(|(c, _)| *c);
    let star = |index: usize| chars.get(index) == Some(&('*', false));
    let mut bold = Vec::new();
    let mut open = None;
    for index in 0..chars.len() {
        let before = index.checked_sub(1);
        if !(star(index) && star(index + 1)) || star(index + 2) || before.is_some_and(star) {
            continue;
        }
        let (before, after) = (before.and_then(at), at(index + 2));
        if let Some(start) = open {
            if before.is_some_and(|c| !c.is_whitespace() && c != '/')
                && after.is_none_or(|c| {
                    c.is_whitespace() || matches!(c, '.' | ',' | ':' | ';' | '!' | '?' | ')')
                })
            {
                bold.extend([start, start + 1, index, index + 1]);
                open = None;
            }
        } else if before.is_none_or(|c| c.is_whitespace() || c == '(')
            && chars
                .get(index + 2)
                .is_some_and(|(c, code)| *code || c.is_alphanumeric())
        {
            open = Some(index);
        }
    }
    chars
        .iter()
        .enumerate()
        .filter(|(index, _)| !bold.contains(index))
        .map(|(_, (c, _))| c)
        .collect()
}

pub(crate) fn needs_message_preview(body: &str) -> bool {
    body.lines().nth(3).is_some() || body.chars().nth(180).is_some()
}

pub(crate) fn message_disclosure(
    id: String,
    expanded: bool,
    subject: &str,
    cx: &gpui::App,
) -> Button {
    use gpui_component::Selectable as _;
    let label = if expanded {
        "Hide full message"
    } else {
        "Show full message"
    };
    let icon = if expanded {
        gpui_component::IconName::ChevronUp
    } else {
        gpui_component::IconName::ChevronDown
    };
    quiet_icon_action(id.clone(), icon, (label, format!("{label} {subject}")), cx)
        .debug_selector(move || id.clone())
        .toggled(expanded)
        .selected(expanded)
}

/// A small quiet icon-only action with a tooltip and an accessible name, such as Rewind or Take back.
pub(crate) fn quiet_icon_action(
    id: impl Into<gpui::ElementId>,
    icon: impl Into<gpui_component::Icon>,
    (tooltip, accessibility_label): (&str, impl Into<gpui::SharedString>),
    cx: &gpui::App,
) -> Button {
    action_button(id, ActionVariant::Quiet, ActionSize::Small)
        .child(gpui_component::Icon::new(icon).text_color(cx.hull_theme().text_muted))
        .tooltip(tooltip.to_owned())
        .accessibility_label(accessibility_label)
}

/// Navigation inside content, such as Open Reviewer: an accent label with no fill, underlined on
/// hover and focus. The caller may add a leading icon.
pub(crate) fn link_action(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
) -> Button {
    const GROUP: &str = "link-action";
    let label = label.into();
    let height = px(crate::theme::CONTROL_HEIGHT_SM);
    Button::new(id)
        .link()
        .small()
        .h(height)
        .rounded(height / 2.)
        // No underline at rest: the kit's link variant draws one.
        .text_decoration_0()
        .group(GROUP)
        .focus_visible(|style| style.text_decoration_1())
        .accessibility_label(label.clone())
        .child(
            div()
                .min_w_0()
                .truncate()
                .group_hover(GROUP, |style| style.text_decoration_1())
                .child(label),
        )
}

fn style_action_button(button: Button, variant: ActionVariant, size: ActionSize) -> Button {
    let height = px(match size {
        ActionSize::Small | ActionSize::SmallIcon => crate::theme::CONTROL_HEIGHT_SM,
        ActionSize::Default | ActionSize::Icon => crate::theme::CONTROL_HEIGHT,
    });
    let button = match size {
        ActionSize::Small | ActionSize::SmallIcon => button.small(),
        ActionSize::Default | ActionSize::Icon => button.with_size(gpui_component::Size::Medium),
    };
    let button = match variant {
        ActionVariant::Primary => solid(button.primary(), SolidTone::Primary),
        // The kit's default button, in the colours `Theme::apply_to_kit` gives it.
        ActionVariant::Default if matches!(size, ActionSize::Default | ActionSize::Icon) => {
            glass(button)
        }
        ActionVariant::Default => button,
        ActionVariant::Destructive => solid(button.danger(), SolidTone::Danger),
        ActionVariant::Selector => glass(button),
        ActionVariant::Quiet | ActionVariant::Plain => button.ghost(),
    };
    let pill = |button: Button| {
        button
            .h(height)
            .rounded(height / 2.)
            .px(px(crate::theme::spacing::SM))
    };
    match (variant, size) {
        (ActionVariant::Quiet, _) | (_, ActionSize::SmallIcon | ActionSize::Icon) => button
            .w(height)
            .min_w(height)
            .h(height)
            .p_0()
            .rounded_full(),
        (ActionVariant::Default, ActionSize::Small) => pill(button)
            .min_w(px(72.))
            .px(px(crate::theme::spacing::XS)),
        _ => pill(button),
    }
}

pub(crate) fn inset_focus_control(
    child: impl IntoElement,
    focus: &gpui::FocusHandle,
    window: &gpui::Window,
    cx: &gpui::App,
    (radius, show_focus): (f32, bool),
) -> impl IntoElement + gpui::Styled {
    let ring = crate::theme::focus_ring(child, focus, window, cx)
        .border_0()
        .relative()
        .rounded(px(radius))
        .when(
            show_focus && focus.is_focused(window) && window.last_input_was_keyboard(),
            |ring| {
                ring.child(crate::theme::focus_outline(
                    radius,
                    0.,
                    cx.hull_theme().focus,
                ))
            },
        );
    #[cfg(feature = "offscreen-capture")]
    let ring = {
        use gpui_kit::TestSupportExt as _;
        ring.id(gpui::ElementId::from(focus))
            .test_support()
            .track_focus(&focus.clone().tab_stop(true))
    };
    ring
}

pub(crate) fn composer_menu_row(keyboard_highlight: bool, cx: &gpui::App) -> gpui::Div {
    div()
        .h(px(crate::theme::CONTROL_HEIGHT))
        .w_full()
        .flex()
        .items_center()
        .menu_row_style()
        .text_size(px(crate::theme::BODY_SIZE))
        .text_color(cx.hull_theme().text)
        .when(keyboard_highlight, |row| composer_menu_row_focus(row, cx))
}

/// The clickable, non-focusable wrapper every menu row sits in. `checked` is
/// `Some` for radio rows and `None` for plain items.
pub(crate) fn menu_row_button(
    id: impl Into<gpui::ElementId>,
    checked: Option<bool>,
    label: impl Into<gpui::SharedString>,
) -> gpui_kit::base::Button {
    gpui_kit::base::Button::new(id)
        .role(if checked.is_some() {
            gpui::Role::MenuItemRadio
        } else {
            gpui::Role::MenuItem
        })
        .when_some(checked, |row, on| row.aria_toggled(on.into()))
        .accessibility_label(label)
        .focusable(false)
        .tab_stop(false)
        .w_full()
}

pub(crate) fn composer_menu_row_focus<T: gpui::Styled>(row: T, cx: &gpui::App) -> T {
    row.shadow(vec![crate::theme::inset_focus_shadow(
        cx,
        px(crate::theme::spacing::XXXS),
    )])
}

/// Menu panel capped to the window so a long list scrolls instead of running off screen.
pub(crate) fn composer_menu_shell(
    id: &'static str,
    window: &gpui::Window,
    cx: &gpui::App,
) -> gpui::Stateful<gpui::Div> {
    use gpui_component::ActiveTheme as _;
    let glass = crate::composer_pill::control_glass::underlay(
        format!("{id}-glass"),
        crate::theme::MENU_RADIUS,
        cx.theme().popover,
        false,
    );
    div()
        .id(id)
        .min_h_0()
        .max_h(window.viewport_size().height - px(16.))
        .menu_content_style()
        .flex()
        .flex_col()
        .menu_surface_style(cx)
        .relative()
        .bg(gpui::transparent_black())
        .child(glass)
}

/// Height of the fade over a transcript's bottom edge, and the rest its last row leaves under it.
pub(crate) const BOTTOM_FADE_HEIGHT: f32 = crate::theme::spacing::LG;

/// Softens the cut where scrolling content leaves through a viewport edge; it passes pointer
/// events through. The top one is short, so it stays clear of the controls below it.
pub(crate) fn scroll_fade(top: bool, cx: &gpui::App) -> gpui::Div {
    let background: gpui::Hsla = cx.hull_theme().bg.into();
    let (angle, height) = if top {
        (0., crate::theme::spacing::XS)
    } else {
        (180., BOTTOM_FADE_HEIGHT)
    };
    div()
        .absolute()
        .when(top, |fade| fade.top_0())
        .when(!top, |fade| fade.bottom_0())
        .left_0()
        .right_0()
        .h(px(height))
        .bg(gpui::linear_gradient(
            angle,
            gpui::linear_color_stop(background.opacity(0.), 0.),
            gpui::linear_color_stop(background, 1.),
        ))
}

/// Carries a pane's vertical divider up through the title strip to the window's top edge. The
/// caller places it on the line the pane draws.
pub(crate) fn titlebar_divider(cx: &gpui::App) -> gpui::Div {
    div()
        .absolute()
        .top(px(-crate::shell::TITLEBAR_HEIGHT))
        .h(px(crate::shell::TITLEBAR_HEIGHT))
        .w(px(1.))
        .bg(cx.hull_theme().border)
}

pub(crate) fn page_title(text: impl IntoElement) -> gpui::Div {
    div()
        .text_size(px(crate::theme::PAGE_TITLE_SIZE))
        .line_height(px(crate::theme::PAGE_TITLE_LINE))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

/// Widest a page's column gets; Chat and Inbox keep their own layouts.
const PAGE_COLUMN_WIDTH: f32 = 700.0;
/// Every page title starts 84 pt down the window, at every width.
pub(crate) const PAGE_TITLE_TOP: f32 = 84.0 - crate::shell::TITLEBAR_HEIGHT;
/// The back button sits above the title, 46 pt down the window, so it never moves the title.
const PAGE_BACK_TOP: f32 = 46.0 - crate::shell::TITLEBAR_HEIGHT;

/// The one page frame: a centred column under the titlebar. The caller owns the scroll region.
pub(crate) fn page_column(back: Option<Button>, content: impl IntoElement) -> gpui::Div {
    div().w_full().flex().justify_center().child(
        div()
            .w_full()
            .min_w_0()
            .max_w(px(PAGE_COLUMN_WIDTH + 2.0 * crate::theme::spacing::LG))
            .px(px(crate::theme::spacing::LG))
            .child(
                div()
                    .relative()
                    .w_full()
                    .pt(px(PAGE_TITLE_TOP))
                    .pb(px(crate::theme::spacing::XL))
                    .children(back.map(|back| {
                        h_flex()
                            .absolute()
                            .top(px(PAGE_BACK_TOP))
                            .left_0()
                            .child(back)
                    }))
                    .child(content),
            ),
    )
}

/// "Back to {name}", for the page frame.
pub(crate) fn back_button(id: impl Into<gpui::ElementId>, name: &str) -> Button {
    action_button(id, ActionVariant::Default, ActionSize::Default)
        .icon(gpui_component::IconName::ArrowLeft)
        .label(format!("Back to {name}"))
}

pub(crate) fn section_heading(
    label: impl IntoElement,
    trailing: Option<gpui::AnyElement>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let label = div()
        .flex_1()
        .min_w_0()
        .text_size(px(16.))
        .line_height(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child(label);
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(crate::theme::spacing::XS))
        .child(label)
        .when_some(trailing, gpui::ParentElement::child)
}

#[cfg(test)]
mod activation_tests {
    use super::is_plain_activation;
    use gpui::{KeyDownEvent, Keystroke};

    fn press(key: &'static str, is_held: bool) -> bool {
        is_plain_activation(&KeyDownEvent {
            keystroke: Keystroke::parse(key).unwrap(),
            is_held,
            prefer_character_input: false,
        })
    }

    #[test]
    fn only_a_plain_first_return_or_space_activates() {
        assert!(press("enter", false) && press("space", false));
        assert!(!press("enter", true) && !press("space", true));
        for chord in [
            "cmd-enter",
            "shift-enter",
            "alt-space",
            "ctrl-space",
            "fn-enter",
        ] {
            assert!(!press(chord, false), "{chord}");
        }
        assert!(!press("a", false));
    }
}

#[cfg(test)]
mod plain_text_tests {
    use super::plain_text;

    #[test]
    fn questions_lose_markdown_marks_but_keep_literal_characters() {
        assert_eq!(
            plain_text("## **Yes**, `*.rs`\n#12 is 2 * 3"),
            "Yes, *.rs\n#12 is 2 * 3"
        );
        // What the user approves is what the seat asked, character for character.
        for (asked, shown) in [
            (
                "Delete build/**/*.json and **/tmp/**?",
                "Delete build/**/*.json and **/tmp/**?",
            ),
            (
                "Run ```rm a``` or ``echo `b` `` (**now**)?",
                "Run rm a or echo `b`  (now)?",
            ),
            ("```\n# **all**\n```", "# **all**"),
            (
                "**Run `rm -rf build/** dist/**`?**",
                "Run rm -rf build/** dist/**?",
            ),
            (
                "**Check ``a`b``** then run `rm build/** dist/**`",
                "Check a`b then run rm build/** dist/**",
            ),
            (
                "Use \\` to quote `**bold** text`.",
                "Use ` to quote **bold** text.",
            ),
            ("**Delete build/** now?**", "Delete build/** now?"),
            ("**Keep `a/**/b` only.** 2**3", "Keep a/**/b only. 2**3"),
        ] {
            assert_eq!(plain_text(asked), shown);
        }
    }
}
