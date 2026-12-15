use super::*;
use hull_core::{
    CommandId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId,
};
use hull_runtime::{Runtime, ShutdownMode};

#[gpui::test]
async fn completed_result_links_open_safely_and_evidence_retries_reject_stale_outcomes(
    test_cx: &mut gpui::TestAppContext,
) {
    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let text = format!(
        "Start {} end",
        "review notes ".repeat(EVIDENCE_PAGE_CHARS / 12)
    );
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text { text: text.clone() }],
    )
    .with_sender_label("Reviewer\u{202e}".into());
    let artifact = executor
        .block_on(runtime.write_work_evidence_artifact(project, run, &message))
        .unwrap();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    drop(runtime);
    let archive = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new(format!("{project}/archive.zip")).unwrap(),
        content_hash: hull_core::ContentHash::sha256(b"archive"),
        media_type: Some("application/zip".into()),
    };
    let archive_path = root.path().join("artifacts").join(archive.path.as_str());
    std::fs::create_dir_all(archive_path.parent().unwrap()).unwrap();
    std::fs::write(archive_path, b"archive").unwrap();
    use hull_runtime::testing::{ScriptedProvider, text_turn, tool_calls_turn};
    use hull_runtime::{ProviderId, ProviderRegistration, Route, ToolRegistration};
    let runtime = executor.block_on(async {
        let scope = Scope::of_project(project);
        let route = hull_runtime::RouteId::from("evidence-fixture");
        let evidence = [artifact.clone(), archive];
        let provider = ScriptedProvider::new(vec![
            tool_calls_turn(&[(
                "complete-review",
                "project.complete_work",
                serde_json::json!({"result": "**Done** with [review](https://example.invalid/review)", "evidence": evidence}),
            )]),
            text_turn("Result recorded"),
        ]);
        let provider_id = ProviderId::from("evidence-fixture");
        let runtime = Runtime::open_with_tools(
            root.path(),
            vec![Route::new(
                route.clone(),
                provider_id.clone(),
                "https://example.invalid",
                "fixture",
                None,
            )],
            vec![ProviderRegistration {
                id: provider_id,
                name: "Evidence fixture".into(),
                adapter: std::sync::Arc::new(provider),
            }],
            vec![ToolRegistration::project_complete_work(project)],
            None,
        )
        .await
        .unwrap();
        runtime
            .create_project(project, "Evidence".into(), root.path().to_owned())
            .await
            .unwrap();
        runtime
            .create_seat(project, seat, "Reviewer".into(), "worker".into())
            .await
            .unwrap();
        let messages = vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Record the review".into(),
            }],
        )];
        runtime
            .create_work(hull_core::CreateWorkInput {
                task,
                scope,
                title: "Review".into(),
                outcome: "Done".into(),
                done_condition: "Done".into(),
                owner: seat, input: messages.clone(), })
            .await
            .unwrap();
        runtime
            .generate(
                seat,
                hull_runtime::SeatMessageExecution {
                    run,
                    work: Some((scope, task)),
                    route,
                    max_output_tokens: None,
                },
                messages,
                None,
            )
            .await
            .unwrap();
        runtime
    });
    let item = executor
        .block_on(runtime.project_completed_work_page(project, 0))
        .unwrap()
        .items
        .remove(0);
    let mut preview_item = item.clone();
    preview_item.result_preview = Some(
        format!(
            "**Done** with [review](https://example.invalid/review) {}",
            "details ".repeat(40)
        )
        .chars()
        .take(hull_core::PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT)
        .collect(),
    );
    preview_item.result_preview_has_more = true;
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Evidence",
    );
    let selection = crate::runtime_data::ProjectSelection::new(project, CommandId::new());
    test_cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_root, window) = test_cx.add_window_view(|window, cx| {
        let results = cx.new(|cx| {
            let mut results =
                CompletedResults::new(data.clone(), selection, window.window_handle(), cx);
            results.items =
                super::super::CompletedResultsPage::Ready(hull_runtime::ProjectCompletedWorkPage {
                    items: vec![preview_item.clone()],
                    next_offset: None,
                });
            results
        });
        *capture.borrow_mut() = Some(results.clone());
        gpui_kit::base::Root::new(results, window, cx)
    });
    let results = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(px(848.), px(1000.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let labels = gpui_kit::base::test_support::snapshots(window);
        assert!(labels.iter().any(|item| item.label().is_some_and(|label| {
            label.starts_with(
                "Result preview: **Done** with [review](https://example.invalid/review)",
            )
        })));
    });
    window.update(|window, cx| {
        results.update(cx, |results, cx| {
            results.items =
                super::super::CompletedResultsPage::Ready(hull_runtime::ProjectCompletedWorkPage {
                    items: vec![item.clone()],
                    next_offset: None,
                });
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    window.update(|_, cx| results.update(cx, |results, cx| results.load_visible_results(cx)));
    window
        .condition(&results, |results, _| {
            results
                .details
                .get(&task)
                .and_then(|detail| detail.outcome.as_ref())
                .is_some_and(|outcome| {
                    outcome.content == OutcomeContentState::Loaded && !outcome.loading
                })
        })
        .await;
    let full_result = window.update(|_, cx| {
        results
            .read(cx)
            .details
            .get(&task)
            .and_then(|detail| detail.outcome.as_ref())
            .expect("loaded outcome")
            .text
            .clone()
    });
    let link_label = "Review the reserved synthetic checklist and confirm this destination before any browser launch";
    let safe_link = format!("[{link_label}](https://example.invalid/review)");
    window.update(|window, cx| {
        results.update(cx, |results, cx| {
            results
                .details
                .get_mut(&task)
                .unwrap()
                .outcome
                .as_mut()
                .unwrap()
                .text = safe_link.clone();
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let link = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some(safe_link.as_str()))
            .expect("loaded Markdown link is visible")
            .bounds()
    });
    window.simulate_click(link.center(), gpui::Modifiers::default());
    assert!(!window.has_pending_prompt());
    assert_eq!(
        window.opened_url().as_deref(),
        Some("https://example.invalid/review")
    );
    assert!(window.update(|_, cx| {
        results
            .read(cx)
            .details
            .get(&task)
            .and_then(|detail| detail.outcome.as_ref())
            .is_some_and(|outcome| {
                outcome.content == OutcomeContentState::Loaded && outcome.text == safe_link
            })
    }));

    // A path in inline code links like it does in chat; a missing file is reported.
    let file_text = "`campaigns/02-phase1-quiet-start.md`";
    window.update(|window, cx| {
        results.update(cx, |results, cx| {
            results
                .details
                .get_mut(&task)
                .unwrap()
                .outcome
                .as_mut()
                .unwrap()
                .text = file_text.into();
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let file_link = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some(file_text))
            .expect("loaded file reference is visible")
            .bounds()
    });
    window.simulate_click(
        gpui::point(file_link.left() + px(40.), file_link.center().y),
        gpui::Modifiers::default(),
    );
    let mut reported = false;
    for _ in 0..200 {
        window.run_until_parked();
        reported = window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Couldn’t open this file."))
        });
        if reported {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(reported, "a missing file is reported");

    let unsafe_link = format!("[{link_label}](https://example.invalid/review%0Ahidden)");
    window.update(|window, cx| {
        results.update(cx, |results, cx| {
            results
                .details
                .get_mut(&task)
                .unwrap()
                .outcome
                .as_mut()
                .unwrap()
                .text = unsafe_link.clone();
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let unsafe_bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some(unsafe_link.as_str()))
            .expect("encoded-control link remains visible")
            .bounds()
    });
    window.simulate_click(unsafe_bounds.center(), gpui::Modifiers::default());
    assert!(!window.has_pending_prompt());
    assert_eq!(
        window.opened_url().as_deref(),
        Some("https://example.invalid/review")
    );
    window.update(|window, cx| {
        results.update(cx, |results, cx| {
            results
                .details
                .get_mut(&task)
                .unwrap()
                .outcome
                .as_mut()
                .unwrap()
                .text = full_result.clone();
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let button = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Conversation evidence"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(button.center(), gpui::Modifiers::default());
    window
        .condition(&results, |results, _| {
            results
                .evidence_artifact
                .as_ref()
                .is_some_and(|state| state.text.is_some())
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let labels = gpui_kit::base::test_support::snapshots(window);
        assert!(labels.iter().any(|item| item.label().is_some_and(|label| {
            label.starts_with("**Done** with [review](https://example.invalid/review)")
        })));
        assert!(
            labels
                .iter()
                .any(|item| item.label() == Some("Conversation evidence"))
        );
        let evidence = labels
            .iter()
            .find(|item| {
                item.label().is_some_and(|label| {
                    label.starts_with("Reviewer: Start ") && !label.contains(" end")
                })
            })
            .expect("bounded evidence preview");
        let accept = labels
            .iter()
            .find(|item| item.label() == Some("Accept completed result: Review"))
            .expect("guarded Accept remains available");
        assert!(evidence.bounds().size.height > px(crate::theme::BODY_LINE_HEIGHT));
        assert!(evidence.bounds().top() > accept.bounds().bottom());
        let clear = labels
            .iter()
            .find(|item| item.label() == Some("Clear Review"))
            .expect("Clear result");
        assert!((evidence.bounds().right() - clear.bounds().right()).abs() <= px(1.));
        assert!(labels.iter().all(|item| {
            item.label()
                .is_none_or(|label| !label.contains(artifact.path.as_str()))
        }));
    });
    let more = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Show more text"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(more.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let expanded = format!("Reviewer: {text}");
        assert_eq!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .filter(|item| item.label() == Some(expanded.as_str()))
                .count(),
            1,
            "Show more renders exactly one full evidence label"
        );
    });
    let archive = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("archive.zip"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(archive.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("This file type can’t be previewed."))
        );
    });
    let path = root.path().join("artifacts").join(artifact.path.as_str());
    let original = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"damaged").unwrap();
    let conversation = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Conversation evidence"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(conversation.center(), gpui::Modifiers::default());
    window
        .condition(&results, |results, _| {
            results
                .evidence_artifact
                .as_ref()
                .is_some_and(|state| state.error.as_deref() == Some(&ContinuationError::Request))
        })
        .await;
    std::fs::write(&path, &original).unwrap();
    let height = window.update(|window, _| window.bounds().size.height);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            snapshots.iter().any(|snapshot| {
                snapshot.label() == Some("Retry")
                    && snapshot.bounds().origin.y + snapshot.bounds().size.height <= height
            })
        },
    )
    .await;
    // The toast layer re-arms a 50ms timer after each tick, so step the clock past expiry.
    for _ in 0..200 {
        clock.advance_clock(std::time::Duration::from_millis(50));
        window.run_until_parked();
    }
    let retry = window.update(|window, cx| {
        assert!(
            results
                .read(cx)
                .evidence_artifact
                .as_ref()
                .is_some_and(|state| {
                    state.error.as_deref() == Some(&ContinuationError::Request) && !state.loading
                })
        );
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let mut retries = items.iter().filter(|item| item.label() == Some("Retry"));
        let retry = retries.next().expect("evidence Retry after expiry");
        assert_eq!(
            retry.path().last(),
            Some(&gpui::ElementId::from(
                "completed-result-evidence-content-retry"
            ))
        );
        assert!(retries.next().is_none());
        retry.bounds()
    });
    window.update(|window, cx| {
        use gpui::InputEvent as _;
        let position = retry.center();
        let modifiers = gpui::Modifiers::default();
        window.dispatch_event(
            gpui::MouseDownEvent {
                position,
                button: gpui::MouseButton::Left,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        let replacement = Rc::new(ContinuationError::Request);
        results.update(cx, |results, _| {
            results.evidence_artifact.as_mut().unwrap().error = Some(replacement.clone());
        });
        window.dispatch_event(
            gpui::MouseUpEvent {
                position,
                button: gpui::MouseButton::Left,
                modifiers,
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        let state = results.read(cx).evidence_artifact.as_ref().unwrap();
        assert!(!state.loading);
        assert!(
            state
                .error
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, &replacement))
        );
        window.draw(cx).clear(cx);
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window
        .condition(&results, |results, _| {
            results
                .evidence_artifact
                .as_ref()
                .is_some_and(|state| state.text.is_some() && state.error.is_none())
        })
        .await;

    // Leave a rendered Retry tied to the old revision while persistence advances.
    window.simulate_click(conversation.center(), gpui::Modifiers::default());
    window
        .condition(&results, |results, _| results.evidence_artifact.is_none())
        .await;
    std::fs::write(&path, b"damaged").unwrap();
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(conversation.center(), gpui::Modifiers::default());
    window
        .condition(&results, |results, _| {
            results.evidence_artifact.as_ref().is_some_and(|state| {
                state.error.as_deref() == Some(&ContinuationError::Request) && !state.loading
            })
        })
        .await;
    let clickable_retry = |item: &gpui_kit::base::test_support::ElementSnapshot| {
        item.label() == Some("Retry") && item.visible() && item.bounds().bottom() <= height
    };
    let retry = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |items| items.iter().any(clickable_retry),
    )
    .await
    .into_iter()
    .find(clickable_retry)
    .unwrap()
    .bounds();
    std::fs::write(&path, original).unwrap();
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    assert_eq!(
        database
            .execute(
                "UPDATE tasks SET outcome_revision=outcome_revision+1 WHERE id=?1",
                [task.to_string()],
            )
            .unwrap(),
        1
    );
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window
        .condition(&results, |results, _| {
            results.evidence_artifact.as_ref().is_some_and(|state| {
                state.error.as_deref() == Some(&ContinuationError::Changed) && state.text.is_none()
            })
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label()
                        .is_some_and(|label| label.starts_with("Reviewer: Start "))
                })
        );
    });
    let changed_retry = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |items| items.iter().any(clickable_retry),
    )
    .await
    .into_iter()
    .find(clickable_retry)
    .unwrap()
    .bounds();
    window.simulate_click(changed_retry.center(), gpui::Modifiers::default());
    window
        .condition(&results, |results, _| results.evidence_artifact.is_none())
        .await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
