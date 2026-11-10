use crate::theme::ActiveHullTheme as _;
use std::ops::Range;

use gpui::{Element, HighlightStyle, StyledText};
use hull_runtime::HostConversationTurn;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ChatFindTarget {
    User,
    Assistant,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ChatFindMatch {
    pub turn_index: usize,
    target: ChatFindTarget,
    range: Range<usize>,
}

pub(super) fn conversation_find_matches(
    query: &str,
    turns: &[HostConversationTurn],
    response_texts: &[Option<String>],
) -> Vec<ChatFindMatch> {
    if query.trim().is_empty() {
        return Vec::new();
    }

    let mut matches = Vec::new();
    for (turn_index, turn) in turns.iter().enumerate() {
        matches.extend(
            find_occurrence_ranges(&turn.user_text, query)
                .into_iter()
                .map(|range| ChatFindMatch {
                    turn_index,
                    target: ChatFindTarget::User,
                    range,
                }),
        );
        if let Some(response) = response_texts.get(turn_index).and_then(Option::as_deref) {
            matches.extend(
                find_occurrence_ranges(response, query)
                    .into_iter()
                    .map(|range| ChatFindMatch {
                        turn_index,
                        target: ChatFindTarget::Assistant,
                        range,
                    }),
            );
        }
    }
    matches
}

fn find_occurrence_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let needle = query
        .chars()
        .flat_map(char::to_lowercase)
        .collect::<Vec<_>>();
    if needle.is_empty() || query.trim().is_empty() {
        return Vec::new();
    }

    let haystack = text
        .char_indices()
        .flat_map(|(start, character)| {
            let end = start + character.len_utf8();
            character
                .to_lowercase()
                .map(move |lowercase| (lowercase, start, end))
        })
        .collect::<Vec<_>>();
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut offset = 0;
    while offset + needle.len() <= haystack.len() {
        let end = offset + needle.len();
        let is_match = haystack[offset..end]
            .iter()
            .map(|(character, _, _)| *character)
            .eq(needle.iter().copied());
        if is_match {
            let range = haystack[offset].1..haystack[end - 1].2;
            if ranges
                .last()
                .is_none_or(|previous| range.start >= previous.end)
            {
                ranges.push(range);
                offset = end;
                continue;
            }
        }
        offset += 1;
    }
    ranges
}

pub(super) fn highlight_styles(
    matches: &[ChatFindMatch],
    active_match: Option<usize>,
    turn_index: usize,
    target: ChatFindTarget,
    cx: &gpui::App,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let theme = cx.hull_theme();
    matches
        .iter()
        .enumerate()
        .filter(|(_, found)| found.turn_index == turn_index && found.target == target)
        .map(|(index, found)| {
            let active = Some(index) == active_match;
            let background = theme.chat_find_highlight(active);
            (
                found.range.clone(),
                HighlightStyle {
                    font_weight: Some(gpui::FontWeight::SEMIBOLD),
                    background_color: Some(background.into()),
                    ..Default::default()
                },
            )
        })
        .collect()
}

pub(super) fn render_text(
    text: String,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
) -> gpui::AnyElement {
    StyledText::new(text).with_highlights(highlights).into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::CommandId;
    use hull_runtime::HostConversationTurnState;

    #[test]
    fn chat_find_case_folding_preserves_utf8_match_ranges() {
        assert_eq!(
            find_occurrence_ranges("Möde, MÖDE!", "möde"),
            vec![0..5, 7..12]
        );
        assert_eq!(
            find_occurrence_ranges("Möde", "   "),
            Vec::<Range<usize>>::new()
        );
    }

    #[test]
    fn chat_find_searches_both_sides_of_a_conversation_turn() {
        let turns = vec![HostConversationTurn {
            command_id: CommandId::new(),
            user_text: "Ask about the Needle incident".into(),
            assistant_text: Some("The needle was found".into()),
            state: HostConversationTurnState::Completed,
            failure: None,
        }];
        let responses = vec![Some("The needle was found".to_owned())];

        let matches = conversation_find_matches("needle", &turns, &responses);

        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].target, ChatFindTarget::User);
        assert_eq!(matches[0].range, 14..20);
        assert_eq!(matches[1].target, ChatFindTarget::Assistant);
        assert_eq!(matches[1].range, 4..10);
    }
}
