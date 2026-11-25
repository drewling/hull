use super::results::{
    Availability, PaletteDiagnosticDetail, PaletteResult, cap_seat_results, visible_results,
};
use super::{CommandPalette, PaletteCommandId, PaletteResultId, label_match_ranges};
use crate::format::truncate_seat_name;
use crate::hull_row::HullRow;
use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, CONTROL_HEIGHT_SM, ICON_SIZE, LABEL_SIZE, LIST_ROW_HEIGHT,
    META_SIZE, spacing,
};
use gpui::{
    App, Context, FontWeight, HighlightStyle, InteractiveElement, IntoElement, Keystroke,
    ParentElement, RenderOnce, Styled, StyledText, Task, WeakEntity, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::kbd::Kbd;
use gpui_component::list::{ListDelegate, ListState};
use gpui_component::{Icon, IconName, IndexPath, Selectable, Sizable, h_flex};

/// The list delegate: it owns the filtered results, grouped into list sections. The list owns the
/// query input and the selection.
pub(super) struct PaletteResults {
    items: Vec<PaletteResult>,
    results: Vec<PaletteResult>,
    seat_overflow: usize,
    pub(super) query: String,
    recent_seats: Vec<hull_core::SeatId>,
    palette: WeakEntity<CommandPalette>,
}

impl PaletteResults {
    pub(super) fn new(palette: WeakEntity<CommandPalette>) -> Self {
        Self {
            items: Vec::new(),
            results: Vec::new(),
            seat_overflow: 0,
            query: String::new(),
            recent_seats: Vec::new(),
            palette,
        }
    }

    pub(super) fn set_items(
        &mut self,
        items: Vec<PaletteResult>,
        running_seats: &[hull_core::SeatId],
    ) {
        self.items = items;
        for id in running_seats {
            self.remember_seat(id);
        }
        self.refilter();
    }

    pub(super) fn remember_seat(&mut self, id: &hull_core::SeatId) {
        self.recent_seats.retain(|recent| recent != id);
        self.recent_seats.insert(0, *id);
        self.recent_seats.truncate(5);
        self.refilter();
    }

    /// Swaps the prompt-command rows discovered from the project for a fresh set.
    pub(super) fn replace_discovered(&mut self, discovered: Vec<PaletteResult>) {
        self.items.retain(|item| {
            !matches!(
                item.id,
                PaletteResultId::PromptCommand(_)
                    | PaletteResultId::PromptCommandRetry
                    | PaletteResultId::PromptCommandEmpty
                    | PaletteResultId::PromptCommandDiagnostics
            )
        });
        self.items.extend(discovered);
        self.refilter();
    }

    fn refilter(&mut self) {
        (self.results, self.seat_overflow) = cap_seat_results(visible_results(
            &self.items,
            &self.query,
            &self.recent_seats,
        ));
    }

    pub(super) fn result_count(&self) -> usize {
        self.results.len() + self.seat_overflow
    }

    pub(super) fn seat_overflow_message(&self) -> Option<String> {
        (self.seat_overflow > 0)
            .then(|| format!("{} more seats. Keep typing to narrow.", self.seat_overflow))
    }

    /// Consecutive results with the same group form one section.
    fn section_sizes(&self) -> Vec<usize> {
        let mut sizes: Vec<usize> = Vec::new();
        let mut previous_group = None;
        for result in &self.results {
            if previous_group == Some(result.group.as_str()) {
                if let Some(last) = sizes.last_mut() {
                    *last += 1;
                }
            } else {
                previous_group = Some(result.group.as_str());
                sizes.push(1);
            }
        }
        sizes
    }

    pub(super) fn result_at(&self, path: IndexPath) -> Option<&PaletteResult> {
        let before: usize = self.section_sizes().iter().take(path.section).sum();
        self.results.get(before + path.row)
    }

    fn path_of_index(&self, index: usize) -> Option<IndexPath> {
        let mut remaining = index;
        for (section, size) in self.section_sizes().into_iter().enumerate() {
            if remaining < size {
                return Some(IndexPath::new(remaining).section(section));
            }
            remaining -= size;
        }
        None
    }

    pub(super) fn path_of(&self, id: &PaletteResultId) -> Option<IndexPath> {
        self.path_of_index(self.results.iter().position(|result| &result.id == id)?)
    }

    pub(super) fn first_available_path(&self) -> Option<IndexPath> {
        let index = self
            .results
            .iter()
            .position(|result| result.availability.is_available())
            .or(if self.results.is_empty() {
                None
            } else {
                Some(0)
            })?;
        self.path_of_index(index)
    }
}

impl ListDelegate for PaletteResults {
    type Item = PaletteRow;

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        query.clone_into(&mut self.query);
        self.refilter();
        Task::ready(())
    }

    fn sections_count(&self, _: &App) -> usize {
        self.section_sizes().len().max(1)
    }

    fn items_count(&self, section: usize, _: &App) -> usize {
        self.section_sizes().get(section).copied().unwrap_or(0)
    }

    fn render_section_header(
        &mut self,
        section: usize,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<impl IntoElement> {
        if self.query.trim().is_empty() {
            return None;
        }
        let group = self
            .result_at(IndexPath::new(0).section(section))?
            .group
            .clone();
        Some(
            div()
                .h(px(CONTROL_HEIGHT_SM))
                .px(px(spacing::XS))
                .flex()
                .items_center()
                .text_size(px(LABEL_SIZE))
                .text_color(cx.hull_theme().text_muted)
                .child(group),
        )
    }

    fn set_selected_index(
        &mut self,
        _: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
    }

    fn render_item(
        &mut self,
        path: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<PaletteRow> {
        let result = self.result_at(path)?;
        Some(PaletteRow {
            row: result_row(path, result, &self.query, &self.palette, cx),
            selected: false,
            compact: self.query.trim().is_empty(),
        })
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let query = &self.query;
        if query.is_empty() {
            return div().into_any_element();
        }
        div()
            .min_h(px(120.0))
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .text_size(px(BODY_SIZE))
            .text_color(theme.text)
            .child(format!(
                "No matches for \"{}\"",
                crate::format::ellipsize(query, 32)
            ))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Try a seat, command, skill or action name."),
            )
            .into_any_element()
    }
}

/// A result row. The list tells it whether it is selected, so the accent bar is added at render.
#[derive(IntoElement)]
pub(super) struct PaletteRow {
    row: HullRow,
    selected: bool,
    compact: bool,
}

impl Selectable for PaletteRow {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }
}

