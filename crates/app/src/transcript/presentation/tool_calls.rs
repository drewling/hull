mod row;

pub(super) use row::ActivityRow;

use super::{
    CompactionDivider, ContentBlock, MAX_HOOK_TOOL_RESULT_CHARS, MAX_TOOL_CARD_PATH_CHARS,
    MAX_TOOL_CARD_PREVIEW_CHARS, Message, RunId, ToolCallId, ToolFileCardDetails, ToolResult,
    TranscriptMessageKey, TranscriptRenderContext, TranscriptRow, TranscriptToolPairs,
    TranscriptView, append_content, bounded_text, div, inbox_question_result_for_tool_result, px,
    redact_embedded_urls, render_plain_message_row, research_result_from_content,
    transcript_message_for_display, transcript_message_without_paired_results, visible_tool_error,
};
use crate::hull_spinner::LoaderMode;
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::*;
use gpui_component::ActiveTheme as _;
use std::collections::HashMap;

/// The first line of a shell command shown in its row; the full script stays in the call.
const MAX_SHELL_SUMMARY_CHARS: usize = 60;

/// The Thinking and tool calls between two pieces of prose share one row: the row that starts
/// the stretch summarizes it, and its steps show once it is opened.
#[derive(Default)]
pub(in crate::transcript) struct ToolGroups {
    /// For each row, the row that starts the stretch holding its Thinking, then its calls.
    /// `None` outside a stretch of two or more steps.
    starts: Vec<[Option<usize>; 2]>,
    /// The last row of each stretch, by the index of its first row.
    ends: HashMap<usize, usize>,
    /// The stretch nothing has followed yet: the one a live run is still adding to.
    tail: Option<usize>,
}

/// Where a row keeps the stretch of its Thinking and of its calls in `ToolGroups::starts`.
const THINKING: usize = 0;
const CALLS: usize = 1;

impl ToolGroups {
    pub(in crate::transcript) fn new(rows: &[TranscriptRow], pairs: &TranscriptToolPairs) -> Self {
        let mut groups = Self {
            starts: vec![[None; 2]; rows.len()],
            ..Self::default()
        };
        // The row and part of each step so far, and how many steps they are.
        let mut members: Vec<(usize, usize)> = Vec::new();
        let mut steps = 0;
        for (index, row) in rows.iter().enumerate() {
            let Some(shape) = row_shape(row, pairs) else {
                continue;
            };
            let continues = members
                .first()
                .and_then(|(first, _)| rows.get(*first))
                .is_some_and(|first| first.run == row.run);
            if !continues {
                groups.close(&mut members, &mut steps);
            }
            if shape.thinking {
                members.push((index, THINKING));
                steps += 1;
            }
            if shape.prose {
                groups.close(&mut members, &mut steps);
            }
            if shape.calls > 0 {
                members.push((index, CALLS));
                steps += shape.calls;
            }
        }
        groups.tail = groups.close(&mut members, &mut steps);
        groups
    }

    fn close(&mut self, members: &mut Vec<(usize, usize)>, steps: &mut usize) -> Option<usize> {
        let members = std::mem::take(members);
        let (&(first, _), &(last, _)) = (members.first()?, members.last()?);
        if std::mem::take(steps) < 2 {
            return None;
        }
        for (row, part) in members {
            if let Some(start) = self.starts.get_mut(row).and_then(|row| row.get_mut(part)) {
                *start = Some(first);
            }
        }
        self.ends.insert(first, last);
        Some(first)
    }

    fn start(&self, row: usize, part: usize) -> Option<usize> {
        self.starts.get(row)?.get(part).copied().flatten()
    }

    /// The stretch `run` is still adding to.
    pub(super) fn live(&self, rows: &[TranscriptRow], run: Option<RunId>) -> Option<usize> {
        self.tail
            .filter(|start| rows.get(*start).map(|row| row.run) == run)
    }
}

/// What a row shows, in order: Thinking, then prose or anything else outside a stretch, then calls.
struct RowShape {
    thinking: bool,
    prose: bool,
    calls: usize,
}

/// `None` when the row shows nothing.
fn row_shape(row: &TranscriptRow, pairs: &TranscriptToolPairs) -> Option<RowShape> {
    let message = transcript_message_for_display(row.message()?)?;
    // A paired result usually shows nothing, but a hook's result keeps its own row.
    let visible = transcript_message_without_paired_results(&message, row.run, pairs)?;
    let calls = visible
        .content()
        .iter()
        .filter(|block| matches!(block, ContentBlock::ToolCall(_)))
        .count();
    let thinking = visible.reasoning_summary().is_some();
    Some(RowShape {
        thinking,
        prose: if calls > 0 || thinking {
            visible.covered_up_to().is_some() || visible.content().iter().any(is_prose)
        } else {
            true
        },
        calls,
    })
}

/// Content shown outside a stretch. Models often send blank text beside their calls.
pub(super) fn is_prose(block: &ContentBlock) -> bool {
    match block {
        ContentBlock::ToolCall(_) => false,
        ContentBlock::Text { text } => !text.trim().is_empty(),
        ContentBlock::Image { .. } | ContentBlock::File { .. } | ContentBlock::ToolResult(_) => {
            true
        }
    }
}

/// A row's Thinking: on its own, or as a step of its stretch, after the summary when it starts one.
pub(super) fn render_thinking_step(
    header: impl FnOnce() -> Option<gpui::Div>,
    render_context: &TranscriptRenderContext<'_>,
) -> Option<gpui::Div> {
    let index = render_context.row_index;
    let Some(start) = render_context.tool_groups.start(index, THINKING) else {
        return header();
    };
    let state = group_state(start, render_context);
    let step = state.and_then(|state| Some(render_step(index, header()?, state)));
    Some(
        div()
            .w_full()
            .flex()
            .flex_col()
            .when(start == index, |row| {
                row.child(render_tool_group_row(start, render_context))
            })
            .children(step),
    )
}

/// The Thinking still streaming, as the last step of the stretch it belongs to.
pub(super) fn render_live_thinking_step(
    header: gpui::Div,
    stretch: Option<usize>,
    render_context: &TranscriptRenderContext<'_>,
) -> Option<gpui::Div> {
    let Some(start) = stretch else {
        return Some(header);
    };
    group_state(start, render_context)
        .map(|state| div().w_full().child(render_step("live", header, state)))
}

/// Whether the reader has opened the stretch starting at `start`.
fn group_state(
    start: usize,
    render_context: &TranscriptRenderContext<'_>,
) -> Option<crate::components::DisclosureState> {
    let key = render_context.rows.get(start)?.key();
    render_context.expanded_tool_groups.state(&key)
}

/// One step of an opened stretch; it grows open and shut with the summary.
fn render_step(
    id: impl std::fmt::Display,
    step: gpui::Div,
    state: crate::components::DisclosureState,
) -> impl IntoElement {
    crate::components::DisclosureReveal::new(
        gpui::ElementId::Name(format!("tool-group-step-{id}").into()),
        div().w_full().pl(px(crate::theme::spacing::LG)).child(step),
    )
    .state(state)
}

