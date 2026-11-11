use super::presentation::{
    CompactionSummaryPart, INTERNAL_REFERENCE_PREAMBLE, compaction_summary_display_text,
    compaction_summary_parts, compaction_summary_scroll_handoff, compaction_summary_view,
    message_text, next_compaction_summary_scroll_offset, should_show_summary_continuation,
    transcript_run_outcome,
};
use super::{
    CompactionDivider, LoadedTranscriptRun, OlderRunLoadState, TranscriptHistoryLoadState,
    TranscriptPageLoadState, TranscriptRow, TranscriptRowKind, TranscriptView, compaction_divider,
};
use crate::{runtime_data::RuntimeHost, seat_view::SeatViewTarget};
use gpui::px;
use hull_core::{ContentBlock, Message, MessageId, Role, RunId, RunState, SeatId, TaskId};
use hull_runtime::{SeatTranscriptRun, TranscriptMessageBlock};

fn seed_loaded_transcript(
    view: &mut TranscriptView,
    current_run: RunId,
    older_run: RunId,
    task: TaskId,
) {
    view.error = None;
    view.run = Some(current_run);
    view.history_load_state = TranscriptHistoryLoadState::Loaded;
    view.run_descriptors = vec![
        SeatTranscriptRun {
            run: current_run,
            state: None,
            task: Some(TaskId::new()),
            user_messages: vec![],
        },
        SeatTranscriptRun {
            run: older_run,
            state: None,
            task: Some(task),
            user_messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Older prompt".into(),
                }],
            )],
        },
    ];
    view.loaded_runs = vec![LoadedTranscriptRun {
        metadata: view.run_descriptors[0].clone(),
        descriptor_index: 0,
        next_cursor: None,
        page_load_state: TranscriptPageLoadState::Loaded,
    }];
    view.next_older_run_index = 1;
    view.rows = vec![TranscriptRow {
        run: current_run,
        kind: TranscriptRowKind::Prompt {
            task: TaskId::new(),
            index: 0,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Current prompt".into(),
                }],
            ),
        },
    }];
    view.list.reset(view.rows.len());
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Checks actual saved history before release and after wake with one provider request"
)]
async fn idle_release_drops_buffers_and_reloads_saved_history_without_rerunning(
    test_cx: &mut gpui::TestAppContext,
) {
    use hull_core::{CommandId, ContentHash, ProjectId, ProjectRelativePath, SourceRevision};
    use hull_runtime::{
        DeliverSeatMessageInput, ProviderId, ProviderRegistration, Route, RouteId, Runtime,
        SeatMessageExecution, ShutdownMode, Store,
        testing::{ScriptedProvider, text_turn},
    };
    use std::sync::Arc;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("saved reply")]));
    let route = RouteId::from("idle-route");
    let provider_id = ProviderId::from("scripted");
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Scripted".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    executor
        .block_on(runtime.send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: target.seat,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "remember this".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: None,
                route,
                route_source: SourceRevision::new(
                    ProjectRelativePath::new("routes.json").unwrap(),
                    ContentHash::sha256(b"route"),
                ),
                max_output_tokens: None,
            },
        }))
        .unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        ProjectId::new(),
        "Fixture",
        directory.path().to_owned(),
    );
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(data.host_data(), target, "Hull".into(), window, cx)
    });
    window
        .condition(&view, |view, _| {
            view.rows.iter().any(|row| {
                row.message()
                    .is_some_and(|message| message_text(message) == "saved reply")
            })
        })
        .await;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert!(!view.rows.is_empty());
            assert!(!view.run_descriptors.is_empty());
            view.release_idle(cx);
            assert_eq!(view.rows.capacity(), 0);
            assert_eq!(view.loaded_runs.capacity(), 0);
            assert_eq!(view.run_descriptors.capacity(), 0);
            assert_eq!(view.provisional_text.capacity(), 0);
            assert!(view.load_task.is_none());
            assert!(view.stream_task.is_none());
            assert!(view.tool_activity_task.is_none());
            view.refresh_from_durable_event(cx);
        })
    });
    window
        .condition(&view, |view, _| {
            view.rows.iter().any(|row| {
                row.message()
                    .is_some_and(|message| message_text(message) == "saved reply")
            })
        })
        .await;
    assert_eq!(provider.request_count(), 1);
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

