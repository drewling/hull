use super::super::*;
use super::super::{Composer, ComposerConfig, ComposerEvent};
use gpui::{Context, Entity, EntityId, Render, TestAppContext, VisualTestContext, div};

const FIRST_ROUTE_ID: &str = "019a1b2c-0000-7000-8000-000000000001";
const SECOND_ROUTE_ID: &str = "019a1b2c-0000-7000-8000-000000000002";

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
    sign_in_route: Option<hull_runtime::RouteId>,
    retry_requested: bool,
    effort_changes: usize,
    last_effort: Option<String>,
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
            .on_action(cx.listener(
                |this, action: &crate::settings_view::SignInProvider, _, cx| {
                    this.sign_in_route = Some(action.0.clone());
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
                reserve_model_status_line: false,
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
            ComposerEvent::EffortChanged(_, effort) => {
                this.effort_changes += 1;
                this.last_effort = effort.clone();
            }
            ComposerEvent::Send => this.sends += 1,
            _ => {}
        }
        cx.notify();
    });
    ModelMenuHarness {
        selected: None,
        provider_settings_opened: false,
        sign_in_route: None,
        retry_requested: false,
        effort_changes: 0,
        last_effort: None,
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
                    disabled_reason: Some("Choose another configured model".to_owned()),
                    ..Default::default()
                },
                ModelPickerChoice {
                    heading: None,
                    label: "GPT-4.1".to_owned(),
                    target: Some(saved_target()),
                    selected: true,
                    disabled_reason: None,
                    ..Default::default()
                },
                ModelPickerChoice {
                    heading: None,
                    label: "Claude Haiku".to_owned(),
                    target: Some(explicit_target()),
                    selected: false,
                    disabled_reason: None,
                    ..Default::default()
                },
            ],
            ..ComposerStatus::default()
        },
    }
}

#[gpui::test]
fn composer_status_prefers_the_notice_and_shows_only_one_message(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.props.error = Some("Could not send message".to_owned());
            this.props.notice = Some("Provider notice".to_owned());
            this.props.model_status = Some("Next: applies on the next turn".to_owned());
            cx.notify();
        });
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let labels: Vec<_> = snapshots
            .iter()
            .filter_map(|snapshot| snapshot.label())
            .map(str::to_owned)
            .collect();
        assert!(labels.iter().any(|label| label == "Provider notice"));
        assert!(!labels.iter().any(|label| label == "Could not send message"));
        assert!(
            !labels
                .iter()
                .any(|label| label == "Next: applies on the next turn")
        );
    });
}

#[gpui::test]
fn failed_send_recovery_stays_actionable_alongside_a_notice(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.props.error = Some("Could not send the failed message".to_owned());
            this.props.error_action = Some("Edit");
            this.props.notice =
                Some("Earlier failed messages remain in the transcript.".to_owned());
            cx.notify();
        });
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let labels: Vec<_> = snapshots
            .iter()
            .filter_map(|snapshot| snapshot.label())
            .map(str::to_owned)
            .collect();
        assert!(
            labels
                .iter()
                .any(|label| label.contains("Earlier failed messages"))
        );
        assert!(labels.iter().any(|label| label == "Edit"));
        assert!(
            labels
                .iter()
                .any(|label| label.contains("Could not send the failed message")),
            "the failure stays visible alongside the separate notice"
        );
    });
    let action = window.debug_bounds("composer-retry").unwrap();
    let surface = window.debug_bounds("composer-surface").unwrap();
    assert!(
        action.top() >= surface.top() && action.bottom() <= surface.bottom(),
        "failed-send recovery stays inside the composer"
    );
    window.simulate_click(action.center(), gpui::Modifiers::default());
    window.update(|_, cx| assert!(view.read(cx).retry_requested));
}

#[gpui::test]
fn failed_send_recovery_is_keyboard_reachable(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.props.error = Some("Could not send the failed message".to_owned());
            view.props.error_action = Some("Edit");
            cx.notify();
        });
        window.draw(cx).clear(cx);
        view.read(cx)
            .composer
            .read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    for _ in 0..6 {
        window.simulate_keystrokes("tab");
        let focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Edit") && item.focused() == Some(true))
        });
        if focused {
            break;
        }
    }
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    window.update(|_, cx| {
        assert!(
            view.read(cx).retry_requested,
            "failed-turn action must be keyboard reachable"
        );
        view.update(cx, |view, _| view.retry_requested = false);
    });
    window.simulate_keystrokes("space");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("space").unwrap(),
    });
    window.update(|_, cx| {
        assert!(
            view.read(cx).retry_requested,
            "Space activates failed-turn action"
        );
        view.update(cx, |view, _| view.retry_requested = false);
    });
}

#[gpui::test]
fn model_search_is_centered_in_its_row(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_view, window) = cx.add_window_view(fixture);
    window.update(|window, cx| window.draw(cx).clear(cx));
    let chip = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let row = window.debug_bounds("model-search-row").unwrap();
    let input = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Search models."))
            })
            .unwrap()
            .bounds()
    });
    assert!((row.center().y - input.center().y).abs() <= px(1.));
}

