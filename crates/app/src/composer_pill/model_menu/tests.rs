use super::super::*;
use super::super::{Composer, ComposerConfig, ComposerEvent};
use gpui::{Context, Entity, EntityId, Render, TestAppContext, VisualTestContext, div};

fn explicit_target() -> ModelChoiceTarget {
    ModelChoiceTarget::Configured(
        hull_core::SeatModelRoute::new("anthropic:haiku").expect("valid route target"),
    )
}

fn saved_target() -> ModelChoiceTarget {
    ModelChoiceTarget::Configured(
        hull_core::SeatModelRoute::new("openai:gpt-4.1").expect("valid route target"),
    )
}

struct ModelMenuHarness {
    props: ComposerStatus,
    composer: Entity<Composer>,
    _subscription: gpui::Subscription,
    selected: Option<ModelChoiceTarget>,
    provider_settings_opened: bool,
    retry_requested: bool,
    effort_changes: usize,
    sends: usize,
}

impl Render for ModelMenuHarness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.props.clone();
        self.composer
            .update(cx, |composer, cx| composer.set_status(status, cx));
        div()
            .on_action(cx.listener(|this, _: &crate::keymap::OpenSettings, _, cx| {
                this.provider_settings_opened = true;
                cx.notify();
            }))
            .child(self.composer.clone())
    }
}

fn fixture(window: &mut Window, cx: &mut Context<ModelMenuHarness>) -> ModelMenuHarness {
    let composer = cx.new(|cx| {
        let editor = cx.new(|cx| TextareaState::new(window, cx));
        Composer::new(
            ComposerConfig {
                id_prefix: "model-menu-test",
                send_label: "Send",
                empty_send_label: "Write work",
                max_width: 720.,
                show_routine: false,
                show_schedule: false,
                show_model_chip: true,
                provider_sign_in: true,
            },
            editor,
            None,
            cx,
        )
    });
    let subscription = cx.subscribe(&composer, |this, _, event, cx| {
        match event {
            ComposerEvent::ModelMenuOpen(open) => {
                this.props.model_menu_open = *open;
                if !open {
                    *this.props.model_menu.borrow_mut() = None;
                }
            }
            ComposerEvent::ModelChanged(target) => {
                this.selected = Some(target.clone());
                this.props.model_menu_open = false;
            }
            ComposerEvent::Retry => this.retry_requested = true,
            ComposerEvent::EffortChanged(_, _) => this.effort_changes += 1,
            ComposerEvent::Send => this.sends += 1,
            _ => {}
        }
        cx.notify();
    });
    ModelMenuHarness {
        selected: None,
        provider_settings_opened: false,
        retry_requested: false,
        effort_changes: 0,
        sends: 0,
        composer,
        _subscription: subscription,
        props: ComposerStatus {
            input_label: "Work".to_owned(),
            model: "OpenAI · GPT-4.1".to_owned(),
            model_chip_state: ModelChipState::Ready,
            model_choices: vec![
                ModelPickerChoice {
                    heading: None,
                    label: "Unavailable route".to_owned(),
                    target: None,
                    selected: false,
                    ..Default::default()
                },
                ModelPickerChoice {
                    heading: None,
                    label: "GPT-4.1".to_owned(),
                    target: Some(saved_target()),
                    selected: true,
                    ..Default::default()
                },
                ModelPickerChoice {
                    heading: None,
                    label: "Claude Haiku".to_owned(),
                    target: Some(explicit_target()),
                    selected: false,
                    ..Default::default()
                },
                ModelPickerChoice {
                    label: "Manage providers…".to_owned(),
                    target: Some(ModelChoiceTarget::OpenSettings),
                    ..Default::default()
                },
            ],
            ..ComposerStatus::default()
        },
    }
}

#[gpui::test]
fn failed_send_recovery_is_an_actionable_toast_outside_the_composer(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let slot = Rc::new(std::cell::RefCell::new(None));
    let (_root, window) = cx.add_window_view({
        let slot = slot.clone();
        move |window, cx| {
            let harness = cx.new(|cx| fixture(window, cx));
            *slot.borrow_mut() = Some(harness.clone());
            gpui_kit::base::Root::new(harness, window, cx)
        }
    });
    let view = slot.borrow().clone().expect("harness");
    window.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.props.error = Some("Could not send the failed message".to_owned());
            this.props.error_action = Some("Edit");
            cx.notify();
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    let action = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Could not send the failed message")),
            "the failure reaches the user"
        );
        snapshots
            .iter()
            .find(|item| item.label() == Some("Edit"))
            .expect("the toast offers Edit")
            .bounds()
    });
    assert!(
        window.debug_bounds("composer-retry").is_none(),
        "the composer no longer draws the message or its action"
    );
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(12));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Edit")),
            "a failure with an action stays until it is used"
        );
    });
    window.simulate_click(action.center(), gpui::Modifiers::default());
    window.update(|_, cx| assert!(view.read(cx).retry_requested));
}