fn compaction_summary_row(run: RunId, sequence: u64, text: &str) -> TranscriptRow {
    TranscriptRow {
        run,
        kind: TranscriptRowKind::Block(TranscriptMessageBlock {
            sequence,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: text.to_owned(),
                }],
            )
            .with_covered_up_to(MessageId::new()),
            committed_at: None,
        }),
    }
}

#[test]
fn outcome_follows_only_the_final_loaded_row_of_its_run() {
    let first = RunId::new();
    let second = RunId::new();
    let rows = vec![
        compaction_summary_row(first, 0, "same prompt"),
        compaction_summary_row(first, 1, "partial reply"),
        compaction_summary_row(second, 0, "same prompt"),
    ];
    let mut loaded = vec![LoadedTranscriptRun {
        metadata: SeatTranscriptRun {
            run: first,
            state: Some(RunState::Failed),
            task: None,
            user_messages: vec![],
        },
        descriptor_index: 1,
        next_cursor: None,
        page_load_state: TranscriptPageLoadState::Loaded,
    }];
    let repeated_prompts = super::repeated_prompts::repeated_failed_prompts(&rows, &loaded);
    assert_eq!(
        transcript_run_outcome(&rows, &loaded, 0, &repeated_prompts),
        None
    );
    assert_eq!(
        transcript_run_outcome(&rows, &loaded, 1, &repeated_prompts),
        Some("Run failed")
    );
    assert_eq!(
        transcript_run_outcome(&rows, &loaded, 2, &repeated_prompts),
        None
    );
    loaded[0].metadata.state = Some(RunState::Cancelled);
    assert_eq!(
        transcript_run_outcome(&rows, &loaded, 1, &repeated_prompts),
        Some("Run stopped")
    );
    for state in [
        None,
        Some(RunState::Running),
        Some(RunState::Interrupted),
        Some(RunState::Completed),
    ] {
        loaded[0].metadata.state = state;
        assert_eq!(
            transcript_run_outcome(&rows, &loaded, 1, &repeated_prompts),
            None
        );
    }
    loaded[0].metadata.state = Some(RunState::Failed);
    loaded[0].page_load_state = TranscriptPageLoadState::NotLoaded;
    assert_eq!(
        transcript_run_outcome(&rows, &loaded, 1, &repeated_prompts),
        None
    );
}

#[test]
fn retried_failure_is_historical_without_hiding_the_latest_failure_or_stop() {
    let previous = RunId::new();
    let current = RunId::new();
    for previous_state in [RunState::Failed, RunState::Cancelled] {
        for (current_state, current_label) in [
            (RunState::Completed, None),
            (RunState::Failed, Some("Run failed")),
            (RunState::Cancelled, Some("Run stopped")),
        ] {
            for prompt in ["same prompt", "different request"] {
                let rows = [(previous, "same prompt"), (current, prompt)].map(|(run, text)| {
                    TranscriptRow {
                        run,
                        kind: TranscriptRowKind::Prompt {
                            task: TaskId::new(),
                            index: 0,
                            message: Message::new(
                                MessageId::new(),
                                Role::User,
                                vec![ContentBlock::Text { text: text.into() }],
                            ),
                        },
                    }
                });
                let loaded = [(previous, previous_state, 1), (current, current_state, 0)].map(
                    |(run, state, descriptor_index)| LoadedTranscriptRun {
                        metadata: SeatTranscriptRun {
                            run,
                            state: Some(state),
                            task: None,
                            user_messages: vec![],
                        },
                        descriptor_index,
                        next_cursor: None,
                        page_load_state: TranscriptPageLoadState::Loaded,
                    },
                );
                let repeated = super::repeated_prompts::repeated_failed_prompts(&rows, &loaded);
                let previous_label = match previous_state {
                    RunState::Failed if prompt == "same prompt" => {
                        "Earlier attempt failed · retried"
                    }
                    RunState::Failed => "Run failed",
                    _ => "Run stopped",
                };
                assert_eq!(
                    transcript_run_outcome(&rows, &loaded, 0, &repeated),
                    Some(previous_label)
                );
                assert_eq!(
                    transcript_run_outcome(&rows, &loaded, 1, &repeated),
                    current_label
                );
            }
        }
    }
}