#[gpui::test]
fn inline_selection_retry_dispatches_a_read_only_refresh(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.props.model_choices = vec![ModelPickerChoice {
                heading: None,
                label: "Can’t confirm the current model.".to_owned(),
                target: Some(ModelChoiceTarget::RefreshSelection),
                style: ModelPickerChoiceStyle::InlineRetry,
                ..Default::default()
            }];
            cx.notify();
        })
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let chip = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let retry = window.debug_bounds("model-selection-retry").unwrap();
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert_eq!(
            snapshots
                .iter()
                .filter(|item| {
                    item.role() == Some(gpui::Role::MenuItem)
                        && item.label() == Some("Can’t confirm the current model. Retry")
                })
                .count(),
            1
        );
        assert!(!snapshots.iter().any(|item| {
            item.role() == Some(gpui::Role::Button) && item.label() == Some("Retry")
        }));
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).selected,
            Some(ModelChoiceTarget::RefreshSelection)
        )
    });
}

#[gpui::test]
fn old_model_menu_dismissal_does_not_close_reopened_menu(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|window, cx| window.draw(cx).clear(cx));
    let chip = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    let old = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        view.read(cx)
            .props
            .model_menu
            .borrow()
            .clone()
            .expect("first menu")
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    let (new_id, newer_focus) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let new_id = view
            .read(cx)
            .props
            .model_menu
            .borrow()
            .as_ref()
            .expect("reopened menu")
            .entity_id();
        let composer = view.read(cx).composer.clone();
        let editor = composer.read(cx).editor.clone();
        let focus = editor.read(cx).focus_handle(cx);
        focus.focus(window, cx);
        (new_id, focus)
    });
    assert_ne!(old.entity_id(), new_id);
    window.update(|_, cx| old.update(cx, |_, cx| cx.emit(gpui::DismissEvent)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(
            view.props.model_menu_open,
            "old dismissal must not close reopened menu"
        );
        assert!(
            newer_focus.is_focused(window),
            "old dismissal must not steal newer focus"
        );
        assert_eq!(
            view.props
                .model_menu
                .borrow()
                .as_ref()
                .map(|menu| menu.entity_id()),
            Some(new_id)
        );
    });
}

#[gpui::test]
fn keyboard_selection_retry_dispatches_a_read_only_refresh(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.props.model_choices = vec![ModelPickerChoice {
                heading: None,
                label: "Can’t confirm the current model.".to_owned(),
                target: Some(ModelChoiceTarget::RefreshSelection),
                style: ModelPickerChoiceStyle::InlineRetry,
                ..Default::default()
            }];
            cx.notify();
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let chip = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).selected,
            Some(ModelChoiceTarget::RefreshSelection)
        )
    });
}

#[gpui::test]
fn model_chip_loading_and_unavailable_states_preserve_sign_in_accessibility(
    cx: &mut TestAppContext,
) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });

    window.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.props.model_chip_state = ModelChipState::Loading;
            this.props.model_status = None;
            this.composer.update(cx, |composer, _| {
                composer.config.reserve_model_status_line = true
            });
            cx.notify();
        });
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let loading_chip = window
        .debug_bounds("model-menu-trigger-button")
        .expect("loading chip is rendered");
    window.simulate_click(loading_chip.center(), gpui::Modifiers::default());
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(!view.read(cx).props.model_menu_open);
        assert!(!view.read(cx).provider_settings_opened);
    });

    window.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.props.model_chip_state = ModelChipState::Unavailable;
            this.props.model_status = Some("No default model is set up.".to_owned());
            cx.notify();
        });
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let unavailable_chip = window
        .debug_bounds("model-menu-trigger-button")
        .expect("unavailable chip is rendered");
    window.simulate_click(unavailable_chip.center(), gpui::Modifiers::default());
    window.run_until_parked();
    window.update(|_, cx| assert!(!view.read(cx).props.model_menu_open));
    let _test_result = window
        .debug_bounds("model-sign-in-button")
        .expect("explicit unavailable route keeps its sign-in recovery action");
    window.update(|window, cx| {
        let focus = view
            .read(cx)
            .composer
            .read(cx)
            .focus
            .provider_settings
            .clone();
        focus.focus(window, cx);
    });
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|_, cx| assert!(view.read(cx).provider_settings_opened));

    window.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.provider_settings_opened = false;
            this.props.recovery_notice = Some(ComposerRecoveryNotice {
                identity: std::rc::Rc::new(()),
                welcome: false,
                message: "Connect Anthropic to use this provider.".to_owned(),
                action_label: "Connect Anthropic".to_owned(),
                actions: vec!["Connect Anthropic".to_owned()],
                busy: false,
                inline: false,
            });
            cx.notify();
        });
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let quiet_chip = window
        .debug_bounds("model-menu-trigger-button")
        .expect("sign-in recovery keeps the quiet model picker active");
    window.simulate_click(quiet_chip.center(), gpui::Modifiers::default());
    window.run_until_parked();
    window.update(|_, cx| assert!(view.read(cx).props.model_menu_open));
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
            menu.update_contents(
                choices,
                Some(ModelMenuNotice::Text(
                    crate::model_picker::MODEL_DISCOVERY_FAILED.to_owned(),
                )),
                cx,
            );
        });
        assert!(view.read(cx).props.model_menu_open);
        assert_eq!(menu.entity_id(), menu_id);
        assert_eq!(
            menu.read(cx).status,
            Some(ModelMenuNotice::Text(
                crate::model_picker::MODEL_DISCOVERY_FAILED.to_owned()
            ))
        );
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

