//! Host-scoped plain-text chat with durable turns and no project capabilities.

use gpui::{
    Context, Entity, FocusHandle, Focusable, Render, Subscription, Task, Window, div, prelude::*,
    px,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, Textarea, TextareaState},
    scroll::ScrollableElement,
    spinner::Spinner,
};
use hull_core::CommandId;
use hull_runtime::{HostConversationSubmission, HostConversationTurn, HostConversationTurnState};
use tokio_util::sync::CancellationToken;

use crate::{
    shell::runtime_data::HullConversationController,
    theme::{
        BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, COMPOSER_INPUT_SIZE, HULL_CHAT_COMPOSER_LINE_HEIGHT,
        META_SIZE, PAGE_TITLE_SIZE, SURFACE_RADIUS, Theme, spacing,
    },
};

const CHAT_ONLY_COPY: &str =
    "Chat only for now. Hull cannot delegate project work from this conversation yet.";
const APPROX_CHARS_PER_LINE: usize = 72;
const MIN_COMPOSER_LINES: usize = 3;
const MAX_COMPOSER_LINES: usize = 10;

#[derive(Clone, Copy, Eq, PartialEq)]
enum HistoryLoad {
    Loading,
    Ready,
    Failed,
}

pub(crate) struct HullConversationView {
    controller: HullConversationController,
    editor: Entity<TextareaState>,
    _editor_subscription: Subscription,
    focus: FocusHandle,
    turns: Vec<HostConversationTurn>,
    history_load: HistoryLoad,
    sending: bool,
    error: Option<String>,
    load_task: Option<Task<()>>,
    send_task: Option<Task<()>>,
    draft_save_task: Option<Task<()>>,
    draft_revision: u64,
    draft_text: String,
    cancellation: Option<CancellationToken>,
    window_handle: gpui::AnyWindowHandle,
    active: bool,
    unread: bool,
}