#[test]
fn saved_compaction_summary_stays_hidden_until_requested() {
    let summary_text = "Earlier conversation summary";
    let summary = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: summary_text.to_owned(),
        }],
    )
    .with_covered_up_to(MessageId::new());

    assert_eq!(compaction_summary_display_text(&summary, false), None);
    assert_eq!(
        compaction_summary_display_text(&summary, true),
        Some(summary_text.to_owned())
    );
    assert_eq!(message_text(&summary), summary_text);
}

#[test]
fn compaction_summary_hides_internal_preambles_only_in_expanded_display() {
    for prompt in [
        "Summarize the conversation for later continuation...",
        "Summarize the supplied conversation for a later continuation.",
    ] {
        for newline in ["\n", "\r\n"] {
            let stored_text = format!(
                "{prompt}{newline}{newline}{INTERNAL_REFERENCE_PREAMBLE}{newline}{newline}Objective: Keep the task."
            );
            let summary = Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: stored_text.clone(),
                }],
            )
            .with_covered_up_to(MessageId::new());

            assert_eq!(
                compaction_summary_display_text(&summary, true),
                Some("Objective: Keep the task.".to_owned())
            );
            assert_eq!(message_text(&summary), stored_text);
        }
    }
}

#[test]
fn compaction_summary_styles_standalone_and_markdown_headings() {
    let summary = "Objective\nKeep the current task.\n\nDecisions\n- Preserve saved text.\nAdditional note\nNext steps:\nContinue";
    assert_eq!(
        compaction_summary_parts(summary),
        Some(vec![
            CompactionSummaryPart::Heading("Objective".to_owned()),
            CompactionSummaryPart::Body("Keep the current task.".to_owned()),
            CompactionSummaryPart::Heading("Decisions".to_owned()),
            CompactionSummaryPart::ListItem("Preserve saved text.".to_owned()),
            CompactionSummaryPart::Body("Additional note\nNext steps:\nContinue".to_owned()),
        ])
    );

    for label in [
        "Objective",
        "Decisions",
        "Done",
        "In progress",
        "Blockers",
        "Next steps",
        "Relevant files",
    ] {
        assert!(compaction_summary_parts(&format!("{label}\nContent")).is_some());
    }
    assert_eq!(
        compaction_summary_parts("Objective: Keep the current task."),
        None
    );
    assert_eq!(
        compaction_summary_parts("Ordinary summary text\n- a body item"),
        None
    );
    assert_eq!(
        compaction_summary_parts("## Objective\nKeep going.\n\n# Next steps\nPrior work."),
        Some(vec![
            CompactionSummaryPart::Heading("Objective".to_owned()),
            CompactionSummaryPart::Body("Keep going.".to_owned()),
            CompactionSummaryPart::Heading("Next steps".to_owned()),
            CompactionSummaryPart::Body("Prior work.".to_owned()),
        ])
    );
    assert_eq!(compaction_summary_parts("# Context\nPrior work."), None);
    assert_eq!(
        compaction_summary_parts("## Objective\nKeep going.\n# Context\nPrior work."),
        Some(vec![
            CompactionSummaryPart::Heading("Objective".to_owned()),
            CompactionSummaryPart::Body("Keep going.\n# Context\nPrior work.".to_owned()),
        ])
    );
}

#[test]
fn saved_summary_scroll_keys_clamp_and_continuation_tracks_remaining_content() {
    let step = px(20.);
    let page = px(80.);
    let max = px(100.);
    assert_eq!(
        next_compaction_summary_scroll_offset("down", px(0.), max, step, page),
        Some(px(-20.))
    );
    assert_eq!(
        next_compaction_summary_scroll_offset("pagedown", px(-40.), max, step, page),
        Some(px(-100.))
    );
    assert_eq!(
        next_compaction_summary_scroll_offset("home", px(-40.), max, step, page),
        Some(px(0.))
    );
    assert_eq!(
        next_compaction_summary_scroll_offset("end", px(-40.), max, step, page),
        Some(px(-100.))
    );
    assert_eq!(
        next_compaction_summary_scroll_offset("left", px(-40.), max, step, page),
        None
    );
    assert_eq!(
        next_compaction_summary_scroll_offset("down", px(0.), px(0.), step, page),
        None
    );
    assert!(should_show_summary_continuation(px(0.), max));
    assert!(should_show_summary_continuation(px(-40.), max));
    assert!(!should_show_summary_continuation(px(-100.), max));
    assert!(!should_show_summary_continuation(px(0.), px(0.)));
}