#[gpui::test]
fn narrow_model_menu_escape_restores_focus_and_keeps_unsent_draft(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| {
        let composer = view.read(cx).composer.clone();
        let editor = composer.read(cx).editor.clone();
        editor.update(cx, |editor, cx| {
            editor.set_value("keep this unsent".to_owned(), window, cx)
        });
        window.draw(cx).clear(cx);
    });
    open_model_menu(&view, window);
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let harness = view.read(cx);
        let composer = harness.composer.read(cx);
        assert!(!harness.props.model_menu_open);
        assert!(composer.focus.model.is_focused(window));
        assert_eq!(composer.editor.read(cx).value(), "keep this unsent");
        assert_eq!(harness.selected, None);
        assert_eq!(harness.sends, 0);
        assert!(
            harness
                .props
                .model_choices
                .iter()
                .any(|choice| choice.selected && choice.target == Some(saved_target()))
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
fn model_picker_builds_only_visible_rows_for_large_catalog(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.props.model_choices = (0..500)
                .map(|index| ModelPickerChoice {
                    label: format!("Model {index}"),
                    target: Some(ModelChoiceTarget::Catalog {
                        source_route: hull_runtime::RouteId::from("fixture"),
                        model: format!("model-{index}"),
                    }),
                    ..Default::default()
                })
                .collect();
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let chip = window.debug_bounds("model-menu-trigger-button").unwrap();
    let opened = std::time::Instant::now();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let models = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .filter(|item| item.role() == Some(gpui::Role::MenuItemRadio))
            .count();
        assert!(
            models > 0 && models <= 20,
            "rendered {models} of 500 models"
        );
    });
    let open_time = opened.elapsed();
    let first = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.role() == Some(gpui::Role::MenuItemRadio))
            .unwrap()
            .bounds()
            .center()
    });
    let hovered = std::time::Instant::now();
    window.simulate_mouse_move(first, None, gpui::Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    eprintln!(
        "500-model menu open: {open_time:?}; hover: {:?}",
        hovered.elapsed()
    );
}

#[gpui::test]
fn no_provider_menu_keeps_one_keyboard_connect_action(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.props.model_choices = vec![ModelPickerChoice {
                label: "Manage providers".to_owned(),
                target: Some(ModelChoiceTarget::OpenSettings),
                ..Default::default()
            }];
            view.props.model_menu_status = None;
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
        assert!(menu.read(cx).no_provider_state());
        assert_eq!(menu.read(cx).selected, 0);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots.iter().any(|snapshot| {
                snapshot.role() == Some(gpui::Role::Status)
                    && snapshot.label() == Some("Sign in to see models")
            }),
            "disconnected status missing: {:?}",
            snapshots
                .iter()
                .map(|snapshot| (snapshot.role(), snapshot.label()))
                .collect::<Vec<_>>()
        );
        assert!(
            snapshots
                .iter()
                .any(|snapshot| { snapshot.label() == Some("Manage providers") })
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
fn model_auth_error_routes_sign_in_to_the_affected_provider(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    let route = hull_runtime::RouteId::from("fixture-account");
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.props.model_choices = vec![ModelPickerChoice {
                label: "Couldn’t load models: sign-in expired.".to_owned(),
                target: Some(ModelChoiceTarget::SignIn(route.clone())),
                style: ModelPickerChoiceStyle::InlineRetry,
                ..Default::default()
            }];
            view.props.model_menu_status = None;
            cx.notify();
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let chip = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    let action = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Couldn’t load models: sign-in expired. Sign in"))
            .expect("sign-in action")
            .bounds()
    });
    window.simulate_click(action.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(view.read(cx).sign_in_route.as_ref(), Some(&route));
        assert!(!view.read(cx).provider_settings_opened);
    });
}

fn open_matching_routes(view: &Entity<ModelMenuHarness>, window: &mut VisualTestContext) {
    window.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.props.model_choices[0].target = Some(ModelChoiceTarget::Configured(
                hull_core::SeatModelRoute::new("unavailable").unwrap(),
            ));
            this.props.model_choices[0].selected = true;
            this.props.model_choices[0].disabled = true;
            this.props.model_choices[0].disabled_reason = None;
            this.props.model_choices[1].selected = false;
            this.props.model_choices[1].target = Some(ModelChoiceTarget::Catalog {
                source_route: hull_runtime::RouteId::from(FIRST_ROUTE_ID),
                model: "same-model".to_owned(),
            });
            this.props.model_choices[1].label = "same-model".to_owned();
            this.props.model_choices[1].route_label = Some("OpenAI-compatible 1".to_owned());
            this.props.model_choices[2].target = Some(ModelChoiceTarget::Catalog {
                source_route: hull_runtime::RouteId::from(SECOND_ROUTE_ID),
                model: "same-model".to_owned(),
            });
            this.props.model_choices[2].label = "same-model".to_owned();
            this.props.model_choices[2].route_label = Some("OpenAI-compatible 2".to_owned());
            cx.notify();
        });
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    open_model_menu(view, window);
}

