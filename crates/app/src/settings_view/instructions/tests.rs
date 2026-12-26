use super::*;
use crate::test_wait::RealCondition as _;
use gpui::VisualTestContext;
use hull_core::SeatId;

async fn saved(window: &mut VisualTestContext, view: &Entity<InstructionsView>) {
    window
        .real_condition(view, "the prompt to save", |view, _| !view.busy)
        .await;
}

fn text(window: &mut VisualTestContext, view: &Entity<InstructionsView>) -> String {
    view.read_with(window, |view, cx| view.editor.read(cx).value().to_string())
}

#[gpui::test]
async fn a_prompt_row_is_opened_edited_reset_and_seen_by_a_seat(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    let seat = SeatId::new();
    executor
        .block_on(runtime.create_seat(data.project(), seat, "Reviewer".into(), "worker".into()))
        .unwrap();
    let host = data.host_data();
    let projects = vec![(data.project(), "Atlas".to_owned())];
    let (view, window) = cx.add_window_view(move |window, cx| {
        let mut view = InstructionsView::new(window, cx);
        view.set_projects(projects);
        view.set_data(Some(host), cx);
        view
    });
    window
        .real_condition(&view, "the prompts", |view, _| !view.prompts.is_empty())
        .await;
    let shipped = PromptId::Seat.shipped();

    let open = |window: &mut VisualTestContext, row: &'static str| {
        window.run_until_parked();
        let row = window.debug_bounds(row).expect("the row is drawn");
        window.simulate_click(row.center(), gpui::Modifiers::default());
    };
    open(window, "prompt-Seat");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("Unsaved seat draft.", window, cx)
            });
        });
    });
    open(window, "prompt-Instructions");
    open(window, "prompt-Seat");
    assert_eq!(text(window, &view), "Unsaved seat draft.");

    view.update(window, |view, cx| {
        view.save("Answer in one line.".into(), cx)
    });
    saved(window, &view).await;
    view.read_with(window, |view, _| {
        assert!(view.prompt(PromptId::Seat).unwrap().edited.is_some());
    });

    view.update(window, |view, cx| {
        view.seats.shown = true;
        view.choose_seat(seat, cx);
    });
    window
        .real_condition(&view, "what the seat receives", |view, _| {
            view.seats.snapshot.is_some()
        })
        .await;
    view.read_with(window, |view, _| {
        assert_eq!(view.seats.choices[0].label, "Hull chat");
        assert!(
            view.seats
                .choices
                .iter()
                .any(|choice| choice.label == "Reviewer  ·  Atlas")
        );
        let layers = &view.seats.snapshot.as_ref().unwrap().layers;
        assert!(layers.iter().any(|layer| {
            layer.prompt == Some(PromptId::Seat) && layer.content.contains("Answer in one line.")
        }));
    });

    window.update(|window, cx| {
        view.update(cx, |view, cx| view.reset_or_undo(window, cx));
    });
    saved(window, &view).await;
    window.run_until_parked();
    assert_eq!(text(window, &view), shipped);
    view.read_with(window, |view, cx| {
        assert!(view.prompt(PromptId::Seat).unwrap().edited.is_none());
        assert!(view.can_undo(cx));
    });
}
