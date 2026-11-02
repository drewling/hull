use std::time::{Duration, Instant};

use super::*;
use crate::seat_view::SeatView;
use gpui::{Entity, Render};
use hull_core::{CommandId, ProjectId, SeatId, ViewAvailability};
use hull_runtime::{Runtime, RuntimeCommand, Store};

struct SeatHarness(Entity<SeatView>);
impl Render for SeatHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

fn preview_fixture(
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
) -> (
    Runtime,
    RuntimeProjectData,
    SeatViewTarget,
    hull_core::SeatView,
) {
    let runtime = Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let project = ProjectId::new();
    let seat_id = SeatId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Preview project".into(),
            root: Some(root.to_owned()),
        }))
        .unwrap();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: seat_id,
            name: "Builder".into(),
            role: "implementer".into(),
        }))
        .unwrap();
    let seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .remove(0);
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Preview project",
    );
    let target = SeatViewTarget {
        project,
        seat: seat_id,
        epoch: 1,
    };
    (runtime, data, target, seat)
}

fn assert_truncated_preview(panel: &ContextInspector, window: &Window) {
    let PreviewState::Ready(snapshot) = &panel.state else {
        panic!("preview should be ready")
    };
    assert_eq!(snapshot.layers.first().unwrap().kind, PromptLayerKind::Base);
    assert!(
        snapshot
            .layers
            .iter()
            .any(|layer| layer.kind == PromptLayerKind::ProjectInstructions && layer.truncated)
    );
    assert!(panel.focus.is_focused(window));
}

async fn wait_for_preview_phase(
    phase: &str,
    window: &mut gpui::VisualTestContext,
    panel: &Entity<ContextInspector>,
    predicate: impl Fn(&ContextInspector, &gpui::App) -> bool + Copy,
) {
    let started = Instant::now();
    loop {
        if window.update(|_, cx| predicate(panel.read(cx), cx)) {
            return;
        }
        let current_state = window.update(|_, cx| match &panel.read(cx).state {
            PreviewState::Loading => "Loading".to_owned(),
            PreviewState::Ready(_) => "Ready".to_owned(),
            PreviewState::Failed(error) => format!("Failed: {error}"),
        });
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "timed out waiting for prompt preview phase: {phase}; current state: {current_state}"
        );

        let notification = panel.condition::<gpui::DismissEvent>(window, predicate);
        let poll = window.executor().timer(Duration::from_millis(50));
        let _ = futures_util::future::select(Box::pin(notification), Box::pin(poll)).await;
    }
}

fn focus_context_button(
    window: &mut gpui::VisualTestContext,
    panel: &Entity<ContextInspector>,
    label: &str,
) {
    window.update(|window, cx| {
        let focus = panel.read(cx).focus.clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    for _ in 0..8 {
        let focused = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .any(|snapshot| {
                    snapshot.label() == Some(label)
                        && snapshot.role() == Some(gpui::Role::Button)
                        && snapshot.focused() == Some(true)
                })
        });
        if focused {
            return;
        }
        window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
        });
    }
    panic!("keyboard focus did not reach button {label:?}");
}

fn activate_focused_button(window: &mut gpui::VisualTestContext, key: &str) {
    let keystroke = gpui::Keystroke::parse(key).expect("valid keyboard activation key");
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke });
}

fn repaired_instruction_fixture() -> String {
    use std::fmt::Write as _;

    let mut instructions = String::new();
    for line in 0..120 {
        writeln!(
            &mut instructions,
            "Recovered project instruction line {line}"
        )
        .expect("writing to a String cannot fail");
    }
    instructions
}

fn assert_retry_keeps_preview_open_and_focused(
    window: &mut gpui::VisualTestContext,
    view: &Entity<SeatView>,
    panel: &Entity<ContextInspector>,
) {
    window.update(|window, cx| {
        assert!(
            panel.read(cx).focus.is_focused(window),
            "the prompt preview should retain focus after Retry finishes"
        );
        assert!(
            view.read(cx).context_open,
            "the preview stays open after Retry"
        );
        window.draw(cx).clear(cx);
    });
}

fn assert_typed_context_opens_read_only(
    window: &mut gpui::VisualTestContext,
    view: &Entity<SeatView>,
) {
    window.simulate_keystrokes("cmd-a backspace");
    for character in "/context".chars() {
        window.simulate_input(&character.to_string());
    }
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        assert!(view.read(cx).context_open);
        assert_eq!(view.read(cx).editor.read(cx).value(), "/context\n");
        assert!(!view.read(cx).composer_sending);
    });
}