#[gpui::test]
fn shift_tab_dismisses_model_search_without_selecting(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    open_model_menu(&view, window);
    window.simulate_keystrokes("shift-tab");
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(!view.read(cx).props.model_menu_open);
        assert!(view.read(cx).selected.is_none());
        assert!(!view.read(cx).provider_settings_opened);
    });
}

fn long_model_menu(cx: &mut TestAppContext) -> (Entity<ModelMenuHarness>, &mut VisualTestContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(800.)));
    window.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.props
                .model_choices
                .extend((0..15).map(|index| ModelPickerChoice {
                    heading: (index % 5 == 0).then(|| format!("Fixture group {index}")),
                    label: format!("Fixture model {index:02}"),
                    target: Some(ModelChoiceTarget::Catalog {
                        source_route: hull_runtime::RouteId::from("fixture"),
                        model: format!("fixture-{index:02}"),
                    }),
                    selected: false,
                    disabled_reason: None,
                    ..Default::default()
                }));
            cx.notify();
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    open_model_menu(&view, window);
    (view, window)
}

#[gpui::test]
fn model_picker_uses_preferred_width_and_fits_narrow_viewport(cx: &mut TestAppContext) {
    let (view, window) = long_model_menu(cx);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        let list = menu.read(cx).scroll.bounds();
        let popup = window
            .popup_obstructions()
            .next()
            .expect("open picker registers notice obstruction");
        assert_eq!(window.popup_obstructions().count(), 1);
        assert!(popup.left() <= list.left() && popup.right() >= list.right());
        assert!(
            list.size.width >= gpui::px(270.),
            "normal picker retains 280pt shell: {list:?}"
        );
    });
    window.simulate_resize(gpui::size(gpui::px(120.), gpui::px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        let list = menu.read(cx).scroll.bounds();
        assert!(
            list.left() >= gpui::px(0.) && list.right() <= window.viewport_size().width,
            "picker list fits narrow viewport: {list:?}"
        );
        let items = gpui_kit::base::test_support::snapshots(window);
        let footer = items
            .iter()
            .find(|item| item.label() == Some("Manage providers…"))
            .unwrap()
            .bounds();
        assert!(
            footer.left() >= gpui::px(0.) && footer.right() <= window.viewport_size().width,
            "footer fits narrow viewport: {footer:?}"
        );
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
            menu.update_contents(choices, menu.status.clone(), cx);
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
            menu.update_contents(choices, menu.status.clone(), cx);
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
            menu.update_contents(choices, menu.status.clone(), cx);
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
fn retained_manage_providers_opens_settings_after_catalog_growth(cx: &mut TestAppContext) {
    use gpui::InputEvent as _;
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|window, cx| window.draw(cx).clear(cx));
    open_model_menu(&view, window);
    let footer = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Manage providers…"))
            .expect("Manage providers")
            .bounds()
    });
    window.update(|window, cx| {
        window.dispatch_event(
            gpui::MouseDownEvent {
                position: footer.center(),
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
            choices.push(ModelPickerChoice {
                label: "New catalog model".into(),
                target: Some(explicit_target()),
                ..Default::default()
            });
            menu.update_contents(choices, menu.status.clone(), cx);
        });
        window.dispatch_event(
            gpui::MouseUpEvent {
                position: footer.center(),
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
            view.read(cx).provider_settings_opened,
            "painted Manage providers must open Settings; selected {:?}",
            view.read(cx).selected
        );
        assert!(
            view.read(cx).selected.is_none(),
            "painted footer must not select a model"
        );
    });
}

#[gpui::test]
fn reordered_model_refresh_reveals_preserved_keyboard_target(cx: &mut TestAppContext) {
    let (view, window) = long_model_menu(cx);
    for _ in 0..16 {
        window.simulate_keystrokes("down");
    }
    window.update(|_, cx| {
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        let mut choices = menu.read(cx).choices.clone();
        let last = choices.pop().unwrap();
        choices.insert(1, last);
        let status = menu.read(cx).status.clone();
        menu.update(cx, |menu, cx| menu.update_contents(choices, status, cx));
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let search = items
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.contains("Highlighted: Fixture model 14"))
            })
            .unwrap();
        assert_eq!(search.focused(), Some(true));
        let row = items
            .iter()
            .find(|item| item.label() == Some("Fixture model 14"))
            .unwrap();
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        let bounds = menu.read(cx).scroll.bounds();
        assert!(
            row.bounds().top() >= bounds.top() && row.bounds().bottom() <= bounds.bottom(),
            "reordered selected row clipped: row={:?}, bounds={bounds:?}",
            row.bounds()
        );
    });
}