impl HullConversationView {
    pub(crate) fn new(
        controller: HullConversationController,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder("Message Hull"));
        let focus = cx.focus_handle().tab_stop(true);
        let editor_subscription = cx.subscribe(&editor, move |this, _, event, cx| match event {
            InputEvent::Change => {
                this.error = None;
                this.save_draft(cx);
                cx.notify();
            }
            InputEvent::PressEnter {
                secondary: false, ..
            } => this.submit(cx),
            _ => {}
        });
        let mut view = Self {
            controller,
            editor,
            _editor_subscription: editor_subscription,
            focus,
            turns: Vec::new(),
            history_load: HistoryLoad::Loading,
            sending: false,
            error: None,
            load_task: None,
            send_task: None,
            draft_save_task: None,
            draft_revision: 0,
            draft_text: String::new(),
            cancellation: None,
            window_handle: window.window_handle(),
            active: false,
            unread: false,
        };
        view.load_task = Some(view.startup_load(cx));
        view
    }

    pub(crate) fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(crate) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if active {
            self.unread = false;
        }
        cx.notify();
    }

    pub(crate) fn has_unread(&self) -> bool {
        self.unread
    }

    fn startup_load(&self, cx: &mut Context<Self>) -> Task<()> {
        let controller = self.controller.clone();
        cx.spawn(async move |this, cx| {
            let result = async {
                controller.recover_after_restart().await?;
                let turns = controller.load().await?;
                let draft = controller.load_draft().await?;
                Ok::<_, hull_runtime::RuntimeError>((turns, draft))
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((turns, draft)) => {
                        this.history_load = HistoryLoad::Ready;
                        this.turns = turns;
                        this.unread = false;
                        this.draft_revision = draft.revision;
                        this.draft_text = draft.text.clone();
                        let editor = this.editor.clone();
                        let _ = this.window_handle.update(cx, |_, window, cx| {
                            editor
                                .update(cx, |editor, cx| editor.set_value(draft.text, window, cx));
                        });
                    }
                    Err(error) => {
                        this.history_load = HistoryLoad::Failed;
                        this.error = Some(format!("Could not load Hull chat: {error}"));
                    }
                }
                cx.notify();
            });
        })
    }

    fn save_draft(&mut self, cx: &mut Context<Self>) {
        if self.history_load != HistoryLoad::Ready {
            return;
        }
        let text = self.editor.read(cx).value().to_string();
        if text == self.draft_text {
            return;
        }
        let Some(revision) = self.draft_revision.checked_add(1) else {
            self.error =
                Some("Hull could not save this draft. Keep a copy before closing the app.".into());
            return;
        };
        self.draft_revision = revision;
        self.draft_text = text.clone();
        let save = self.controller.save_draft(revision, text);
        self.draft_save_task = Some(cx.spawn(async move |this, cx| {
            let result = save.await;
            let _ = this.update(cx, |this, cx| {
                if revision == this.draft_revision && result.is_err() {
                    this.error = Some(
                        "Hull could not save this draft. Keep a copy before closing the app."
                            .into(),
                    );
                    cx.notify();
                }
            });
        }));
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.sending || self.history_load != HistoryLoad::Ready {
            return;
        }
        let submitted_draft = self.editor.read(cx).value().to_owned();
        let text = submitted_draft.trim().to_owned();
        if text.is_empty() {
            return;
        }
        let command = CommandId::new();
        let cancellation = CancellationToken::new();
        self.cancellation = Some(cancellation.clone());
        self.sending = true;
        self.error = None;
        self.turns.push(HostConversationTurn {
            command_id: command,
            user_text: text.clone(),
            assistant_text: None,
            state: HostConversationTurnState::Pending,
            failure: None,
        });
        let controller = self.controller.clone();
        self.send_task = Some(cx.spawn(async move |this, cx| {
            let result = controller.send(command, text, cancellation).await;
            let _ = this.update(cx, |this, cx| {
                this.apply_submission(result, command, &submitted_draft, cx)
            });
        }));
        cx.notify();
    }

    fn apply_submission(
        &mut self,
        result: Result<HostConversationSubmission, hull_runtime::RuntimeError>,
        command: CommandId,
        submitted_draft: &str,
        cx: &mut Context<Self>,
    ) {
        self.sending = false;
        self.cancellation = None;
        match result {
            Ok(submission) => {
                let turn = submission.turn;
                if turn.state == HostConversationTurnState::Completed
                    && self.editor.read(cx).value().as_str() == submitted_draft
                {
                    let editor = self.editor.clone();
                    let window_handle = self.window_handle;
                    let _ = window_handle.update(cx, |_, window, cx| {
                        editor.update(cx, |editor, editor_cx| {
                            editor.set_value(String::new(), window, editor_cx);
                        });
                    });
                }
                if turn.state == HostConversationTurnState::Completed && !self.active {
                    self.unread = true;
                }
                if let Some(existing) = self
                    .turns
                    .iter_mut()
                    .find(|item| item.command_id == command)
                {
                    *existing = turn;
                } else {
                    self.turns.push(turn);
                }
            }
            Err(error) => {
                self.turns.retain(|turn| turn.command_id != command);
                self.error = Some(format!(
                    "Hull could not confirm this message's outcome: {error}. Your input is kept; it was not automatically resent."
                ));
            }
        }
        cx.notify();
    }
}