// The GPUI test simulates Return as a newline; send_message trims it before dispatch.
#[gpui::test]
async fn prompt_preview_preserves_draft_reads_runtime_and_retries_source_failure(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = preview_fixture(root.path(), &executor);
    let instructions = root.path().join("AGENTS.md");
    std::fs::write(
        &instructions,
        "x".repeat(hull_runtime::prompt_context::MAX_INSTRUCTION_BYTES + 1),
    )
    .unwrap();
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) =
        test_cx.add_window_view(|window, cx| {
            SeatHarness(cx.new(|cx| {
                SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx)
            }))
        });
    let view = window.update(|_, cx| harness.read(cx).0.clone());
    let panel = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("Keep my unsent draft", window, cx);
            });
            view.open_prompt_context(window, cx);
            view.context_inspector.clone().unwrap()
        })
    });
    wait_for_preview_phase("initial Ready snapshot", window, &panel, |panel, _| {
        matches!(&panel.state, PreviewState::Ready(_))
    })
    .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "Keep my unsent draft"
        );
        assert!(!view.read(cx).composer_sending);
        assert_truncated_preview(panel.read(cx), window);
    });
    window.simulate_keystrokes("down right");
    window.update(|_, cx| {
        let panel = panel.read(cx);
        assert_eq!(panel.selected, Some(1));
        assert_eq!(panel.expanded, Some(1));
    });
    std::fs::write(&instructions, [0xff]).unwrap();
    window.update(|_, cx| panel.update(cx, ContextInspector::load));
    wait_for_preview_phase("invalid-source failure", window, &panel, |panel, _| {
        matches!(&panel.state, PreviewState::Failed(_))
    })
    .await;
    window.update(|_, cx| {
        assert!(
            matches!(&panel.read(cx).state, PreviewState::Failed(reason) if !reason.is_empty())
        );
    });
    std::fs::write(&instructions, "Repaired instructions").unwrap();
    window.update(|_, cx| panel.update(cx, ContextInspector::load));
    wait_for_preview_phase("repaired Ready snapshot", window, &panel, |panel, _| {
        matches!(&panel.state, PreviewState::Ready(_))
    })
    .await;
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        assert!(!view.read(cx).context_open);
        assert!(view.read(cx).editor.focus_handle(cx).is_focused(window));
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "Keep my unsent draft"
        );
    });
    assert_typed_context_opens_read_only(window, &view);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn prompt_preview_opens_from_slash_typing_and_keyboard_copy_copies_the_layer(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = preview_fixture(root.path(), &executor);
    let project_instructions = "Copy the entire project prompt layer, including its trailing text.";
    std::fs::write(root.path().join("AGENTS.md"), project_instructions).unwrap();
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) =
        test_cx.add_window_view(|window, cx| {
            SeatHarness(cx.new(|cx| {
                SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx)
            }))
        });
    let view = window.update(|_, cx| harness.read(cx).0.clone());
    window.update(|window, cx| view.read(cx).editor.focus_handle(cx).focus(window, cx));
    assert_typed_context_opens_read_only(window, &view);
    let panel = window.update(|_, cx| view.read(cx).context_inspector.clone().unwrap());
    wait_for_preview_phase("initial Ready snapshot", window, &panel, |panel, _| {
        matches!(&panel.state, PreviewState::Ready(_))
    })
    .await;

    let project_layer = window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "/context\n");
        assert!(!view.composer_sending);
        let panel = panel.read(cx);
        let PreviewState::Ready(snapshot) = &panel.state else {
            panic!("preview should be ready")
        };
        snapshot
            .layers
            .iter()
            .position(|layer| layer.kind == PromptLayerKind::ProjectInstructions)
            .expect("fixture should include project instructions")
    });
    let navigation = format!("{}right", "down ".repeat(project_layer));
    window.simulate_keystrokes(&navigation);
    window.update(|_, cx| assert_eq!(panel.read(cx).expanded, Some(project_layer)));

    focus_context_button(window, &panel, "Copy");
    activate_focused_button(window, "enter");
    window.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(project_instructions)
        );
        assert!(view.read(cx).context_open);
        assert!(!view.read(cx).composer_sending);
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn prompt_preview_keyboard_retry_recovers_inside_a_small_scrollable_window(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = preview_fixture(root.path(), &executor);
    let instructions = root.path().join("AGENTS.md");
    std::fs::write(&instructions, [0xff]).unwrap();
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) =
        test_cx.add_window_view(|window, cx| {
            SeatHarness(cx.new(|cx| {
                SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx)
            }))
        });
    let view = window.update(|_, cx| harness.read(cx).0.clone());
    window.simulate_resize(gpui::size(gpui::px(640.), gpui::px(480.)));
    window.update(|window, cx| view.read(cx).editor.focus_handle(cx).focus(window, cx));
    assert_typed_context_opens_read_only(window, &view);
    let panel = window.update(|_, cx| view.read(cx).context_inspector.clone().unwrap());
    wait_for_preview_phase("invalid-source failure", window, &panel, |panel, _| {
        matches!(&panel.state, PreviewState::Failed(_))
    })
    .await;

    let repaired_instructions = repaired_instruction_fixture();
    std::fs::write(&instructions, &repaired_instructions).unwrap();
    focus_context_button(window, &panel, "Retry");
    activate_focused_button(window, "enter");
    window.update(|window, cx| {
        assert!(
            matches!(&panel.read(cx).state, PreviewState::Loading),
            "activating Retry should start a fresh preview load"
        );
        assert!(
            panel.read(cx).focus.is_focused(window),
            "Retry should return keyboard focus to the prompt preview"
        );
    });
    wait_for_preview_phase("Retry reload to Ready", window, &panel, |panel, _| {
        matches!(&panel.state, PreviewState::Ready(_))
    })
    .await;
    window.run_until_parked();
    assert_retry_keeps_preview_open_and_focused(window, &view, &panel);

    let bounds = window
        .debug_bounds("seat-context-preview")
        .expect("the prompt preview should render in the narrow window");
    assert!(f32::from(bounds.origin.x) >= 0.);
    assert!(f32::from(bounds.origin.y) >= 0.);
    assert!(f32::from(bounds.origin.x + bounds.size.width) <= 640.);
    assert!(f32::from(bounds.origin.y + bounds.size.height) <= 480.);

    let project_layer = window.update(|_, cx| {
        let panel = panel.read(cx);
        let PreviewState::Ready(snapshot) = &panel.state else {
            panic!("retry should load the repaired preview")
        };
        assert!(
            snapshot
                .layers
                .iter()
                .any(|layer| layer.content == repaired_instructions)
        );
        snapshot
            .layers
            .iter()
            .position(|layer| layer.kind == PromptLayerKind::ProjectInstructions)
            .expect("fixture should include project instructions")
    });
    let navigation = format!("{}right", "down ".repeat(project_layer));
    window.simulate_keystrokes(&navigation);
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(panel.read(cx).expanded, Some(project_layer));
        assert!(f32::from(panel.read(cx).scroll.max_offset().y) > 0.);
    });
    let layers_bounds = window
        .debug_bounds("prompt-layers")
        .expect("prompt layers should be inside the scroll viewport");
    assert!(f32::from(layers_bounds.origin.x) >= f32::from(bounds.origin.x));
    assert!(f32::from(layers_bounds.origin.y) >= f32::from(bounds.origin.y));
    assert!(
        f32::from(layers_bounds.origin.x + layers_bounds.size.width)
            <= f32::from(bounds.origin.x + bounds.size.width)
    );
    assert!(
        f32::from(layers_bounds.origin.y + layers_bounds.size.height)
            <= f32::from(bounds.origin.y + bounds.size.height)
    );

    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn successful_send_clears_voice_draft_and_allows_dictation_again(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = preview_fixture(root.path(), &executor);
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) =
        test_cx.add_window_view(|window, cx| {
            SeatHarness(cx.new(|cx| {
                SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx)
            }))
        });
    let view = window.update(|_, cx| harness.read(cx).0.clone());

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("spoken words", window, editor_cx);
            });
            view.composer_sending = true;
            view.voice_state = crate::seat_view::voice::SeatVoiceState::Draft;
            view.voice_previous_text = Some("prior draft".to_owned());
            view.voice_inserted_text = Some("spoken words".to_owned());
            view.apply_send_result(Err("temporary send failure".to_owned()), window, cx);
            assert!(matches!(
                view.voice_state,
                crate::seat_view::voice::SeatVoiceState::Draft
            ));
            assert_eq!(view.editor.read(cx).value(), "spoken words");
            assert_eq!(view.voice_previous_text.as_deref(), Some("prior draft"));
            assert_eq!(view.voice_inserted_text.as_deref(), Some("spoken words"));

            view.composer_sending = true;
            view.apply_send_result(
                Ok(crate::shell::runtime_data::SeatMessageResult::Compacted),
                window,
                cx,
            );

            assert_eq!(view.editor.read(cx).value(), "");
            assert!(!view.composer_sending);
            assert!(matches!(
                view.voice_state,
                crate::seat_view::voice::SeatVoiceState::Idle
            ));
            assert!(view.voice_previous_text.is_none());
            assert!(view.voice_inserted_text.is_none());
            assert!(view.voice_context.is_none());

            view.begin_voice_capture(cx);
            assert!(matches!(
                view.voice_state,
                crate::seat_view::voice::SeatVoiceState::Starting
            ));
            view.cancel_voice_capture(cx);

            view.voice_model_availability =
                crate::seat_view::voice::VoiceModelAvailability::Missing;
            view.begin_voice_capture(cx);
            assert!(matches!(
                view.voice_state,
                crate::seat_view::voice::SeatVoiceState::Idle
            ));
            assert_eq!(
                view.composer_error.as_deref(),
                Some(crate::seat_view::voice::MODEL_MISSING_MESSAGE)
            );
        });
    });

    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn unknown_run_blocks_send_and_preserves_the_draft(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = preview_fixture(root.path(), &executor);
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) =
        test_cx.add_window_view(|window, cx| {
            SeatHarness(cx.new(|cx| {
                SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx)
            }))
        });
    let view = window.update(|_, cx| harness.read(cx).0.clone());

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.seat.current_run = ViewAvailability::Unknown;
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("keep this draft", window, editor_cx);
            });
            view.send_message(cx);

            assert_eq!(view.editor.read(cx).value(), "keep this draft");
            assert!(!view.composer_sending);
            assert!(view.message_task.is_none());
        });
    });

    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}
