use crate::runtime_data::test_support;
use crate::seat_view::SeatViewTarget;
use crate::transcript::TranscriptView;
use hull_core::{CommandId, ContentBlock, Message, MessageId, Role, RunId, SeatId};
use hull_runtime::{
    DeliverSeatMessageInput, RouteId, SeatMessageExecution,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use std::{sync::Arc, time::Duration};

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises a real completed tool call through pointer and keyboard disclosure actions."
)]
async fn real_tool_card_discloses_and_hides_details_with_pointer_and_keyboard(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("tool-card", "list_projects", serde_json::json!({})),
        text_turn("Finished listing projects."),
    ]));
    let runtime = test_support::scripted_host_runtime(root.path(), provider);
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    executor
        .block_on(runtime.send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: SeatId::HULL_LEAD,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "List projects".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: None,
                route: RouteId::from("host-wake-test"),
                max_output_tokens: None,
            },
        }))
        .unwrap();
    let data = test_support::host_without_projects(runtime, executor.handle().clone());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = cx.add_window_view(move |window, cx| {
        TranscriptView::new(data, target, "Hull".into(), None, window, cx)
    });
    let items = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Show details for Listed projects"))
            })
        },
    )
    .await;
    let card = items
        .iter()
        .find(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("Show details for Listed projects"))
        })
        .unwrap();
    assert_eq!(card.role(), Some(gpui::Role::Button));
    window.simulate_click(card.bounds().center(), gpui::Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Hide details for Listed projects"))
            })
        },
    )
    .await;
    window.simulate_click(card.bounds().center(), gpui::Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Show details for Listed projects"))
            })
        },
    )
    .await;
    let mut focused = false;
    for _ in 0..20 {
        focused = window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label()
                        .is_some_and(|label| label.starts_with("Show details for Listed projects"))
                        && item.focused() == Some(true)
                })
        });
        if focused {
            break;
        }
    }
    assert!(focused, "tool disclosure must be reachable by keyboard");
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Hide details for Listed projects"))
            })
        },
    )
    .await;
    let keystroke = gpui::Keystroke::parse("space").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Show details for Listed projects"))
            })
        },
    )
    .await;
    drop(view);
}
