use super::super::*;
use gpui::{
    Context, Entity, EntityId, Render, TestAppContext, VisualTestContext, WindowAppearance,
};

fn explicit_target() -> SeatModelTarget {
    SeatModelTarget::Explicit(
        hull_core::SeatModelRoute::new(
            "anthropic:haiku",
            hull_core::SourceRevision::new(
                hull_core::ProjectRelativePath::new("routes/providers.json")
                    .expect("valid route path"),
                hull_core::ContentHash::sha256(b"route config"),
            ),
        )
        .expect("valid route target"),
    )
}

struct ModelMenuHarness {
    props: ComposerPillProps,
    selected: Option<SeatModelTarget>,
}

impl Render for ModelMenuHarness {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.props.theme;
        ComposerPill::new(self.props.clone())
            .handlers(ComposerPillHandlers {
                model_menu_open: Some(Rc::new(cx.listener(|this, open: &bool, _, cx| {
                    this.props.model_menu_open = *open;
                    if !open {
                        *this.props.model_menu.borrow_mut() = None;
                    }
                    cx.notify();
                }))),
                model_choice: Some(Rc::new(cx.listener(
                    |this, target: &SeatModelTarget, _, cx| {
                        this.selected = Some(target.clone());
                        this.props.model_menu_open = false;
                        cx.notify();
                    },
                ))),
                ..ComposerPillHandlers::default()
            })
            .model_chip(window, &theme)
    }
}

fn fixture(window: &mut Window, cx: &mut Context<ModelMenuHarness>) -> ModelMenuHarness {
    let focus = cx.focus_handle();
    ModelMenuHarness {
        selected: None,
        props: ComposerPillProps {
            id_prefix: "model-menu-test".to_owned(),
            editor: cx.new(|cx| TextareaState::new(window, cx)),
            input_label: "Work".to_owned(),
            send_label: "Send".to_owned(),
            empty_send_label: "Write work".to_owned(),
            max_width: 720.,
            show_schedule: false,
            show_routine: false,
            routine_selected: false,
            project: Some("Project".to_owned()),
            seat: Some("Seat".to_owned()),
            model: "Auto".to_owned(),
            model_choices: vec![
                ModelPickerChoice {
                    label: "Unavailable route".to_owned(),
                    detail: "Configuration changed".to_owned(),
                    target: None,
                    selected: false,
                    disabled_reason: Some("Choose another model".to_owned()),
                },
                ModelPickerChoice {
                    label: "Auto".to_owned(),
                    detail: "Configured host default".to_owned(),
                    target: Some(SeatModelTarget::HostDefault),
                    selected: true,
                    disabled_reason: None,
                },
                ModelPickerChoice {
                    label: "Claude Haiku".to_owned(),
                    detail: "Anthropic · anthropic:haiku".to_owned(),
                    target: Some(explicit_target()),
                    selected: false,
                    disabled_reason: None,
                },
            ],
            model_menu_open: false,
            model_menu: Rc::default(),
            model_menu_status: Some(
                "Local session: Unknown. Checked locally when this menu opened.".to_owned(),
            ),
            recovery_notice: None,
            error: None,
            notice: None,
            send_disabled_reason: None,
            progress: None,
            sending: false,
            model_picker_enabled: true,
            theme: Theme::for_appearance(WindowAppearance::Light, false),
            schedule_focus: focus.clone(),
            routine_focus: focus.clone(),
            focus_handles: ComposerPillFocusHandles {
                project: cx.focus_handle(),
                seat: cx.focus_handle(),
                model: focus,
                voice: cx.focus_handle(),
                voice_cancel: cx.focus_handle(),
                voice_stop: cx.focus_handle(),
                voice_discard: cx.focus_handle(),
                send: cx.focus_handle(),
                recovery_actions: Vec::new(),
            },
            focus_mode: ComposerFocusMode::Inline,
        },
    }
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

fn refresh_menu_after_credential_timeout(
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
                .disabled_reason = Some("Route became unavailable".to_owned());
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
                Some("Local session: Unknown (lookup timed out)".to_owned()),
                cx,
            );
        });
        assert!(view.read(cx).props.model_menu_open);
        assert_eq!(menu.entity_id(), menu_id);
        assert_eq!(
            menu.read(cx).status.as_deref(),
            Some("Local session: Unknown (lookup timed out)")
        );
        assert!(menu.read(cx).choices.iter().any(|choice| {
            choice.label == "Auto" && choice.target == Some(SeatModelTarget::HostDefault)
        }));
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
        assert!(view.read(cx).props.focus_handles.model.is_focused(window));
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
        assert!(view.read(cx).props.focus_handles.model.is_focused(window));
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

fn assert_keyboard_target_survives_loading(
    view: &Entity<ModelMenuHarness>,
    window: &mut VisualTestContext,
) {
    window.update(|_, cx| {
        let menu = view
            .read(cx)
            .props
            .model_menu
            .borrow()
            .clone()
            .expect("open menu");
        let mut loading_choices = view.read(cx).props.model_choices.clone();
        for choice in &mut loading_choices {
            choice.disabled_reason = Some("Wait for the saved selection to load".to_owned());
        }
        menu.update(cx, |menu, cx| {
            menu.update_contents(
                loading_choices,
                Some("Loading saved model selection…".to_owned()),
                cx,
            );
        });
        assert_eq!(
            menu.read(cx).selected,
            1,
            "saved model stays highlighted while routes are loading"
        );
        let loaded_choices = view.read(cx).props.model_choices.clone();
        menu.update(cx, |menu, cx| {
            menu.update_contents(loaded_choices, None, cx);
        });
        assert_eq!(
            menu.read(cx).selected,
            1,
            "saved model is highlighted after loading"
        );
        menu.update(cx, |menu, cx| menu.step(true, cx));
        assert_eq!(
            menu.read(cx).selected,
            2,
            "keyboard target differs from saved model"
        );
        let mut loading_choices = view.read(cx).props.model_choices.clone();
        for choice in &mut loading_choices {
            choice.disabled_reason = Some("Wait for the saved selection to load".to_owned());
        }
        menu.update(cx, |menu, cx| {
            menu.update_contents(
                loading_choices,
                Some("Loading saved model selection…".to_owned()),
                cx,
            );
        });
        let loaded_choices = view.read(cx).props.model_choices.clone();
        menu.update(cx, |menu, cx| {
            menu.update_contents(loaded_choices, None, cx);
        });
        assert_eq!(
            menu.read(cx).selected,
            2,
            "unsaved keyboard target survives transient loading"
        );
        menu.update(cx, |menu, cx| menu.step(false, cx));
        assert_eq!(
            menu.read(cx).selected,
            1,
            "restore saved target for navigation checks"
        );
    });
}

#[gpui::test]
fn model_menu_preserves_keyboard_target_across_refresh_and_falls_back_when_disabled(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let menu_id = open_model_menu(&view, window);
    assert_keyboard_target_survives_loading(&view, window);
    assert_navigation_skips_disabled_routes(&view, window);
    refresh_menu_after_credential_timeout(&view, menu_id, window, 1, false, true);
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
    refresh_menu_after_credential_timeout(&view, settings_menu_id, window, 3, false, false);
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
    refresh_menu_after_credential_timeout(&view, unavailable_menu_id, window, 1, true, false);
    window.simulate_keystrokes("escape");
    window.run_until_parked();
}
