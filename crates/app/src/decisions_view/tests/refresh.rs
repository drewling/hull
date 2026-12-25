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
            first.request.scope = hull_core::DecisionScope::Project(
                hull_core::Scope::new(project, None, None).expect("question scope"),
            );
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
    window.simulate_keystrokes("cmd-a");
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
