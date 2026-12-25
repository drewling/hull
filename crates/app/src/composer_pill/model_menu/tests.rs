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
    provider_model_settings: Option<(String, String)>,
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
            .on_action(
                cx.listener(|this, _: &crate::seat_view::OpenProviderSettings, _, cx| {
                    this.provider_settings_opened = true;
                    cx.notify();
                }),
            )
            .on_action(cx.listener(
                |this, action: &crate::seat_view::OpenProviderModelSettings, _, cx| {
                    this.provider_model_settings =
                        Some((action.route.clone(), action.model.clone()));
                    cx.notify();
                },
            ))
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
        provider_model_settings: None,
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
fn duplicate_model_names_use_distinct_compact_suffixes(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.props.model_choices = [
                ("claude-sonnet-4-5", "Anthropic 1"),
                ("claude-sonnet-4-5-20250929", "Anthropic 1"),
                ("claude-sonnet-4-5", "Anthropic 2"),
                ("claude-sonnet-4-5-20250929", "Anthropic 2"),
            ]
            .into_iter()
            .map(|(model_id, account)| ModelPickerChoice {
                label: crate::model_display::name(model_id),
                route_label: Some(account.to_owned()),
                model_id: Some(model_id.to_owned()),
                target: Some(explicit_target()),
                ..Default::default()
            })
            .collect();
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let menu_id = open_model_menu(&view, window);
    window.update(|_, cx| {
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        assert_eq!(menu.entity_id(), menu_id);
        assert_eq!(menu.read(cx).route_suffix(0).as_deref(), Some(" · 1"));
        assert_eq!(menu.read(cx).route_suffix(1).as_deref(), Some(" · 2"));
        assert_eq!(menu.read(cx).route_suffix(2).as_deref(), Some(" · 3"));
        assert_eq!(
            menu.read(cx).accessible_label(1),
            "Claude Sonnet 4.5, Anthropic 1, claude-sonnet-4-5-20250929"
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
fn context_popup_survives_pointer_transfer_and_supports_focus_and_escape(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|window, _| window.activate_window());
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.props.context_usage = Some(crate::transcript::ContextUsage::Unknown);
            cx.notify();
        })
    });
    let settle = |window: &mut VisualTestContext| {
        window.run_until_parked();
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
    };
    let shown =
        |window: &mut VisualTestContext| window.debug_bounds("context-usage-details").is_some();
    settle(window);
    let trigger = window.debug_bounds("context-usage-trigger").unwrap();
    window.simulate_mouse_move(trigger.center(), None, gpui::Modifiers::default());
    settle(window);
    let popup = window
        .debug_bounds("context-usage-details")
        .expect("hover opens the popup");
    window.simulate_mouse_move(popup.center(), None, gpui::Modifiers::default());
    window
        .executor()
        .advance_clock(std::time::Duration::from_millis(200));
    settle(window);
    assert!(shown(window), "the popup stays open under the pointer");
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.props.context_window_tokens = Some(200_000);
            cx.notify();
        })
    });
    settle(window);
    assert!(shown(window), "redraw retains the popup");
    window.simulate_mouse_move(
        gpui::point(px(0.), px(0.)),
        None,
        gpui::Modifiers::default(),
    );
    window
        .executor()
        .advance_clock(std::time::Duration::from_millis(200));
    settle(window);
    assert!(!shown(window), "leaving closes the popup");

    let focus_meter = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            let focus = view.read(cx).composer.read(cx).focus.context_usage.clone();
            focus.focus(window, cx);
        });
        settle(window);
    };
    focus_meter(window);
    assert!(shown(window), "keyboard focus opens the popup");
    window.simulate_keystrokes("escape");
    settle(window);
    assert!(!shown(window), "Escape closes the popup");
    window.update(|window, cx| {
        let focus = view.read(cx).composer.read(cx).focus.model.clone();
        focus.focus(window, cx);
    });
    settle(window);
    assert!(!shown(window), "leaving focus keeps it closed");
    focus_meter(window);
    assert!(shown(window), "focus reopens after Escape");
}