impl RenderOnce for PaletteRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let row = self.row.selected(self.selected);
        if self.compact {
            div()
                .w_full()
                .px(px(spacing::XS))
                .child(row.rounded(px(crate::theme::CONTROL_RADIUS)))
                .into_any_element()
        } else if self.selected {
            row.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(spacing::XS))
                    .w(px(spacing::XXXS))
                    .h(px(ICON_SIZE))
                    .bg(cx.hull_theme().accent),
            )
            .into_any_element()
        } else {
            row.into_any_element()
        }
    }
}

pub(super) fn diagnostic_details(
    selected: Option<&PaletteResult>,
    expanded: bool,
    cx: &App,
) -> Vec<impl IntoElement + use<>> {
    let details = selected
        .filter(|result| expanded && result.id == PaletteResultId::PromptCommandDiagnostics)
        .map(|result| result.diagnostic_details.as_slice())
        .unwrap_or_default();
    details
        .iter()
        .enumerate()
        .map(|(index, detail)| diagnostic_detail_row(detail, index, cx))
        .collect()
}

fn diagnostic_detail_row(
    diagnostic: &PaletteDiagnosticDetail,
    index: usize,
    cx: &App,
) -> impl IntoElement + use<> {
    div()
        .id(("palette-diagnostic-detail", index))
        .flex()
        .flex_col()
        .flex_shrink_0()
        .w_full()
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .gap(px(spacing::XXS))
        .text_size(px(META_SIZE))
        .text_color(cx.hull_theme().text_muted)
        .child(
            div()
                .min_w_0()
                .whitespace_normal()
                .child(diagnostic.path.clone()),
        )
        .child(
            div()
                .min_w_0()
                .whitespace_normal()
                .child(format!("· {}", diagnostic.reason)),
        )
}

pub(super) fn overflow_line(message: &str, cx: &App) -> impl IntoElement + use<> {
    div()
        .h(px(LIST_ROW_HEIGHT))
        .flex_shrink_0()
        .w_full()
        .px(px(spacing::XS))
        .flex()
        .items_center()
        .text_size(px(META_SIZE))
        .text_color(cx.hull_theme().text_faint)
        .child(message.to_owned())
}

