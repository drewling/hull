use super::*;

pub(super) fn palette_search_header(palette: &PaletteState, theme: &Theme) -> impl IntoElement {
    let query = palette.query();
    div()
        .h(px(PALETTE_SEARCH_HEIGHT))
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
                    palette.query_with_caret()
                }),
        )
        .child(Kbd::new(Keystroke::parse("esc").expect("valid escape key")))
}

pub(super) fn palette_results_rows(
    palette: &PaletteState,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    max_height: f32,
    scroll_handle: &ScrollHandle,
) -> impl IntoElement {
    let no_matches = !palette.query().is_empty()
        && palette.results().iter().any(|result| {
            matches!(
                &result.id,
                PaletteResultId::Command(PaletteCommandId::ClearSearch)
            )
        });
    let mut rows = div()
        .flex()
        .flex_col()
        .w_full()
        .max_h(px((max_height - 112.0).max(0.0)))
        .id("palette-results")
        .overflow_y_scroll()
        .track_scroll(scroll_handle);
    if let Some(selected_id) = palette.selected_id()
        && let Some(child_index) = palette_row_child_index(palette, selected_id, no_matches)
    {
        scroll_handle.scroll_to_item(child_index);
    }
    if no_matches {
        rows = rows.child(palette_no_matches(palette.query(), theme));
    }

    let mut previous_group: Option<&str> = None;
    for (index, result) in palette.results().iter().enumerate() {
        if !no_matches && previous_group != Some(result.group.as_str()) {
            previous_group = Some(result.group.as_str());
            rows = rows.child(
                div()
                    .h(px(CONTROL_HEIGHT_SM))
                    .flex_shrink_0()
                    .px(px(spacing::XS))
                    .flex()
                    .items_center()
                    .text_size(px(LABEL_SIZE))
                    .text_color(theme.text_muted)
                    .child(result.group.clone()),
            );
        }
        rows = rows.child(palette_result_row(
            index,
            result,
            palette.selected_id() == Some(&result.id),
            palette.query(),
            theme,
            shell,
        ));
        if palette.diagnostics_expanded()
            && palette.selected_id() == Some(&result.id)
            && matches!(&result.id, PaletteResultId::PromptCommandDiagnostics)
        {
            for (detail_index, diagnostic) in result.diagnostic_details.iter().take(5).enumerate() {
                rows = rows.child(palette_diagnostic_detail_row(
                    diagnostic,
                    detail_index,
                    theme,
                ));
            }
            let remaining = result.diagnostic_details.len().saturating_sub(5);
            if remaining > 0 {
                rows = rows.child(
                    div()
                        .h(px(CONTROL_HEIGHT_SM))
                        .flex_shrink_0()
                        .w_full()
                        .px(px(spacing::SM))
                        .flex()
                        .items_center()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(format!("{remaining} more")),
                );
            }
        }
        if palette.seat_overflow_count() > 0
            && matches!(&result.id, PaletteResultId::Seat(_))
            && palette.results()[index + 1..]
                .iter()
                .all(|next| !matches!(&next.id, PaletteResultId::Seat(_)))
            && let Some(message) = palette.seat_overflow_message()
        {
            rows = rows.child(palette_seat_overflow_row(&message, theme));
        }
    }
    rows
}

fn palette_diagnostic_detail_row(
    diagnostic: &crate::palette::PaletteDiagnosticDetail,
    index: usize,
    theme: &Theme,
) -> impl IntoElement {
    let path = diagnostic.path.clone();
    let tooltip = path.clone();
    let visible_path = middle_truncate(&path, 52);
    div()
        .h(px(CONTROL_HEIGHT_SM))
        .flex_shrink_0()
        .w_full()
        .px(px(spacing::SM))
        .flex()
        .items_center()
        .gap(px(spacing::XS))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .id(("palette-diagnostic-path", index))
                .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                .child(visible_path),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(format!("· {}", diagnostic.reason)),
        )
}

fn middle_truncate(text: &str, max_chars: usize) -> String {
    let characters = text.chars().collect::<Vec<_>>();
    if characters.len() <= max_chars {
        return text.to_owned();
    }
    let visible_chars = max_chars.saturating_sub(1);
    let prefix_len = visible_chars.div_ceil(2);
    let suffix_len = visible_chars - prefix_len;
    let prefix = characters[..prefix_len].iter().collect::<String>();
    let suffix = characters[characters.len() - suffix_len..]
        .iter()
        .collect::<String>();
    format!("{prefix}…{suffix}")
}

fn palette_seat_overflow_row(message: &str, theme: &Theme) -> impl IntoElement {
    div()
        .h(px(LIST_ROW_HEIGHT))
        .flex_shrink_0()
        .w_full()
        .px(px(spacing::XS))
        .flex()
        .items_center()
        .text_size(px(META_SIZE))
        .text_color(theme.text_faint)
        .child(message.to_owned())
}