pub(super) fn render_tool_call_row(
    message: &Message,
    key: TranscriptMessageKey,
    display_sequence: u64,
    committed_at: Option<hull_core::Timestamp>,
    thinking: impl FnOnce() -> Option<gpui::Div>,
    render_context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let plain_content = message
        .content()
        .iter()
        .filter(|block| is_prose(block))
        .cloned()
        .collect::<Vec<_>>();
    let index = render_context.row_index;
    let groups = render_context.tool_groups;
    let group = groups.start(index, CALLS);
    let group_state = group.and_then(|start| group_state(start, render_context));
    let mut row = div()
        .w_full()
        .flex()
        .flex_col()
        .children(render_thinking_step(thinking, render_context));
    if !plain_content.is_empty() {
        let plain = Message::new(message.id(), message.role(), plain_content);
        row = row.child(render_plain_message_row(
            &plain,
            key,
            display_sequence,
            committed_at,
            CompactionDivider::First,
            render_context,
        ));
    }
    if group == Some(index) && groups.start(index, THINKING) != group {
        row = row.child(render_tool_group_row(index, render_context));
    }
    for call in message.content().iter().filter_map(|block| match block {
        ContentBlock::ToolCall(call) => Some(call),
        ContentBlock::Text { .. }
        | ContentBlock::Image { .. }
        | ContentBlock::File { .. }
        | ContentBlock::ToolResult(_) => None,
    }) {
        let card = || render_tool_call_card(call, key, group.is_some(), render_context);
        if group.is_none() {
            row = row.child(card());
        } else if asks_the_user(call) {
            let open = group_state.is_some_and(crate::components::DisclosureState::is_open);
            let indent = if open { crate::theme::spacing::LG } else { 0.0 };
            row = row.child(div().w_full().pl(px(indent)).child(card()));
        } else if let Some(state) = group_state {
            row = row.child(render_step(call.id(), card(), state));
        }
    }
    row
}

fn tool_result<'a>(
    call: &hull_core::ToolCall,
    key: TranscriptMessageKey,
    render_context: &TranscriptRenderContext<'a>,
) -> Option<&'a ToolResult> {
    render_context
        .tool_pairs
        .result(render_context.rows, key.run(), call.id())
}

/// Questions for the user stay actionable while their group is closed.
fn asks_the_user(call: &hull_core::ToolCall) -> bool {
    decode_provider_tool_name(call.name()).as_deref() == Some("project.ask_user")
}

/// The one row standing for a stretch: what is happening now, or a summary once it is done.
fn render_tool_group_row(start: usize, render_context: &TranscriptRenderContext<'_>) -> gpui::Div {
    let cx = render_context.cx;
    let groups = render_context.tool_groups;
    let end = groups.ends.get(&start).copied().unwrap_or(start);
    let Some(start_key) = render_context.rows.get(start).map(TranscriptRow::key) else {
        return div();
    };
    let open =
        group_state(start, render_context).is_some_and(crate::components::DisclosureState::is_open);
    let mut thoughts = 0;
    let mut calls = Vec::new();
    for (index, row) in render_context
        .rows
        .iter()
        .enumerate()
        .take(end + 1)
        .skip(start)
    {
        if groups.start(index, THINKING) == Some(start) {
            thoughts += 1;
        }
        if groups.start(index, CALLS) == Some(start) {
            calls.extend(
                row.message()
                    .into_iter()
                    .flat_map(|message| message.content().iter())
                    .filter_map(|block| match block {
                        ContentBlock::ToolCall(call) => {
                            Some((call, tool_result(call, row.key(), render_context)))
                        }
                        ContentBlock::Text { .. }
                        | ContentBlock::Image { .. }
                        | ContentBlock::File { .. }
                        | ContentBlock::ToolResult(_) => None,
                    }),
            );
        }
    }
    let id = format!("transcript-tool-group-{}", start_key.suffix());
    let running = calls.iter().rev().find(|(_, result)| result.is_none());
    let unloaded = running.is_some_and(|(call, _)| {
        !render_context
            .tool_pairs
            .is_paired(start_key.run(), call.id())
    }) && render_context.unloaded_runs.contains(&start_key.run());
    let now = if unloaded {
        Some(("More results on next page".to_owned(), None))
    } else if let Some((call, _)) = running {
        let title = tool_call_title(call, None, render_context.live_shell.get(&call.id()));
        Some((title, Some(LoaderMode::Working)))
    } else {
        render_context
            .live_step
            .filter(|(live, ..)| *live == start)
            .map(|(_, step, mode)| (step.to_owned(), Some(mode)))
    };
    // An opened stretch leaves the shimmer to the step that is running, and a question waiting
    // for the user is not running.
    let thinking_now =
        matches!(render_context.live_step, Some((live, _, LoaderMode::Thinking)) if live == start);
    let shimmer = now.as_ref().is_some_and(|(_, pending)| pending.is_some())
        && !running.is_some_and(|(call, _)| asks_the_user(call))
        && !(open && (running.is_some() || thinking_now));
    let outcomes = tool_group_outcomes(&calls, now.is_some());
    let summary = || tool_group_summary(thoughts, &calls);
    let (label, problem, icon) = if let Some((now, pending)) = now {
        let label = join_present(&[&now, &outcomes]);
        (label, 0, row::status_icon(None, pending, cx))
    } else if let Some(result) = leading_problem(&calls) {
        let label = join_present(&[&outcomes, &summary()]);
        let problem = if is_failure_or_denied(Some(result)) {
            outcomes.len()
        } else {
            0
        };
        (label, problem, row::status_icon(Some(result), None, cx))
    } else {
        let icon = gpui_component::Icon::new(gpui_component::IconName::Check)
            .text_color(cx.hull_theme().text_muted)
            .into_any_element();
        (summary(), 0, icon)
    };
    let action = if open { "Hide" } else { "Show" };
    let weak = render_context.weak.clone();
    ActivityRow {
        id,
        icon,
        accessibility_label: format!("{action} {} steps: {label}", thoughts + calls.len()),
        label,
        problem,
        preview: None,
        trailing: None,
        open,
        running: shimmer,
        tooltip: if open { "Hide steps" } else { "Show steps" },
    }
    .render(
        move |_, _, cx| {
            // The view or window may already be closed.
            let _released_view = weak.update(cx, |this, cx| {
                let generation = this.expanded_tool_groups.toggle(start_key);
                this.settle_disclosure(
                    move |this| this.expanded_tool_groups.settle(&start_key, generation),
                    cx,
                );
                let Some(start) = this.rows.iter().position(|row| row.key() == start_key) else {
                    return;
                };
                let end = this.rows[start..]
                    .iter()
                    .position(|row| row.run != start_key.run())
                    .map_or(this.rows.len(), |offset| start + offset);
                this.list.pause_following_tail();
                // Only the group's own run changes height.
                this.list.remeasure_items(start..end);
                cx.notify();
            });
        },
        cx,
    )
}