#[gpui::test]
fn adjacent_model_rows_have_menu_gap_and_keyboard_navigable(cx: &mut TestAppContext) {
    let (view, window) = long_model_menu(cx);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let first = items
            .iter()
            .find(|item| item.label() == Some("Fixture model 00"))
            .unwrap();
        let second = items
            .iter()
            .find(|item| item.label() == Some("Fixture model 01"))
            .unwrap();
        assert_eq!(first.bounds().size.height, gpui::px(28.));
        assert_eq!(
            second.bounds().top() - first.bounds().bottom(),
            gpui::px(4.)
        );
    });
    window.simulate_keystrokes("down");
    window.update(|_, cx| {
        assert!(view.read(cx).selected.is_none());
        assert_eq!(view.read(cx).sends, 0);
    });
}

#[gpui::test]
fn keyboard_highlight_in_long_model_list_stays_visible(cx: &mut TestAppContext) {
    let (view, window) = long_model_menu(cx);
    for _ in 0..16 {
        window.simulate_keystrokes("down");
    }
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let search = items
            .iter()
            .find(|item| {
                item.role() == Some(gpui::Role::TextInput)
                    && item
                        .label()
                        .is_some_and(|label| label.starts_with("Search models."))
            })
            .unwrap();
        assert_eq!(search.focused(), Some(true));
        assert!(search.label().unwrap().contains("Fixture model 14"));
        let row = items
            .iter()
            .find(|item| item.label() == Some("Fixture model 14"))
            .unwrap();
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        let results = menu.read(cx).scroll.bounds();
        assert!(
            row.visible()
                && row.bounds().top() >= results.top()
                && row.bounds().bottom() <= results.bottom(),
            "highlighted row clipped: row={:?}, results={results:?}",
            row.bounds()
        );
        assert!(
            search.bounds().bottom() <= results.top(),
            "search remains pinned"
        );
        assert!(view.read(cx).selected.is_none());
        assert_eq!(view.read(cx).sends, 0);
    });
}

#[gpui::test]
fn model_settings_and_previous_choice_remain_visible_during_navigation(cx: &mut TestAppContext) {
    let (view, window) = long_model_menu(cx);
    for _ in 0..16 {
        window.simulate_keystrokes("down");
    }
    window.simulate_keystrokes("down");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let search = items
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.contains("Highlighted: Manage providers…"))
            })
            .unwrap();
        assert_eq!(search.focused(), Some(true));
        let settings = items
            .iter()
            .find(|item| item.label() == Some("Manage providers…"))
            .unwrap();
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        let results = menu.read(cx).scroll.bounds();
        assert!(
            settings.bounds().top() >= results.bottom()
                && settings.bounds().bottom() <= window.viewport_size().height,
            "Manage providers stays pinned below results"
        );
        assert!(
            settings.bounds().bottom() - search.bounds().top()
                > window.viewport_size().height * 0.6,
            "model picker should use available side rather than an arbitrary viewport fraction"
        );
        assert!(!view.read(cx).provider_settings_opened);
        assert_eq!(view.read(cx).sends, 0);
    });
    window.simulate_keystrokes("up up");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let search = items
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.contains("Highlighted: Fixture model 13"))
            })
            .unwrap();
        assert_eq!(search.focused(), Some(true));
        let row = items
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label == "Fixture model 13")
            })
            .unwrap();
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        let results = menu.read(cx).scroll.bounds();
        assert!(row.bounds().top() >= results.top() && row.bounds().bottom() <= results.bottom());
    });
}

#[gpui::test]
fn filtered_model_highlight_and_empty_results_remain_visible(cx: &mut TestAppContext) {
    let (view, window) = long_model_menu(cx);
    window.simulate_input("Fixture model 0");
    window.simulate_keystrokes("down down down down");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let search = items
            .iter()
            .find(|item| {
                item.role() == Some(gpui::Role::TextInput)
                    && item
                        .label()
                        .is_some_and(|label| label.contains("Highlighted: Fixture model 04"))
            })
            .unwrap();
        assert_eq!(search.focused(), Some(true));
        assert_eq!(search.value(), Some("Fixture model 0"));
        let row = items
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label == "Fixture model 04")
            })
            .unwrap();
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        let results = menu.read(cx).scroll.bounds();
        assert!(row.bounds().top() >= results.top() && row.bounds().bottom() <= results.bottom());
        assert!(view.read(cx).selected.is_none());
        assert_eq!(view.read(cx).sends, 0);
    });
    window.simulate_keystrokes("cmd-a backspace");
    window.simulate_input("definitely-no-model");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let no_match = items
            .iter()
            .find(|item| item.label() == Some("No models match “definitely-no-model”"))
            .unwrap();
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        let results = menu.read(cx).scroll.bounds();
        assert!(
            no_match.bounds().top() >= results.top()
                && no_match.bounds().bottom() <= results.bottom()
        );
        assert!(view.read(cx).selected.is_none());
        assert_eq!(view.read(cx).sends, 0);
    });
}

