//! Host-scoped plain-text chat with durable turns and no project capabilities.

use gpui::{
    Context, Entity, FocusHandle, Focusable, Render, Subscription, Task, Window, div, prelude::*,
    px,
};
use gpui_component::{
    Disableable,
    button::Button,
    input::{InputEvent, Textarea, TextareaState},
    scroll::ScrollableElement,
};
use hull_core::CommandId;
use hull_runtime::{HostConversationSubmission, HostConversationTurn, HostConversationTurnState};
use tokio_util::sync::CancellationToken;

use crate::{
    shell::runtime_data::HullConversationController,
    theme::{BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, META_SIZE, PAGE_TITLE_SIZE, Theme, spacing},
};

const CHAT_ONLY_COPY: &str =
    "Chat only for now. Hull cannot delegate project work from this conversation yet.";

pub(crate) struct HullConversationView {
    controller: HullConversationController,
    editor: Entity<TextareaState>,
    editor_subscription: Subscription,
    focus: FocusHandle,
    turns: Vec<HostConversationTurn>,
    loading: bool,
    sending: bool,
    error: Option<String>,
    load_task: Option<Task<()>>,
    send_task: Option<Task<()>>,
    cancellation: Option<CancellationToken>,
    window_handle: gpui::AnyWindowHandle,
    theme: Theme,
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
                cx.notify();
            }
            InputEvent::PressEnter {
                secondary: false, ..
            } => this.submit(cx),
            _ => {}
        });
        let theme = Theme::for_appearance(window.appearance(), false);
        let mut view = Self {
            controller,
            editor,
            editor_subscription,
            focus,
            turns: Vec::new(),
            loading: true,
            sending: false,
            error: None,
            load_task: None,
            send_task: None,
            cancellation: None,
            window_handle: window.window_handle(),
            theme,
        };
        view.load_task = Some(view.startup_load(cx));
        view
    }

    pub(crate) fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn startup_load(&self, cx: &mut Context<Self>) -> Task<()> {
        let controller = self.controller.clone();
        cx.spawn(async move |this, cx| {
            let result = async {
                controller.recover_after_restart().await?;
                controller.load().await
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(turns) => this.turns = turns,
                    Err(error) => this.error = Some(format!("Could not load Hull chat: {error}")),
                }
                cx.notify();
            });
        })
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.sending || self.loading {
            return;
        }
        let text = self.editor.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let command = CommandId::new();
        let cancellation = CancellationToken::new();
        self.cancellation = Some(cancellation.clone());
        self.sending = true;
        self.error = None;
        let controller = self.controller.clone();
        self.send_task = Some(cx.spawn(async move |this, cx| {
            let result = controller.send(command, text, cancellation).await;
            let _ = this.update(cx, |this, cx| this.apply_submission(result, command, cx));
        }));
        cx.notify();
    }

    fn apply_submission(
        &mut self,
        result: Result<HostConversationSubmission, hull_runtime::RuntimeError>,
        command: CommandId,
        cx: &mut Context<Self>,
    ) {
        self.sending = false;
        self.cancellation = None;
        match result {
            Ok(submission) => {
                let turn = submission.turn;
                if turn.state == HostConversationTurnState::Completed {
                    let editor = self.editor.clone();
                    let window_handle = self.window_handle;
                    let _ = window_handle.update(cx, |_, window, cx| {
                        editor.update(cx, |editor, editor_cx| {
                            editor.set_value(String::new(), window, editor_cx);
                        });
                    });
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
            Err(error) => self.error = Some(format!("Hull could not send that message: {error}")),
        }
        cx.notify();
    }
}

impl Render for HullConversationView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let mut messages = div().w_full().flex().flex_col().gap(px(spacing::LG));
        for turn in &self.turns {
            messages = messages.child(
                div().w_full().flex().flex_col().gap(px(spacing::SM))
                    .child(div().text_size(px(BODY_SIZE)).child(turn.user_text.clone()))
                    .when_some(turn.assistant_text.clone(), |this, text| this.child(div().text_size(px(BODY_SIZE)).text_color(theme.text_muted).child(text)))
                    .when(turn.state == HostConversationTurnState::Pending, |this| this.child(div().text_size(px(META_SIZE)).text_color(theme.text_muted).child("Waiting for a reply…")))
                    .when(turn.state == HostConversationTurnState::Uncertain, |this| this.child(div().text_size(px(META_SIZE)).text_color(theme.status_waiting).child("Hull may not have received a reply. This message was not resent. Send it again if you want to retry.")))
                    .when(turn.state == HostConversationTurnState::Failed, |this| this.child(div().text_size(px(META_SIZE)).text_color(theme.status_error).child(turn.failure.clone().unwrap_or_else(|| "Hull could not complete this reply. Try sending a new message.".to_owned())))),
            );
        }
        if self.turns.is_empty() && !self.loading {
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
                messages = messages.child(Button::new(id).label(prompt).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.editor.update(cx, |editor, editor_cx| {
                            editor.set_value(value.clone(), window, editor_cx);
                        });
                        this.focus_composer(window, cx);
                    },
                )));
            }
        } else if self.loading {
            messages = messages.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Loading conversation…"),
            );
        }
        let error = self.error.clone();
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
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(CHAT_ONLY_COPY),
                    )
                    .when_some(error, |this, text| {
                        this.child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.status_error)
                                .child(text),
                        )
                    })
                    .child(Textarea::new(&self.editor).w_full().h(px(92.)))
                    .child(
                        div().w_full().flex().justify_end().child(
                            Button::new("hull-chat-send")
                                .label(if self.sending { "Sending…" } else { "Send" })
                                .disabled(self.sending || self.loading)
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