/// "Thought, ran 28 commands, read 3 files": what a finished stretch did, by kind of step.
fn tool_group_summary(
    thoughts: usize,
    calls: &[(&hull_core::ToolCall, Option<&ToolResult>)],
) -> String {
    let (mut commands, mut read, mut images, mut edited, mut other) = (0, 0, 0, 0, 0);
    for (call, result) in calls {
        // The outcomes beside the summary already count a call that never ran.
        if is_withheld(*result) || result.is_some_and(never_started) {
            continue;
        }
        // A call that showed the agent images counts as those images.
        let looked_at = looked_at(*result).len();
        if looked_at > 0 {
            images += looked_at;
            continue;
        }
        match decode_provider_tool_name(call.name()).as_deref() {
            Some("shell") => commands += 1,
            Some("project.read_file") => read += 1,
            Some("project.write_file" | "project.edit" | "project.apply_patch") => edited += 1,
            _ => other += 1,
        }
    }
    let plural = |count: usize, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    let mut parts = Vec::new();
    if thoughts > 0 {
        parts.push("thought".to_owned());
    }
    if commands > 0 {
        parts.push(format!("ran {}", plural(commands, "command", "commands")));
    }
    if read > 0 {
        parts.push(format!("read {}", plural(read, "file", "files")));
    }
    if images > 0 {
        parts.push(format!("read {}", plural(images, "image", "images")));
    }
    if edited > 0 {
        parts.push(format!("edited {}", plural(edited, "file", "files")));
    }
    if other > 0 {
        let other_tools = if commands + read + images + edited == 0 {
            plural(other, "tool", "tools")
        } else {
            plural(other, "other tool", "other tools")
        };
        parts.push(format!("used {other_tools}"));
    }
    let summary = parts.join(", ");
    let mut letters = summary.chars();
    letters
        .next()
        .map_or_default(|first| first.to_uppercase().chain(letters).collect())
}

/// The images a tool returned for the agent to look at.
fn looked_at(result: Option<&ToolResult>) -> Vec<&hull_core::ArtifactRef> {
    let mut images = Vec::new();
    if let Some(hull_core::ToolOutcome::Success { content }) = result.map(ToolResult::outcome) {
        for block in content {
            block.visit_images(&mut |artifact| images.push(artifact));
        }
    }
    images
}

/// "4 done, 1 failed" while a stretch runs; only what went wrong once it has finished.
fn tool_group_outcomes(
    calls: &[(&hull_core::ToolCall, Option<&ToolResult>)],
    running: bool,
) -> String {
    let (mut done, mut failed, mut denied, mut cancelled) = (0, 0, 0, 0);
    for (_, result) in calls {
        match result.map(ToolResult::outcome) {
            _ if is_withheld(*result) => {}
            Some(hull_core::ToolOutcome::Success { .. }) => done += 1,
            Some(hull_core::ToolOutcome::Error { .. }) => failed += 1,
            Some(hull_core::ToolOutcome::Denied { .. }) => denied += 1,
            Some(hull_core::ToolOutcome::Cancelled) => cancelled += 1,
            None => {}
        }
    }
    [
        (if running { done } else { 0 }, "done"),
        (failed, "failed"),
        (denied, "denied"),
        (cancelled, "cancelled"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, label)| format!("{count} {label}"))
    .collect::<Vec<_>>()
    .join(", ")
}

/// The result whose icon leads a finished stretch: a failure or denial before a cancelled call.
fn leading_problem<'a>(
    calls: &[(&hull_core::ToolCall, Option<&'a ToolResult>)],
) -> Option<&'a ToolResult> {
    let results = || {
        calls
            .iter()
            .filter_map(|(_, result)| *result)
            .filter(|result| !is_withheld(Some(result)))
    };
    results()
        .find(|result| is_failure_or_denied(Some(result)))
        .or_else(|| {
            results()
                .find(|result| !matches!(result.outcome(), hull_core::ToolOutcome::Success { .. }))
        })
}

fn join_present(parts: &[&str]) -> String {
    let present: Vec<_> = parts
        .iter()
        .copied()
        .filter(|part| !part.is_empty())
        .collect();
    present.join(" · ")
}

/// A row's title: what the call did, or is doing.
fn tool_call_title(
    call: &hull_core::ToolCall,
    result: Option<&ToolResult>,
    live: Option<&hull_runtime::LiveShellOutput>,
) -> String {
    if is_withheld(result) {
        let (tool_name, _) = tool_name_display(call.name());
        return match decode_provider_tool_name(call.name()).as_deref() {
            Some("project.ask_user") => "Another question not asked yet".to_owned(),
            _ => format!("{} not run", sentence_case_tool_name(&tool_name)),
        };
    }
    let images = looked_at(result).len();
    if images > 1 {
        return format!("Read {images} images");
    }
    if let Some(details) = tool_file_card_details(call, result) {
        return details.title;
    }
    if let Some(hull_core::ToolOutcome::Success { content }) = result.map(ToolResult::outcome)
        && let Some(research) = research_result_from_content(content)
    {
        return research.summary;
    }
    if let Some(title) =
        row::skill_call_title(call, result).or_else(|| shell_call_title(call, result, live))
    {
        return title;
    }
    let (tool_name, host_name) = tool_name_display(call.name());
    let tool_name = if is_failure_or_denied(result) {
        sentence_case_tool_name(&tool_name)
    } else {
        tool_name
    };
    match host_name {
        Some(host) => format!("{host} · {tool_name}"),
        None => tool_name,
    }
}

/// "Running cargo test · 4m 12s": the first line of a shell command, without credentials, and how
/// long it has run.
fn shell_call_title(
    call: &hull_core::ToolCall,
    result: Option<&ToolResult>,
    live: Option<&hull_runtime::LiveShellOutput>,
) -> Option<String> {
    let action = shell_command_action(call)?;
    let mut lines = call
        .arguments()
        .get("command")?
        .as_str()?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let mut summary = clean_tool_text(lines.next()?, MAX_SHELL_SUMMARY_CHARS);
    if lines.next().is_some() && !summary.ends_with('…') {
        summary.push_str(" …");
    }
    Some(match (result, live) {
        (None, Some(live)) => format!("Running {summary} · {}", elapsed_label(live.elapsed)),
        (None, None) => format!("Running {summary}"),
        (Some(result), _) if matches!(result.outcome(), hull_core::ToolOutcome::Cancelled) => {
            format!("Stopped {summary}")
        }
        (Some(result), _) if never_started(result) => format!("Didn't run {summary}"),
        (Some(_), _) if action == "start" => format!("Started {summary}"),
        (Some(_), _) => format!("Ran {summary}"),
    })
}

