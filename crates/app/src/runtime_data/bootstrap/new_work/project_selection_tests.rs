use super::tests::{close_test_data, close_test_harness};
use super::*;

#[gpui::test]
fn prompt_command_open_keeps_project_and_caret_after_prefill(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(KeymapState::default()));
    let (_root, _executor, data) = close_test_data();
    let startup = data.project();
    let selected = ProjectId::new();
    let (harness, window) = close_test_harness(test_cx, &data);

    window.update(|window, cx| {
        let composer = harness.read(cx).composer.clone();
        composer.update(cx, |composer, cx| {
            composer.status.projects = vec![ProjectListItem {
                id: startup,
                name: data.project_name().to_owned(),
                root: "/project".into(),
                created_at: hull_core::Timestamp::now(),
                order: 0,
                archived_at: None,
            }];
            composer.status.projects_loaded = true;
            composer.drafts.insert(startup, WorkDraft {
                project: Some(startup),
                ask: "Keep my original draft".to_owned(),
                ..WorkDraft::default()
            });
            composer.open_for_prompt_command(
                selected,
                "Added project",
                "review-diff",
                "check 🧪",
                window,
                cx,
            );
            assert_eq!(composer.status.selected_project, Some(selected));
            assert_eq!(composer.status.seat_selection.unwrap().project(), selected);
            let draft = composer.drafts.get(&selected).expect("selected draft exists");
            assert_eq!(draft.project, Some(selected));
            assert_eq!(draft.ask, "/review-diff check 🧪");
            assert_eq!(
                composer.editor.read(cx).cursor_position(),
                Position {
                    line: 0,
                    character: u32::try_from("/review-diff check 🧪".chars().count())
                        .unwrap_or(u32::MAX),
                }
            );
            assert_eq!(composer.drafts[&startup].ask, "Keep my original draft");
            eprintln!("selected project {selected}; startup {startup}; draft and roster IDs match selected");
            assert_eq!(composer.data.project(), selected);
            assert_eq!(composer.data.project_name(), "Added project");
            assert_eq!(composer.presentation().project_name, "Added project");
            composer.open_for_project(startup, data.project_name(), window, cx);
            assert_eq!(composer.status.selected_project, Some(startup));
            assert_eq!(composer.data.project(), startup);
            assert_eq!(composer.editor.read(cx).value().as_str(), "Keep my original draft");
            assert_eq!(composer.drafts[&selected].ask, "/review-diff check 🧪");
        });
    });
}