#[gpui::test]
fn tiny_model_picker_reveals_footer_without_undoing_wheel(cx: &mut TestAppContext) {
    let (view, window) = long_model_menu(cx);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(80.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert_eq!(window.viewport_size().height, gpui::px(80.));
    });
    for _ in 0..17 {
        window.simulate_keystrokes("down");
    }
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let footer = snapshots
            .iter()
            .find(|item| item.label() == Some("Manage providers…"))
            .expect("footer")
            .bounds();
        assert!(
            footer.top() >= gpui::px(0.) && footer.bottom() <= window.viewport_size().height,
            "keyboard must reveal footer: {footer:?}"
        );
        assert!(!view.read(cx).provider_settings_opened);
        assert_eq!(view.read(cx).sends, 0);
    });
    let scroll = window.update(|_, cx| {
        view.read(cx)
            .props
            .model_menu
            .borrow()
            .clone()
            .unwrap()
            .read(cx)
            .fallback_scroll
            .0
            .clone()
    });
    let before_wheel = scroll.offset();
    window.simulate_event(gpui::ScrollWheelEvent {
        position: scroll.bounds().center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(1000.))),
        ..Default::default()
    });
    let after_wheel = scroll.offset();
    assert!(
        after_wheel.y > before_wheel.y,
        "wheel must actually move toward the top"
    );
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    assert_eq!(
        scroll.offset(),
        after_wheel,
        "redraw must not undo wheel scroll"
    );
    window.simulate_keystrokes("up down");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_input("Fixture model 0");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let first = snapshots
            .iter()
            .find(|item| item.label() == Some("Fixture model 00"))
            .expect("first filtered model")
            .bounds();
        let viewport = scroll.bounds();
        assert!(
            first.top() >= viewport.top() && first.bottom() <= viewport.bottom(),
            "filter must reveal first highlighted match: {first:?}, {viewport:?}"
        );
        assert!(view.read(cx).selected.is_none());
        assert_eq!(view.read(cx).sends, 0);
    });
}

#[gpui::test]
fn effort_dismiss_preserves_newer_focus_after_choice(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.props.effort = Some((
                hull_runtime::RouteId::from("fixture"),
                None,
                vec!["low".into(), "medium".into(), "xhigh".into()],
            ));
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let trigger = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Effort: Default"))
            .expect("effort trigger")
            .bounds()
    });
    window.simulate_click(trigger.center(), gpui::Modifiers::default());
    let high = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Xhigh"))
            .expect("provider-reported Xhigh")
            .bounds()
    });
    let editor_focus = window.update(|window, cx| {
        let down = gpui::MouseDownEvent {
            position: high.center(),
            button: gpui::MouseButton::Left,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        };
        let up = gpui::MouseUpEvent {
            position: high.center(),
            button: gpui::MouseButton::Left,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
        };
        window.dispatch_event(gpui::InputEvent::to_platform_input(down), cx);
        window.dispatch_event(gpui::InputEvent::to_platform_input(up), cx);
        let composer = view.read(cx).composer.clone();
        let editor = composer.read(cx).editor.clone();
        let focus = editor.read(cx).focus_handle(cx);
        focus.focus(window, cx);
        focus
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(view.read(cx).effort_changes, 1, "choice was activated");
        assert_eq!(view.read(cx).last_effort.as_deref(), Some("xhigh"));
        assert!(
            editor_focus.is_focused(window),
            "dismiss must not steal newer editor focus"
        );
    });
    window.simulate_click(trigger.center(), gpui::Modifiers::default());
    let high = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Xhigh"))
            .expect("provider-reported Xhigh")
            .bounds()
    });
    window.simulate_click(high.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(view.read(cx).effort_changes, 2);
        assert!(
            view.read(cx)
                .composer
                .read(cx)
                .focus
                .effort
                .is_focused(window),
            "ordinary pointer choice returns focus to effort"
        );
    });
    window.simulate_click(trigger.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx)
                .composer
                .read(cx)
                .focus
                .effort
                .is_focused(window),
            "Escape returns focus to effort"
        );
    });
}