/// `run` or `start` for a shell call that runs a command; read and cancel calls run none.
fn shell_command_action(call: &hull_core::ToolCall) -> Option<&str> {
    if decode_provider_tool_name(call.name()).as_deref() != Some("shell") {
        return None;
    }
    let action = call
        .arguments()
        .get("action")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("run");
    matches!(action, "run" | "start").then_some(action)
}

pub(in crate::transcript) fn background_shell_task(
    call: &hull_core::ToolCall,
    result: &ToolResult,
) -> Option<String> {
    shell_command_action(call)?;
    let hull_core::ToolOutcome::Success { content } = result.outcome() else {
        return None;
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        return None;
    };
    #[derive(serde::Deserialize)]
    struct Page {
        status: String,
        task_id: String,
    }
    let page: Page = serde_json::from_str(text).ok()?;
    matches!(page.status.as_str(), "running" | "queued").then_some(page.task_id)
}

fn elapsed_label(elapsed: std::time::Duration) -> String {
    let seconds = elapsed.as_secs();
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, seconds) => format!("{seconds}s"),
        (0, minutes, seconds) => format!("{minutes}m {seconds:02}s"),
        (hours, minutes, _) => format!("{hours}h {minutes:02}m"),
    }
}

/// The latest output of a running shell command, or a note that it has printed nothing yet.
fn live_shell_text(
    call: &hull_core::ToolCall,
    live: Option<&hull_runtime::LiveShellOutput>,
) -> Option<String> {
    shell_command_action(call)?;
    let Some(output) = live
        .map(|live| live.output.as_str())
        .filter(|output| !output.trim().is_empty())
    else {
        return Some("No output yet".to_owned());
    };
    // Mask the full retained page before taking its tail: otherwise the tail can begin in the
    // middle of a credential and defeat a token-based masker.
    let output = sanitize_tool_output(output);
    let skip = output
        .chars()
        .count()
        .saturating_sub(MAX_HOOK_TOOL_RESULT_CHARS);
    let text = output.chars().skip(skip).collect::<String>();
    Some(if live.is_some_and(|live| live.truncated) || skip > 0 {
        format!("Earlier output not shown.\n{text}")
    } else {
        text
    })
}

