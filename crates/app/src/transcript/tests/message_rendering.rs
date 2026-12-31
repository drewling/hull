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

/// A reply too long to draw whole every frame: the patched `gpui-base` draws only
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

    // A selection does not bring the off-screen blocks back. Away from both code blocks, only
    // the last one is still drawn, because the selection ends in it.
    scroll.set_offset(point(px(0.), -scroll.max_offset().y / 2.));
    draw(cx);
    assert_eq!(draw(cx), ["last"]);
}

/// What a drag over the reading area, above the bottom fade, picks up: the text a person can read.
fn readable_text(
    view: &gpui::Entity<TranscriptView>,
    window: &mut gpui::VisualTestContext,
) -> String {
    use gpui::{Modifiers, MouseButton, point, px};
    let viewport = view.read_with(window, |view, _| view.list.viewport_bounds());
    // Only count text below the floating Find panel, not a covered match.
    let top = window.debug_bounds("chat-find").unwrap().bottom() + px(crate::theme::spacing::XS);
    let start = point(viewport.left() + px(60.), top);
    let end = point(
        viewport.right() - px(60.),
        viewport.bottom() - px(crate::theme::spacing::LG + 2.),
    );
    window.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    window.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    let text = window.update(gpui_kit::base::TextSelection::selected_text);
    window.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    window.update(gpui_kit::base::TextSelection::clear);
    window.run_until_parked();
    text
}

fn draw_frames(window: &mut gpui::VisualTestContext) {
    for _ in 0..4 {
        window.run_until_parked();
        window.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }
}

