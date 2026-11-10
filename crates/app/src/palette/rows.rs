use super::results::{Availability, PaletteDiagnosticDetail, PaletteResult};
use super::state::PaletteState;
use super::{CommandPalette, PaletteCommandId, PaletteResultId, label_match_ranges};
use crate::format::truncate_seat_name;
use crate::hull_row::HullRow;
use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, CONTROL_HEIGHT_SM, ICON_SIZE, LABEL_SIZE, LIST_ROW_HEIGHT,
    META_SIZE, PALETTE_SEARCH_HEIGHT, spacing,
};
use gpui::{
    App, Context, FontWeight, HighlightStyle, InteractiveElement, IntoElement, Keystroke,
    ParentElement, Styled, StyledText, WeakEntity, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::kbd::Kbd;
use gpui_component::list::{ListDelegate, ListState};
use gpui_component::{Icon, IconName, IndexPath, Sizable, h_flex};

/// The list delegate: it owns the palette state, and results are grouped into list sections.
pub(super) struct PaletteResults {
    pub(super) state: PaletteState,
    palette: WeakEntity<CommandPalette>,
}

impl PaletteResults {
    pub(super) fn new(state: PaletteState, palette: WeakEntity<CommandPalette>) -> Self {
        Self { state, palette }
    }

    /// Consecutive results with the same group form one section.
    fn section_sizes(&self) -> Vec<usize> {
        let mut sizes: Vec<usize> = Vec::new();
        let mut previous_group = None;
        for result in self.state.results() {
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

    fn result_at(&self, path: IndexPath) -> Option<&PaletteResult> {
        let before: usize = self.section_sizes().iter().take(path.section).sum();
        self.state.results().get(before + path.row)
    }

    pub(super) fn selected_path(&self) -> Option<IndexPath> {
        let selected = self.state.selected_id()?;
        let index = self
            .state
            .results()
            .iter()
            .position(|result| &result.id == selected)?;
        let mut remaining = index;
        for (section, size) in self.section_sizes().into_iter().enumerate() {
            if remaining < size {
                return Some(IndexPath::new(remaining).section(section));
            }
            remaining -= size;
        }
        None
    }
}

impl ListDelegate for PaletteResults {
    type Item = HullRow;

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

    fn render_item(
        &mut self,
        path: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<HullRow> {
        let result = self.result_at(path)?;
        let selected = self.state.selected_id() == Some(&result.id);
        Some(result_row(
            path,
            result,
            selected,
            self.state.query(),
            &self.palette,
            cx,
        ))
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let query = self.state.query();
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

    fn set_selected_index(
        &mut self,
        path: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        if let Some(id) = path
            .and_then(|path| self.result_at(path))
            .map(|result| result.id.clone())
        {
            self.state.select_result(&id);
        }
    }
}

pub(super) fn search_header(state: &PaletteState, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let query = state.query();
    div()
        .h(px(PALETTE_SEARCH_HEIGHT))
        .flex_shrink_0()
        .w_full()
        .px(px(spacing::SM))
        .flex()
        .items_center()
        .gap(px(spacing::XS))
        .border_b_1()
        .border_color(theme.border)
        .text_size(px(BODY_SIZE))
        .text_color(theme.text_faint)
        .child(
            Icon::new(IconName::Search)
                .size(px(ICON_SIZE))
                .text_color(theme.text_faint),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(BODY_SIZE))
                .text_color(if query.is_empty() {
                    theme.text_faint
                } else {
                    theme.text
                })
                .child(if query.is_empty() {
                    "Search seats and actions".to_owned()
                } else {
                    state.query_with_caret()
                }),
        )
        .child(Kbd::new(Keystroke::parse("esc").expect("valid escape key")))
}

pub(super) fn diagnostic_details(state: &PaletteState, cx: &App) -> Vec<impl IntoElement + use<>> {
    let expanded = state.diagnostics_expanded()
        && matches!(
            state.selected_id(),
            Some(PaletteResultId::PromptCommandDiagnostics)
        );
    let details = state
        .selected_result()
        .filter(|_| expanded)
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
    selected: bool,
    query: &str,
    palette: &WeakEntity<CommandPalette>,
    cx: &App,
) -> HullRow {
    let theme = cx.hull_theme();
    let hover_id = result.id.clone();
    let hover_palette = palette.clone();
    let mut row = HullRow::new(("palette-row", path.section * 1000 + path.row))
        .selected(selected)
        .h(px(LIST_ROW_HEIGHT))
        .w_full()
        .flex_shrink_0()
        .px(px(spacing::XS))
        .relative()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(spacing::XS))
        .text_size(px(BODY_SIZE))
        .on_mouse_move(move |_, window, cx| {
            let _ = hover_palette.update(cx, |palette, cx| palette.hover(&hover_id, window, cx));
        });
    if selected {
        row = row.child(
            div()
                .absolute()
                .left(px(0.0))
                .top(px(spacing::XS))
                .w(px(spacing::XXXS))
                .h(px(ICON_SIZE))
                .bg(theme.accent),
        );
    }
    if result.id == PaletteResultId::Command(PaletteCommandId::OpenProject) {
        row = row.child(
            Icon::new(IconName::Folder)
                .size(px(ICON_SIZE))
                .text_color(theme.text_muted),
        );
    }
    row = row
        .child(
            div()
                .w(px(150.0))
                .flex_shrink_0()
                .overflow_hidden()
                .text_ellipsis()
                .child(result_label(result, query, cx)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .text_ellipsis()
                .child(result.detail.clone()),
        );
    if matches!(&result.id, PaletteResultId::PromptCommandRetry) {
        let retry_palette = palette.clone();
        row.child(
            Button::new("palette-command-retry")
                .label("Retry")
                .small()
                .outline()
                .on_click(move |_, window, cx| {
                    let _ = retry_palette.update(cx, |palette, cx| palette.retry(window, cx));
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
        row.child(Kbd::new(stroke))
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

pub(super) fn footer(state: &PaletteState, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let enter_action = state.selected_result().map(|result| {
        let status = if matches!(&result.id, PaletteResultId::PromptCommandDiagnostics) {
            if state.diagnostics_expanded() {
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
            .child(Kbd::new(
                Keystroke::parse("enter").expect("valid enter key"),
            ))
            .child(status)
    });
    let result_count = state.result_count();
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
                .child(Kbd::new(Keystroke::parse("up").expect("valid up key")))
                .child(Kbd::new(Keystroke::parse("down").expect("valid down key")))
                .child("Navigate")
                .children(enter_action)
                .child(Kbd::new(Keystroke::parse("esc").expect("valid escape key")))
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