#[gpui::test]
fn an_attachment_does_not_make_the_composer_taller(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    let height = |window: &mut VisualTestContext| {
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.debug_bounds("composer-surface").unwrap().size.height
    };
    let empty = height(window);
    window.update(|_, cx| {
        view.update(cx, |this, cx| {
            let attachment = std::sync::Arc::new(crate::runtime_data::PendingAttachment {
                display_name: "notes.txt".to_owned(),
                contents: crate::runtime_data::AttachmentContent::File(b"notes".to_vec()),
            });
            this.props.attachment_name = Some(attachment.display_name.clone());
            this.props.attachment_identity = Some(attachment);
            cx.notify();
        });
    });
    assert_eq!(height(window), empty);
}

fn assert_navigation_skips_disabled_routes(
    view: &Entity<ModelMenuHarness>,
    window: &mut VisualTestContext,
) {
    for (key, expected) in [("down", 2), ("up", 1), ("down", 2)] {
        window.simulate_keystrokes(key);
        window.update(|_, cx| {
            let menu = view
                .read(cx)
                .props
                .model_menu
                .borrow()
                .clone()
                .expect("open menu");
            assert_eq!(
                menu.read(cx).selected,
                expected,
                "skip disabled rows on {key}"
            );
            assert_eq!(view.read(cx).selected, None);
        });
    }
}

fn refresh_menu_after_discovery_failure(
    view: &Entity<ModelMenuHarness>,
    menu_id: EntityId,
    window: &mut VisualTestContext,
    expected_selected: usize,
    disable_explicit_route: bool,
    reorder_routes: bool,
) {
    window.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    window.run_until_parked();
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx)
                .props
                .model_menu
                .borrow()
                .as_ref()
                .expect("same open menu")
                .entity_id(),
            menu_id,
        );
    });
    window.update(|_, cx| {
        let mut choices = view.read(cx).props.model_choices.clone();
        if disable_explicit_route {
            choices
                .iter_mut()
                .find(|choice| choice.label == "Claude Haiku")
                .expect("explicit route choice")
                .disabled = true;
        }
        if reorder_routes {
            choices.swap(1, 2);
        }
        let menu = view
            .read(cx)
            .props
            .model_menu
            .borrow()
            .clone()
            .expect("open menu survives refresh");
        menu.update(cx, |menu, cx| {
            menu.update_contents(choices, cx);
        });
        assert!(view.read(cx).props.model_menu_open);
        assert_eq!(menu.entity_id(), menu_id);
        assert!(
            menu.read(cx).choices.iter().any(|choice| {
                choice.label == "GPT-4.1" && choice.target == Some(saved_target())
            })
        );
        assert_eq!(menu.read(cx).selected, expected_selected);
    });
}

fn activate_enabled_route_and_restore_focus(
    view: &Entity<ModelMenuHarness>,
    window: &mut VisualTestContext,
) {
    window.run_until_parked();
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        assert_eq!(view.read(cx).selected, Some(explicit_target()));
        assert!(!view.read(cx).props.model_menu_open);
        assert!(
            view.read(cx)
                .composer
                .read(cx)
                .focus
                .model
                .is_focused(window)
        );
    });
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.update(|window, cx| {
        assert_eq!(view.read(cx).selected, Some(explicit_target()));
        assert!(!view.read(cx).props.model_menu_open);
        assert!(
            view.read(cx)
                .composer
                .read(cx)
                .focus
                .model
                .is_focused(window)
        );
    });
}

fn open_model_menu(view: &Entity<ModelMenuHarness>, window: &mut VisualTestContext) -> EntityId {
    let chip = window
        .debug_bounds("model-menu-trigger-button")
        .expect("model chip is rendered");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        assert!(view.read(cx).props.model_menu_open);
        let menu = view
            .read(cx)
            .props
            .model_menu
            .borrow()
            .clone()
            .expect("open menu");
        assert!(menu.focus_handle(cx).is_focused(window));
        assert_eq!(
            menu.read(cx).selected,
            1,
            "saved model is initially highlighted"
        );
        menu.entity_id()
    })
}