impl Render for HullConversationView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(
            crate::theme::effective_appearance(window.appearance()),
            false,
        );
        let mut messages = div().w_full().flex().flex_col().gap(px(spacing::LG));
        for turn in &self.turns {
            messages = messages.child(
                div().w_full().flex().flex_col().gap(px(spacing::SM))
                    .child(div().w_full().flex().justify_end().child(div().max_w(px(520.)).rounded(px(12.)).bg(theme.surface).px(px(spacing::MD)).py(px(spacing::SM)).text_size(px(BODY_SIZE)).text_color(theme.text).child(turn.user_text.clone())))
                    .when_some(turn.assistant_text.clone(), |this, text| this.child(div().w_full().text_size(px(BODY_SIZE)).text_color(theme.text).child(text)))
                    .when(turn.state == HostConversationTurnState::Pending, |this| this.child(div().flex().items_center().gap(px(spacing::XS)).text_size(px(META_SIZE)).text_color(theme.text_muted).child(Spinner::new().small().color(theme.text_muted.into())).child("Waiting for a reply…")))
                    .when(turn.state == HostConversationTurnState::Uncertain, |this| this.child(div().text_size(px(META_SIZE)).text_color(theme.status_waiting).child("Hull may not have received a reply. This message was not resent. Send it again if you want to retry.")))
                    .when(turn.state == HostConversationTurnState::Failed, |this| this.child(div().text_size(px(META_SIZE)).text_color(theme.status_error).child(turn.failure.clone().unwrap_or_else(|| "Hull could not complete this reply. Try sending a new message.".to_owned())))),
            );
        }
        if self.turns.is_empty() && self.history_load == HistoryLoad::Ready {
            messages = messages.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Start a conversation with Hull."),
            );
            for (id, prompt) in [
                ("hull-example-capabilities", "What can you help me with?"),
                ("hull-example-general", "Help me think through an idea."),
                ("hull-example-explain", "Explain a topic I am learning."),
            ] {
                let value = prompt.to_owned();
                messages = messages.child(
                    Button::new(id)
                        .label(prompt)
                        .ghost()
                        .w_full()
                        .justify_start()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.editor.update(cx, |editor, editor_cx| {
                                editor.set_value(value.clone(), window, editor_cx);
                            });
                            this.focus_composer(window, cx);
                        })),
                );
            }
        } else if self.history_load == HistoryLoad::Loading {
            messages = messages.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Loading conversation…"),
            );
        }
        let error = self.error.clone();
        let editor_text = self.editor.read(cx).value().to_owned();
        let estimated_lines = editor_text
            .lines()
            .map(|line| line.chars().count().max(1).div_ceil(APPROX_CHARS_PER_LINE))
            .sum::<usize>()
            .clamp(MIN_COMPOSER_LINES, MAX_COMPOSER_LINES);
        let editor_height = estimated_lines as f32 * HULL_CHAT_COMPOSER_LINE_HEIGHT;
        div()
            .id("hull-conversation")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .bg(theme.bg)
            .child(
                div()
                    .w_full()
                    .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                    .px(px(spacing::LG))
                    .pt(px(spacing::XL))
                    .child(
                        div()
                            .text_size(px(PAGE_TITLE_SIZE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Hull"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scrollbar()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                            .px(px(spacing::LG))
                            .py(px(spacing::XL))
                            .flex()
                            .flex_col()
                            .gap(px(spacing::LG))
                            .when(
                                self.turns.is_empty() && self.history_load == HistoryLoad::Ready,
                                |content| content.justify_center(),
                            )
                            .child(messages),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                    .px(px(spacing::LG))
                    .pb(px(spacing::XL))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::SM))
                    .when_some(error, |this, text| {
                        this.child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.status_error)
                                .child(text),
                        )
                    })
                    .when(self.history_load == HistoryLoad::Failed, |content| {
                        content.child(
                            Button::new("hull-chat-retry-load")
                                .label("Retry loading")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.history_load = HistoryLoad::Loading;
                                    this.error = None;
                                    this.load_task = Some(this.startup_load(cx));
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(CHAT_ONLY_COPY),
                    )
                    .child(
                        div()
                            .w_full()
                            .border_1()
                            .border_color(theme.border)
                            .rounded(px(SURFACE_RADIUS))
                            .bg(theme.raised)
                            .p(px(spacing::SM))
                            .child(
                                Textarea::new(&self.editor)
                                    .w_full()
                                    .disabled(self.history_load != HistoryLoad::Ready)
                                    .h(px(editor_height))
                                    .text_size(px(COMPOSER_INPUT_SIZE))
                                    .appearance(false)
                                    .bordered(false),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(META_SIZE))
                                    .text_color(theme.text_muted)
                                    .child("Enter to send · Shift+Enter for a new line"),
                            )
                            .child(
                                Button::new("hull-chat-send")
                                    .label(if self.sending { "Sending…" } else { "Send" })
                                    .primary()
                                    .small()
                                    .disabled(
                                        self.sending || self.history_load != HistoryLoad::Ready,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                            ),
                    ),
            )
    }
}

impl Focusable for HullConversationView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}