#[gpui::test]
fn find_shows_a_match_deep_inside_a_very_long_reply(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    test_cx.update(|cx| cx.set_reduce_motion(true));
    let root = tempfile::tempdir().unwrap();
    let rows = |range: std::ops::Range<usize>| {
        range
            .map(|row| format!("Row {row:04} has **one bold word** and enough words after it to make a line of about a hundred characters."))
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let long = "wrapping words ".repeat(60);
    let code = (0..80)
        .map(|line| format!("line_{line:02}();"))
        .collect::<Vec<_>>()
        .join("\n");
    let reply = format!(
        "# Opening heading\n\n{}\n\n{long}wraptarget\n\n{}\n\n```\n{code}\n```\n\n{}\n\n# Closing heading",
        rows(0..150),
        rows(150..300),
        rows(300..400),
    );
    let message = Message::from_text(Role::Assistant, reply);
    let (_executor, view, window) =
        super::tool_cards::mount_tool_history(test_cx, root.path(), vec![message]);
    window.simulate_resize(gpui::size(gpui::px(480.), gpui::px(600.)));
    draw_frames(window);

    for (query, from_end) in [
        ("Row 0150", true),
        ("Row 0250", false),
        ("wraptarget", true),
        ("line_40", false),
        ("Row 0007", true),
        ("Row 0390", false),
    ] {
        view.update(window, |view, _| {
            if from_end {
                view.list.scroll_to_end();
            } else {
                view.list.scroll_to(gpui::ListOffset::default());
            }
        });
        draw_frames(window);
        window.update(|window, cx| view.update(cx, |view, cx| view.open_find(window, cx)));
        draw_frames(window);
        window.simulate_input(query);
        draw_frames(window);
        for step in ["first search", "Return"] {
            if step == "Return" {
                window.update(|_, cx| view.update(cx, |view, cx| view.move_find_match(false, cx)));
                draw_frames(window);
            }
            if query != "line_40" {
                let shown = readable_text(&view, window);
                assert!(shown.contains(query), "{step} for {query}: {shown:?}");
                continue;
            }
            let panel_bottom = window.debug_bounds("chat-find").unwrap().bottom();
            // Code is not selectable text, so place its line from the block's bounds.
            view.read_with(window, |view, _| {
                let block = view
                    .code_scroll_controls
                    .values()
                    .next()
                    .unwrap()
                    .scroll
                    .bounds();
                let inset = gpui::px(crate::theme::spacing::XXS + 1.);
                let line = (block.size.height - inset * 2.) / 80.;
                let top = block.top() + inset + line * 40.;
                let viewport = view.list.viewport_bounds();
                let fade = gpui::px(crate::theme::spacing::LG);
                assert!(
                    top >= panel_bottom + gpui::px(crate::theme::spacing::XS)
                        && top + line <= viewport.bottom() - fade,
                    "{step}: line at {top:?} + {line:?} outside {viewport:?}"
                );
            });
        }
        window.update(|window, cx| view.update(cx, |view, cx| view.close_find(window, cx)));
    }
}

/// Off-screen blocks are not drawn while text is selected, so a selection made by scrolling has
/// to copy exactly what the same selection copies when the whole reply is on screen.
#[gpui::test]
fn a_selection_copies_the_same_text_whether_or_not_it_scrolled_off_screen(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::{Modifiers, MouseButton, point, px, size};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let reply = (0..10)
        .map(|row| {
            format!(
                "## Part {row}\n\nRow {row:04} has **one bold word** and a [link](https://example.com) in it.\n\n- first {row}\n- second {row}\n\n> quoted {row}\n\n| a | b |\n| - | - |\n| {row} | cell |"
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let message = Message::from_text(Role::Assistant, reply);
    let (_executor, view, window) =
        super::tool_cards::mount_tool_history(test_cx, root.path(), vec![message]);
    let resize = |window: &mut gpui::VisualTestContext, height: f32| {
        window.simulate_resize(size(px(900.), px(height)));
        view.update(window, |view, _| {
            view.list.scroll_to(gpui::ListOffset::default())
        });
        draw_frames(window);
    };
    resize(window, 600.);
    let height = view.read_with(window, |view, _| {
        view.list.bounds_for_item(0).unwrap().size.height.as_f32()
    });
    assert!(height > 1800., "the reply is many screens long: {height}");

    // Each gesture is a press and then drags, as points in the reply's own coordinates.
    let gestures: [&[(f32, f32)]; 4] = [
        // Down the whole reply, from the middle of a line.
        &[(130., 90.), (400., height - 200.)],
        // Up it, so the press scrolls off below.
        &[(200., height - 500.), (300., 120.)],
        // Down past the press and then back above it.
        &[
            (130., height / 2.),
            (400., height / 2. + 300.),
            (250., 200.),
        ],
        // Far down and most of the way back.
        &[(150., 130.), (400., height - 100.), (350., 420.)],
    ];
    // A press between two blocks starts no selection, so each gesture begins on the first
    // line of text at or below its starting point.
    resize(window, height + 400.);
    let top = view.read_with(window, |view, _| view.list.viewport_bounds().top());
    let on_text = |window: &mut gpui::VisualTestContext, x: f32, y: f32| {
        (0..20)
            .map(|step| y + step as f32 * 6.)
            .find(|y| {
                let at = point(px(x), top + px(*y));
                window.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
                window.simulate_mouse_move(
                    point(px(400.), at.y + px(150.)),
                    MouseButton::Left,
                    Modifiers::default(),
                );
                window.update(|window, cx| window.draw(cx).clear(cx));
                let hit = window.update(gpui_kit::base::TextSelection::has_selection);
                window.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
                window.update(gpui_kit::base::TextSelection::clear);
                draw_frames(window);
                hit
            })
            .unwrap_or_else(|| panic!("no text to press on at {x} {y} of {height}"))
    };
    let gestures = gestures.map(|gesture| {
        resize(window, height + 400.);
        let mut gesture = gesture.to_vec();
        gesture[0].1 = on_text(window, gesture[0].0, gesture[0].1);
        gesture
    });
    for gesture in &gestures {
        let mut copies = Vec::new();
        for window_height in [height + 400., 600.] {
            resize(window, window_height);
            let top = view.read_with(window, |view, _| view.list.viewport_bounds().top());
            let mut scrolled = 0.;
            for (step, &(x, y)) in gesture.iter().enumerate() {
                if window_height < height {
                    let wanted = (y - 300.).max(0.);
                    view.update(window, |view, _| view.list.scroll_by(px(wanted - scrolled)));
                    draw_frames(window);
                    // The list stops at its end.
                    scrolled = view.read_with(window, |view, _| {
                        view.list.logical_scroll_top().offset_in_item.as_f32()
                    });
                }
                let at = point(px(x), top + px(y - scrolled));
                if step == 0 {
                    window.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
                } else {
                    window.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
                }
                draw_frames(window);
            }
            copies.push(window.update(gpui_kit::base::TextSelection::selected_text));
            let at = point(px(10.), top + px(10.));
            window.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            window.update(gpui_kit::base::TextSelection::clear);
            draw_frames(window);
        }
        assert!(copies[0].len() > 100, "{gesture:?}: {:?}", copies[0]);
        assert_eq!(copies[1], copies[0], "{gesture:?}");
    }
}

/// A turn that ends on empty text drew a bare author heading above the next reply.
#[gpui::test]
fn an_empty_reply_draws_no_author_row(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let messages = ["Starting it.", "", "Started it."]
        .map(|text| Message::from_text(Role::Assistant, text.to_owned()))
        .to_vec();
    let (_executor, view, window) =
        super::tool_cards::mount_tool_history(test_cx, root.path(), messages);
    draw_frames(window);
    view.read_with(window, |view, _| {
        let height = |row| view.list.bounds_for_item(row).unwrap().size.height;
        assert_eq!(height(1), gpui::px(0.));
        assert!(height(2) > gpui::px(0.));
    });
}

/// Week-old errors read as current when nothing said the history was days old.
#[gpui::test]
fn a_chat_from_earlier_days_breaks_at_each_date(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let messages = ["old", "same day", "now"]
        .map(|text| Message::from_text(Role::Assistant, text.to_owned()))
        .to_vec();
    let (_executor, view, window) =
        super::tool_cards::mount_tool_history(test_cx, root.path(), messages);
    let old: hull_core::Timestamp = serde_json::from_str("\"2020-01-05T12:00:00Z\"").unwrap();
    view.update(window, |view, cx| {
        let times = [old, old, hull_core::Timestamp::now()];
        view.edit_rows(|rows| {
            for (row, at) in rows.iter_mut().zip(times) {
                if let TranscriptRowKind::Block(block) = &mut row.kind {
                    block.committed_at = Some(at);
                }
            }
        });
        cx.notify();
    });
    draw_frames(window);
    let mut labels = super::tool_cards::visible_labels(window);
    labels.sort_by(|(_, a), (_, b)| a.top().partial_cmp(&b.top()).unwrap());
    let breaks: Vec<_> = labels
        .into_iter()
        .map(|(label, _)| label)
        .filter(|label| label == "Today" || label.ends_with("2020"))
        .collect();
    assert_eq!(breaks, ["5 Jan 2020", "Today"]);
}