#[test]
fn saved_summary_wheel_forwards_only_unconsumed_motion_to_transcript() {
    let max = px(100.);
    assert_eq!(
        compaction_summary_scroll_handoff(px(-60.), max, px(-20.)),
        (px(-60.), px(0.))
    );
    assert_eq!(
        compaction_summary_scroll_handoff(px(-110.), max, px(-20.)),
        (px(-100.), px(-10.))
    );
    assert_eq!(
        compaction_summary_scroll_handoff(px(-120.), max, px(-20.)),
        (px(-100.), px(-20.))
    );
    assert_eq!(
        compaction_summary_scroll_handoff(px(20.), max, px(20.)),
        (px(0.), px(20.))
    );
    assert_eq!(
        compaction_summary_scroll_handoff(px(-20.), px(0.), px(-20.)),
        (px(0.), px(-20.))
    );
}

#[test]
fn structured_summary_scope_label_does_not_change_saved_text() {
    let stored_text = "Objective\nKeep the current task.\n\nDecisions\n- Preserve saved text.";
    let summary = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: stored_text.to_owned(),
        }],
    )
    .with_covered_up_to(MessageId::new());
    let stored_display_text = message_text(&summary);
    let display = compaction_summary_view(&stored_display_text)
        .expect("known summary sections should get the scope label");

    assert_eq!(display.scope_label, "Summary up to this checkpoint");
    assert_eq!(stored_display_text, stored_text);
}

#[test]
fn compaction_summary_hides_empty_done_heading_without_changing_saved_text() {
    let stored_text =
        "Objective\nKeep the current task.\n\nDecisions\n- Preserve saved text.\n\nDone\n";
    let summary = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: stored_text.to_owned(),
        }],
    )
    .with_covered_up_to(MessageId::new());

    assert_eq!(
        compaction_summary_display_text(&summary, true),
        Some(stored_text.to_owned())
    );
    assert_eq!(message_text(&summary), stored_text);
    assert_eq!(
        compaction_summary_parts(stored_text),
        Some(vec![
            CompactionSummaryPart::Heading("Objective".to_owned()),
            CompactionSummaryPart::Body("Keep the current task.".to_owned()),
            CompactionSummaryPart::Heading("Decisions".to_owned()),
            CompactionSummaryPart::ListItem("Preserve saved text.".to_owned()),
        ])
    );
}

#[test]
fn successive_compactions_in_one_run_say_again_but_a_new_run_starts_over() {
    let (run, other_run) = (RunId::new(), RunId::new());
    let rows = vec![
        compaction_summary_row(run, 1, "Earlier conversation summary"),
        compaction_summary_row(run, 2, "Earlier conversation summary"),
        compaction_summary_row(other_run, 1, "Earlier conversation summary"),
    ];

    assert_eq!(compaction_divider(&rows, 0), CompactionDivider::First);
    assert_eq!(compaction_divider(&rows, 1), CompactionDivider::Again);
    assert_eq!(compaction_divider(&rows, 2), CompactionDivider::First);
}

#[gpui::test]
fn older_run_scroll_defers_list_splice(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    let directory = tempfile::tempdir().unwrap();
    let host = RuntimeHost::start_at(directory.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let current_run = RunId::new();
    let older_run = RunId::new();
    let task = TaskId::new();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let mut view = TranscriptView::new(data, target, "Hull".into(), window, cx);
        view.request_generation += 1;
        view.load_task = None;
        view.history_task = None;
        seed_loaded_transcript(&mut view, current_run, older_run, task);
        view
    });

    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let scroll_position = window.update(|_, cx| view.read(cx).list.viewport_bounds().center());
    let scroll_event = gpui::ScrollWheelEvent {
        position: scroll_position,
        delta: gpui::ScrollDelta::Lines(gpui::point(0.0, 1.0)),
        ..Default::default()
    };
    window.update(|window, cx| {
        window.dispatch_event(gpui::InputEvent::to_platform_input(scroll_event), cx);
    });

    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.older_run_load_state,
            OlderRunLoadState::Loading(older_run)
        );
        assert!(
            view.loaded_runs
                .iter()
                .any(|loaded| loaded.metadata.run == older_run),
            "scroll should insert the available older run"
        );
        assert_eq!(
            view.rows.iter().map(|row| row.run).collect::<Vec<_>>(),
            vec![older_run, current_run]
        );
    });
}
