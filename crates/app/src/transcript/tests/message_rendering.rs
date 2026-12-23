use super::*;

#[test]
fn loaded_work_prompt_survives_an_empty_history_refresh() {
    let run = RunId::new();
    let task = TaskId::new();
    let prompt = Message::from_text(Role::User, "Write the requested file");
    let started_at = hull_core::Timestamp::now();
    let loaded = SeatTranscriptRun {
        run,
        state: Some(hull_core::RunState::Running),
        error: None,
        task: Some(task),
        user_messages: vec![prompt],
        started_at,
        fresh_start: None,
        shell_completion_source: None,
    };

    let refreshed = SeatTranscriptRun {
        run,
        state: Some(hull_core::RunState::Running),
        error: None,
        task: Some(task),
        user_messages: Vec::new(),
        started_at,
        fresh_start: None,
        shell_completion_source: None,
    };
    assert_eq!(merge_run_descriptor(&loaded, &refreshed), loaded);
}

#[test]
fn transcript_fences_preserve_unclosed_text_and_parse_tilde_crlf_blocks() {
    assert_eq!(
        transcript_segments("before\r\n~~~~rust\r\nline\r\n~~~~~\r\nafter\r\n"),
        vec![
            TranscriptSegment::Text("before\r\n".to_owned()),
            TranscriptSegment::Code {
                text: "line".to_owned(),
                language: Some("rust".to_owned())
            },
            TranscriptSegment::Text("after\r\n".to_owned()),
        ]
    );
    assert_eq!(
        transcript_segments(
            "```\nplain\n```\n```c++ extra\ncode\n```\n```rust\u{202e}spoof\ncode\n```"
        ),
        vec![
            TranscriptSegment::Code {
                text: "plain".into(),
                language: None
            },
            TranscriptSegment::Code {
                text: "code".into(),
                language: Some("c++".into())
            },
            TranscriptSegment::Code {
                text: "code".into(),
                language: None
            },
        ]
    );
    assert_eq!(
        transcript_segments("plain\n```rust\nnot closed"),
        vec![TranscriptSegment::Text(
            "plain\n```rust\nnot closed".to_owned()
        )]
    );
}

#[test]
fn saved_instruction_layer_is_hidden_and_the_typed_message_is_shown() {
    let layer = "<hull-command name=\"/aside\" source=\"user\" path=\"/Users/x/SKILL.md\">\nSkill body\n</hull-command>";
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![
            ContentBlock::Text {
                text: layer.to_owned(),
            },
            ContentBlock::Text {
                text: "/aside check the site".to_owned(),
            },
        ],
    );
    let message = message.with_display_text("/aside check the site".to_owned());
    assert_eq!(
        transcript_display_message(&message).map(|(_, text)| text),
        Some("/aside check the site".to_owned())
    );
}

/// A reply too long to draw whole every frame: `vendor/gpui-base` draws only
/// the blocks in view, without losing what copy and Find need from the rest.
#[gpui::test]
fn a_long_reply_draws_only_what_shows_and_still_copies_and_finds_the_rest(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{
        AppContext as _, InteractiveElement as _, Modifiers, MouseButton, ParentElement as _,
        StatefulInteractiveElement as _, Styled as _, div, point, px,
    };
    use gpui_kit::base::text::{TextView, TextViewState};
    use std::sync::{Arc, Mutex};

    struct Reply {
        text: gpui::Entity<TextViewState>,
        scroll: gpui::ScrollHandle,
        painted: Arc<Mutex<Vec<String>>>,
    }
    impl gpui::Render for Reply {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            let painted = self.painted.clone();
            let scroll = self.scroll.clone();
            div()
                .size_full()
                .child(gpui_kit::base::TextSelectionLayer)
                .child(
                    div()
                        .id("scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(
                            TextView::new(&self.text)
                                .selectable(true)
                                .code_block_actions(move |block, _, _| {
                                    let painted = painted.clone();
                                    let name = block.code().to_string();
                                    gpui::canvas(
                                        |_, _, _| {},
                                        move |_, _, _, _| {
                                            painted.lock().unwrap().push(name.clone())
                                        },
                                    )
                                })
                                .on_reveal(move |line, _, _| {
                                    let mut offset = scroll.offset();
                                    offset.y -= line.top() - scroll.bounds().top();
                                    scroll.set_offset(offset);
                                }),
                        ),
                )
        }
    }

    cx.update(crate::theme::init_test_app);
    let filler = (0..200)
        .map(|index| format!("paragraph {index}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let source = format!("opening\n\n```\nfirst\n```\n\n{filler}\n\n```\nlast\n```");
    let painted = Arc::new(Mutex::new(Vec::new()));
    let (reply, cx) = cx.add_window_view(|_, cx| Reply {
        text: cx.new(|cx| TextViewState::markdown(&source, cx)),
        scroll: gpui::ScrollHandle::new(),
        painted: painted.clone(),
    });
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        painted.lock().unwrap().clear();
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        painted.lock().unwrap().clone()
    };
    let (text, scroll) = reply.read_with(cx, |reply, _| (reply.text.clone(), reply.scroll.clone()));

    draw(cx);
    assert_eq!(draw(cx), ["first"]);

    // Find: a line far below is revealed.
    text.update(cx, |text, cx| {
        let start = text.rendered_text().as_str().find("paragraph 199").unwrap();
        text.reveal_range(start..start + 13, cx).unwrap();
    });
    for _ in 0..3 {
        draw(cx);
    }
    assert!(scroll.offset().y < px(-1000.), "{:?}", scroll.offset());
    scroll.set_offset(point(px(0.), -scroll.max_offset().y));
    assert_eq!(draw(cx), ["last"]);

    // Copy: a drag from the top to the bottom takes what never showed.
    scroll.set_offset(point(px(0.), px(0.)));
    draw(cx);
    let viewport = scroll.bounds();
    cx.simulate_mouse_down(
        viewport.origin + point(px(1.), px(8.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    scroll.set_offset(point(px(0.), -scroll.max_offset().y));
    draw(cx);
    let end = viewport.bottom_right() - point(px(2.), px(2.));
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    draw(cx);
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    draw(cx);
    let copied = cx.update(gpui_kit::base::TextSelection::selected_text);
    for needle in [
        "opening",
        "first",
        "paragraph 0",
        "paragraph 100",
        "paragraph 199",
    ] {
        assert!(copied.contains(needle), "{needle} missing from {copied:?}");
    }
}
