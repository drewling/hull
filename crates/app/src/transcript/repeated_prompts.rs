use super::{LoadedTranscriptRun, Role, TranscriptPageLoadState, TranscriptRow};
use std::collections::HashSet;

pub(super) fn repeated_failed_prompts(
    rows: &[TranscriptRow],
    runs: &[LoadedTranscriptRun],
) -> HashSet<usize> {
    let mut repeated = HashSet::new();
    for pair in runs.windows(2) {
        let [previous, current] = pair else { continue };
        if previous.metadata.state != Some(hull_core::RunState::Failed)
            || previous.descriptor_index.checked_sub(1) != Some(current.descriptor_index)
            || pair.iter().any(|run| {
                run.page_load_state != TranscriptPageLoadState::Loaded || run.next_cursor.is_some()
            })
        {
            continue;
        }
        let prompts = |run| {
            rows.iter().enumerate().filter_map(move |(index, row)| {
                row.message()
                    .filter(|message| row.run == run && message.role() == Role::User)
                    .map(|message| (index, message.content()))
            })
        };
        let current_prompts = prompts(current.metadata.run).collect::<Vec<_>>();
        if !current_prompts.is_empty()
            && prompts(previous.metadata.run)
                .map(|(_, content)| content)
                .eq(current_prompts.iter().map(|(_, content)| *content))
        {
            repeated.extend(current_prompts.into_iter().map(|(index, _)| index));
        }
    }
    repeated
}