#[gpui::test]
fn effort_menu_reveals_keyboard_choice_in_short_window(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.props.effort = Some((
                hull_runtime::RouteId::from("fixture"),
                None,
                vec!["low".into(), "medium".into(), "high".into()],
            ));
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let trigger = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Effort: Default"))
            .expect("effort trigger")
            .bounds()
    });
    window.simulate_click(trigger.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let menu = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Reasoning effort"))
            .unwrap()
            .bounds();
        assert_eq!(
            menu.size.width,
            gpui::px(160.),
            "normal effort menu keeps its width"
        );
        let gap = if menu.bottom() <= trigger.top() {
            trigger.top() - menu.bottom()
        } else {
            menu.top() - trigger.bottom()
        };
        assert_eq!(gap, gpui::px(4.));
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let rows: Vec<_> = ["Default", "Low", "Medium", "High"]
            .into_iter()
            .map(|label| {
                snapshots
                    .iter()
                    .find(|item| item.label() == Some(label))
                    .expect("effort option")
                    .bounds()
            })
            .collect();
        for pair in rows.windows(2) {
            assert_eq!(pair[1].top() - pair[0].top(), gpui::px(28.));
        }
    });
    window.simulate_resize(gpui::size(gpui::px(120.), gpui::px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let menu = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Reasoning effort"))
            .unwrap()
            .bounds();
        assert!(
            menu.left() >= gpui::px(0.) && menu.right() <= window.viewport_size().width,
            "effort menu fits narrow viewport: {menu:?}"
        );
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(80.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let menu = snapshots
            .iter()
            .find(|item| item.label() == Some("Reasoning effort"))
            .expect("effort menu")
            .bounds();
        let high = snapshots
            .iter()
            .find(|item| item.label() == Some("High"))
            .expect("High effort")
            .bounds();
        assert!(
            high.bottom() > menu.bottom(),
            "High starts clipped by effort viewport"
        );
    });
    window.simulate_keystrokes("down down down down");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let high = snapshots
            .iter()
            .find(|item| item.label() == Some("High"))
            .expect("High effort")
            .bounds();
        let menu = snapshots
            .iter()
            .find(|item| item.label() == Some("Reasoning effort"))
            .expect("effort menu")
            .bounds();
        assert!(
            high.top() >= menu.top() && high.bottom() <= menu.bottom(),
            "highlighted effort must be in the menu viewport: {high:?}, {menu:?}"
        );
        assert_eq!(view.read(cx).effort_changes, 0);
        assert_eq!(view.read(cx).sends, 0);
    });
    let (menu, before_high, trigger_before_wheel) = window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        (
            snapshots
                .iter()
                .find(|item| item.label() == Some("Reasoning effort"))
                .unwrap()
                .bounds(),
            snapshots
                .iter()
                .find(|item| item.label() == Some("High"))
                .unwrap()
                .bounds(),
            snapshots
                .iter()
                .find(|item| item.label() == Some("Effort: Default"))
                .unwrap()
                .bounds(),
        )
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: menu.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let high = snapshots
            .iter()
            .find(|item| item.label() == Some("High"))
            .unwrap()
            .bounds();
        let trigger_after = snapshots
            .iter()
            .find(|item| item.label() == Some("Effort: Default"))
            .unwrap()
            .bounds();
        assert!(
            high.top() > before_high.top(),
            "wheel moves away from highlighted choice"
        );
        assert_eq!(
            trigger_after, trigger_before_wheel,
            "wheel does not move the trigger"
        );
        assert_eq!(view.read(cx).effort_changes, 0);
    });
    window.simulate_keystrokes("escape");
}

#[gpui::test]
fn model_wheel_position_survives_refresh_and_click_selects_without_send(cx: &mut TestAppContext) {
    let (view, window) = long_model_menu(cx);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    for _ in 0..16 {
        window.simulate_keystrokes("down");
    }
    window.update(|window, cx| window.draw(cx).clear(cx));
    let scroll = window.update(|_, cx| {
        view.read(cx)
            .props
            .model_menu
            .borrow()
            .clone()
            .unwrap()
            .read(cx)
            .scroll
            .clone()
    });
    let before_wheel = scroll.offset();
    let footer_before = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Manage providers…"))
            .unwrap()
            .bounds()
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: scroll.bounds().center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(1200.))),
        ..Default::default()
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let offset = scroll.offset();
    let footer_after = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Manage providers…"))
            .unwrap()
            .bounds()
    });
    assert_eq!(
        footer_before, footer_after,
        "footer remains pinned while the list scrolls"
    );
    assert!(
        offset.y > before_wheel.y,
        "wheel must scroll toward the first row"
    );
    window.update(|_, cx| {
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        let choices = menu.read(cx).choices.clone();
        let status = menu.read(cx).status.clone();
        menu.update(cx, |menu, cx| menu.update_contents(choices, status, cx));
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        scroll.offset(),
        offset,
        "redraw must not override wheel scrolling"
    );
    let saved_model = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("GPT-4.1"))
            })
            .unwrap()
            .bounds()
    });
    window.simulate_click(saved_model.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(view.read(cx).selected, Some(saved_target()));
        assert_eq!(view.read(cx).sends, 0);
    });
}

#[gpui::test]
fn searching_keeps_text_focus_and_saved_selection_when_provider_action_is_highlighted(
    cx: &mut TestAppContext,
) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    open_model_menu(&view, window);
    window.simulate_input("a");
    window.simulate_keystrokes("down");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let search = items
            .iter()
            .find(|item| {
                item.role() == Some(gpui::Role::TextInput)
                    && item
                        .label()
                        .is_some_and(|label| label.starts_with("Search models."))
            })
            .expect("model search has an accessible name");
        assert_eq!(search.focused(), Some(true));
        assert!(
            search
                .label()
                .unwrap()
                .contains("Highlighted: Manage providers…"),
            "search label was {:?}",
            search.label()
        );
        assert_eq!(search.value(), Some("a"));
        let menu = view.read(cx).props.model_menu.borrow().clone().unwrap();
        let saved = menu
            .read(cx)
            .choices
            .iter()
            .find(|choice| choice.label == "GPT-4.1")
            .expect("saved model remains selected while filtered out");
        assert!(saved.selected);
        let highlighted = items
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Claude Haiku"))
            })
            .expect("matching model remains available");
        assert_eq!(highlighted.checked(), Some(false));
    });
    window.simulate_input("i");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(items.iter().any(|item| {
            item.role() == Some(gpui::Role::TextInput)
                && item
                    .label()
                    .is_some_and(|label| label.starts_with("Search models."))
                && item.focused() == Some(true)
                && item.value() == Some("ai")
        }));
    });
}

