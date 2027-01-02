use super::*;

#[gpui::test]
fn switching_questions_keeps_their_drafts_and_cancels_recording(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::RuntimeProjectData;
    use hull_core::ProjectId;
    use hull_runtime::{DecisionInboxFilter, Runtime};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().expect("draft directory");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("draft executor");
    let runtime = executor
        .block_on(Runtime::open_local(root.path()))
        .expect("draft runtime");
    let project = ProjectId::new();
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Draft review");
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx)
    });
    let (first_id, second_id, microphone) = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (dictation, microphone) =
                crate::dictation::tests::recording_fixture(view.editor.clone(), window, cx);
            view.dictation = dictation;
            let (mut first, _) = crate::decisions::test_support::fixture();
            let (mut second, _) = crate::decisions::test_support::fixture();
            first.request.scope =
                hull_core::DecisionScope::Project(hull_core::Scope::of_project(project));
            second.request.scope = first.request.scope;
            let (first_id, second_id) = (first.request.id, second.request.id);
            view.state.rows = vec![first, second];
            view.state.authorized_projects = vec![project];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.select(second_id, true, window, cx);
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
            (first_id, second_id, microphone)
        })
    });
    window.simulate_input("Second answer");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.select(first_id, true, window, cx);
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
    });
    window.simulate_input("First answer");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.dictation
                .update(cx, |dictation, cx| dictation.begin(cx));
            assert!(*microphone.capturing.borrow());
            view.row_focus_handle.focus(window, cx);
        });
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.select(second_id, true, window, cx);
            assert!(!*microphone.capturing.borrow());
            view.dictation
                .update(cx, |dictation, cx| dictation.stop(cx));
            assert_eq!(view.state.selected, Some(second_id));
            assert_eq!(view.editor_decision, Some(second_id));
            assert_eq!(view.editor.read(cx).value(), "Second answer");
            assert_eq!(view.state.draft, "Second answer");
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.row_focus_handle.focus(window, cx));
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("h");
    assert_eq!(
        window.update(|_, cx| view.read(cx).state.selected),
        Some(second_id)
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.read(cx).focus_handle(cx).focus(window, cx)
        });
    });
    window.simulate_keystrokes("secondary-a");
    window.simulate_input("Second answer edited");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.select(first_id, true, window, cx);
            assert_eq!(view.editor.read(cx).value(), "First answer");
            view.select(second_id, true, window, cx);
            assert_eq!(view.state.draft, "Second answer edited");
        });
    });
    // A hidden Inbox reads nothing until it shows again.
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            view.set_detail_active(false, cx);
            drop(view.refresh_external_projects(None, cx));
            assert!(view.load_task.is_none());
            view.set_detail_active(true, cx);
            assert!(view.load_task.is_some());
        });
    });
}

#[test]
fn set_aside_question_stays_counted_and_can_be_restored_with_its_draft() {
    use crate::runtime_data::test_support;
    use hull_runtime::DecisionReadContext;

    let (_root, runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let id = test_support::ask_routed_question(&data).answer.decision;
    let project = data.project();
    let workspace = DecisionReadContext::for_local_user_including_host(vec![project]);
    let scoped = DecisionReadContext::for_local_inbox(vec![project], false).unwrap();
    let mut state = InboxState::default();
    let reload = |state: &mut InboxState, context: &DecisionReadContext| {
        let request = state.begin_load(InboxTab::NeedsYou);
        let page = executor
            .block_on(runtime.decision_inbox_feed_page(
                context,
                state.filter.runtime_filter(),
                None,
            ))
            .unwrap();
        assert!(state.finish_load(request, Ok(page), false, false));
        assert_eq!(state.rows.len(), 1);
        assert_eq!(state.rows[0].request.id, id);
    };
    reload(&mut state, &workspace);
    state.draft = "Keep the draft".into();
    let question = state.selected().unwrap().request.clone();
    executor
        .block_on(data.host_data().set_inbox_dismissal(question.clone(), true))
        .unwrap();
    for context in [&workspace, &scoped] {
        reload(&mut state, context);
        assert_eq!(
            executor
                .block_on(runtime.decision_inbox_count(context))
                .unwrap(),
            1
        );
        assert!(state.selected.is_none());
        assert!(state.visible_rows().next().is_none());
        assert!(InboxState::is_aside(&state.rows[0]));
    }
    let direct = executor
        .block_on(runtime.get_decision(&workspace, project, id))
        .unwrap()
        .unwrap();
    let mut detail = InboxState::default();
    assert!(detail.begin_direct_detail(id));
    assert!(detail.finish_direct_detail(id, Some(direct.snapshot)));
    let request = detail.begin_load(InboxTab::NeedsYou);
    let page = hull_runtime::DecisionInboxPage {
        decisions: vec![crate::decisions::test_support::fixture().0],
        next_after_id: None,
    };
    assert!(detail.finish_load(request, Ok(page), false, false));
    assert!(detail.selected().is_some_and(InboxState::is_aside));
    state.show_aside = true;
    assert_eq!(state.visible_rows().count(), 1);
    assert!(state.select(Some(id)));
    assert_eq!(state.draft, "Keep the draft");
    executor
        .block_on(data.host_data().set_inbox_dismissal(question, false))
        .unwrap();
    state.show_aside = false;
    reload(&mut state, &workspace);
    assert_eq!(state.visible_rows().next().unwrap().request.id, id);
}