impl TranscriptView {
    pub(in crate::transcript) fn watch_live_shell(&mut self, cx: &mut gpui::Context<Self>) {
        if self.live_shell_task.is_some() || self.running_shell_calls().is_empty() {
            return;
        }
        let runtime = self.data.runtime.clone();
        self.live_shell_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(super::super::LIVE_SHELL_TICK)
                    .await;
                let Ok(calls) = this.update(cx, |view, cx| {
                    let calls = view.running_shell_calls();
                    if calls.is_empty() {
                        view.live_shell_task = None;
                        view.show_live_shell(HashMap::new(), cx);
                    }
                    calls
                }) else {
                    break;
                };
                if calls.is_empty() {
                    break;
                }
                let runtime = runtime.clone();
                // Reading the retained output touches a file, so keep it off the UI thread.
                let live = cx
                    .background_executor()
                    .spawn(async move {
                        calls
                            .into_iter()
                            .filter_map(|(run, call)| {
                                Some((call, runtime.live_shell_output(run, call)?))
                            })
                            .collect()
                    })
                    .await;
                if this
                    .update(cx, |view, cx| view.show_live_shell(live, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn show_live_shell(
        &mut self,
        live: HashMap<ToolCallId, hull_runtime::LiveShellOutput>,
        cx: &mut gpui::Context<Self>,
    ) {
        for (index, row) in self.rows.iter().enumerate() {
            let open = row.message().is_some_and(|message| {
                message.content().iter().any(|block| {
                    matches!(block, ContentBlock::ToolCall(call)
                    if (live.contains_key(&call.id()) || self.live_shell.contains_key(&call.id()))
                    && self.expanded_tool_calls.is_open(&(row.key(), call.id())))
                })
            });
            if open {
                self.list.remeasure_items(index..index + 1);
            }
        }
        self.live_shell = std::rc::Rc::new(live);
        cx.notify();
    }

    fn running_shell_calls(&self) -> Vec<(RunId, ToolCallId)> {
        let mut calls = Vec::new();
        for row in self.rows.iter() {
            for block in row
                .message()
                .into_iter()
                .flat_map(|message| message.content())
            {
                if let ContentBlock::ToolCall(call) = block
                    && (self.tool_pairs.is_paired(row.run, call.id())
                        || (self.stream_task.is_some() && self.run == Some(row.run)))
                    && self
                        .tool_pairs
                        .result(&self.rows, row.run, call.id())
                        .is_none()
                    && shell_command_action(call).is_some()
                {
                    calls.push((row.run, call.id()));
                }
            }
        }
        calls
    }
}

fn render_tool_call_card(
    call: &hull_core::ToolCall,
    message_key: TranscriptMessageKey,
    in_stretch: bool,
    render_context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let cx = render_context.cx;
    let call_key = (message_key, call.id());
    let disclosure = render_context.expanded_tool_calls.state(&call_key);
    let expanded = disclosure.is_some_and(crate::components::DisclosureState::is_open);
    let result = tool_result(call, message_key, render_context);
    let live = render_context.live_shell.get(&call.id());
    let file_details = tool_file_card_details(call, result).filter(|_| !is_withheld(result));
    let unloaded = result.is_none()
        && !render_context
            .tool_pairs
            .is_paired(message_key.run(), call.id())
        && render_context.unloaded_runs.contains(&message_key.run());
    let status = if unloaded {
        "Result on next page"
    } else {
        tool_call_status(result, cx).0
    };
    let id = format!(
        "transcript-tool-call-{}-{}",
        message_key.suffix(),
        call.id()
    );
    let weak = render_context.weak.clone();
    let failed_or_denied = is_failure_or_denied(result);
    let research = match result.map(ToolResult::outcome) {
        Some(hull_core::ToolOutcome::Success { content }) => research_result_from_content(content),
        _ => None,
    };
    let unavailable = research
        .as_ref()
        .is_some_and(|research| research.summary.ends_with("unavailable"));
    let name = tool_call_title(call, result, live);
    let collapsed_success = !expanded
        && !unavailable
        && matches!(
            result.map(ToolResult::outcome),
            Some(hull_core::ToolOutcome::Success { .. })
        );
    let message_success = call.name() == "send_message"
        && matches!(
            result.map(ToolResult::outcome),
            Some(hull_core::ToolOutcome::Success { .. })
        );
    let count = collapsed_success_preview(
        call.name(),
        file_details
            .as_ref()
            .and_then(|details| details.preview.as_deref()),
    );
    let expanded_count = expanded
        && count.is_some()
        && matches!(
            result.map(ToolResult::outcome),
            Some(hull_core::ToolOutcome::Success { .. })
        );
    let open_recipient = message_success
        .then(|| handoff_receipt(result))
        .flatten()
        .map(|(recipient, project, seat, task)| {
            let weak = weak.clone();
            let label = format!("Open {recipient}");
            crate::components::link_action(format!("{id}-open-recipient"), label)
                .icon(gpui_component::Icon::new(
                    gpui_kit::assets::IconName::ArrowUpRight,
                ))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    // The view or window may already be closed.
                    let _released_view = weak.update(cx, |_, cx| {
                        cx.emit(super::super::TranscriptEvent::OpenSeatRequested {
                            project,
                            seat,
                            task,
                        });
                    });
                })
                .into_any_element()
        });
    let accessible_title = visible_tool_call_title(&name, result);
    // A success that needs no more words than its title and, for lists, how many it found.
    let settled = collapsed_success || message_success || expanded_count;
    let label = match count {
        Some(count) if settled => format!("{name} · {count}"),
        _ => accessible_title.clone(),
    };
    let preview = file_details
        .as_ref()
        .filter(|_| !settled && (!expanded || !failed_or_denied))
        .and_then(|details| details.preview.clone());
    let action = if expanded { "Hide" } else { "Show" };
    let accessibility_label = if failed_or_denied {
        format!("{action} details for {accessible_title}")
    } else {
        format!("{action} details for {accessible_title}, status {status}")
    };
    let mut card = ActivityRow {
        running: result.is_none() && !unloaded && !asks_the_user(call),
        id,
        icon: row::status_icon(result, (!unloaded).then_some(LoaderMode::Working), cx),
        problem: if failed_or_denied { label.len() } else { 0 },
        label,
        preview,
        trailing: open_recipient,
        open: expanded,
        accessibility_label,
        tooltip: if expanded {
            "Hide tool details"
        } else {
            "Show tool details"
        },
    }
    .render(
        move |_, _, cx| {
            // The view or window may already be closed.
            let _released_view = weak.update(cx, |this, cx| {
                    let Some(index) = this.rows.iter().position(|row| {
                        row.key() == message_key
                            && row.message().is_some_and(|message| message.content().iter().any(|block| {
                                matches!(block, ContentBlock::ToolCall(call) if call.id() == call_key.1)
                            }))
                    }) else {
                        return;
                    };
                    let generation = this.expanded_tool_calls.toggle(call_key);
                    this.tool_details.entry(call_key).or_default();
                    this.settle_disclosure(
                        move |this| this.expanded_tool_calls.settle(&call_key, generation),
                        cx,
                    );
                    this.list.pause_following_tail();
                    // Only this row changes height; remeasuring every row stalls a long chat.
                    this.list.remeasure_items(index..index + 1);
                    cx.notify();
                });
        },
        cx,
    );
    let images = looked_at(result);
    let mut thumbnails = render_context
        .tool_pairs
        .result_message(render_context.rows, message_key.run(), call.id())
        .and_then(|message| {
            super::super::images::render_message_images(
                message,
                super::super::images::ImageRow::LookedAt(&images),
                render_context.message_images,
                render_context.weak,
                cx,
            )
        })
        .map(|thumbnails| {
            // Level with the row's title.
            thumbnails
                .pl(px(crate::theme::ICON_SIZE + crate::theme::spacing::ICON_GAP))
                .py(px(crate::theme::spacing::XS))
        });
    // In an opened stretch they sit under their call; a lone call's row is the activity row, so
    // they open with it.
    if in_stretch {
        card = card.children(thumbnails.take());
    }
    if let Some(state) = disclosure {
        let describe = || {
            let shell_text = shell_result_text(call, result).or_else(|| {
                result
                    .is_none()
                    .then(|| live_shell_text(call, live))
                    .flatten()
            });
            let prose = message_success || (failed_or_denied && shell_text.is_none());
            let mut details = if unloaded {
                "Load the next page to see this result.".to_owned()
            } else {
                shell_text.unwrap_or_else(|| tool_result_details_text(result))
            };
            if message_success
                && let Some(text) = call
                    .arguments()
                    .get("text")
                    .and_then(serde_json::Value::as_str)
            {
                let text = clean_tool_output(text);
                if !text.is_empty() {
                    details = text;
                }
            }
            (prose, gpui::SharedString::from(details))
        };
        // A saved result never changes; a running call's output does.
        let (prose, details) = match render_context.tool_details.get(&call_key) {
            Some(saved) if result.is_some() => saved.get_or_init(describe).clone(),
            _ => describe(),
        };
        if !details.is_empty() || thumbnails.is_some() {
            let result_block = (!details.is_empty())
                .then(|| render_tool_result_block(&details, prose, message_success, cx));
            let result_card = div()
                .w_full()
                .min_w_0()
                .mt(px(crate::theme::spacing::XS))
                .pb(px(crate::theme::spacing::XS))
                .children(thumbnails)
                .children(result_block);
            card = card.child(
                crate::components::DisclosureReveal::new(
                    gpui::ElementId::Name(format!("tool-details-{}", call.id()).into()),
                    result_card,
                )
                .state(state),
            );
        }
    }
    card
}

fn tool_call_status(result: Option<&ToolResult>, cx: &gpui::App) -> (&'static str, gpui::Rgba) {
    let theme = cx.hull_theme();
    match result.map(ToolResult::outcome) {
        Some(hull_core::ToolOutcome::Success { .. }) => ("Done", theme.text_muted),
        Some(hull_core::ToolOutcome::Error { code, .. }) if code == "tool_unavailable" => {
            ("Unavailable", theme.status_error)
        }
        Some(_) if is_withheld(result) => ("Not run", theme.text_muted),
        Some(hull_core::ToolOutcome::Error { .. }) => ("Failed", theme.status_error),
        Some(hull_core::ToolOutcome::Denied { .. }) => ("Denied", theme.status_error),
        Some(hull_core::ToolOutcome::Cancelled) => ("Cancelled", theme.text_muted),
        None => ("Running", theme.status_waiting),
    }
}

fn visible_tool_call_title(name: &str, result: Option<&ToolResult>) -> String {
    match result.map(ToolResult::outcome) {
        _ if is_withheld(result) => name.to_owned(),
        Some(hull_core::ToolOutcome::Error { code, .. }) if code != "tool_unavailable" => {
            format!("{name} · Failed")
        }
        Some(hull_core::ToolOutcome::Denied { .. }) => format!("{name} · Denied"),
        _ => name.to_owned(),
    }
}

fn is_failure_or_denied(result: Option<&ToolResult>) -> bool {
    matches!(
        result.map(ToolResult::outcome),
        Some(hull_core::ToolOutcome::Error { code, .. }) if code != "tool_unavailable"
    ) && !is_withheld(result)
        || is_denied_result(result)
}

/// Held back because the turn was already waiting on the user.
/// A command Hull or a hook refused before any process existed.
fn never_started(result: &ToolResult) -> bool {
    match result.outcome() {
        hull_core::ToolOutcome::Denied { .. } => true,
        hull_core::ToolOutcome::Error { code, .. } => matches!(
            code.as_str(),
            "shell_environment_unavailable"
                | "project_secrets_unavailable"
                | "project_root_unavailable"
                | "shell_wake_unavailable"
        ),
        _ => false,
    }
}

fn is_withheld(result: Option<&ToolResult>) -> bool {
    matches!(
        result.map(ToolResult::outcome),
        Some(hull_core::ToolOutcome::Error { code, .. }) if code == hull_core::ToolOutcome::AWAITING_USER
    )
}

fn is_denied_result(result: Option<&ToolResult>) -> bool {
    matches!(
        result.map(ToolResult::outcome),
        Some(hull_core::ToolOutcome::Denied { .. })
    )
}

fn sentence_case_tool_name(name: &str) -> String {
    let mut words = name.split_whitespace();
    let Some(first) = words.next() else {
        return String::new();
    };
    std::iter::once(first.to_owned())
        .chain(words.map(str::to_lowercase))
        .collect::<Vec<_>>()
        .join(" ")
}

fn render_tool_result_block(text: &str, prose: bool, message: bool, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    let mut content = div()
        .w_full()
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .bg(theme.surface)
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::SM))
        .text_size(px(if message {
            crate::theme::BODY_SIZE
        } else {
            crate::theme::META_SIZE
        }))
        .line_height(px(if prose {
            crate::theme::BODY_LINE_HEIGHT
        } else {
            crate::theme::META_LINE_HEIGHT
        }))
        .font_weight(gpui::FontWeight::NORMAL)
        .text_color(theme.text);
    if prose {
        content = content.font_family(".AppleSystemUIFont");
    } else {
        content = content.font_family(cx.theme().mono_font_family.clone());
    }
    #[cfg(test)]
    let content = {
        use gpui_kit::TestSupportExt as _;
        content
            .id("transcript-tool-result")
            .aria_label(text.to_owned())
            .test_support()
    };
    div().w_full().child(content.child(text.to_owned()))
}