#[gpui::test]
fn no_provider_menu_keeps_one_keyboard_connect_action(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.props.model_choices = vec![ModelPickerChoice {
                label: "Connect a provider to choose a model".to_owned(),
                target: Some(ModelChoiceTarget::OpenSettings),
                ..Default::default()
            }];
            cx.notify();
        });
    });
    window.update(|window, cx| {
        let focus = view.read(cx).composer.read(cx).focus.model.clone();
        focus.focus(window, cx);
    });
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        let menu = view
            .read(cx)
            .props
            .model_menu
            .borrow()
            .clone()
            .expect("open menu");
        assert!(menu.focus_handle(cx).is_focused(window));
        assert!(!menu.read(cx).has_models());
        assert_eq!(menu.read(cx).selected, 0);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots.iter().any(|snapshot| {
                snapshot.label() == Some("Connect a provider to choose a model")
            })
        );
        assert!(!snapshots.iter().any(|snapshot| {
            snapshot.role() == Some(gpui::Role::MenuItem)
                && snapshot.label() == Some("Manage providers…")
        }));
        assert!(snapshots.iter().all(|snapshot| {
            snapshot.label().is_none_or(|label| {
                !label.starts_with("Search models.") && !label.starts_with("Keys:")
            })
        }));
    });
    window.simulate_keystrokes("down");
    window.update(|_, cx| {
        let menu = view
            .read(cx)
            .props
            .model_menu
            .borrow()
            .clone()
            .expect("open menu");
        assert_eq!(
            menu.read(cx).selected,
            0,
            "keyboard navigation stays on the Connect action"
        );
    });
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(view.read(cx).provider_settings_opened);
        assert!(view.read(cx).selected.is_none());
    });
}
#[gpui::test]
fn retained_model_row_activates_its_displayed_target_after_reorder(cx: &mut TestAppContext) {
    use gpui::InputEvent as _;
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|window, cx| window.draw(cx).clear(cx));
    open_model_menu(&view, window);
    let row = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("GPT-4.1"))
            .expect("saved model row")
            .bounds()
    });
    window.update(|window, cx| {
        window.dispatch_event(
            gpui::MouseDownEvent {
                position: row.center(),
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        menu.update(cx, |menu, cx| {
            let mut choices = menu.choices.clone();
            choices.swap(1, 2);
            menu.update_contents(choices, cx);
        });
        window.dispatch_event(
            gpui::MouseUpEvent {
                position: row.center(),
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
    });
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).selected,
            Some(saved_target()),
            "click must activate the model the user saw"
        )
    });
}

