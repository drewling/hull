use super::*;

#[gpui::test]
fn detail_question_keeps_final_question_mark_with_word_at_supported_widths(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        let original = "Should we merge the release now, or wait until the final cost estimate is available and the team has reviewed its impact?";
        let text = join_question_punctuation(original.to_owned());
        let mut font = gpui::font(".AppleSystemUIFont");
        font.weight = gpui::FontWeight::SEMIBOLD;
        let mut wrapper = cx.text_system().line_wrapper(font, gpui::px(20.));
        for width in 384..=395 {
            assert!(!wrapper.wrap_line(&[gpui::LineFragment::text(&text)], gpui::px(width as f32), gpui::IndentAdjustment::NoIndent).any(|boundary| text[boundary.ix..].trim_start_matches('\u{2060}') == "?"), "question mark orphaned at {width}pt");
        }
    });
}

#[gpui::test]
fn question_mark_before_suffix_does_not_start_a_wrapped_line(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        let original = "Which support channel should launch first? (batch 10)";
        let text = join_question_punctuation(original.to_owned());
        assert_eq!(text.replace('\u{2060}', ""), original);
        assert_eq!(
            join_question_punctuation("Read notes.txt: next step".to_owned()),
            "Read notes.txt: next step"
        );
        let unicode = "¿Listo? (東京) 你好!";
        assert_eq!(
            join_question_punctuation(unicode.to_owned()).replace('\u{2060}', ""),
            unicode
        );
        let mut wrapper = cx
            .text_system()
            .line_wrapper(gpui::font("Helvetica"), gpui::px(13.));
        for width in 80..=352 {
            for boundary in wrapper.wrap_line(
                &[gpui::LineFragment::text(&text)],
                gpui::px(width as f32),
                gpui::IndentAdjustment::NoIndent,
            ) {
                assert!(
                    !text[boundary.ix..]
                        .trim_start_matches([' ', '\u{2060}'])
                        .starts_with('?'),
                    "question mark orphaned at {width}pt"
                );
            }
        }
    });
}

#[gpui::test]
fn question_punctuation_stays_with_its_final_word_when_it_fits(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        let text_system = gpui::WindowTextSystem::new(cx.text_system().clone());
        let text = "When should we review the new navigation\u{2060}?";
        let run = gpui::TextRun {
            font: gpui::font("Helvetica"),
            ..Default::default()
        };
        let last_word = "navigation\u{2060}?";
        let last_word_width = text_system
            .shape_text(
                last_word.into(),
                gpui::px(13.),
                &[gpui::TextRun {
                    len: last_word.len(),
                    ..run.clone()
                }],
                None,
                None,
            )
            .unwrap()[0]
            .width();
        let mut wrapper = cx
            .text_system()
            .line_wrapper(gpui::font("Helvetica"), gpui::px(13.));
        let fragments = [gpui::LineFragment::text(text)];
        let mut checked = 0;
        for width in 80..400 {
            let width = gpui::px(width as f32);
            if width < last_word_width {
                continue;
            }
            let lines = text_system
                .shape_text(
                    text.into(),
                    gpui::px(13.),
                    &[gpui::TextRun {
                        len: text.len(),
                        ..run.clone()
                    }],
                    Some(width),
                    None,
                )
                .unwrap();
            let layout = &lines[0];
            for boundary in layout.wrap_boundaries() {
                let index = layout.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index;
                assert!(text.is_char_boundary(index));
                assert_ne!(
                    text[index..].trim_start_matches('\u{2060}'),
                    "?",
                    "orphan at width {width:?}, byte {index}"
                );
            }
            for boundary in wrapper.wrap_line(&fragments, width, gpui::IndentAdjustment::NoIndent) {
                assert!(text.is_char_boundary(boundary.ix));
                assert_ne!(
                    text[boundary.ix..].trim_start_matches('\u{2060}'),
                    "?",
                    "raw wrap orphan at width {width:?}"
                );
            }
            checked += 1;
        }
        assert!(checked > 0);
    });
}