pub(in crate::transcript) fn tool_result_details_text(result: Option<&ToolResult>) -> String {
    let Some(result) = result else {
        return String::new();
    };
    let details = if let Some(inbox_question) = inbox_question_result_for_tool_result(result) {
        format!("{}\n{}", inbox_question.summary, inbox_question.details)
    } else {
        match result.outcome() {
            hull_core::ToolOutcome::Success { content } => {
                if let Some(research_result) = research_result_from_content(content) {
                    research_result.copy_text()
                } else {
                    let mut parts = Vec::new();
                    append_content(&mut parts, content);
                    if parts.is_empty() {
                        "Completed without output".to_owned()
                    } else {
                        parts.join("\n")
                    }
                }
            }
            hull_core::ToolOutcome::Error { code, .. }
                if code == hull_core::ToolOutcome::AWAITING_USER =>
            {
                "Not run, because Hull was already waiting for your answer.".to_owned()
            }
            hull_core::ToolOutcome::Error { code, message } => {
                if let Some(summary) = super::pre_tool_use_error_summary(code, message) {
                    format!("Error: {summary}")
                } else {
                    format!("Error: {}", visible_tool_error(code, message))
                }
            }
            hull_core::ToolOutcome::Denied { reason } => format!("Tool denied: {reason}"),
            hull_core::ToolOutcome::Cancelled => "Tool call was cancelled.".to_owned(),
        }
    };
    clean_tool_output(&details)
}

/// A shell result reaches the model as a JSON envelope; show the command's own output, with the
/// status line first when it did not finish cleanly and a note when output was cut.
pub(in crate::transcript) fn shell_result_text(
    call: &hull_core::ToolCall,
    result: Option<&ToolResult>,
) -> Option<String> {
    let page = match result?.outcome() {
        hull_core::ToolOutcome::Success { content } => {
            let mut parts = Vec::new();
            append_content(&mut parts, content);
            parts.join("\n")
        }
        // A command that exits unsuccessfully keeps its output page after the error.
        hull_core::ToolOutcome::Error { message, .. } => {
            message.split_once("\nRetained output page: ")?.1.to_owned()
        }
        hull_core::ToolOutcome::Denied { .. } | hull_core::ToolOutcome::Cancelled => return None,
    };
    let serde_json::Value::Object(envelope) = serde_json::from_str(page.trim()).ok()? else {
        return None;
    };
    if decode_provider_tool_name(call.name()).as_deref() != Some("shell") {
        return None;
    }
    let output = envelope.get("output")?.as_str()?;
    let status = envelope.get("status")?.as_str()?;
    let flag = |key| envelope.get(key).and_then(serde_json::Value::as_bool) == Some(true);
    let mut lines = Vec::new();
    let exit_code = envelope
        .get("exit_code")
        .and_then(serde_json::Value::as_i64);
    match exit_code {
        Some(0) if status == "completed" => {}
        Some(code) => lines.push(format!("Exit code {code}")),
        None => lines.push(format!("Status {status}")),
    }
    // An exit code already says why the command failed.
    if let Some(detail) = envelope.get("detail").and_then(serde_json::Value::as_str)
        && exit_code.is_none_or(|code| code == 0)
    {
        lines.push(detail.to_owned());
    }
    lines.push(output.to_owned());
    let mut text = clean_tool_output(&lines.join("\n"));
    // After bounding, so long output cannot cut the note off.
    if flag("output_unavailable") {
        text.push_str("\nOutput unavailable.");
    } else if flag("has_more") || flag("gap") || flag("truncated") || text.ends_with('…') {
        text.push_str("\nMore output not shown.");
    }
    Some(text)
}

fn clean_tool_output(text: &str) -> String {
    bounded_text(&sanitize_tool_output(text), MAX_HOOK_TOOL_RESULT_CHARS)
}

fn sanitize_tool_output(text: &str) -> String {
    let clean = text
        .split('\n')
        .map(super::without_control_and_bidi)
        .collect::<Vec<_>>()
        .join("\n");
    let redacted = redact_embedded_urls(&clean);
    super::credential_redaction::redact_tool_text(&redacted)
}

pub(in crate::transcript) fn decode_provider_tool_name(name: &str) -> Option<String> {
    let Some(encoded) = name.strip_prefix("hull_") else {
        return Some(name.to_owned());
    };
    if encoded.len() % 2 != 0 || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = Vec::with_capacity(encoded.len() / 2);
    for pair in encoded.as_bytes().as_chunks::<2>().0 {
        let pair = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(pair, 16).ok()?);
    }
    String::from_utf8(bytes)
        .ok()
        .filter(|decoded| !decoded.is_empty() && !decoded.chars().any(char::is_control))
}