fn result_row(
    path: IndexPath,
    result: &PaletteResult,
    query: &str,
    palette: &WeakEntity<CommandPalette>,
    cx: &App,
) -> HullRow {
    let theme = cx.hull_theme();
    let compact = query.trim().is_empty();
    let hover_palette = palette.clone();
    let mut row = HullRow::new(("palette-row", path.section * 1000 + path.row))
        .h(px(LIST_ROW_HEIGHT))
        .w_full()
        .flex_shrink_0()
        .px(px(if compact { spacing::SM } else { spacing::XS }))
        .relative()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(spacing::XS))
        .text_size(px(BODY_SIZE))
        .on_mouse_move(move |_, window, cx| {
            // The view or window may already be closed.
            hover_palette
                .update(cx, |palette, cx| palette.hover(path, window, cx))
                .ok();
        });
    if !compact && result.id == PaletteResultId::Command(PaletteCommandId::OpenProject) {
        row = row.child(
            Icon::new(IconName::Folder)
                .size(px(ICON_SIZE))
                .text_color(theme.text_muted),
        );
    }
    let label = div()
        .min_w(px(0.0))
        .overflow_hidden()
        .text_ellipsis()
        .child(result_label(result, query, cx));
    row = row.child(if compact {
        label.flex_1()
    } else {
        label.w(px(150.0)).flex_shrink_0()
    });
    if !compact {
        row = row.child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .text_ellipsis()
                .child(result.detail.clone()),
        );
    }
    if matches!(&result.id, PaletteResultId::PromptCommandRetry) {
        let retry_palette = palette.clone();
        row.child(
            Button::new("palette-command-retry")
                .label("Retry")
                .small()
                .outline()
                .on_click(move |_, window, cx| {
                    // The view or window may already be closed.
                    retry_palette
                        .update(cx, |palette, cx| palette.retry(window, cx))
                        .ok();
                }),
        )
    } else if let Availability::Unavailable(reason) = &result.availability
        && result.detail.as_str() != reason.as_str()
        && !matches!(&result.id, PaletteResultId::PromptCommandDiagnostics)
    {
        row.child(
            div()
                .max_w(px(180.0))
                .flex_shrink_0()
                .overflow_hidden()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .text_ellipsis()
                .child(reason.clone()),
        )
    } else if matches!(&result.availability, Availability::Available)
        && let Some(shortcut) = &result.shortcut
        && let Ok(stroke) = Keystroke::parse(shortcut)
    {
        if compact {
            row.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(Kbd::format(&stroke)),
            )
        } else {
            row.child(Kbd::new(stroke))
        }
    } else {
        row
    }
}

fn result_label(result: &PaletteResult, query: &str, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let available = matches!(&result.availability, Availability::Available);
    let visible_label = truncate_seat_name(&result.label, 30);
    let highlights = if available {
        label_match_ranges(&visible_label, query)
            .into_iter()
            .map(|range| {
                (
                    range,
                    HighlightStyle {
                        color: Some(theme.accent.into()),
                        font_weight: Some(FontWeight::SEMIBOLD),
                        ..Default::default()
                    },
                )
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    div()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_color(if available {
            theme.text
        } else {
            theme.text_faint
        })
        .child(StyledText::new(visible_label).with_highlights(highlights))
}

pub(super) fn footer(
    selected: Option<&PaletteResult>,
    diagnostics_expanded: bool,
    result_count: usize,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let enter_action = selected.map(|result| {
        let status = if matches!(&result.id, PaletteResultId::PromptCommandDiagnostics) {
            if diagnostics_expanded {
                "Hide"
            } else {
                "Details"
            }
        } else {
            match &result.availability {
                Availability::Unavailable(_) => "Unavailable",
                Availability::Available => match &result.id {
                    PaletteResultId::Seat(_)
                    | PaletteResultId::Command(PaletteCommandId::OpenProject) => "Open",
                    PaletteResultId::PromptCommand(_) => "Use",
                    PaletteResultId::PromptCommandRetry => "Retry",
                    PaletteResultId::PromptCommandEmpty
                    | PaletteResultId::PromptCommandDiagnostics => "Unavailable",
                    PaletteResultId::Command(_) => "Run",
                },
            }
        };
        h_flex()
            .items_center()
            .gap(px(spacing::XS))
            .children(Keystroke::parse("enter").ok().map(Kbd::new))
            .child(status)
    });
    let count_label = if result_count == 1 {
        "1 result".to_owned()
    } else {
        format!("{result_count} results")
    };
    div()
        .h(px(32.0))
        .flex_shrink_0()
        .w_full()
        .px(px(11.0))
        .flex()
        .items_center()
        .justify_between()
        .border_t_1()
        .border_color(theme.border)
        .text_size(px(LABEL_SIZE))
        .text_color(theme.text_faint)
        .child(
            h_flex()
                .items_center()
                .gap(px(12.0))
                .children(Keystroke::parse("up").ok().map(Kbd::new))
                .children(Keystroke::parse("down").ok().map(Kbd::new))
                .child("Navigate")
                .children(enter_action)
                .children(Keystroke::parse("esc").ok().map(Kbd::new))
                .child("Close"),
        )
        .child(count_label)
}

pub(super) fn notice(notice: &str, cx: &App) -> impl IntoElement + use<> {
    div()
        .w_full()
        .flex_shrink_0()
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .border_t_1()
        .border_color(cx.hull_theme().border)
        .text_size(px(LABEL_SIZE))
        .text_color(cx.hull_theme().text_faint)
        .whitespace_normal()
        .child(notice.to_owned())
}