#[gpui::test]
fn search_highlight_distinguishes_equal_model_names_by_route(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    open_matching_routes(&view, window);
    window.simulate_input("same-model");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.role() == Some(gpui::Role::TextInput)
                        && item.focused() == Some(true)
                        && item
                            .label()
                            .is_some_and(|label| label.contains("OpenAI-compatible 1"))
                })
        );
    });
    window.simulate_keystrokes("down");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.role() == Some(gpui::Role::TextInput)
                        && item.focused() == Some(true)
                        && item
                            .label()
                            .is_some_and(|label| label.contains("OpenAI-compatible 2"))
                })
        );
    });
}

#[gpui::test]
fn model_search_filters_and_selects_the_matching_route(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    open_model_menu(&view, window);
    window.simulate_input("haiku");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(items.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("Claude Haiku"))
        }));
        assert!(!items.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("GPT-4.1"))
        }));
    });
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|_, cx| assert_eq!(view.read(cx).selected, Some(explicit_target())));
}

#[gpui::test]
fn clear_search_after_no_match_brings_the_models_back(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    open_model_menu(&view, window);
    window.simulate_input("no-such-model");
    let clear = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Clear search"))
            .expect("a no-match search offers Clear search")
            .bounds()
    });
    window.simulate_click(clear.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !items.iter().any(|item| item
                .label()
                .is_some_and(|label| label.starts_with("No models match"))),
            "clearing the search removes the no-match message"
        );
        assert!(
            items
                .iter()
                .any(|item| item.role() == Some(gpui::Role::MenuItemRadio)),
            "the models are listed again"
        );
        assert!(view.read(cx).props.model_menu_open);
        assert_eq!(view.read(cx).sends, 0);
    });
}

#[gpui::test]
fn no_model_search_match_does_not_open_settings(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    open_model_menu(&view, window);
    window.simulate_input("no-such-model");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.role() == Some(gpui::Role::Status)
                    && item.label() == Some("No models match “no-such-model”"))
        );
    });
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(view.read(cx).props.model_menu_open);
        assert!(!view.read(cx).provider_settings_opened);
        assert!(view.read(cx).selected.is_none());
    });
    window.simulate_keystrokes("cmd-a backspace");
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|_, cx| {
        assert_eq!(view.read(cx).selected, Some(saved_target()));
    });
}

#[gpui::test]
fn model_choices_expose_distinct_accessible_routes_and_disabled_saved_state(
    cx: &mut TestAppContext,
) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    open_matching_routes(&view, window);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        for label in [
            "same-model, OpenAI-compatible 1",
            "same-model, OpenAI-compatible 2",
        ] {
            assert_eq!(
                snapshots
                    .iter()
                    .filter(|item| {
                        item.role() == Some(gpui::Role::MenuItemRadio)
                            && item.label() == Some(label)
                    })
                    .count(),
                1,
                "each route should have one accessible item"
            );
        }
        assert!(snapshots.iter().all(|item| {
            item.label().is_none_or(|label| {
                !label.contains(FIRST_ROUTE_ID) && !label.contains(SECOND_ROUTE_ID)
            })
        }));
        let unavailable = snapshots
            .iter()
            .find(|item| item.label() == Some("Unavailable route · Saved, Offline"))
            .expect("unavailable saved route has an accessible node");
        assert_eq!(unavailable.role(), Some(gpui::Role::MenuItemRadio));
        assert_eq!(unavailable.disabled(), Some(true));
        assert_eq!(unavailable.checked(), Some(true));
        assert!(snapshots.iter().any(|item| {
            item.role() == Some(gpui::Role::MenuItem) && item.label() == Some("Manage providers…")
        }));
    });
}

#[gpui::test]
fn accessible_model_choices_support_keyboard_and_pointer(cx: &mut TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(fixture);
    open_matching_routes(&view, window);
    window.simulate_keystrokes("down enter");
    window.run_until_parked();
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).selected,
            Some(ModelChoiceTarget::Catalog {
                source_route: hull_runtime::RouteId::from(SECOND_ROUTE_ID),
                model: "same-model".to_owned(),
            })
        );
    });
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    let route_a = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("same-model, OpenAI-compatible 1"))
            .expect("first configured route accessible item")
            .bounds()
            .center()
    });
    window.simulate_click(route_a, gpui::Modifiers::default());
    window.run_until_parked();
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).selected,
            Some(ModelChoiceTarget::Catalog {
                source_route: hull_runtime::RouteId::from(FIRST_ROUTE_ID),
                model: "same-model".to_owned(),
            })
        );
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