/// The recipient, seat, project and task a successful `send_message` receipt names.
fn handoff_receipt(
    result: Option<&ToolResult>,
) -> Option<(
    String,
    Option<hull_core::ProjectId>,
    hull_core::SeatId,
    Option<hull_core::TaskId>,
)> {
    let hull_core::ToolOutcome::Success { content } = result?.outcome() else {
        return None;
    };
    let text = content.iter().find_map(|block| match block {
        ContentBlock::Text { text } => Some(text.as_str()),
        _ => None,
    })?;
    let receipt: serde_json::Value = serde_json::from_str(text).ok()?;
    let id = |key: &str| uuid::Uuid::parse_str(receipt.get(key)?.as_str()?).ok();
    let recipient = receipt.get("recipient")?.as_str()?.to_owned();
    Some((
        recipient,
        id("project").map(hull_core::ProjectId::from_uuid),
        hull_core::SeatId::from_uuid(id("seat")?),
        id("task").map(hull_core::TaskId::from_uuid),
    ))
}

fn send_message_summary(
    arguments: &serde_json::Value,
    success: Option<&serde_json::Value>,
    failure: Option<&str>,
) -> Option<(String, Option<String>)> {
    let receipt_recipient = success
        .and_then(|value| value.get("recipient"))
        .and_then(serde_json::Value::as_str);
    let recipient = arguments
        .get("to")
        .and_then(serde_json::Value::as_str)
        .or(receipt_recipient)
        .or_else(|| {
            if arguments
                .get("seat_id")
                .is_some_and(serde_json::Value::is_string)
            {
                Some("the selected seat")
            } else if arguments
                .get("project_id")
                .is_some_and(serde_json::Value::is_string)
            {
                Some("the project lead")
            } else {
                None
            }
        })
        .map(|value| clean_tool_text(value, 48))?;
    let state = failure.map(|reason| format!("Couldn't send: {reason}"));
    let sent = receipt_recipient.is_some();
    let excerpt = arguments
        .get("text")
        .and_then(serde_json::Value::as_str)
        .map(|value| clean_tool_text(value, 60))
        .map(|excerpt| format!("\"{excerpt}\""));
    let title = if sent && state.is_none() {
        format!("Sent to {recipient}")
    } else {
        format!("Message to {recipient}")
    };
    let preview = [state, excerpt]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    Some((title, (!preview.is_empty()).then_some(preview)))
}

/// Text from a tool call a person can read: control and bidi characters dropped, URLs redacted,
/// bounded.
fn clean_tool_text(value: &str, limit: usize) -> String {
    let clean = super::without_control_and_bidi(value);
    let clean = redact_embedded_urls(clean.trim());
    bounded_text(
        &super::credential_redaction::redact_tool_text(&clean),
        limit,
    )
}

/// The text of a successful result (parsed as JSON when it is JSON) or a bounded error line.
fn tool_result_view(result: Option<&ToolResult>) -> (Option<serde_json::Value>, Option<String>) {
    let success: Option<serde_json::Value> = result
        .and_then(|result| match result.outcome() {
            hull_core::ToolOutcome::Success { content } => {
                content.iter().find_map(|block| match block {
                    ContentBlock::Text { text } => Some(text.clone()),
                    _ => None,
                })
            }
            _ => None,
        })
        .map(|text| serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)));
    let failure = result.and_then(|result| match result.outcome() {
        hull_core::ToolOutcome::Error { code, message } => Some(bounded_text(
            &super::credential_redaction::redact_tool_text(&visible_tool_error(code, message)),
            MAX_TOOL_CARD_PREVIEW_CHARS,
        )),
        _ => None,
    });
    (success, failure)
}

fn count_line(items: Option<&Vec<serde_json::Value>>, noun: &str, partial: bool) -> Option<String> {
    items.map(|items| {
        let plural = if items.len() == 1 { "" } else { "s" };
        let so_far = if partial { " so far" } else { "" };
        format!("{} {noun}{plural}{so_far}", items.len())
    })
}

fn mcp_servers_title(arguments: &serde_json::Value) -> Option<&'static str> {
    Some(match arguments.get("action")?.as_str()? {
        "list" => "Listed MCP servers",
        "add" => "Added MCP server",
        "set_enabled" if arguments.get("enabled")?.as_bool()? => "Enabled MCP server",
        "set_enabled" => "Disabled MCP server",
        "remove" => "Removed MCP server",
        _ => return None,
    })
}

fn run_state_line(state: &str) -> String {
    match state {
        "running" => "Still running".to_owned(),
        "completed" => "Finished".to_owned(),
        other => {
            let mut letters = other.chars();
            letters
                .next()
                .map_or_default(|first| first.to_uppercase().chain(letters).collect())
        }
    }
}

/// One plain line for the host and project tools that move work between seats. Success only means
/// the call was accepted, so rows say "Sent" or "Queued", never "Delivered" or "Finished" unless
/// the result itself says the run finished.
fn team_tool_summary(
    call: &hull_core::ToolCall,
    result: Option<&ToolResult>,
    decoded_name: &str,
) -> Option<ToolFileCardDetails> {
    let arguments = call.arguments();
    let (success, failure) = tool_result_view(result);
    let field = |key: &str| success.as_ref().and_then(|value| value.get(key));
    let flag = |key: &str| field(key).and_then(serde_json::Value::as_bool) == Some(true);
    let (title, preview) = match decoded_name {
        "send_message" => send_message_summary(arguments, success.as_ref(), failure.as_deref())?,
        "list_projects" => {
            let projects = success.as_ref().and_then(serde_json::Value::as_array);
            (
                "Listed projects".to_owned(),
                count_line(projects, "project", false),
            )
        }
        "project.list_seats" => {
            let seats = field("seats").and_then(serde_json::Value::as_array);
            (
                "Listed seats".to_owned(),
                count_line(seats, "seat", flag("truncated")),
            )
        }
        "project.list_active_work" => {
            let items = field("items").and_then(serde_json::Value::as_array);
            (
                "Listed active work".to_owned(),
                count_line(items, "item", flag("has_more")),
            )
        }
        "project.read_work_outcome" => (
            "Checked work outcome".to_owned(),
            field("attempt")
                .and_then(|attempt| attempt.get("state"))
                .and_then(serde_json::Value::as_str)
                .map(run_state_line),
        ),
        "mcp_servers" => (mcp_servers_title(arguments)?.to_owned(), None),
        "project.ask_user" => ("Asked you a question".to_owned(), None),
        "project.set_working_directory" => ("Set working folder".to_owned(), None),
        "project.complete_work" => ("Marked work complete".to_owned(), None),
        _ => return None,
    };
    Some(ToolFileCardDetails {
        title,
        preview: preview
            .or(failure)
            .map(|text| super::credential_redaction::redact_tool_text(&text)),
    })
}