#[gpui::test]
fn retained_model_row_rejects_disabled_or_filtered_target(cx: &mut TestAppContext) {
    use gpui::InputEvent as _;
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|window, cx| window.draw(cx).clear(cx));
    open_model_menu(&view, window);
    let row = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("GPT-4.1"))
            .expect("saved model row")
            .bounds()
    });
    window.update(|window, cx| {
        window.dispatch_event(
            gpui::MouseDownEvent {
                position: row.center(),
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        menu.update(cx, |menu, cx| {
            let mut choices = menu.choices.clone();
            choices[1].disabled = true;
            menu.update_contents(choices, cx);
        });
        window.dispatch_event(
            gpui::MouseUpEvent {
                position: row.center(),
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
    });
    window.update(|_, cx| {
        assert!(
            view.read(cx).selected.is_none(),
            "disabled target must not dispatch"
        );
        assert!(view.read(cx).props.model_menu_open);
    });
    window.update(|window, cx| {
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        menu.update(cx, |menu, cx| {
            let mut choices = menu.choices.clone();
            choices[1].disabled = false;
            menu.update_contents(choices, cx);
        });
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        window.dispatch_event(
            gpui::MouseDownEvent {
                position: row.center(),
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        let search = menu.read(cx).search.clone();
        search.update(cx, |search, cx| search.set_value("Claude", window, cx));
        window.dispatch_event(
            gpui::MouseUpEvent {
                position: row.center(),
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
    });
    window.update(|_, cx| {
        assert!(
            view.read(cx).selected.is_none(),
            "filtered target must not dispatch"
        );
        assert!(view.read(cx).props.model_menu_open);
    });
}

#[gpui::test]
fn model_menu_preserves_keyboard_target_across_refresh_and_falls_back_when_disabled(
    cx: &mut TestAppContext,
) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let menu_id = open_model_menu(&view, window);
    assert_navigation_skips_disabled_routes(&view, window);
    refresh_menu_after_discovery_failure(&view, menu_id, window, 1, false, true);
    activate_enabled_route_and_restore_focus(&view, window);

    let settings_menu_id = open_model_menu(&view, window);
    window.simulate_keystrokes("up");
    window.update(|_, cx| {
        let menu = view
            .read(cx)
            .props
            .model_menu
            .borrow()
            .clone()
            .expect("open menu");
        assert_eq!(menu.read(cx).selected, 3, "Settings is the final menu row");
    });
    refresh_menu_after_discovery_failure(&view, settings_menu_id, window, 3, false, false);
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|_, cx| assert!(!view.read(cx).props.model_menu_open));

    let unavailable_menu_id = open_model_menu(&view, window);
    window.simulate_keystrokes("down");
    window.update(|_, cx| {
        let menu = view
            .read(cx)
            .props
            .model_menu
            .borrow()
            .clone()
            .expect("open menu");
        assert_eq!(menu.read(cx).selected, 2);
    });
    refresh_menu_after_discovery_failure(&view, unavailable_menu_id, window, 1, true, false);
    window.simulate_keystrokes("escape");
    window.run_until_parked();
}

#[gpui::test]
fn long_catalog_renders_only_visible_rows_and_keeps_keyboard_selection_in_view(
    cx: &mut TestAppContext,
) {
    cx.update(crate::theme::init_test_app);
    let mut choices: Vec<_> = (0..400)
        .map(|i| ModelPickerChoice {
            heading: (i % 100 == 0).then(|| format!("Provider {}", i / 100)),
            label: format!("Model {i}"),
            route_label: Some(format!("Provider {} 1", i / 100)),
            target: Some(ModelChoiceTarget::Configured(
                hull_core::SeatModelRoute::new(format!("p{}:m{i}", i / 100)).expect("route"),
            )),
            selected: i == 250,
            ..Default::default()
        })
        .collect();
    choices.push(ModelPickerChoice {
        label: "Manage providers…".to_owned(),
        target: Some(ModelChoiceTarget::OpenSettings),
        ..Default::default()
    });
    let (menu, window) =
        cx.add_window_view(|window, cx| super::ModelMenu::new(choices, None, None, window, cx));
    let labels = |window: &mut VisualTestContext| {
        window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .filter_map(|item| item.label().map(str::to_owned))
                .collect::<Vec<_>>()
        })
    };
    for _ in 0..3 {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
        });
    }
    let shown = labels(window);
    assert!(
        shown.iter().any(|label| label == "Model 250"),
        "saved model is revealed"
    );
    assert!(
        !shown.iter().any(|label| label == "Model 0"),
        "rows far away are not built"
    );
    assert!(
        shown.len() < 60,
        "built {} rows for 400 models",
        shown.len()
    );
    window.simulate_keystrokes("down down");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let selected = window.update(|_, cx| menu.read(cx).selected);
    assert_eq!(selected, 252);
    assert!(labels(window).iter().any(|label| label == "Model 252"));
}

#[gpui::test]
fn model_rows_span_the_menu_whatever_the_label_length(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let choices = ["Haiku", "Claude Sonnet with a much longer model name"]
        .into_iter()
        .enumerate()
        .map(|(i, label)| ModelPickerChoice {
            label: label.to_owned(),
            target: Some(ModelChoiceTarget::Configured(
                hull_core::SeatModelRoute::new(format!("p:m{i}")).expect("route"),
            )),
            ..Default::default()
        })
        .collect();
    let (_menu, window) =
        cx.add_window_view(|window, cx| super::ModelMenu::new(choices, None, None, window, cx));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    });
    let short = window
        .debug_bounds("model-choice-row-0")
        .expect("short row");
    let long = window.debug_bounds("model-choice-row-1").expect("long row");
    assert_eq!(short.size.width, long.size.width);
    assert_eq!(short.origin.x, long.origin.x);
}

#[gpui::test]
fn highlighted_row_is_the_row_under_the_pointer_and_the_row_clicked(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let chosen = Rc::new(std::cell::RefCell::new(None));
    let choices = (0..30)
        .map(|i| ModelPickerChoice {
            label: format!("Model {i}"),
            target: Some(ModelChoiceTarget::Configured(
                hull_core::SeatModelRoute::new(format!("p:m{i}")).expect("route"),
            )),
            selected: i == 2,
            ..Default::default()
        })
        .collect();
    let handler: ModelChoiceListener = {
        let chosen = chosen.clone();
        Rc::new(move |target, _, _| *chosen.borrow_mut() = Some(target.clone()))
    };
    let (menu, window) = cx.add_window_view(|window, cx| {
        super::ModelMenu::new(choices, Some(handler), None, window, cx)
    });
    let settle = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    };
    settle(window);
    let center = |window: &mut VisualTestContext, index: usize| {
        // The selector lookup wants a 'static name; leaking a few short test strings is harmless.
        let selector: &'static str =
            Box::leak(format!("model-choice-row-{index}").into_boxed_str());
        window.debug_bounds(selector).expect("row").center()
    };
    // Sweep down, then reverse and stop on a row the pointer has already passed.
    for index in [3, 4, 5, 6, 5, 4] {
        let point = center(window, index);
        window.simulate_mouse_move(point, None, gpui::Modifiers::default());
        settle(window);
    }
    assert_eq!(window.update(|_, cx| menu.read(cx).selected), 4);
    let point = center(window, 4);
    window.simulate_click(point, gpui::Modifiers::default());
    window.run_until_parked();
    assert_eq!(
        *chosen.borrow(),
        Some(ModelChoiceTarget::Configured(
            hull_core::SeatModelRoute::new("p:m4").expect("route")
        ))
    );
}