#[gpui::test]
fn word_joiner_preserves_ordinary_breaks_and_overwide_progress(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        let text_system = gpui::WindowTextSystem::new(cx.text_system().clone());
        let shape = |text: &str, width| {
            text_system
                .shape_text(
                    text.to_owned().into(),
                    gpui::px(13.),
                    &[gpui::TextRun {
                        len: text.len(),
                        font: gpui::font("Helvetica"),
                        ..Default::default()
                    }],
                    width,
                    None,
                )
                .unwrap()
                .remove(0)
        };
        let ordinary = "alpha?beta";
        let width = shape("alpha", None).width() + gpui::px(1.);
        let mut wrapper = cx
            .text_system()
            .line_wrapper(gpui::font("Helvetica"), gpui::px(13.));
        assert!(
            wrapper
                .wrap_line(
                    &[gpui::LineFragment::text(ordinary)],
                    width,
                    gpui::IndentAdjustment::NoIndent
                )
                .any(|boundary| boundary.ix == 5)
        );
        let line = shape(ordinary, Some(width));
        assert!(
            line.wrap_boundaries().iter().any(|boundary| {
                line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index == 5
            }),
            "unjoined question mark remains a break opportunity"
        );

        let overwide = "éééééé\u{2060}?";
        let line = shape(overwide, Some(gpui::px(1.)));
        let indices = line
            .wrap_boundaries()
            .iter()
            .map(|boundary| line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index)
            .collect::<Vec<_>>();
        assert!(!indices.is_empty());
        assert!(
            indices
                .iter()
                .all(|index| overwide.is_char_boundary(*index))
        );
        assert!(
            indices.windows(2).all(|pair| pair[0] < pair[1]),
            "overwide wrapping must advance"
        );
        let raw_indices = wrapper
            .wrap_line(
                &[gpui::LineFragment::text(overwide)],
                gpui::px(1.),
                gpui::IndentAdjustment::NoIndent,
            )
            .map(|boundary| boundary.ix)
            .collect::<Vec<_>>();
        assert!(!raw_indices.is_empty());
        assert!(
            raw_indices
                .iter()
                .all(|index| overwide.is_char_boundary(*index))
        );
        assert!(raw_indices.windows(2).all(|pair| pair[0] < pair[1]));
    });
}

pub(crate) fn answer_settled(view: &DecisionsView) -> bool {
    !view.state.answer_in_flight
        && view.state.pending_answer.is_none()
        && view.direct_decision_loading.is_none()
}

pub(crate) fn answer_ready(view: &DecisionsView, decision: DecisionId) -> bool {
    view.state.selected == Some(decision)
        && view.state.can_answer()
        && view.direct_decision_loading.is_none()
}

pub(crate) fn answer_retry_state(view: &DecisionsView) -> Option<(CommandId, FocusHandle)> {
    if !view.state.can_retry_answer() {
        return None;
    }
    let command = view.state.pending_answer.as_ref()?.answer.command;
    Some((command, view.focus_handle.clone()))
}

pub(crate) fn selected_is(view: &DecisionsView, decision: DecisionId) -> bool {
    view.state.selected == Some(decision)
}

pub(crate) fn has_row(view: &DecisionsView, decision: DecisionId) -> bool {
    view.state.rows.iter().any(|row| row.request.id == decision)
}

pub(crate) fn select_row(
    view: &mut DecisionsView,
    decision: DecisionId,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<DecisionsView>,
) {
    view.select(decision, true, window, cx);
}

pub(crate) fn choose_first(
    view: &mut DecisionsView,
    decision: DecisionId,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<DecisionsView>,
) {
    view.select_answer_choice(decision, 0, window, cx);
    view.answer_selected_choice(cx);
}

#[test]
fn scoped_inbox_queries_use_only_the_authorized_project() {
    let first = ProjectId::new();
    let second = ProjectId::new();
    let unauthorized = ProjectId::new();
    let authorized = [first, second];

    assert_eq!(
        inbox_query_project_ids(&authorized, Some(second)),
        vec![second]
    );
    assert_eq!(
        inbox_query_project_ids(&authorized, Some(unauthorized)),
        Vec::<ProjectId>::new()
    );
    assert_eq!(
        inbox_query_project_ids(&authorized, None),
        authorized.to_vec()
    );
}

mod actions;
mod approval;
mod correction;
mod handling;
mod inline;
mod keyboard_overrides;
mod keys;
mod refresh;
mod scroll;