pub(in crate::transcript) fn tool_file_card_details(
    call: &hull_core::ToolCall,
    result: Option<&ToolResult>,
) -> Option<ToolFileCardDetails> {
    let decoded_name = decode_provider_tool_name(call.name())?;
    if let Some(summary) = team_tool_summary(call, result, &decoded_name) {
        return Some(summary);
    }
    let (action, is_write) = match decoded_name.as_str() {
        "project.read_file" => ("Read", false),
        "project.write_file" => ("Write", true),
        "project.edit" => ("Edit", true),
        _ => return None,
    };
    let raw_path = call.arguments().get("path")?.as_str()?;
    if raw_path.chars().any(char::is_control) {
        return None;
    }
    let path = hull_core::ProjectRelativePath::new(raw_path.to_owned()).ok()?;
    let path = redact_embedded_urls(path.as_str())
        .split('/')
        .map(super::credential_redaction::redact_tool_text)
        .collect::<Vec<_>>()
        .join("/");
    let path = bounded_text(&path, MAX_TOOL_CARD_PATH_CHARS);
    if path.is_empty() {
        return None;
    }

    let is_denied = result
        .is_some_and(|result| matches!(result.outcome(), hull_core::ToolOutcome::Denied { .. }));
    let is_success = result
        .is_some_and(|result| matches!(result.outcome(), hull_core::ToolOutcome::Success { .. }));
    let title = if !is_write && result.is_none() {
        format!("Reading {path}")
    } else if is_denied {
        format!("Blocked: {action} {path}")
    } else if is_write && is_success {
        if action == "Edit" {
            format!("Edited {path}")
        } else {
            format!("Wrote {path}")
        }
    } else {
        format!("{action} {path}")
    };
    let preview = if is_denied {
        result.and_then(|result| match result.outcome() {
            hull_core::ToolOutcome::Denied { reason } if !reason.trim().is_empty() => {
                let redacted = redact_embedded_urls(reason);
                let redacted = super::credential_redaction::redact_tool_text(&redacted);
                Some(bounded_text(&redacted, MAX_TOOL_CARD_PREVIEW_CHARS))
            }
            _ => None,
        })
    } else {
        None
    };
    Some(ToolFileCardDetails { title, preview })
}

fn collapsed_success_preview<'a>(tool_name: &str, preview: Option<&'a str>) -> Option<&'a str> {
    if matches!(
        decode_provider_tool_name(tool_name).as_deref(),
        Some("list_projects" | "project.list_seats" | "project.list_active_work")
    ) {
        preview
    } else {
        None
    }
}

pub(in crate::transcript) fn tool_name_display(name: &str) -> (String, Option<String>) {
    let Some(decoded) = decode_provider_tool_name(name) else {
        return ("Unknown tool".to_owned(), None);
    };
    let (host, name) = decoded
        .split_once('.')
        .map_or((None, decoded.as_str()), |(host, name)| {
            (Some(host.to_owned()), name)
        });
    let display = name
        .split(['_', '-'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            if matches!(word, "mcp" | "url" | "id" | "api") {
                return word.to_uppercase();
            }
            let mut chars = word.chars();
            chars
                .next()
                .map_or_default(|first| first.to_uppercase().collect::<String>() + chars.as_str())
        })
        .collect::<Vec<_>>()
        .join(" ");
    if display.is_empty() {
        ("Unknown tool".to_owned(), None)
    } else {
        (display, host)
    }
}

#[cfg(test)]
mod collapsed_success_display_tests {
    use super::{
        MAX_HOOK_TOOL_RESULT_CHARS, clean_tool_output, live_shell_text, tool_group_outcomes,
    };
    use hull_core::{ContentBlock, ToolCall, ToolOutcome, ToolResult};

    #[test]
    fn expanded_message_masks_credentials_and_preserves_lines() {
        let text = clean_tool_output(
            "First line\nsk-proj-fixture-token\n-----BEGIN PRIVATE KEY-----\nfixture-key-material\n-----END PRIVATE KEY-----\nLast line",
        );
        assert!(text.contains("First line\n"));
        assert!(text.contains("Last line"));
        assert!(!text.contains("sk-proj-fixture-token"));
        assert!(!text.contains("fixture-key-material"));
    }

    #[test]
    fn live_shell_tail_masks_a_credential_cut_by_the_tail_boundary() {
        let call = ToolCall::new(
            hull_core::ToolCallId::new(),
            "shell",
            serde_json::json!({"action":"run"}),
        )
        .unwrap();
        let secret = "sk-fixture-live-shell-secret";
        let output = format!(
            "{} {secret} complete",
            "x".repeat(MAX_HOOK_TOOL_RESULT_CHARS)
        );
        let live = hull_runtime::LiveShellOutput {
            elapsed: std::time::Duration::ZERO,
            output,
            truncated: false,
        };

        let shown = live_shell_text(&call, Some(&live)).unwrap();

        assert!(!shown.contains(secret));
        assert!(shown.contains("[credential redacted]"));
    }

    #[test]
    fn grouped_outcomes_keep_mixed_results_distinct() {
        let calls = (0..3)
            .map(|_| {
                ToolCall::new(
                    hull_core::ToolCallId::new(),
                    "project.edit",
                    serde_json::json!({"path":"notes.md"}),
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        let success = ToolResult::new(
            calls[0].id(),
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: "done".into(),
                }],
            },
        );
        let failure = ToolResult::new(
            calls[1].id(),
            ToolOutcome::Error {
                code: "edit_failed".into(),
                message: "conflict".into(),
            },
        );
        assert_eq!(
            super::tool_call_title(&calls[1], Some(&failure), None),
            "Edit notes.md"
        );
        assert_eq!(
            tool_group_outcomes(
                &[(&calls[0], Some(&success)), (&calls[1], Some(&failure))],
                false
            ),
            "1 failed"
        );
        assert_eq!(
            tool_group_outcomes(
                &[
                    (&calls[0], Some(&success)),
                    (&calls[1], Some(&failure)),
                    (&calls[2], None)
                ],
                true
            ),
            "1 done, 1 failed"
        );

        // A call held behind an open question is a pause, not a failure.
        let question = ToolCall::new(
            hull_core::ToolCallId::new(),
            "project.ask_user",
            serde_json::json!({"question":"Publish anyway?"}),
        )
        .unwrap();
        let held = ToolResult::new(
            question.id(),
            ToolOutcome::Error {
                code: ToolOutcome::AWAITING_USER.into(),
                message: "Not run".into(),
            },
        );
        assert_eq!(
            super::tool_call_title(&question, Some(&held), None),
            "Another question not asked yet"
        );
        assert!(!super::is_failure_or_denied(Some(&held)));
        assert_eq!(
            tool_group_outcomes(
                &[(&calls[0], Some(&success)), (&question, Some(&held))],
                false
            ),
            ""
        );

        // A command refused before any process existed never reads as one that ran.
        let command = ToolCall::new(
            hull_core::ToolCallId::new(),
            "shell",
            serde_json::json!({"command":"pwd"}),
        )
        .unwrap();
        let refused = ToolResult::new(
            command.id(),
            ToolOutcome::Error {
                code: "shell_environment_unavailable".into(),
                message: "No process was started".into(),
            },
        );
        assert_eq!(
            super::tool_call_title(&command, Some(&refused), None),
            "Didn't run pwd"
        );
    }
}
