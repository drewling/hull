use super::*;

#[test]
fn scoped_inbox_queries_use_only_the_authorized_project() {
    let first = ProjectId::new();
    let second = ProjectId::new();
    let unauthorized = ProjectId::new();
    let authorized = [first, second];

    assert_eq!(
        inbox_query_project_ids(&authorized, Some(second)),
        vec![second]
    );
    assert_eq!(
        inbox_query_project_ids(&authorized, Some(unauthorized)),
        Vec::<ProjectId>::new()
    );
    assert_eq!(
        inbox_query_project_ids(&authorized, None),
        authorized.to_vec()
    );
}

#[gpui::test]
fn project_inbox_reentry_resets_filter_and_global_entry_preserves_it(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::shell::runtime_data::RuntimeProjectData;
    use hull_core::CommandId;
    use hull_runtime::{DecisionInboxFilter, Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("project-inbox-entry.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor");
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Project inbox entry test".into(),
            root: Some(root.path().to_owned()),
        }))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Project inbox entry test",
    );
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new_scoped(
            data,
            DecisionInboxFilter::InProgressElsewhere,
            Some(project),
            window,
            cx,
        )
    });

    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let (mut stale_snapshot, answer) = crate::decisions::tests::fixture();
            stale_snapshot.request.scope =
                hull_core::Scope::new(project, None, None).expect("project scope");
            let stale_decision = stale_snapshot.request.id;
            view.state.status = crate::decisions::InboxStatus::Ready;
            assert!(view.state.begin_direct_detail(stale_decision));
            assert!(
                view.state
                    .finish_direct_detail(stale_decision, Some(stale_snapshot))
            );
            assert!(view.state.begin_answer(answer.clone()));
            view.notices
                .confirm_action("A's answer recorded", std::time::Instant::now());
            view.state.change_filter(DecisionInboxFilter::Answered);
            view.set_project_scope(Some(other_project), cx);
            assert_eq!(view.state.filter, DecisionInboxFilter::WaitingOnYou);
            assert_eq!(view.state.rows.as_slice(), &[]);
            assert_eq!(view.state.direct_detail_id(), None);
            assert!(view.state.selected().is_none());
            assert!(
                view.notices.toast.is_none(),
                "scope change clears A's toast"
            );
            assert_eq!(
                view.state
                    .pending_answer
                    .as_ref()
                    .map(|pending| pending.answer.command),
                Some(answer.answer.command),
                "scope change keeps the submitted A answer for reconciliation"
            );

            view.finish_successful_answer(
                answer.answer.command,
                ManualAnswerLearningStatus::NotApplicable,
                cx,
            );
            assert!(
                view.notices.toast.is_none(),
                "late A success must not toast in B"
            );
            assert!(view.state.pending_answer.is_none());
            assert!(!view.state.answer_in_flight);
            assert!(view.state.answer_status.is_none());
            assert!(view.state.answer_confirmation.is_none());

            view.state.change_filter(DecisionInboxFilter::Answered);
            view.set_project_scope(None, cx);
            assert_eq!(view.state.filter, DecisionInboxFilter::Answered);
        });
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window.debug_bounds("inbox-direct-detail-loading").is_none(),
        "an empty selection should not render a direct-detail loading state"
    );
}

#[path = "tests/approval.rs"]
mod approval;
#[path = "tests/keys.rs"]
mod keys;
#[path = "tests/refresh.rs"]
mod refresh;