fn palette_no_matches(query: &str, theme: &Theme) -> impl IntoElement {
    let query_preview = crate::format::ellipsize(query, 32);
    div()
        .min_h(px(120.0))
        .flex_shrink_0()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .text_size(px(BODY_SIZE))
        .text_color(theme.text)
        .child(format!("No matches for \"{query_preview}\""))
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Try a seat, command, skill or action name."),
        )
}

fn palette_result_row(
    index: usize,
    result: &crate::palette::PaletteResult,
    selected: bool,
    query: &str,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let hover_result_id = result.id.clone();
    let click_result_id = result.id.clone();
    let retry_row = matches!(&result.id, PaletteResultId::PromptCommandRetry);
    let hover_shell = (*shell).clone();
    let click_shell = (*shell).clone();
    let mut row = crate::hull_row::HullRow::new(("palette-row", index), theme)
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
        .on_mouse_move(move |_, _, cx| {
            let _ = hover_shell.update(cx, |shell, cx| {
                if shell.palette.selected_id() != Some(&hover_result_id)
                    && shell.palette.select_result(&hover_result_id)
                {
                    shell.palette_notice = None;
                    cx.notify();
                }
            });
        })
        .on_click(move |_, window, cx| {
            let _ = click_shell.update(cx, |shell, cx| {
                if shell.palette.select_result(&click_result_id) {
                    shell.palette_notice = None;
                    if !retry_row {
                        shell.activate_palette_selection(window, cx, false);
                    }
                }
            });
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

    row = row.child(
        div()
            .w(px(150.0))
            .flex_shrink_0()
            .overflow_hidden()
            .text_ellipsis()
            .child(palette_result_label(result, query, theme)),
    );
    let detail = match (&result.id, &result.availability) {
        (
            PaletteResultId::Command(PaletteCommandId::TakeControl),
            Availability::Unavailable(reason),
        ) => reason,
        _ => &result.detail,
    };
    row = row.child(
        div()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .text_ellipsis()
            .child(detail.to_owned()),
    );
    if matches!(&result.id, PaletteResultId::PromptCommandRetry) {
        row = row.child(palette_retry_button(shell));
    } else if let Availability::Unavailable(reason) = &result.availability
        && result.detail.as_str() != reason.as_str()
        && !matches!(
            &result.id,
            PaletteResultId::Command(PaletteCommandId::TakeControl)
                | PaletteResultId::PromptCommandDiagnostics
        )
    {
        row = row.child(
            div()
                .max_w(px(180.0))
                .flex_shrink_0()
                .overflow_hidden()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .text_ellipsis()
                .child(reason.clone()),
        );
    } else if matches!(&result.availability, Availability::Available)
        && let Some(shortcut) = &result.shortcut
        && let Ok(stroke) = Keystroke::parse(shortcut)
    {
        row = row.child(Kbd::new(stroke));
    }
    row
}

fn palette_retry_button(shell: &gpui::WeakEntity<AppShell>) -> impl IntoElement {
    let retry_shell = shell.clone();
    Button::new("palette-command-retry")
        .label("Retry")
        .small()
        .outline()
        .on_click(move |_, _, cx| {
            let _ = retry_shell.update(cx, |shell, cx| {
                shell.palette_notice = None;
                shell.refresh_palette_commands(cx);
            });
        })
}

fn palette_result_label(
    result: &crate::palette::PaletteResult,
    query: &str,
    theme: &Theme,
) -> impl IntoElement {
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

pub(super) fn palette_row_child_index(
    palette: &PaletteState,
    selected_id: &PaletteResultId,
    no_matches: bool,
) -> Option<usize> {
    let mut child_index = usize::from(no_matches);
    let mut previous_group = None;
    for (index, result) in palette.results().iter().enumerate() {
        if !no_matches && previous_group != Some(result.group.as_str()) {
            previous_group = Some(result.group.as_str());
            child_index += 1;
        }
        if &result.id == selected_id {
            return Some(child_index);
        }
        child_index += 1;
        if palette.seat_overflow_count() > 0
            && matches!(&result.id, PaletteResultId::Seat(_))
            && palette.results()[index + 1..]
                .iter()
                .all(|next| !matches!(&next.id, PaletteResultId::Seat(_)))
        {
            child_index += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::middle_truncate;

    #[test]
    fn diagnostic_path_truncation_keeps_the_filename_visible() {
        let path = "~/a/very/long/nested/path/to/definition.md";
        let truncated = middle_truncate(path, 32);

        assert_eq!(truncated.chars().count(), 32);
        assert!(truncated.starts_with("~/a/very/long/"));
        assert!(truncated.ends_with("definition.md"));
        assert_eq!(middle_truncate("short.md", 24), "short.md");
    }
}
